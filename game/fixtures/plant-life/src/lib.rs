//! Plant Life: plant seeds, tend crops, harvest fruit, sell it and expand the garden.
//!
//! The simulation is hostless. Growth is a schedule of events in garden time, so a
//! tick costs what is due in it, and a garden closed for a while is told how long
//! and brought forward over the span at once, as if it had ticked through it.
//! A player's actions arrive as bound actions or as one typed message, `COMMAND`;
//! what an action did leaves as a `NOTE` cue; everything a picture and a HUD read
//! is declared as looks in `present`.

#![forbid(unsafe_code)]

pub mod art;
pub mod balance;
pub mod contract_hud;
#[cfg(any(debug_assertions, exact_game_development))]
pub mod development_commands;
#[cfg(not(target_arch = "wasm32"))]
pub mod diagnostics;
pub mod drawn;
pub mod farm;
#[development_only]
pub use development_commands::Development;
pub mod garden;
pub mod gardener;
pub mod host;
pub mod hud;
#[cfg(not(target_arch = "wasm32"))]
pub mod indirect_ambient;
pub mod look;
mod paged;
pub mod picture;
pub mod play;
pub mod present;
pub mod published;
pub mod schedule;
pub mod tuning;
#[cfg(all(
    feature = "native-window",
    any(target_os = "macos", target_os = "linux", target_os = "windows")
))]
pub mod window;

use exact_game_core::math::Vec3;
use exact_game_core::*;
use exact_game_input::{AxisConfig, Bindings, Composite};

#[cfg(not(any(target_arch = "wasm32", target_os = "android")))]
pub use contract_hud::apple_world;
#[cfg(not(target_arch = "wasm32"))]
pub use contract_hud::{hosted_world, hosted_world_with_assets};
pub use drawn::{Drawn, Shown, PAGE};
pub use farm::{Farm, Plots, Shop, MAX_AWAY};
pub use garden::{Bagged, Census, Fruit, Plant, Sky, Weather};
pub use gardener::{Gardener, Gesture};
pub use hud::{Note, What};
pub use present::{
    BagRow, Clock, FruitLook, GardenerLook, PlantLook, PlotHud, ShopRow, Status, Timers,
};
pub use schedule::{GardenClock, Schedule};

/// The seed a page and a window begin a garden with, as the played session does.
pub const SEED: u64 = 7;

/// The topic of a [`Command`] sent into the world.
pub const COMMAND: &str = "plant-life.command";
/// The host's recorded absence in milliseconds.
pub const AWAY: &str = "plant-life.away";

/// What an action did, or why it did nothing: a [`Note`].
pub const NOTE: CueKind = CueKind::named("plant-life.note");
/// A seed went into the ground; from the new plant.
pub const PLANTED: CueKind = CueKind::named("plant-life.planted");
/// A plant was watered; from the plant.
pub const WATERED: CueKind = CueKind::named("plant-life.watered");
/// A plant was fed; from the plant.
pub const FED: CueKind = CueKind::named("plant-life.fed");
/// The can was refilled at the barrel.
pub const REFILLED: CueKind = CueKind::named("plant-life.refilled");
/// A fruit was picked; from its backpack row, with where it hung (a `Vec3`).
pub const PICKED: CueKind = CueKind::named("plant-life.picked");

/// What a player can ask of the garden. Bound actions and HUD buttons both arrive
/// as one of these.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Data)]
pub enum Command {
    // Tag 13 is reserved for the retired stress command; new variants use explicit tags from 14.
    /// Harvest what is ripe on the gardener's plot, or plant the seed in hand there.
    Act,
    Water,
    Refill,
    Feed,
    /// Buy one seed of a kind.
    Buy(u8),
    /// Hold seeds of a kind.
    Hold(u8),
    /// Sell one backpack fruit, or all of them.
    Sell(Entity),
    SellAll,
    /// Compost one backpack fruit into a dose of plant food.
    Compost(Entity),
    /// Deliver the market's current request.
    Deliver,
    HarvestAll,
    Expand,
    /// The garden was closed this many ticks: bring it forward. Each one adds its
    /// span, so a host that sends one twice brings the garden forward twice. A span
    /// past [`MAX_AWAY`] is refused, and changes nothing.
    Away(u64),
}

/// Where fruit is placed: in the world, or as a child of its plant.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Data)]
pub enum Placement {
    #[default]
    World,
    Child,
}

/// A retained mutation that a check must refuse.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Data)]
pub enum Seeded {
    #[default]
    None,
    /// Chance is addressed by the world's tick, not garden time.
    AwayByWorldTick,
    /// Bringing a garden forward moves its clock and runs none of its events.
    AwayDropsEvents,
    /// The gardener's stride is kept outside the save.
    StrideNotSaved,
    /// Watering spends a dose where it does nothing.
    WaterTwice,
    /// Feeding a fruit changes what its ripening draws.
    FeedRerolls,
    /// An obsolete stage event still advances its plant.
    ObsoleteGrows,
    /// A command whose bytes do not decode sells the whole backpack.
    SellAllOnUnreadable,
    /// The backpack's looks are declared again on every present.
    PublishEveryRow,
    /// Each tick visits every plant.
    VisitEveryPlant,
    /// No crop's model is drawn as its stand-in until its group arrives
    /// (development builds).
    StandInsOff,
    /// The second crop's model is not drawn as its stand-in (development builds).
    CropStandInOff,
}

/// What a host or a scenario passes the game.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Data)]
pub struct Args {
    pub paused: bool,
    pub placement: Placement,
    pub seeded: Seeded,
}

/// The rules a garden was begun under, which a save keeps: where its fruit is
/// placed, and the mutation, if any, that it runs.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Data)]
pub struct Rules {
    pub placement: Placement,
    pub seeded: Seeded,
}

components! {
    saved: [Plant, Fruit, Bagged, Gardener],
    looks: [PlantLook, FruitLook, BagRow, GardenerLook, PlotHud, Status, Timers, ShopRow, Clock],
    resources: [Rules, GardenClock, Schedule, Farm, Plots, Shop, Weather, Census],
    cues: [NOTE, PLANTED, WATERED, FED, REFILLED, PICKED],
}

/// The game's identity, which a save carries: the number of its logic, and the
/// digest of its balance as its content.
pub const IDENTITY: Identity = Identity {
    logic: 0x706c_616e_7401,
    content: balance::digest(),
};

/// Player zero's controls: walk with WASD (the `move` axis) or the arrows (the four
/// held directions, which a touch pad and a scenario press too); Space jumps; E
/// plants or harvests, Q waters, R refills, F feeds.
pub fn bindings() -> Bindings {
    let mut bindings = Bindings::new();
    let axis = AxisConfig::new(0.0, 1.0).expect("the unit axis is valid");
    bindings
        .bind_composite(Player(0), "move", Composite::wasd(), axis)
        .expect("the walking keys are distinct");
    for (action, key) in [
        ("act", "KeyE"),
        ("water", "KeyQ"),
        ("refill", "KeyR"),
        ("feed", "KeyF"),
        ("jump", "Space"),
        ("north", "ArrowUp"),
        ("south", "ArrowDown"),
        ("east", "ArrowRight"),
        ("west", "ArrowLeft"),
    ] {
        bindings
            .bind_action(Player(0), action, key)
            .expect("each action's key is distinct");
    }
    bindings.validate().expect("the bindings are whole");
    bindings
}

/// The actions bound to keys, in the order a tick applies them, and their commands.
pub const ACTIONS: [(&str, Command); 4] = [
    ("act", Command::Act),
    ("water", Command::Water),
    ("refill", Command::Refill),
    ("feed", Command::Feed),
];

pub struct PlantLife;

impl Game for PlantLife {
    type Args = Args;

    fn registration() -> Registration {
        Registration::new()
            .hz(balance::HZ)
            .pause("paused")
            .list(list())
            .paged::<Schedule>()
            .paged::<Plots>()
    }

    fn setup(w: &mut World, args: &Args) {
        let seed = w.roll("plant-life.garden", "plant-life.garden.seed");
        w.insert_resource(Rules {
            placement: args.placement,
            seeded: args.seeded,
        });
        w.insert_resource(GardenClock { away: 0, seed });
        w.insert_resource(Schedule::default());
        w.insert_resource(Farm::new());
        w.insert_resource(Plots {
            size: balance::START_SIZE,
            ..Plots::default()
        });
        w.insert_resource(Shop::default());
        w.insert_resource(Weather::default());
        w.insert_resource(Census::default());
        let mut at = Transform::default();
        at.0.translation = Vec3::ZERO;
        w.spawn((Gardener::new(), at));
        farm::restock(w, args.seeded, 0);
        garden::first_weather(w, args.seeded);
    }

    fn tick(w: &mut World, input: &Input, _: &Args) {
        let seeded = w.resource::<Rules>().seeded;
        if seeded == Seeded::VisitEveryPlant {
            let mut growing = 0u32;
            w.query::<&Plant>()
                .for_each(|p| growing += u32::from(p.stage < garden::MATURE));
            std::hint::black_box(growing);
        }
        schedule::run_due(w, seeded, schedule::now(w));
        for message in input.messages() {
            if message.topic == AWAY {
                match message
                    .value::<u64>()
                    .ok()
                    .and_then(|ms| ms.checked_mul(u64::from(balance::HZ)))
                {
                    Some(ms) => farm::apply(w, seeded, Command::Away(ms / 1000)),
                    None => {
                        w.cue(NOTE, None, Note::new(What::Unreadable));
                    }
                }
                continue;
            }
            if message.topic != COMMAND {
                continue;
            }
            match message.value::<Command>() {
                Ok(command) => farm::apply(w, seeded, command),
                Err(_) if seeded == Seeded::SellAllOnUnreadable => {
                    farm::apply(w, seeded, Command::SellAll)
                }
                Err(_) => {
                    w.cue(NOTE, None, Note::new(What::Unreadable));
                }
            }
        }
        development! { development_commands::tick(w, input); }
        let player = input.player(Player(0));
        let [x, y] = player.axis("move");
        let held = |action| f32::from(u8::from(player.held(action)));
        let axis = [
            x + held("east") - held("west"),
            y + held("north") - held("south"),
        ];
        gardener::walk(w, seeded, axis, player.pressed("jump"));
        for (action, command) in ACTIONS {
            if player.pressed(action) {
                farm::apply(w, seeded, command);
            }
        }
    }

    fn present(read: &Read, out: &mut Present, settings: &Settings) {
        present::present(read, out, settings);
    }

    fn view(_: &Read, _: &mut ViewTick) {}
}
