//! One contact as the player's controls: a virtual stick, a tap that acts and
//! an upward flick that jumps.
//!
//! A contact goes down at its anchor. Once it is farther than [`DEAD`] from the
//! anchor the stick is its offset over [`RADIUS`], with screen down as back, held
//! to the unit disk; within it the stick is at rest. Its `Up` ends it and, in
//! that tick, acts if it never left the dead zone and was held at most
//! [`TAP_TICKS`], or jumps if it was held at most [`FLICK_TICKS`] and let go at
//! least [`FLICK`] above the anchor and more up than across. A tap moves too
//! little to flick, so a tap beside the beacon lights it and never hops. A
//! `Cancel` ends it with neither.
//!
//! The world holds the contact in the capability [`Held`] from its `Down` to its
//! `Up` or `Cancel`. A capability saves and hashes what it holds and nothing when
//! it holds nothing, so a world with no contact held saves the bytes, has the
//! schema and hashes as it did before touch played it, and a save while a
//! contact is held keeps it.
//!
//! A tick's work is its pointer events, folded one by one, and one read of the
//! held contact; it writes the contact at most once, whatever the number of
//! events (`tests/touch.rs`).

use exact_game_core::data::{DecodeError, Reader, Writer};
use exact_game_core::math;
use exact_game_core::{Capability, Cost, Pointer, PointerPhase, Tick, World};
use std::any::Any;

/// A point, in a pointer's sixty-fourths.
pub const POINT: i32 = 64;
/// How far a contact moves from its anchor before the stick leaves rest, and
/// the farthest a tap may stray: 12 points.
pub const DEAD: i32 = 12 * POINT;
/// The offset that pushes the stick to its edge: 96 points.
pub const RADIUS: i32 = 96 * POINT;
/// The longest a tap is held, in ticks.
pub const TAP_TICKS: u64 = 18;
/// How far above its anchor a flick is let go: 48 points.
pub const FLICK: i32 = 48 * POINT;
/// The longest a flick is held, in ticks.
pub const FLICK_TICKS: u64 = 12;

/// A held contact: its view, where and at which tick it went down, where it is,
/// and whether it has been farther than [`DEAD`] from where it went down. Its
/// save is its view, anchor, tick, position and the flag, little-endian.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Touch {
    pub view: u32,
    pub anchor: [i32; 2],
    pub down: Tick,
    pub at: [i32; 2],
    pub strayed: bool,
}

/// The world's held contact.
#[derive(Debug, Default)]
pub struct Held {
    pub touch: Option<Touch>,
    /// The contact's writes since the world was made: counted in a development
    /// build only, for the tick's cost check.
    #[cfg(debug_assertions)]
    pub writes: u64,
}

impl Capability for Held {
    fn name(&self) -> &'static str {
        "greybox.touch"
    }
    fn checkpoint(&self) -> Box<dyn Any> {
        match self.touch {
            Some(touch) => Box::new(touch),
            None => Box::new(()),
        }
    }
    fn restore(&mut self, checkpoint: &dyn Any) {
        self.touch = if let Some(touch) = checkpoint.downcast_ref::<Touch>() {
            Some(*touch)
        } else {
            checkpoint
                .downcast_ref::<()>()
                .expect("a touch's checkpoint");
            None
        };
    }
    fn save(&self, w: &mut Writer) {
        if let Some(t) = &self.touch {
            w.u32(t.view);
            w.i32(t.anchor[0]);
            w.i32(t.anchor[1]);
            w.u64(t.down.0);
            w.i32(t.at[0]);
            w.i32(t.at[1]);
            w.bool(t.strayed);
        }
    }
    fn load(&mut self, r: &mut Reader) -> Result<(), DecodeError> {
        self.touch = if r.is_empty() {
            None
        } else {
            Some(Touch {
                view: r.u32()?,
                anchor: [r.i32()?, r.i32()?],
                down: Tick(r.u64()?),
                at: [r.i32()?, r.i32()?],
                strayed: r.bool()?,
            })
        };
        Ok(())
    }
    fn checkpoint_cost(&self) -> Cost {
        Cost::Bytes(if self.touch.is_some() {
            std::mem::size_of::<Touch>() as u64
        } else {
            0
        })
    }
    fn as_any(&self) -> &dyn Any {
        self
    }
    fn as_any_mut(&mut self) -> &mut dyn Any {
        self
    }
}

/// What touch asks of one tick.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Asked {
    /// The stick, right and ahead, within the unit disk.
    pub stick: [f32; 2],
    pub act: bool,
    pub jump: bool,
}

fn offset(touch: &Touch) -> [i64; 2] {
    [0, 1].map(|i| i64::from(touch.at[i]) - i64::from(touch.anchor[i]))
}

/// Whether the contact is farther than `distance` from its anchor. An offset
/// past `distance` on either axis is beyond it before anything is squared, so
/// the square of an offset across a pointer's whole range is never taken.
fn beyond(touch: &Touch, distance: i32) -> bool {
    let [x, y] = offset(touch);
    let d = i64::from(distance);
    x.abs() > d || y.abs() > d || x * x + y * y > d * d
}

/// The contact after one pointer event at tick `now`, and what its end asks.
pub fn follow(
    touch: Option<Touch>,
    pointer: &Pointer,
    now: Tick,
    asked: &mut Asked,
) -> Option<Touch> {
    let mine = touch.filter(|t| t.view == pointer.view);
    let moved = |t: Touch| {
        let mut t = Touch {
            at: pointer.position,
            ..t
        };
        t.strayed |= beyond(&t, DEAD);
        t
    };
    match (pointer.phase, mine) {
        (PointerPhase::Down, _) => Some(Touch {
            view: pointer.view,
            anchor: pointer.position,
            down: now,
            at: pointer.position,
            strayed: false,
        }),
        (PointerPhase::Move, Some(t)) => Some(moved(t)),
        (PointerPhase::Up, Some(t)) => {
            let t = moved(t);
            let held = now.0 - t.down.0;
            let [across, down] = offset(&t);
            asked.act |= !t.strayed && held <= TAP_TICKS;
            asked.jump |= held <= FLICK_TICKS && -down >= i64::from(FLICK) && -down > across.abs();
            None
        }
        (PointerPhase::Cancel, Some(_)) => None,
        (_, None) => touch,
    }
}

/// The largest `f32` below one.
const SHRINK: f32 = 1.0 - f32::EPSILON / 2.0;

/// The stick a held contact gives: at rest within [`DEAD`], else its offset over
/// [`RADIUS`] with up as ahead, held to the unit disk: `x * x + y * y <= 1` in
/// `f32` for every offset, which a division by the length alone can miss by a
/// rounding.
pub fn stick(touch: &Touch) -> [f32; 2] {
    if !beyond(touch, DEAD) {
        return [0.0; 2];
    }
    let [x, y] = offset(touch);
    let radius = RADIUS as f32;
    let [mut x, mut y] = [x as f32 / radius, -(y as f32) / radius];
    let sq = x * x + y * y;
    if sq > 1.0 {
        let length = math::sqrt(sq);
        [x, y] = [x / length, y / length];
        while x * x + y * y > 1.0 {
            [x, y] = [x * SHRINK, y * SHRINK];
        }
    }
    [x, y]
}

/// Follows the tick's pointer events from the held contact, keeps the contact
/// while it is held, and returns what touch asks of the tick.
pub fn read<'a>(w: &mut World, pointers: impl Iterator<Item = &'a Pointer>) -> Asked {
    let now = w.tick();
    let held = w.capability_mut::<Held>();
    let mut asked = Asked::default();
    let touch = pointers.fold(held.touch, |t, pointer| follow(t, pointer, now, &mut asked));
    if touch != held.touch {
        held.set(touch);
    }
    if let Some(touch) = &touch {
        asked.stick = stick(touch);
    }
    asked
}

impl Held {
    /// Writes the held contact.
    #[doc(hidden)]
    pub fn set(&mut self, touch: Option<Touch>) {
        self.touch = touch;
        #[cfg(debug_assertions)]
        {
            self.writes += 1;
        }
    }
}
