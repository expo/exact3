//! Grey box: a capsule walks a grey field with landmarks, the camera follows, the
//! player jumps, and a press beside the beacon lights it. Its glow fades up over
//! half a second, a chime sounds, footsteps sound with the stride, wind plays, and
//! the page's HUD counts the beacons lit.
//!
//! The simulation is hostless. The player walks with the kinematic tier's
//! character: this game keeps its velocity, accelerates it toward the stick's
//! wish, brakes it with no wish, starts a ballistic hop from the ground, and
//! gives the walk each tick's motion; the walk keeps it on the ground and out of
//! the crates, the beacon and the field's four walls.
//!
//! A contact plays it too (`touch`): dragged, it is a stick; tapped, it acts;
//! flicked up, it jumps.

#![forbid(unsafe_code)]

#[cfg(not(target_os = "android"))]
pub mod drive;
pub mod host;
pub mod look;
pub mod touch;
mod walk;

use exact_game_collide::{self as collide, Collider, Shape};
use exact_game_core::math::{Pose, Vec3};
use exact_game_core::*;
use exact_game_input::{AxisConfig, Bindings};
use exact_game_physics_kinematic::{self as kinematic, Character};
use exact_game_spatial::Grid;

pub use walk::{Walker, ACCEL, BRAKE, GRAVITY, JUMP, SPEED};

/// Ticks a second.
pub const HZ: u32 = 60;
/// The seed a page and a window begin a field with.
pub const SEED: u64 = 7;
/// The capsule's radius and whole height, in metres.
pub const RADIUS: f32 = 0.4;
pub const HEIGHT: f32 = 1.8;
/// How near, across the ground, the player stands to a beacon it lights.
pub const REACH: f32 = 1.5;
/// Ticks a beacon's glow takes to reach full: half a second.
pub const GLOW_TICKS: u32 = 30;
/// Ground distance between two footsteps.
pub const STRIDE: f32 = 0.45;
/// Half the field's side: its walls stand there.
pub const FIELD: f32 = 20.0;
/// Where the beacon stands.
pub const BEACON_AT: Vec3 = Vec3::new(0.0, 0.75, -6.5);

/// A beacon was lit: its number, from one, emitted at the tick of the press.
pub const LIT: &str = "greybox.lit";

/// What a host or a scenario passes the game: whether it is paused, a seeded
/// mutation, and how many beacons stand beyond the first (a test's crowd).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Data)]
pub struct Args {
    pub paused: bool,
    pub seeded: Seeded,
    pub more: u16,
}

/// A retained mutation that a check must refuse.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Data)]
pub enum Seeded {
    #[default]
    None,
    /// A press lights the beacon from anywhere on the field.
    LightsFromAnywhere,
    /// The count of beacons lit is never published.
    CountUnpublished,
    /// Releasing the stick stops the player at once, with no braking.
    StopsAtOnce,
    /// A press of jump in the air starts another hop.
    JumpsInAir,
    /// A beacon's glow is declared again at every tick of its fade.
    GlowRewritten,
}

/// The rules a field was begun under, which a save keeps.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Data)]
pub struct Rules {
    pub seeded: Seeded,
}

/// A beacon: the tick it was lit at, once it is.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Data)]
pub struct Beacon {
    pub lit: Option<Tick>,
}

impl Beacon {
    /// Ground distance and whether a press here can light this beacon.
    pub fn approach(&self, here: Vec3, at: Vec3) -> (f32, bool) {
        let d = at - here;
        let distance = math::sqrt(d.x * d.x + d.z * d.z);
        (distance, self.lit.is_none() && distance <= REACH)
    }
}

/// A crate, a landmark on the field.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Data)]
pub struct Crate;

/// How many beacons are lit, which the HUD reads.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Data)]
pub struct Lit {
    pub beacons: u32,
}

components! {
    saved: [Walker, Beacon, Crate],
    resources: [Rules, Lit],
}

/// The game's identity, which a save carries: the number of its logic.
pub const IDENTITY: Identity = Identity {
    logic: 0x6772_6579_626f_7801,
    content: 0,
};

/// Player zero walks with WASD or arrows, looks with captured motion or IJKL,
/// jumps with Space and acts with E or Enter.
pub fn bindings() -> Bindings {
    let mut bindings = Bindings::new();
    let axis = AxisConfig::new(0.0, 1.0).expect("the unit axis is valid");
    let arrows = ["ArrowUp", "ArrowDown", "ArrowLeft", "ArrowRight"];
    for keys in [["KeyW", "KeyS", "KeyA", "KeyD"], arrows] {
        bindings
            .bind_composite(Player(0), "move", keys, axis)
            .expect("the walking keys are distinct");
    }
    bindings
        .bind_composite(
            Player(0),
            "look",
            ["KeyI", "KeyK", "KeyJ", "KeyL"],
            AxisConfig::new(0.0, 0.03125).unwrap(),
        )
        .expect("distinct look keys");
    bindings
        .bind_axis(
            Player(0),
            "look",
            exact_game_input::POINTER_MOTION,
            AxisConfig::new(0.0, 0.0025).unwrap(),
        )
        .expect("one motion binding");
    bindings
        .bind_axis(
            Player(0),
            "move",
            "GamepadLeftStick",
            AxisConfig::new(0.15, 1.0).expect("left stick axis is valid"),
        )
        .expect("left stick binding is valid");
    for (action, key) in [
        ("act", "KeyE"),
        ("act", "Enter"),
        ("act", "GamepadEast"),
        ("jump", "Space"),
        ("jump", "GamepadSouth"),
    ] {
        bindings
            .bind_action(Player(0), action, key)
            .expect("each action's key is distinct");
    }
    bindings.validate().expect("the bindings are whole");
    bindings
}

/// The actions a page presses by name.
pub const ACTIONS: [&str; 2] = ["act", "jump"];

struct Field;
impl Grid for Field {
    const CELL: f32 = 2.0;
    const COARSE: u32 = 16;
}

struct Limits;
impl kinematic::Limits for Limits {
    const PAIRS: usize = 1;
}

fn at(x: f32, y: f32, z: f32) -> Transform {
    Transform(Pose {
        translation: Vec3::new(x, y, z),
        ..Pose::IDENTITY
    })
}

fn solid(half: Vec3) -> Collider {
    Collider::new(Shape::Box { half })
}

/// A number from `low` to below `high`, drawn by key.
fn drawn(w: &World, n: u32, purpose: &str, low: f32, high: f32) -> f32 {
    let bits = w.roll_n("greybox.crate", purpose, n) >> 40;
    low + (high - low) * (bits as f32 / (1u32 << 24) as f32)
}

/// The player, the one walker.
pub fn player(w: &World) -> Entity {
    let mut found = None;
    w.query::<&Walker>().for_each_entity(|e, _| found = Some(e));
    found.expect("the field has its player")
}

pub struct Greybox;

impl Game for Greybox {
    type Args = Args;

    fn registration() -> Registration {
        let registration = Registration::new()
            .hz(HZ)
            .pause("paused")
            .list(list())
            .list(publish::list())
            .list(exact_game_audio::list())
            .list(exact_game_3d::list())
            .list(exact_game_3d::glow_list())
            .list(exact_game_render_core::list())
            .list(exact_game_post::grade_list())
            .list(exact_game_post::tone_map_list());
        #[cfg(feature = "screen-hud")]
        let registration = registration.list(exact_game_2d::hud_list());
        kinematic::register::<Limits>(collide::register::<Field>(registration))
            .capability(None, |_| Box::<touch::Held>::default())
    }

    fn setup(w: &mut World, args: &Args) {
        w.insert_resource(Rules {
            seeded: args.seeded,
        });
        w.insert_resource(Lit::default());
        w.spawn((at(0.0, -0.5, 0.0), solid(Vec3::new(FIELD, 0.5, FIELD))));
        for (x, z, half) in [
            (FIELD + 0.5, 0.0, Vec3::new(0.5, 2.0, FIELD + 1.0)),
            (-FIELD - 0.5, 0.0, Vec3::new(0.5, 2.0, FIELD + 1.0)),
            (0.0, FIELD + 0.5, Vec3::new(FIELD + 1.0, 2.0, 0.5)),
            (0.0, -FIELD - 0.5, Vec3::new(FIELD + 1.0, 2.0, 0.5)),
        ] {
            w.spawn((at(x, 2.0, z), solid(half)));
        }
        let character = Character::new(RADIUS, HEIGHT);
        let standing = HEIGHT / 2.0 + character.skin;
        w.spawn((at(0.0, standing, 0.0), character, Walker::default()));
        for n in 1..=3 {
            let x = drawn(w, n, "greybox.crate.x", 3.0, 12.0);
            let z = drawn(w, n, "greybox.crate.z", -12.0, 8.0);
            w.spawn((at(x, 0.5, z), solid(Vec3::splat(0.5)), Crate));
        }
        let [x, y, z] = [BEACON_AT.x, BEACON_AT.y, BEACON_AT.z];
        let ball = Collider::new(Shape::Sphere { radius: 0.5 });
        w.spawn((at(x, y, z), ball, Beacon::default()));
        // A crowd beyond the first, in rows behind the field's far half.
        for n in 0..args.more {
            let (column, row) = (f32::from(n % 32), f32::from(n / 32));
            let place = at(column - 15.5, 0.75, -10.0 - row * 0.25);
            w.spawn((place, Beacon::default()));
        }
    }

    fn tick(w: &mut World, input: &Input, args: &Args) {
        step::<0>(w, input, args);
    }

    fn present(read: &Read, out: &mut Present, settings: &Settings) {
        look::present(read, out, settings);
    }

    fn view(read: &Read, view: &mut ViewTick) {
        look::view(read, view);
    }
}

/// Touch's stick, tap and flick: the parts of touch a seeded `step` drops.
#[doc(hidden)]
pub mod dropped {
    pub const STICK: u8 = 1;
    pub const TAP: u8 = 2;
    pub const FLICK: u8 = 4;
}

/// The game's tick. A bit of `DROPPED` drops a part of touch ([`dropped`]): the
/// seeds a check of touch must refuse, which the game never instantiates.
#[doc(hidden)]
pub fn step<const DROPPED: u8>(w: &mut World, input: &Input, _: &Args) {
    let seeded = w.resource::<Rules>().seeded;
    let player = player(w);
    let controls = input.player(Player(0));
    let mut touched = touch::read(w, controls.pointers());
    touched.stick = if DROPPED & dropped::STICK == 0 {
        touched.stick
    } else {
        [0.0; 2]
    };
    touched.act &= DROPPED & dropped::TAP == 0;
    touched.jump &= DROPPED & dropped::FLICK == 0;
    // Keys that move the player steer over a held contact.
    let keys = controls.axis("move");
    let [x, y] = if keys == [0.0; 2] && touched.stick != [0.0; 2] {
        touched.stick
    } else {
        keys
    };
    let [right, up] = controls.axis("look");
    let mut rotation = w.require::<Transform>(player).0.rotation;
    if [right, up] != [0.0; 2] {
        use exact_game_core::math::Quat;
        let ahead = rotation.rotate(-Vec3::Z);
        let yaw = math::atan2(-ahead.x, -ahead.z) - right;
        let pitch = (math::atan2(ahead.y, math::sqrt(ahead.x * ahead.x + ahead.z * ahead.z)) + up)
            .clamp(-1.45, 1.45);
        rotation = Quat::from_axis_angle(Vec3::Y, yaw) * Quat::from_axis_angle(Vec3::X, pitch);
        w.require_mut::<Transform>(player).0.rotation = rotation;
    }
    let wish = if rotation == math::Quat::IDENTITY {
        Vec3::new(x, 0.0, -y)
    } else {
        let front = rotation.rotate(-Vec3::Z);
        let flat = Vec3::new(front.x, 0.0, front.z).normalize_or_zero();
        Vec3::new(-flat.z, 0.0, flat.x) * x + flat * y
    };
    let jump = controls.pressed("jump") | touched.jump;
    let steps = walk::step(w, player, wish, jump, seeded);
    for n in 0..steps {
        let bits = w.roll_n(player, "greybox.footstep.pitch", n) >> 40;
        let pitch = 0.94 + 0.12 * (bits as f32 / (1u32 << 24) as f32);
        exact_game_audio::play(w, host::FOOTSTEP)
            .at(player)
            .gain(exact_game_audio::Gain::new(0.4))
            .pitch(exact_game_audio::Pitch::new(pitch));
    }
    if controls.pressed("act") | touched.act {
        light(w, player, seeded);
    }
}

/// Lights the nearest unlit beacon within reach across the ground, if any: its
/// lit tick saved, the chime at it, the count raised and the beacon's number
/// emitted.
fn light(w: &mut World, player: Entity, seeded: Seeded) {
    let here = w.require::<Transform>(player).0.translation;
    let mut nearest: Option<(f32, Entity)> = None;
    w.query::<(&Beacon, &Transform)>()
        .for_each_entity(|e, (beacon, place)| {
            let (across, reachable) = beacon.approach(here, place.0.translation);
            let anywhere = seeded == Seeded::LightsFromAnywhere && beacon.lit.is_none();
            if (reachable || anywhere) && nearest.is_none_or(|(best, _)| across < best) {
                nearest = Some((across, e));
            }
        });
    let Some((_, beacon)) = nearest else {
        return;
    };
    let now = w.tick();
    w.require_mut::<Beacon>(beacon).lit = Some(now);
    let beacons = {
        let mut lit = w.resource_mut::<Lit>();
        lit.beacons += 1;
        lit.beacons
    };
    w.emit(LIT, beacons);
    for (sound, gain) in [(host::CHIME, 0.3), (host::OVERTONE, 0.12)] {
        exact_game_audio::play(w, sound)
            .at(beacon)
            .gain(exact_game_audio::Gain::new(gain));
    }
}

/// The window: the field's start, its producers and sound, its bindings and its
/// view's size in points. `fn main() { exact_game_native::run(window()) }`.
#[cfg(all(
    feature = "native-window",
    any(target_os = "macos", target_os = "linux", target_os = "windows")
))]
pub fn window() -> exact_game_native::Options<Greybox> {
    let start = exact_game_native::Start::new(IDENTITY, Args::default())
        .seed(SEED)
        .producers(host::producers)
        .consumer(|run, reader| exact_game_native_sound::consumer(&host::sounds(), run, reader));
    exact_game_native::Options {
        title: "Grey box",
        start,
        bindings: Some(bindings()),
        size: [800.0, 600.0],
    }
}

#[cfg(not(target_arch = "wasm32"))]
mod hosted;
#[cfg(not(target_arch = "wasm32"))]
pub use hosted::{
    hosted, hosted_from_args, hosted_with_bundle, hosted_with_bundle_for, hosted_world,
    make_hosted, make_hosted_with_bundle,
};

#[cfg(target_vendor = "apple")]
pub use hosted::apple_world;
