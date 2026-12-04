//! Built-in game registration for the standalone Android host (LLP 1183.014 N1, N11).
//!
//! Launching with no `game` intent extra opens the first registered game (`drift`).
//! An unknown name is refused by name so the Activity displays the sentence and exits.

use exact_game_core::{data, Game, Identity, Present, Read, Settings, Transform, ViewTick};
use exact_game_drift::{
    Args as DriftArgs, Body as DriftBody, Drift, PROPS as DRIFT_PROPS, SEED as DRIFT_SEED,
};
use exact_game_host::{Made, Refusal, WallTime};
use exact_game_hosted::{Bindings, DeviceEvent, HostSpec, HostedWorld, ReadingObserver};
use exact_game_session::Origin as GameOrigin;

/// Ordered list of built-in games; index 0 (`drift`) is the default when no extra is given (N1).
pub const REGISTERED_GAMES: &[&str] = &["drift", "wharf", "plant-life", "greybox"];

/// Resolve an optional intent `game` extra to a canonical registered game name (N1).
pub fn resolve_game_name(extra: Option<&str>) -> Result<&'static str, Refusal> {
    let Some(raw) = extra.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(REGISTERED_GAMES[0]);
    };
    REGISTERED_GAMES
        .iter()
        .copied()
        .find(|&known| known == raw)
        .ok_or_else(|| {
            Refusal(format!(
                "unknown game `{raw}`; registered games: {}; fix: pass a registered game name in the `game` intent extra",
                REGISTERED_GAMES.join(", ")
            ))
        })
}

/// Asset path inside the APK `assets/` folder for a game's baked Vulkan shader bundle (N11).
pub fn vulkan_bundle_asset_path(game_name: &str) -> String {
    format!("shaders/{game_name}.exm")
}

/// Drawn Drift wrapper attaching entity transforms and background props in `Game::setup`.
struct DrawnDrift;

impl Game for DrawnDrift {
    type Args = DriftArgs;

    fn registration() -> exact_game_core::Registration {
        Drift::registration()
    }

    fn setup(w: &mut exact_game_core::World, args: &DriftArgs) {
        Drift::setup(w, args);
        let mut bodies = Vec::new();
        w.query::<&DriftBody>()
            .for_each_entity(|e, b| bodies.push((e, b.position)));
        for (entity, position) in bodies {
            w.insert(
                entity,
                Transform(exact_game_core::math::Pose {
                    translation: exact_game_core::math::Vec3::new(position.x, position.y, 0.0),
                    ..exact_game_core::math::Pose::IDENTITY
                }),
            );
        }
        let (places, behind) = DRIFT_PROPS;
        for [x, y] in places {
            w.spawn(Transform(exact_game_core::math::Pose {
                translation: exact_game_core::math::Vec3::new(x, y, behind),
                ..exact_game_core::math::Pose::IDENTITY
            }));
        }
    }

    fn tick(w: &mut exact_game_core::World, input: &exact_game_core::Input, args: &DriftArgs) {
        Drift::tick(w, input, args);
    }

    fn present(w: &Read, p: &mut Present, settings: &Settings) {
        Drift::present(w, p, settings);
    }

    fn view(w: &Read, v: &mut ViewTick) {
        Drift::view(w, v);
    }
}

fn drift_producers(r: &mut exact_game_render_core::Renderer) {
    r.add(exact_game_drift::sprites());
    r.add(exact_game_drift::meshes());
}

fn wharf_bindings() -> Bindings {
    let mut b = Bindings::new();
    let _ = b.bind_action(exact_game_core::Player(0), "drop", "Space");
    let _ = b.bind_action(exact_game_core::Player(0), "left", "ArrowLeft");
    let _ = b.bind_action(exact_game_core::Player(0), "right", "ArrowRight");
    b
}

/// Construct a standalone silent [`HostedWorld`] for `game_name` (N1, N11, N14).
pub fn open_game_world(
    game_name: &str,
    arguments: &str,
    kept: Option<&[u8]>,
    now: WallTime,
    bundles: Vec<Vec<u8>>,
    observer: Option<ReadingObserver>,
) -> Result<Made<DeviceEvent>, Refusal> {
    let mut spec = match game_name {
        "drift" => HostSpec::standalone(
            |_| {
                Ok(GameOrigin::of::<DrawnDrift>(
                    Identity::default(),
                    data::encode(&DriftArgs::default()),
                    DRIFT_SEED,
                    drift_producers,
                ))
            },
            exact_game_drift::bindings(),
        ),
        "wharf" => HostSpec::standalone(
            |_| {
                Ok(GameOrigin::of::<exact_game_wharf::WharfGame>(
                    exact_game_wharf::IDENTITY,
                    data::encode(&exact_game_wharf::Args::default()),
                    1,
                    exact_game_wharf::producers,
                ))
            },
            wharf_bindings(),
        ),
        "plant-life" => HostSpec::standalone(
            |_| {
                Ok(GameOrigin::of::<
                    exact_game_plant_life::contract_hud::ContractWindowed,
                >(
                    exact_game_plant_life::IDENTITY,
                    data::encode(&exact_game_plant_life::Args::default()),
                    exact_game_plant_life::SEED,
                    exact_game_plant_life::host::producers,
                ))
            },
            exact_game_plant_life::drawn::bindings(),
        ),
        "greybox" => HostSpec::standalone(
            |_| {
                Ok(GameOrigin::of::<exact_game_greybox::Greybox>(
                    exact_game_greybox::IDENTITY,
                    data::encode(&exact_game_greybox::Args::default()),
                    exact_game_greybox::SEED,
                    exact_game_greybox::host::producers,
                ))
            },
            exact_game_greybox::bindings(),
        ),
        other => {
            return Err(Refusal(format!(
                "unknown game `{other}`; registered games: {}",
                REGISTERED_GAMES.join(", ")
            )));
        }
    };
    spec.bundles = bundles;
    spec.observer = observer;
    HostedWorld::open(spec, arguments, kept, now)
}
