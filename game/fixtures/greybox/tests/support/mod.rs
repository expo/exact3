//! A field in a session that takes device events under the game's own bindings,
//! as a window or a whole-game page plays it, and what a test reads of it.
#![allow(dead_code)]

use exact_game_core::math::Vec3;
use exact_game_core::{data, InputEvent, InputKind, Outbound, Player, Settings, Sim, Transform};
use exact_game_greybox::*;
use exact_game_session::{DeviceEvent, Origin, Session};

/// The view a session attaches, in points at a scale.
pub const POINTS: [f32; 2] = [800.0, 600.0];

/// A field begun under `args`, its view attached and its bindings installed.
pub fn session(args: Args) -> Session {
    let mut session = Session::new(1, 0);
    let bytes = data::encode(&args);
    session
        .make(|| {
            Ok(Origin::of::<Greybox>(
                IDENTITY,
                bytes,
                SEED,
                host::producers,
            ))
        })
        .expect("the field is made");
    session
        .attach(exact_game_core::ViewId(0), POINTS, 1.0)
        .expect("the view attaches");
    session.devices(bindings()).expect("the bindings install");
    session
}

/// A key goes down or up, by its W3C code.
pub fn key(session: &mut Session, code: &str, down: bool) {
    session
        .device(DeviceEvent::Key(code.into(), down))
        .expect("the key is taken");
}

/// Runs `ticks` ticks.
pub fn run(session: &mut Session, ticks: u64) {
    session.advance(ticks).expect("the field advances");
}

/// Reads the simulation.
pub fn read<T>(session: &mut Session, f: impl FnOnce(&Sim) -> T) -> T {
    session.read(f).expect("the session is ready")
}

/// A field as a bare simulation, driven by the inputs the bindings make.
pub fn field(args: Args) -> Sim {
    Sim::new::<Greybox>(args, SEED, IDENTITY).expect("the field is made")
}

/// Admits `kind` for player zero at the next tick.
pub fn admit(sim: &mut Sim, kind: InputKind) {
    let at = sim.tick();
    let event = InputEvent {
        at,
        player: Player(0),
        kind,
    };
    sim.input(event).expect("the input is admitted");
}

/// The `move` axis, as the bindings make it from W and S, A and D.
pub fn axis(sim: &mut Sim, value: [f32; 2]) {
    admit(sim, InputKind::Axis("move".into(), value));
}

/// An action pressed for one tick, then released.
pub fn tap(sim: &mut Sim, action: &str) {
    admit(sim, InputKind::Pressed(action.into()));
    sim.step(1);
    admit(sim, InputKind::Released(action.into()));
}

/// Where the player stands.
pub fn position(sim: &Sim) -> Vec3 {
    let world = sim.world();
    let player = world_player(sim);
    world.get::<Transform>(player).unwrap().0.translation
}

/// The player entity.
pub fn world_player(sim: &Sim) -> exact_game_core::Entity {
    let mut found = None;
    sim.world()
        .query::<&Walker>()
        .for_each_entity(|e, _| found = Some(e));
    found.unwrap()
}

/// The beacon's lit tick.
pub fn lit(sim: &Sim) -> Option<u64> {
    let mut found = None;
    sim.world()
        .query::<&Beacon>()
        .for_each(|b| found = b.lit.map(|t| t.0));
    found
}

/// What the HUD reads, after a present: the count, or none when unpublished.
pub fn published(sim: &mut Sim) -> Option<u32> {
    sim.present(&Settings::default());
    let found = sim.looks().publications().find(|p| p.name() == "beacons");
    found.map(|p| data::decode::<Lit>(p.bytes()).unwrap().beacons)
}

/// Every one-shot sound played so far, by sound id, with the tick it was cued
/// at: the audio crate's play cues, confirmed and delivered.
pub fn played(sim: &mut Sim) -> Vec<(u64, u64)> {
    if let Some(ran) = sim.tick().0.checked_sub(1) {
        sim.confirm(exact_game_core::Tick(ran)).unwrap();
    }
    let mut delivery = exact_game_core::Delivery::new(sim.lifetime());
    let out = sim
        .deliver(&mut delivery, exact_game_core::Policy::Live)
        .unwrap();
    out.into_iter()
        .filter_map(|o| match o {
            Outbound::Cue(cue) if cue.key.kind == exact_game_audio::PLAY.id => {
                let play = cue.value::<exact_game_audio::Play>().unwrap();
                Some((cue.key.tick.0, play.sound.0))
            }
            _ => None,
        })
        .collect()
}
