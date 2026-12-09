//! Grey box played by one contact: dragged up, it walks the capsule to the
//! beacon, through a save, a rollback and a replay; tapped there, it lights the
//! beacon; flicked up, it hops; a `Cancel` ends the contact at once, so the walk
//! brakes and it neither acts nor hops; keys steer over it; a contact across a
//! pointer's whole range steers without overflow and the stick keeps to the unit
//! disk; an ended contact leaves the world as no contact would; and keys alone
//! save the same bytes, hash and load as before touch played the game, and a
//! replay recorded before touch plays to its pinned hash. Each `seeded_` test is
//! a failure the checks here must refuse.
// An Android build links neither the page's crates nor the scenario drive.
#![cfg(not(target_os = "android"))]

mod support;

use exact_game_core::{
    components, Capability, Cost, Data, ForkBudget, Game, Input, InputKind, Player, Pointer,
    PointerPhase, Present, Read, Registration, Settings, Sim, ViewTick, World,
};
use exact_game_greybox::touch::{self, Held, Touch, POINT};
use exact_game_greybox::*;
use exact_game_replay::{Capsule, Replay};
use exact_game_scenario::{
    Condition, ConditionValue, Expect, JournalRange, PlayerStart, Report, RunOutcome, Scenario,
    Start, Status, Step, ViewStart,
};
use support::*;

/// Grey box with the parts of touch `D` names dropped ([`dropped`]): the seeds.
struct Dropped<const D: u8>;

impl<const D: u8> Game for Dropped<D> {
    type Args = Args;
    fn registration() -> Registration {
        Greybox::registration()
    }
    fn setup(w: &mut World, args: &Args) {
        Greybox::setup(w, args);
    }
    fn tick(w: &mut World, input: &Input, args: &Args) {
        step::<D>(w, input, args);
    }
    fn present(read: &Read, out: &mut Present, settings: &Settings) {
        Greybox::present(read, out, settings);
    }
    fn view(read: &Read, view: &mut ViewTick) {
        Greybox::view(read, view);
    }
}

/// Grey box that writes the player's touch once for each pointer event: the
/// seed the cost check must refuse.
#[cfg(debug_assertions)]
struct EachEvent;

#[cfg(debug_assertions)]
impl Game for EachEvent {
    type Args = Args;
    fn registration() -> Registration {
        Greybox::registration()
    }
    fn setup(w: &mut World, args: &Args) {
        Greybox::setup(w, args);
    }
    fn tick(w: &mut World, input: &Input, args: &Args) {
        for pointer in input.player(Player(0)).pointers() {
            touch::read(w, std::iter::once(pointer));
        }
        step::<0>(w, input, args);
    }
    fn present(read: &Read, out: &mut Present, settings: &Settings) {
        Greybox::present(read, out, settings);
    }
    fn view(read: &Read, view: &mut ViewTick) {
        Greybox::view(read, view);
    }
}

/// Where every contact here goes down, in points.
const ANCHOR: [f32; 2] = [400.0, 300.0];

fn at(offset: [f32; 2]) -> [f32; 2] {
    [ANCHOR[0] + offset[0], ANCHOR[1] + offset[1]]
}

fn one_lit(read: &Read<'_>) -> ConditionValue {
    let beacons = read.resource::<Lit>().beacons;
    ConditionValue::new(beacons == 1, beacons.to_string())
}

/// Whether the player stands within reach of the beacon, across the ground.
fn in_reach(read: &Read<'_>) -> ConditionValue {
    let mut here = None;
    read.query::<(&Walker, &exact_game_core::Transform)>()
        .for_each(|(_, place)| here = Some(place.0.translation));
    let d = BEACON_AT - here.expect("the field has a player");
    let across = (d.x * d.x + d.z * d.z).sqrt();
    ConditionValue::new(across <= REACH, format!("{across:.2} m"))
}

/// The walk to the beacon by touch: a contact dragged 96 points up for 89 ticks,
/// with a save and a load and a rollback while it is held, let go, and a tap.
fn touch_walk<G: Game<Args = Args>>() -> Report {
    let args = Args::default();
    let start = Start::new(&args, SEED, IDENTITY)
        .player(PlayerStart::new(Player(0), &["act", "jump", "move"]))
        .view(ViewStart::new(0, 800.0, 600.0, 1.0));
    let p = |phase, offset| Step::pointer(Player(0), 0, phase, at(offset));
    let scenario = Scenario::new("touch walks to the beacon and a tap lights it", start)
        .step(p(PointerPhase::Down, [0.0, 0.0]))
        .step(p(PointerPhase::Move, [0.0, -96.0]))
        .step(Step::advance(43))
        .step(Step::save_load())
        .step(Step::advance(30))
        .step(Step::rollback(10))
        .step(Step::advance(24))
        .step(p(PointerPhase::Up, [0.0, -96.0]))
        .expect(Expect::message(LIT, 0, JournalRange::SinceLastStep))
        .expect(Expect::world(Condition::new(
            "the drag walked the player into the beacon's reach",
            in_reach,
        )))
        .step(p(PointerPhase::Down, [0.0, 0.0]))
        .step(p(PointerPhase::Up, [3.0, -2.0]))
        .expect(Expect::message(LIT, 1, JournalRange::SinceLastStep))
        .step(Step::advance(30))
        .step(Step::record_replay())
        .expect(Expect::world(Condition::new("one beacon is lit", one_lit)));
    #[cfg(debug_assertions)]
    let scenario = scenario.prove_scratch();
    scenario.run::<G>()
}

#[test]
fn touch_alone_walks_to_the_beacon_and_a_tap_lights_it() {
    let report = touch_walk::<Greybox>();
    println!("{report}");
    report.assert();
}

#[test]
fn seeded_touch_movement_dropped_is_refused() {
    let report = touch_walk::<Dropped<{ dropped::STICK }>>();
    println!("{report}");
    // The player never left where it began, 6.5 m from the beacon.
    refused_at(&report, "beacon's reach", "6.50 m");
}

#[test]
fn seeded_tap_to_act_dropped_is_refused() {
    let report = touch_walk::<Dropped<{ dropped::TAP }>>();
    println!("{report}");
    // The walk passed; the tap lit nothing.
    refused_at(
        &report,
        "`greybox.lit` since the last step exactly 1",
        "saw 0; messages: none",
    );
}

/// Asserts the run opened, every line before the first that did not pass
/// passed, and that line is the one naming `what` and failed having seen `seen`.
fn refused_at(report: &Report, what: &str, seen: &str) {
    assert!(matches!(report.outcome(), RunOutcome::Opened));
    let lines = report.lines();
    let at = lines.iter().position(|l| l.status != Status::Passed);
    let at = at.expect("a line fails");
    let line = &lines[at];
    assert_eq!(line.status, Status::Failed, "{line:?}");
    assert!(line.text.contains(what), "the first failure is {line:?}");
    assert_eq!(line.seen, seen);
    assert!(at > 0 && lines[..at].iter().all(|l| l.status == Status::Passed));
    println!("refused at line {at}: {line:?}");
}

fn field_of<G: Game<Args = Args>>() -> Sim {
    Sim::new::<G>(Args::default(), SEED, IDENTITY).expect("the field is made")
}

/// A contact event `offset` points from the anchor, admitted at the next tick.
fn contact(sim: &mut Sim, phase: PointerPhase, offset: [f32; 2]) {
    contact_at(sim, phase, at(offset).map(|v| (v * POINT as f32) as i32));
}

/// A contact event at `position`, in a pointer's units.
fn contact_at(sim: &mut Sim, phase: PointerPhase, position: [i32; 2]) {
    let pointer = Pointer {
        position,
        view_size: [800 * POINT as u32, 600 * POINT as u32],
        view: 0,
        phase,
        ray: None,
    };
    admit(sim, InputKind::Pointer(pointer));
}

/// The world's held contact, read through an edit that writes nothing.
fn held(sim: &mut Sim) -> Option<Touch> {
    sim.edit(|w| w.capability::<Held>().touch)
}

fn touches(sim: &mut Sim) -> usize {
    usize::from(held(sim).is_some())
}

/// The highest the player stands over `ticks` ticks, above where it stood.
fn rise(sim: &mut Sim, ticks: u64) -> f32 {
    let ground = position(sim).y;
    let mut top = ground;
    for _ in 0..ticks {
        sim.step(1);
        top = top.max(position(sim).y);
    }
    top - ground
}

/// How high a contact that goes down, moves `offset` and is let go `held`
/// ticks after its `Down` lifts the player.
fn lift<G: Game<Args = Args>>(offset: [f32; 2], held: u64, end: PointerPhase) -> f32 {
    let mut sim = field_of::<G>();
    sim.step(1);
    contact(&mut sim, PointerPhase::Down, [0.0, 0.0]);
    sim.step(1);
    contact(&mut sim, PointerPhase::Move, offset);
    sim.step(held - 1);
    contact(&mut sim, end, offset);
    let lifted = rise(&mut sim, 60);
    assert_eq!(touches(&mut sim), 0, "an ended contact leaves no touch");
    lifted
}

#[test]
fn a_flick_up_hops_and_a_tap_a_slow_drag_or_a_cancel_does_not() {
    let flick = lift::<Greybox>([4.0, -60.0], 4, PointerPhase::Up);
    assert!(flick > 1.0 && flick <= JUMP, "a flick hops {flick} m");
    assert_eq!(lift::<Greybox>([2.0, -2.0], 4, PointerPhase::Up), 0.0);
    let held = touch::FLICK_TICKS + 1;
    assert_eq!(lift::<Greybox>([4.0, -60.0], held, PointerPhase::Up), 0.0);
    assert_eq!(lift::<Greybox>([4.0, -60.0], 4, PointerPhase::Cancel), 0.0);
    // Up by more than a flick, but more across than up.
    assert_eq!(lift::<Greybox>([60.0, -50.0], 4, PointerPhase::Up), 0.0);
}

#[test]
fn seeded_the_flick_dropped_is_refused() {
    let flick = lift::<Dropped<{ dropped::FLICK }>>([4.0, -60.0], 4, PointerPhase::Up);
    assert_eq!(flick, 0.0);
}

/// A field walked by a contact dragged `offset` for 90 ticks, then ended by `end`.
fn walked_then(offset: [f32; 2], end: PointerPhase) -> Sim {
    let mut sim = field_of::<Greybox>();
    contact(&mut sim, PointerPhase::Down, [0.0, 0.0]);
    sim.step(1);
    contact(&mut sim, PointerPhase::Move, offset);
    sim.step(89);
    contact(&mut sim, end, offset);
    sim.step(1);
    sim
}

/// Ahead, to the beacon.
const AHEAD: [f32; 2] = [0.0, -96.0];

#[test]
fn a_cancel_ends_the_contact_at_once_and_the_walk_brakes_in_the_open() {
    // Left, where no crate, beacon or wall stands within ten metres.
    let mut sim = walked_then([-96.0, 0.0], PointerPhase::Cancel);
    assert_eq!(touches(&mut sim), 0, "the cancel ends the contact at once");
    let walked = position(&sim);
    assert!(
        walked.x < -4.0 && walked.z == 0.0,
        "walked left: {walked:?}"
    );
    sim.step(1);
    let braking = position(&sim);
    assert!(
        braking.x < walked.x,
        "it slides on as it brakes: {braking:?}"
    );
    sim.step(20);
    let rest = position(&sim);
    sim.step(10);
    assert_eq!(position(&sim), rest, "the player has stopped");
    assert!(rest.x > -FIELD + 5.0, "short of the wall: {rest:?}");
    assert_eq!(rest.y, walked.y, "nor has it hopped");
    assert_eq!(sim.world().resource::<Lit>().beacons, 0);
}

#[test]
fn a_cancelled_tap_beside_the_beacon_neither_acts_nor_hops() {
    let mut sim = walked_then(AHEAD, PointerPhase::Up);
    sim.step(30);
    contact(&mut sim, PointerPhase::Down, [0.0, 0.0]);
    sim.step(1);
    contact(&mut sim, PointerPhase::Cancel, [0.0, 0.0]);
    sim.step(1);
    assert_eq!(touches(&mut sim), 0, "the cancel ends the contact at once");
    assert_eq!(sim.world().resource::<Lit>().beacons, 0);
    assert_eq!(rise(&mut sim, 30), 0.0);
    // The same tap let go lights it, and does not hop.
    contact(&mut sim, PointerPhase::Down, [0.0, 0.0]);
    sim.step(1);
    contact(&mut sim, PointerPhase::Up, [0.0, 0.0]);
    sim.step(1);
    assert_eq!(sim.world().resource::<Lit>().beacons, 1);
    assert_eq!(rise(&mut sim, 30), 0.0);
}

#[test]
fn only_a_short_contact_that_never_strays_acts() {
    let mut sim = walked_then(AHEAD, PointerPhase::Up);
    sim.step(30);
    let tap = |sim: &mut Sim, path: &[[f32; 2]], held: u64| {
        contact(sim, PointerPhase::Down, [0.0, 0.0]);
        for offset in path {
            sim.step(1);
            contact(sim, PointerPhase::Move, *offset);
        }
        sim.step(held - path.len() as u64);
        contact(sim, PointerPhase::Up, [0.0, 0.0]);
        sim.step(1);
        sim.world().resource::<Lit>().beacons
    };
    // Out past the dead zone and back, then held one tick too long.
    assert_eq!(tap(&mut sim, &[[13.0, 0.0], [0.0, 0.0]], 4), 0);
    assert_eq!(tap(&mut sim, &[], touch::TAP_TICKS + 1), 0);
    assert_eq!(
        tap(&mut sim, &[[12.0, 0.0], [0.0, 0.0]], touch::TAP_TICKS),
        1
    );
}

#[test]
fn the_stick_rests_in_the_dead_zone_and_keeps_to_the_unit_disk() {
    let held = |x: i32, y: i32| Touch {
        view: 0,
        anchor: [0, 0],
        down: exact_game_core::Tick(0),
        at: [x * POINT, y * POINT],
        strayed: false,
    };
    assert_eq!(touch::stick(&held(12, 0)), [0.0; 2]);
    assert_eq!(touch::stick(&held(0, -12)), [0.0; 2]);
    assert_eq!(touch::stick(&held(48, 0)), [0.5, 0.0]);
    assert_eq!(touch::stick(&held(0, -96)), [0.0, 1.0]);
    assert_eq!(touch::stick(&held(0, 192)), [0.0, -1.0]);
    let [x, y] = touch::stick(&held(-200, -200));
    assert!(x < 0.0 && y > 0.0 && x == -y);
    assert!((x * x + y * y) <= 1.0 && (x * x + y * y) > 0.9999);
    // An offset whose division by its length alone rounds past the disk.
    let [x, y] = touch::stick(&held(2, -217));
    assert!(x * x + y * y <= 1.0, "[{x}, {y}] is outside the disk");
    assert!(x > 0.0 && y > 0.9999);
    // A raw subpixel offset whose squared length exceeds 1 in f32 while sqrt rounds to 1.0.
    let subpixel = Touch {
        view: 0,
        anchor: [0, 0],
        down: exact_game_core::Tick(0),
        at: [6144, 2],
        strayed: false,
    };
    let [x, y] = touch::stick(&subpixel);
    assert!(
        x * x + y * y <= 1.0,
        "subpixel [6144, 2] -> [{x}, {y}] is outside the disk"
    );
    assert!(x > 0.9999 && y < 0.0);
    // Every whole-point offset out to twice the edge, in each quadrant.
    let mut outside = Vec::new();
    for x in -200..=200 {
        for y in -200..=200 {
            let [sx, sy] = touch::stick(&held(x, y));
            if sx * sx + sy * sy > 1.0 {
                outside.push([x, y]);
            }
        }
    }
    assert_eq!(outside, Vec::<[i32; 2]>::new(), "offsets outside the disk");
}

#[test]
fn a_contact_across_a_pointers_whole_range_steers_without_overflow() {
    let across = Touch {
        view: 0,
        anchor: [i32::MIN, 0],
        down: exact_game_core::Tick(0),
        at: [i32::MAX, 0],
        strayed: false,
    };
    assert_eq!(touch::stick(&across), [1.0, 0.0]);
    let down = Touch {
        anchor: [0, i32::MIN],
        at: [0, i32::MAX],
        ..across
    };
    assert_eq!(touch::stick(&down), [0.0, -1.0]);
    // Played: the contact goes down at one end and moves to the other.
    let mut sim = field_of::<Greybox>();
    contact_at(&mut sim, PointerPhase::Down, [i32::MIN, 0]);
    sim.step(1);
    contact_at(&mut sim, PointerPhase::Move, [i32::MAX, 0]);
    sim.step(20);
    let held = held(&mut sim).expect("the contact is held");
    assert!(held.strayed);
    let walked = position(&sim);
    assert!(
        walked.x > 0.5 && walked.z == 0.0,
        "walked right: {walked:?}"
    );
    contact_at(&mut sim, PointerPhase::Up, [i32::MAX, 0]);
    sim.step(1);
    assert_eq!(touches(&mut sim), 0);
    assert_eq!(sim.world().resource::<Lit>().beacons, 0);
}

#[test]
fn keys_steer_over_a_held_contact() {
    let mut sim = field_of::<Greybox>();
    contact(&mut sim, PointerPhase::Down, [0.0, 0.0]);
    contact(&mut sim, PointerPhase::Move, [0.0, -96.0]);
    axis(&mut sim, [1.0, 0.0]);
    sim.step(20);
    let keyed = position(&sim);
    assert!(
        keyed.x > 0.5 && keyed.z == 0.0,
        "the keys walk right: {keyed:?}"
    );
    axis(&mut sim, [0.0, 0.0]);
    sim.step(20);
    let ahead = position(&sim);
    assert!(ahead.z < -0.4, "then the contact walks ahead: {ahead:?}");
}

#[test]
fn a_save_while_a_contact_is_held_keeps_it_whole() {
    let mut sim = field_of::<Greybox>();
    sim.step(3);
    contact(&mut sim, PointerPhase::Down, [0.0, 0.0]);
    sim.step(1);
    contact(&mut sim, PointerPhase::Move, [-20.0, 30.0]);
    sim.step(1);
    contact(&mut sim, PointerPhase::Move, [-5.0, 6.0]);
    sim.step(2);
    let touch = held(&mut sim).expect("the contact is held");
    assert!(touch.strayed && touch.down.0 == 3, "{touch:?}");
    let mut loaded = Sim::load::<Greybox>(&sim.save()).expect("the save loads");
    assert_eq!(loaded.hash(), sim.hash());
    assert_eq!(
        held(&mut loaded),
        Some(touch),
        "the save keeps the contact whole"
    );
    // Strayed, it lights nothing when let go, loaded or not.
    for sim in [&mut sim, &mut loaded] {
        contact(sim, PointerPhase::Up, [0.0, 0.0]);
        sim.step(1);
    }
    assert_eq!(loaded.hash(), sim.hash());
}

#[test]
fn an_ended_contact_leaves_the_world_as_no_contact_would() {
    let mut touched = field_of::<Greybox>();
    let mut alone = field_of::<Greybox>();
    contact(&mut touched, PointerPhase::Down, [0.0, 0.0]);
    touched.step(2);
    assert_eq!(touches(&mut touched), 1);
    contact(&mut touched, PointerPhase::Up, [0.0, 0.0]);
    touched.step(1);
    contact(&mut touched, PointerPhase::Down, [0.0, 0.0]);
    touched.step(1);
    contact(&mut touched, PointerPhase::Cancel, [5.0, 0.0]);
    touched.step(1);
    alone.step(5);
    assert_eq!(touches(&mut touched), 0);
    assert_eq!(touched.hash(), alone.hash());
}

/// Grey box with the held contact registered as a saved column, as it was
/// before it was a capability: the seed the replay recorded before touch must
/// refuse, since a saved column is in a save's schema even with no row.
struct SavedContact;

#[derive(Clone, Copy, Data)]
struct Contact {
    view: u32,
    anchor: [i32; 2],
}

components! { saved: [Contact], }

impl Game for SavedContact {
    type Args = Args;
    fn registration() -> Registration {
        Greybox::registration().list(list())
    }
    fn setup(w: &mut World, args: &Args) {
        Greybox::setup(w, args);
    }
    fn tick(w: &mut World, input: &Input, args: &Args) {
        Greybox::tick(w, input, args);
    }
}

/// Plays `touch/walk.capsule.hex` to its end: the drive's walk by keys,
/// recorded by the build before touch played the game. Returns the hash it ends
/// at.
fn replayed<G: Game<Args = Args>>() -> Result<u64, exact_game_replay::Error> {
    let capsule = Capsule::decode(&hex(include_str!("touch/walk.capsule.hex")))?;
    let mut replay = Replay::open::<G>(&capsule, IDENTITY)?;
    replay.step_to(capsule.end_tick())?;
    Ok(replay.sim().hash())
}

#[test]
fn a_keyboard_replay_recorded_before_touch_plays_to_its_pin() {
    assert_eq!(
        replayed::<Greybox>().expect("the replay plays"),
        drive::PINNED
    );
}

#[test]
fn seeded_the_contact_saved_as_a_column_is_refused_by_the_replay() {
    let refused = replayed::<SavedContact>().expect_err("the schema differs");
    println!("{refused}");
    assert!(refused.to_string().contains("schema"), "{refused}");
}

/// Keys alone: the drive's walk, which `touch/walk.save.hex` continues: a save
/// at tick 45 of the walk, written by the build before touch played the game.
#[test]
fn keys_alone_save_hash_and_load_as_before_touch() {
    let last = drive::architecture_hashes().pop().expect("the drive pins");
    assert_eq!(last.world, drive::PINNED);
    let before = &hex(include_str!("touch/walk.save.hex"));
    // The walk's save is the bytes the build before wrote.
    let mut fresh = field_of::<Greybox>();
    axis(&mut fresh, [0.0, 1.0]);
    fresh.step(45);
    assert!(
        fresh.save() == *before,
        "the walk's save is the bytes it was"
    );
    let mut sim = Sim::load::<Greybox>(before).expect("a save from before loads");
    assert_eq!(sim.tick().0, 45);
    sim.step(45);
    axis(&mut sim, [0.0, 0.0]);
    sim.step(1);
    admit(&mut sim, InputKind::Pressed("act".into()));
    sim.step(1);
    admit(&mut sim, InputKind::Released("act".into()));
    sim.step(41);
    assert_eq!(sim.hash(), drive::PINNED);
}

#[test]
fn idle_contact_adds_zero_checkpoint_bytes_to_fork_budget() {
    let mut sim = field_of::<Greybox>();
    // `physics-kinematic` is Grey box's only other stateful capability; idle `greybox.touch` adds zero bytes.
    let base = sim
        .fork(ForkBudget { ticks: 1, bytes: 0 })
        .err()
        .expect("physics-kinematic charges its own checkpoint bytes");
    assert_eq!(base.capability, "physics-kinematic");
    let baseline = ForkBudget {
        ticks: 1,
        bytes: base.bytes,
    };
    assert_eq!(
        sim.edit(|w| w.capability::<Held>().checkpoint_cost()),
        Cost::Bytes(0)
    );
    // Before any contact, a fork at the pre-touch baseline succeeds and keeps the parent idle.
    let mut before = sim.fork(baseline).expect("idle contact adds zero bytes");
    contact(&mut before, PointerPhase::Down, [0.0, 0.0]);
    before.step(1);
    assert_eq!(touches(&mut sim), 0);
    // While a contact is held, the baseline budget is refused by `greybox.touch`,
    // and succeeds once the budget adds `size_of::<Touch>()`.
    contact(&mut sim, PointerPhase::Down, [0.0, 0.0]);
    contact(&mut sim, PointerPhase::Move, [0.0, -96.0]);
    sim.step(1);
    assert_eq!(
        sim.edit(|w| w.capability::<Held>().checkpoint_cost()),
        Cost::Bytes(std::mem::size_of::<Touch>() as u64)
    );
    let refused = sim
        .fork(baseline)
        .err()
        .expect("a held contact charges its checkpoint bytes");
    assert_eq!(refused.capability, "greybox.touch");
    assert_eq!(
        refused.bytes,
        base.bytes + std::mem::size_of::<Touch>() as u64
    );
    let mut during = sim
        .fork(ForkBudget {
            ticks: 1,
            bytes: refused.bytes,
        })
        .expect("a budget covering the held contact forks");
    during.step(1);
    // After release, the checkpoint drops back to zero bytes and restores `None`.
    contact(&mut sim, PointerPhase::Up, [0.0, -96.0]);
    sim.step(1);
    assert_eq!(touches(&mut sim), 0);
    assert_eq!(
        sim.edit(|w| w.capability::<Held>().checkpoint_cost()),
        Cost::Bytes(0)
    );
    let mut after = sim
        .fork(baseline)
        .expect("a released contact adds zero bytes again");
    after.step(1);
    assert_eq!(touches(&mut after), 0);
}

/// Clicking an unlocked field with a mouse to capture pointer lock sends only the primary
/// mouse button (never an absolute contact), so standing beside an unlit beacon and clicking
/// to capture must not light it; a touch tap afterward through the same session still lights it.
#[test]
fn a_mouse_capture_click_beside_the_beacon_does_not_light_it() {
    let mut s = exact_game_web::Session::new(1, 0);
    let mut bytes = exact_game_core::data::encode(&Args::default());
    bytes.extend(SEED.to_le_bytes());
    s.bytes = bytes;
    assert_eq!(s.make::<Greybox>(), 0, "{}", s.message);
    let [width, height] = support::POINTS;
    assert_eq!(s.attach(0, width, height, 1.0), 0, "{}", s.message);
    assert_eq!(
        exact_game_web::devices::install(&mut s, bindings()),
        0,
        "{}",
        s.message
    );
    // Walk to the beacon with W, then stop beside the unlit beacon.
    s.bytes = b"KeyW".to_vec();
    assert_eq!(
        exact_game_web::devices::key(&mut s, true),
        0,
        "{}",
        s.message
    );
    assert_eq!(s.advance(90), 0, "{}", s.message);
    s.bytes = b"KeyW".to_vec();
    assert_eq!(
        exact_game_web::devices::key(&mut s, false),
        0,
        "{}",
        s.message
    );
    assert_eq!(s.advance(30), 0, "{}", s.message);
    assert_eq!(s.shared().read(support::lit).unwrap(), None);
    // Feed the unlocked mouse capture click's device events (primary button down + up, lock
    // granted, no absolute Pointer contact) through Grey box's real device bindings.
    assert_eq!(
        exact_game_web::devices::button(&mut s, 0, true),
        0,
        "{}",
        s.message
    );
    assert_eq!(s.advance(1), 0, "{}", s.message);
    assert_eq!(
        exact_game_web::devices::button(&mut s, 0, false),
        0,
        "{}",
        s.message
    );
    assert_eq!(
        exact_game_web::devices::lock(&mut s, true),
        0,
        "{}",
        s.message
    );
    assert_eq!(s.advance(1), 0, "{}", s.message);
    assert_eq!(
        s.shared().read(support::lit).unwrap(),
        None,
        "capturing with a mouse click beside an unlit beacon must not light it"
    );
    // Positive control: a touch tap beside the same unlit beacon still lights it.
    assert_eq!(
        exact_game_web::devices::lock(&mut s, false),
        0,
        "{}",
        s.message
    );
    assert_eq!(
        exact_game_web::devices::pointer(&mut s, [400.0, 300.0], [0.0, 0.0], 0),
        0,
        "{}",
        s.message
    );
    assert_eq!(s.advance(1), 0, "{}", s.message);
    assert_eq!(
        exact_game_web::devices::pointer(&mut s, [400.0, 300.0], [0.0, 0.0], 2),
        0,
        "{}",
        s.message
    );
    assert_eq!(s.advance(1), 0, "{}", s.message);
    assert!(
        s.shared().read(support::lit).unwrap().is_some(),
        "a touch tap beside the beacon lights it"
    );
}

/// The rows and the contact writes one tick makes when a held contact moves
/// `events` times in it, ending a point from where it began the tick.
#[cfg(debug_assertions)]
fn written<G: Game<Args = Args>>(events: u32) -> [u64; 2] {
    let mut sim = field_of::<G>();
    contact(&mut sim, PointerPhase::Down, [0.0, 0.0]);
    contact(&mut sim, PointerPhase::Move, [0.0, -96.0]);
    sim.step(5);
    for n in 1..events {
        contact(&mut sim, PointerPhase::Move, [n as f32 + 1.0, -96.0]);
    }
    contact(&mut sim, PointerPhase::Move, [1.0, -96.0]);
    let writes = sim.edit(|w| w.capability::<Held>().writes);
    sim.reset_counters();
    sim.step(1);
    let rows = sim.counters().rows_written();
    [rows, sim.edit(|w| w.capability::<Held>().writes) - writes]
}

/// Touch's cost law: a tick folds its pointer events and writes the held
/// contact at most once, so what it writes does not grow with its events.
#[cfg(debug_assertions)]
#[test]
fn a_tick_writes_the_same_for_eight_or_sixty_four_events() {
    let counts = [1, 8, 64].map(written::<Greybox>);
    println!("rows and contact writes for 1, 8 and 64 events: {counts:?}");
    // The walker and its transform, and the contact once.
    assert_eq!(counts, [[2, 1]; 3]);
}

#[cfg(debug_assertions)]
#[test]
fn seeded_a_write_for_each_event_is_refused() {
    let counts = [8, 64].map(written::<EachEvent>);
    println!("rows and contact writes for 8 and 64 events, a write each: {counts:?}");
    assert_eq!(counts, [[2, 8], [2, 64]]);
}

/// The bytes a save's hex text holds, two digits a byte, lines ignored.
fn hex(text: &str) -> Vec<u8> {
    let digits: Vec<u8> = text.bytes().filter(|b| !b.is_ascii_whitespace()).collect();
    let digit = |d: u8| char::from(d).to_digit(16).expect("a hex digit") as u8;
    digits
        .chunks(2)
        .map(|p| digit(p[0]) << 4 | digit(p[1]))
        .collect()
}
