//! A fixed-rate arena driven by actions and two axes.
#![forbid(unsafe_code)]
pub mod arena;
pub mod bots;
use bots::Brain;
mod fighter;
pub mod round;
pub mod weapons;
use exact_game_core::{
    math::{Pose, Vec3},
    *,
};
use exact_game_input::{Bindings, Composite};
use exact_game_physics_3d as physics;
pub use fighter::{place, Fighter, Intent};
pub use round::hud;
use round::{HitLog, Round, Score};
use weapons::Rocket;
pub use weapons::{Combat, Weapon};

pub struct ArenaShooter;
#[derive(Clone, Copy, Debug, Default, PartialEq, Data)]
pub enum Mode {
    Range,
    #[default]
    Duel,
    FreeForAll,
}
impl Mode {
    pub fn fighters(self) -> u8 {
        match self {
            Self::Range => 4,
            Self::Duel => 2,
            Self::FreeForAll => 8,
        }
    }
    fn spawn(self, slot: u8) -> [f32; 2] {
        if self == Self::Range && slot > 1 {
            [
                -2. + 2. * f32::from((slot - 2) % 3),
                12. - 3. * f32::from((slot - 2) / 3),
            ]
        } else {
            arena::SPAWNS[usize::from(slot - 1) % arena::SPAWNS.len()]
        }
    }
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Data)]
pub struct Args {
    pub mode: Mode,
    /// Zero selects the mode's usual population.
    pub opponents: u8,
    /// Zero selects the default skill.
    pub skill: f32,
    pub paused: bool,
}
impl From<Mode> for Args {
    fn from(mode: Mode) -> Self {
        Self {
            mode,
            ..Default::default()
        }
    }
}
#[derive(Default)]
struct Decisions {
    all: Vec<bots::Seen>,
    intents: Vec<(Entity, Intent)>,
    spots: Vec<Vec3>,
}
impl Scratch for Decisions {
    fn clear(&mut self) {
        self.all.clear();
        self.intents.clear();
    }
}
pub const HZ: u32 = 120;
pub const IDENTITY: Identity = Identity {
    logic: data::fnv1a(b"arena-shooter.1"),
    content: data::fnv1a(b"arena-blocks.1"),
};
components! { saved: [Fighter, Combat, Rocket, Score, Brain], resources:[Round,HitLog], }
pub(crate) fn at(translation: Vec3) -> Pose {
    Pose {
        translation,
        ..Pose::IDENTITY
    }
}
pub(crate) fn filter(layers: u32) -> physics::QueryFilter {
    physics::QueryFilter {
        layers,
        ..physics::QueryFilter::ALL
    }
}
pub fn bindings() -> Bindings {
    let mut b = Bindings::new();
    for (name, keys) in [
        ("move", Composite::wasd()),
        ("look", ["ArrowUp", "ArrowDown", "ArrowLeft", "ArrowRight"]),
    ] {
        b.bind_composite(Player(0), name, keys, Default::default())
            .expect("distinct axis keys");
    }
    for (name, key) in [
        ("jump", "Space"),
        ("sprint", "ShiftLeft"),
        ("sprint", "ShiftRight"),
        ("slide", "KeyC"),
        ("slide", "ControlLeft"),
        ("fire", "KeyF"),
        ("fire", "MouseLeft"),
        ("aim", "MouseRight"),
        ("reload", "KeyR"),
        ("rifle", "Digit1"),
        ("rocket", "Digit2"),
        ("knife", "Digit3"),
    ] {
        b.bind_action(Player(0), name, key)
            .expect("distinct action controls");
    }
    b.validate().expect("unambiguous arena bindings");
    b
}
impl Game for ArenaShooter {
    type Args = Args;
    fn registration() -> Registration {
        physics::register(
            Registration::new()
                .list(list())
                .paged::<HitLog>()
                .hz(HZ)
                .pause("paused"),
        )
    }
    fn setup(w: &mut World, args: &Args) {
        let mode = args.mode;
        let count = if args.opponents == 0 {
            mode.fighters()
        } else {
            args.opponents.min(24) + 1
        };
        physics::initialize(w, Some(physics::Limits::sized(32 + u32::from(count), 4, 1)));
        w.resource_mut::<physics::PhysicsConfig>().dt = w.dt();
        arena::build(w);
        w.insert_resource(Round::first());
        w.insert_resource(HitLog::default());
        for slot in 1..=count {
            let e = fighter::spawn(w, slot);
            w.insert(e, Score::default());
            place(w, e, mode.spawn(slot));
            if slot > 1 {
                w.insert(
                    e,
                    Brain {
                        dummy: mode == Mode::Range,
                        skill: if args.skill > 0. {
                            args.skill.min(1.)
                        } else {
                            0.55
                        },
                        range: 11.,
                        ..Default::default()
                    },
                );
            }
            if mode == Mode::Range && slot > 1 {
                w.require_mut::<Fighter>(e).yaw = std::f32::consts::PI;
            }
        }
    }
    fn tick(w: &mut World, input: &Input, args: &Args) {
        if round::frozen(w, args.mode) {
            return;
        }
        w.with_scratch::<Decisions, _>(|w, choices| {
            bots::snapshot(w, &mut choices.all);
            if choices.spots.is_empty() {
                choices.spots = arena::cover_points();
            }
            for &actor in &choices.all {
                let intent = if actor.f.slot == 1 {
                    Intent::player(input, w.dt())
                } else {
                    bots::think(w, actor, &choices.all, &choices.spots)
                };
                choices.intents.push((actor.e, intent));
            }
            for &(e, ref intent) in &choices.intents {
                fighter::step(w, e, intent);
            }
            physics::step(w).expect("arena physics step");
            let mut hits = Vec::new();
            for &(e, ref intent) in &choices.intents {
                weapons::act(w, e, intent, &mut hits);
            }
            weapons::fly(w, &mut hits);
            round::score(w, hits);
            round::finish(w);
        });
    }
}
