//! Touch steering in Drift as a person plays it: a contact held and dragged
//! across past the dead zone moves the first body right or left at each tick it
//! is held, its `Up` or `Cancel` stops it, held keys steer over it (both held
//! cancel), a drag across a pointer's whole range steers without overflow, a
//! save in the middle of a drag keeps it, and a run with no contact saves the
//! same bytes, hashes and loads as it did before contacts steered. A tick writes
//! the drag at most once, whatever its pointer events. Each `seeded_` test is a
//! failure the checks here must refuse.

use exact_game_core::{
    ForkBudget, Game, Input, InputEvent, InputKind, Player, Pointer, PointerPhase, Present, Read,
    Registration, Settings, Sim, ViewTick, World,
};
use exact_game_drift::interactive::{self, Args, Drag, Drift, Held, DEAD, IDENTITY};
use exact_game_drift::Body;

/// A point, in a pointer's sixty-fourths.
const POINT: i32 = 64;
/// Where every contact here goes down.
const ANCHOR: [i32; 2] = [400 * POINT, 300 * POINT];

/// Drift with touch steering dropped: the seed.
struct Untouched;

impl Game for Untouched {
    type Args = Args;
    fn registration() -> Registration {
        Drift::registration()
    }
    fn setup(world: &mut World, args: &Args) {
        Drift::setup(world, args);
    }
    fn tick(world: &mut World, input: &Input, args: &Args) {
        interactive::step::<false>(world, input, args);
    }
    fn present(world: &Read, present: &mut Present, settings: &Settings) {
        Drift::present(world, present, settings);
    }
    fn view(world: &Read, view: &mut ViewTick) {
        Drift::view(world, view);
    }
}

/// Drift that writes the drag once for each pointer event: the seed the cost
/// check must refuse.
#[cfg(debug_assertions)]
struct EachEvent;

#[cfg(debug_assertions)]
impl Game for EachEvent {
    type Args = Args;
    fn registration() -> Registration {
        Drift::registration()
    }
    fn setup(world: &mut World, args: &Args) {
        Drift::setup(world, args);
    }
    fn tick(world: &mut World, input: &Input, args: &Args) {
        for pointer in input.player(Player(0)).pointers() {
            let held = world.capability_mut::<Held>();
            held.set(interactive::follow(held.drag, pointer));
        }
        interactive::step::<true>(world, input, args);
    }
    fn present(world: &Read, present: &mut Present, settings: &Settings) {
        Drift::present(world, present, settings);
    }
    fn view(world: &Read, view: &mut ViewTick) {
        Drift::view(world, view);
    }
}

/// Four bodies at rest, so only steering moves the first.
fn resting<G: Game<Args = Args>>() -> Sim {
    let args = Args {
        bodies: 4,
        rest: true,
        panic_at: 0,
    };
    Sim::new::<G>(args, 7, IDENTITY).expect("the field is made")
}

fn admit(sim: &mut Sim, kind: InputKind) {
    let at = sim.tick();
    let event = InputEvent {
        at,
        player: Player(0),
        kind,
    };
    sim.input(event).expect("the input is admitted");
}

/// A contact event at `across` points right of the anchor, admitted at the next tick.
fn contact(sim: &mut Sim, phase: PointerPhase, across: i32) {
    contact_at(sim, phase, [ANCHOR[0] + across * POINT, ANCHOR[1]]);
}

/// A contact event at `position`, in a pointer's units.
fn contact_at(sim: &mut Sim, phase: PointerPhase, position: [i32; 2]) {
    admit(
        sim,
        InputKind::Pointer(Pointer {
            position,
            view_size: [800 * POINT as u32, 600 * POINT as u32],
            view: 0,
            phase,
            ray: None,
        }),
    );
}

/// The first body's position across.
fn first_x(sim: &Sim) -> f32 {
    let world = sim.world();
    let found = world
        .query::<&Body>()
        .iter()
        .next()
        .map(|(_, b)| b.position.x);
    found.expect("the field has a body")
}

/// The world's held drag, read through an edit that writes nothing.
fn held(sim: &mut Sim) -> Option<Drag> {
    sim.edit(|w| w.capability::<Held>().drag)
}

fn drags(sim: &mut Sim) -> usize {
    usize::from(held(sim).is_some())
}

/// How far the first body went in each of four spans: the tick the contact went
/// down, ten ticks dragged `across` points, the tick `end` ended it, and ten
/// ticks after.
fn spans<G: Game<Args = Args>>(across: i32, end: PointerPhase) -> [f32; 4] {
    let mut sim = resting::<G>();
    let mut x = first_x(&sim);
    let mut went = |sim: &Sim| {
        let now = first_x(sim);
        let moved = now - x;
        x = now;
        moved
    };
    contact(&mut sim, PointerPhase::Down, 0);
    sim.step(1);
    let down = went(&sim);
    contact(&mut sim, PointerPhase::Move, across);
    sim.step(10);
    let held = went(&sim);
    contact(&mut sim, end, across);
    sim.step(1);
    let ended = went(&sim);
    sim.step(10);
    let after = went(&sim);
    assert_eq!(drags(&mut sim), 0, "an ended contact leaves no drag");
    [down, held, ended, after]
}

#[test]
fn a_drag_right_steers_right_at_each_held_tick_and_up_stops_it() {
    assert_eq!(spans::<Drift>(40, PointerPhase::Up), [0.0, 2.5, 0.0, 0.0]);
}

#[test]
fn a_drag_left_steers_left_and_cancel_stops_it() {
    assert_eq!(
        spans::<Drift>(-40, PointerPhase::Cancel),
        [0.0, -2.5, 0.0, 0.0]
    );
}

#[test]
fn a_drag_within_the_dead_zone_steers_nothing() {
    let dead = DEAD / POINT;
    assert_eq!(dead, 12);
    assert_eq!(spans::<Drift>(dead, PointerPhase::Up), [0.0; 4]);
    assert_eq!(spans::<Drift>(-dead, PointerPhase::Up), [0.0; 4]);
    assert_eq!(spans::<Drift>(dead + 1, PointerPhase::Up)[1], 2.5);
}

#[test]
fn held_keys_steer_over_a_held_contact() {
    let mut sim = resting::<Drift>();
    let x = first_x(&sim);
    contact(&mut sim, PointerPhase::Down, 0);
    contact(&mut sim, PointerPhase::Move, -40);
    admit(&mut sim, InputKind::Pressed("right".into()));
    sim.step(4);
    admit(&mut sim, InputKind::Released("right".into()));
    sim.step(2);
    // Four ticks right under the key, then two left under the drag.
    assert_eq!(first_x(&sim) - x, 0.5);
}

#[test]
fn both_keys_held_cancel_and_the_drag_does_not_steer_under_them() {
    let mut sim = resting::<Drift>();
    let x = first_x(&sim);
    contact(&mut sim, PointerPhase::Down, 0);
    contact(&mut sim, PointerPhase::Move, 40);
    admit(&mut sim, InputKind::Pressed("left".into()));
    admit(&mut sim, InputKind::Pressed("right".into()));
    sim.step(4);
    assert_eq!(first_x(&sim), x, "both keys held cancel, over the drag");
    assert_eq!(drags(&mut sim), 1, "the drag is still held");
    admit(&mut sim, InputKind::Released("left".into()));
    admit(&mut sim, InputKind::Released("right".into()));
    sim.step(2);
    assert_eq!(first_x(&sim) - x, 0.5, "then the drag steers right");
}

#[test]
fn a_drag_across_a_pointers_whole_range_steers_without_overflow() {
    assert_eq!(
        interactive::steer(Drag {
            view: 0,
            anchor: [i32::MIN, 0],
            at: [i32::MAX, 0],
        }),
        1
    );
    assert_eq!(
        interactive::steer(Drag {
            view: 0,
            anchor: [i32::MAX, 0],
            at: [i32::MIN, 0],
        }),
        -1
    );
    let mut sim = resting::<Drift>();
    let x = first_x(&sim);
    contact_at(&mut sim, PointerPhase::Down, [i32::MIN, 0]);
    sim.step(1);
    contact_at(&mut sim, PointerPhase::Move, [i32::MAX, 0]);
    sim.step(2);
    assert_eq!(first_x(&sim) - x, 0.5, "the drag steers right");
}

#[test]
fn a_save_in_the_middle_of_a_drag_keeps_steering() {
    let mut sim = resting::<Drift>();
    contact(&mut sim, PointerPhase::Down, 0);
    contact(&mut sim, PointerPhase::Move, 30);
    sim.step(3);
    let drag = held(&mut sim).expect("the drag is held");
    assert_eq!(drag.at[0] - drag.anchor[0], 30 * POINT);
    let mut loaded = Sim::load::<Drift>(&sim.save()).expect("the save loads");
    assert_eq!(loaded.hash(), sim.hash());
    assert_eq!(
        held(&mut loaded),
        Some(drag),
        "the save keeps the drag whole"
    );
    let x = first_x(&loaded);
    loaded.step(4);
    assert_eq!(first_x(&loaded) - x, 1.0);
    sim.step(4);
    assert_eq!(loaded.hash(), sim.hash());
}

/// Keys only, as before contacts steered: `right` held for 20 ticks, then
/// `left` for 12, then none for 8. The world after the first 5 ticks of `left`
/// (tick 25), saved by the build before, is `touch/keys.save.hex`.
fn keys_to_the_save(sim: &mut Sim) {
    admit(sim, InputKind::Pressed("right".into()));
    sim.step(20);
    admit(sim, InputKind::Released("right".into()));
    admit(sim, InputKind::Pressed("left".into()));
    sim.step(5);
}

/// The rest of the keys' run from the save: 7 more ticks of `left`, then 8.
fn keys(mut sim: Sim, from_save: bool) -> u64 {
    if !from_save {
        keys_to_the_save(&mut sim);
    }
    sim.step(7);
    admit(&mut sim, InputKind::Released("left".into()));
    sim.step(8);
    sim.hash()
}

/// The hash the keys reach, read before contacts steered.
const KEYS: u64 = 0xf5fd_cf39_08a9_745e;

#[test]
fn keys_alone_hash_and_load_as_before_contacts_steered() {
    let args = Args {
        bodies: 4,
        rest: false,
        panic_at: 0,
    };
    let fresh = Sim::new::<Drift>(args, 7, IDENTITY).unwrap();
    assert_eq!(keys(fresh, false), KEYS);
    let before = &hex(include_str!("touch/keys.save.hex"));
    let loaded = Sim::load::<Drift>(before).expect("a save from before loads");
    assert_eq!(loaded.tick().0, 25);
    assert_eq!(keys(loaded, true), KEYS);
    // The keys' save is the bytes the build before wrote, which it loads.
    let mut fresh = Sim::new::<Drift>(args, 7, IDENTITY).unwrap();
    keys_to_the_save(&mut fresh);
    assert!(
        fresh.save() == *before,
        "the keys' save is the bytes it was"
    );
}

#[test]
fn idle_contact_forks_under_zero_byte_budget() {
    let zero = ForkBudget { ticks: 1, bytes: 0 };
    let mut sim = resting::<Drift>();
    // Before any drag, a zero-byte fork succeeds and restores cleanly.
    let mut before = sim.fork(zero).expect("idle contact costs zero bytes");
    contact(&mut before, PointerPhase::Down, 0);
    contact(&mut before, PointerPhase::Move, 40);
    before.step(1);
    assert_eq!(held(&mut sim), None);
    // While a drag is held, a zero-byte fork is refused with the capability's name,
    // and succeeds once the budget covers the drag.
    contact(&mut sim, PointerPhase::Down, 0);
    contact(&mut sim, PointerPhase::Move, 40);
    sim.step(1);
    let refused = sim
        .fork(zero)
        .err()
        .expect("a held drag charges its checkpoint bytes");
    assert_eq!(refused.capability, "drift.drag");
    assert_eq!(refused.bytes, std::mem::size_of::<Drag>() as u64);
    let mut during = sim
        .fork(ForkBudget {
            ticks: 1,
            bytes: refused.bytes,
        })
        .expect("a budget covering the held drag forks");
    during.step(1);
    // After release, the checkpoint drops back to zero bytes and restores `None`.
    contact(&mut sim, PointerPhase::Up, 40);
    sim.step(1);
    assert_eq!(held(&mut sim), None);
    let mut after = sim
        .fork(zero)
        .expect("a released contact costs zero bytes again");
    after.step(1);
    assert_eq!(held(&mut after), None);
}

#[test]
fn seeded_touch_steering_dropped_is_refused() {
    let dropped = spans::<Untouched>(40, PointerPhase::Up);
    assert_ne!(dropped, spans::<Drift>(40, PointerPhase::Up));
    assert_eq!(dropped, [0.0; 4]);
}

/// The rows and the drag writes one tick makes when a held drag moves `events`
/// times in it, ending a point from where it began the tick.
#[cfg(debug_assertions)]
fn written<G: Game<Args = Args>>(events: i32) -> [u64; 2] {
    let mut sim = resting::<G>();
    contact(&mut sim, PointerPhase::Down, 0);
    contact(&mut sim, PointerPhase::Move, 40);
    sim.step(3);
    for n in 1..events {
        contact(&mut sim, PointerPhase::Move, 41 + n);
    }
    contact(&mut sim, PointerPhase::Move, 41);
    let writes = sim.edit(|w| w.capability::<Held>().writes);
    sim.reset_counters();
    sim.step(1);
    let rows = sim.counters().rows_written();
    [rows, sim.edit(|w| w.capability::<Held>().writes) - writes]
}

/// The drag's cost law: a tick folds its pointer events and writes the drag at
/// most once, so what it writes does not grow with its events.
#[cfg(debug_assertions)]
#[test]
fn a_tick_writes_the_same_for_eight_or_sixty_four_events() {
    let counts = [1, 8, 64].map(written::<Drift>);
    println!("rows and drag writes for 1, 8 and 64 events: {counts:?}");
    // The first body and its transform, and the drag once.
    assert_eq!(counts, [[2, 1]; 3]);
}

#[cfg(debug_assertions)]
#[test]
fn seeded_a_write_for_each_event_is_refused() {
    let counts = [8, 64].map(written::<EachEvent>);
    println!("rows and drag writes for 8 and 64 events, a write each: {counts:?}");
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
