//! Drift as a person plays it, in a page or on a host's surface: its sprites
//! and props in place, a receipt of the last pointer, and the first body moved
//! by held `left` and `right` or by a held contact dragged across, stepped by
//! [`tick_pinned`]. One game for every mount, so their saves and hashes agree.
use super::*;
use exact_game_core::data::{DecodeError, Reader, Writer};
use exact_game_core::{Capability, Cost, Entity, Pointer, PointerPhase};
use std::any::Any;

/// The game's identity (LLP 1183.000 F7), which its saves carry and a load checks:
/// the number of its logic, which changes when a change makes an older save mean
/// something else. It reads no simulation content.
pub const IDENTITY: Identity = Identity {
    logic: 0x6472_6966_7401,
    content: 0,
};

/// What a mount gives the game. `panic_at` is read only by a page's probes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Data)]
pub struct Args {
    pub bodies: u32,
    pub rest: bool,
    pub panic_at: u64,
}

impl Default for Args {
    fn default() -> Self {
        Self {
            bodies: 64,
            rest: false,
            panic_at: 0,
        }
    }
}

/// Where the last pointer was.
#[derive(Clone, Copy, Debug, PartialEq, Data)]
pub struct Receipt {
    pub pointer: [i32; 2],
}

/// A held contact that steers the first body: its view, where it went down and
/// where it is, in a pointer's units. Its save is those five words, little-endian.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Drag {
    pub view: u32,
    pub anchor: [i32; 2],
    pub at: [i32; 2],
}

/// The world's held drag, from a contact's `Down` to its `Up` or `Cancel`. A
/// capability saves and hashes what it holds and nothing when it holds nothing,
/// so a world with no contact held saves the bytes, has the schema and hashes
/// as it did before contacts steered, and a save in the middle of a drag keeps it.
#[derive(Debug, Default)]
pub struct Held {
    pub drag: Option<Drag>,
    /// The drag's writes since the world was made: counted in a development
    /// build only, for the tick's cost check.
    #[cfg(debug_assertions)]
    pub writes: u64,
}

impl Capability for Held {
    fn name(&self) -> &'static str {
        "drift.drag"
    }
    fn checkpoint(&self) -> Box<dyn Any> {
        match self.drag {
            Some(drag) => Box::new(drag),
            None => Box::new(()),
        }
    }
    fn restore(&mut self, checkpoint: &dyn Any) {
        self.drag = if let Some(drag) = checkpoint.downcast_ref::<Drag>() {
            Some(*drag)
        } else {
            checkpoint
                .downcast_ref::<()>()
                .expect("a drag's checkpoint");
            None
        };
    }
    fn save(&self, w: &mut Writer) {
        if let Some(drag) = &self.drag {
            w.u32(drag.view);
            for v in drag.anchor.into_iter().chain(drag.at) {
                w.i32(v);
            }
        }
    }
    fn load(&mut self, r: &mut Reader) -> Result<(), DecodeError> {
        self.drag = if r.is_empty() {
            None
        } else {
            Some(Drag {
                view: r.u32()?,
                anchor: [r.i32()?, r.i32()?],
                at: [r.i32()?, r.i32()?],
            })
        };
        Ok(())
    }
    fn checkpoint_cost(&self) -> Cost {
        Cost::Bytes(if self.drag.is_some() {
            std::mem::size_of::<Drag>() as u64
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

/// How far across a contact moves before it steers: 12 points, in a pointer's
/// sixty-fourths of a point.
pub const DEAD: i32 = 12 * 64;

components! { resources: [Receipt], }

fn base(args: &Args) -> super::Args {
    super::Args {
        bodies: args.bodies,
        movers: if args.rest { 0 } else { 2 },
        ..super::Args::default()
    }
}

/// What every mount of the game draws with.
pub fn producers(renderer: &mut exact_game_render_core::Renderer) {
    renderer.add(sprites());
    renderer.add(meshes());
}

pub struct Drift;

impl Game for Drift {
    type Args = Args;

    fn registration() -> Registration {
        super::Drift::registration()
            .list(list())
            .capability(None, |_| Box::<Held>::default())
    }

    fn setup(world: &mut World, args: &Args) {
        super::Drift::setup(world, &base(args));
        world.insert_resource(Receipt { pointer: [0, 0] });
        place_picture(world);
    }

    fn tick(world: &mut World, input: &Input, args: &Args) {
        step::<true>(world, input, args);
    }

    fn present(world: &Read, present: &mut Present, settings: &Settings) {
        super::Drift::present(world, present, settings);
    }

    fn view(world: &Read, view: &mut ViewTick) {
        super::Drift::view(world, view);
    }
}

/// The game's tick. With `TOUCH` false a contact steers nothing: the seed a
/// check of touch steering must refuse, which the game never instantiates.
#[doc(hidden)]
pub fn step<const TOUCH: bool>(world: &mut World, input: &Input, args: &Args) {
    tick_pinned(world, input, &base(args));
    let player = input.player(Player(0));
    for pointer in player.pointers() {
        world.resource_mut::<Receipt>().pointer = pointer.position;
    }
    let touch = if TOUCH {
        drag(world, player.pointers())
    } else {
        0
    };
    // Held keys steer over a held contact, even both held, which cancel.
    let (left, right) = (player.held("left"), player.held("right"));
    let direction = if left || right {
        i32::from(right) - i32::from(left)
    } else {
        touch
    };
    if direction != 0 {
        if let Some(e) = first(world) {
            let position = {
                let mut body = world.require_mut::<Body>(e);
                body.position.x += direction as f32 * 0.25;
                body.position
            };
            *world.require_mut::<Transform>(e) = Transform(at(position));
        }
    }
}

fn first(world: &World) -> Option<Entity> {
    world.query::<&Body>().iter().next().map(|(e, _)| e)
}

/// Follows the tick's pointer events from the held drag, keeps it while its
/// contact is held, and returns the steer the drag gives now: -1, 0 or 1. Its
/// work is the tick's events and one write of the drag at most.
fn drag<'a>(world: &mut World, pointers: impl Iterator<Item = &'a Pointer>) -> i32 {
    let held = world.capability_mut::<Held>();
    let now = pointers.fold(held.drag, follow);
    if now != held.drag {
        held.set(now);
    }
    now.map_or(0, steer)
}

impl Held {
    /// Writes the held drag.
    #[doc(hidden)]
    pub fn set(&mut self, drag: Option<Drag>) {
        self.drag = drag;
        #[cfg(debug_assertions)]
        {
            self.writes += 1;
        }
    }
}

/// The drag after one pointer event: a `Down` begins one, a `Move` of its view
/// carries it, and an `Up` or `Cancel` of its view ends it.
pub fn follow(drag: Option<Drag>, pointer: &Pointer) -> Option<Drag> {
    let mine = drag.filter(|d| d.view == pointer.view);
    match pointer.phase {
        PointerPhase::Down => Some(Drag {
            view: pointer.view,
            anchor: pointer.position,
            at: pointer.position,
        }),
        PointerPhase::Move => match mine {
            Some(d) => Some(Drag {
                at: pointer.position,
                ..d
            }),
            None => drag,
        },
        PointerPhase::Up | PointerPhase::Cancel => match mine {
            Some(_) => None,
            None => drag,
        },
    }
}

/// The steer a drag gives: right past [`DEAD`] across from where it went down,
/// left past it the other way, and none within it. The distance is taken in
/// 64 bits, so contacts at the two ends of a pointer's range steer and do not
/// overflow.
pub fn steer(drag: Drag) -> i32 {
    let across = i64::from(drag.at[0]) - i64::from(drag.anchor[0]);
    let dead = i64::from(DEAD);
    i32::from(across > dead) - i32::from(across < -dead)
}
