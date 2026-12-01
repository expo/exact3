//! What tells an agent why (LLP 1183.001 A10, A19; LLP 1183.003 T6, T8): keyed
//! reductions and the order test, a watch on named rows, the warnings at a call
//! site, and why a world has not come to rest.
//!
//! Each check is a function that returns what it found wrong. Its test runs it on
//! the engine as it is; a `seeded_` test breaks one behaviour, in the engine or in
//! a game, and requires the same function to refuse it for the stated reason.
#![cfg(debug_assertions)]

use exact_game_core::*;
use exact_game_drift::{script, Args, Body, Drift, Seeded, Wind, SEED};

mod games;
use games::{bell, ring, started, text, Check};

macro_rules! ensure {
    ($cond:expr, $($why:tt)+) => {
        if !$cond {
            return Err(format!($($why)+));
        }
    };
}

/// Requires a check to refuse a seeded failure, and for the reason named.
#[track_caller]
fn refused<T: std::fmt::Debug>(check: Result<T, String>, why: &str) {
    let found = check.expect_err("the check passed a seeded failure");
    assert!(
        found.contains(why),
        "refused, but not because {why:?}: {found}"
    );
}

/// The source line a warning or a record names, as this file holds it.
fn line(at: &std::panic::Location) -> &'static str {
    assert!(at.file().ends_with("tools.rs"), "{at}");
    include_str!("tools.rs")
        .lines()
        .nth(at.line() as usize - 1)
        .expect("a line of this file")
}

fn event(at: u64, kind: InputKind) -> InputEvent {
    InputEvent {
        at: Tick(at),
        player: Player(0),
        kind,
    }
}

fn pressed(at: u64, action: &str) -> InputEvent {
    event(at, InputKind::Pressed(action.into()))
}

fn released(at: u64, action: &str) -> InputEvent {
    event(at, InputKind::Released(action.into()))
}

/// How often the chase picked a body, by each of the three reductions.
#[derive(Clone, Copy, Debug, Default, PartialEq, Data)]
pub struct Crown {
    pub least: u32,
    pub most: u32,
    pub near: u32,
}

/// A level that a tick raises, and the highest it has been.
#[derive(Clone, Copy, Debug, PartialEq, Data)]
pub struct Gauge {
    pub level: u32,
    pub peak: u32,
}

/// A resource of any size.
#[derive(Clone, Debug, PartialEq, Data)]
pub struct Ledger {
    #[data(owned)]
    pub cells: Vec<u8>,
}

/// A look that moves on its own until its track ends.
#[derive(Clone, Debug, PartialEq)]
pub struct Glint(pub Track<f32>);

components! {
    saved: [Crown, Gauge],
    resources: [Ledger],
    tracks: [Glint(0)],
}

// 1. Reductions name their key, and the order test finds what depends on the walk.

/// The fixture, and after its tick a chase: the body in the nearest band of
/// distance, the one in the farthest, and the one nearest the origin are each
/// counted. Many bodies share a band. `BY_ORDER` is the seeded variant: it picks
/// the nearest band by hand, and the first body it walks keeps a tie.
pub struct Chase<const BY_ORDER: bool>;

fn band(body: &Body) -> u32 {
    (body.position.length_squared() / 64.0) as u32
}

impl<const BY_ORDER: bool> Game for Chase<BY_ORDER> {
    type Args = Args;
    fn registration() -> Registration {
        Drift::registration().list(list())
    }
    fn setup(w: &mut World, args: &Args) {
        Drift::setup(w, args);
        let bodies: Vec<Entity> = w.query::<&Body>().iter().map(|(e, _)| e).collect();
        for entity in bodies {
            w.insert(entity, Crown::default());
        }
    }
    fn tick(w: &mut World, input: &Input, args: &Args) {
        Drift::tick(w, input, args);
        if BY_ORDER {
            let mut best: Option<(u32, Entity)> = None;
            for (entity, body) in w.query::<&Body>().iter() {
                if best.is_none_or(|(least, _)| band(body) < least) {
                    best = Some((band(body), entity));
                }
            }
            let (_, entity) = best.expect("the fixture has bodies");
            w.require_mut::<Crown>(entity).least += 1;
            return;
        }
        let mut bodies = w.query::<(&Body, &mut Crown)>();
        if let Some((_, (_, mut crown))) = bodies.min_by_key(|(body, _)| band(body)) {
            crown.least += 1;
        }
        if let Some((_, (_, mut crown))) = bodies.max_by_key(|(body, _)| band(body)) {
            crown.most += 1;
        }
        let nearest = bodies.nearest([0.0, 0.0], |(body, _)| [body.position.x, body.position.y]);
        if let Some((_, (_, mut crown))) = nearest {
            crown.near += 1;
        }
    }
}

/// Plays the fixture's script on a simulation of `G` and on its twin at each of
/// ten seeds, and requires every saved value to agree at every tick.
fn order_free<G: Game<Args = Args>>(args: Args, fault: Option<Fault>) -> Check {
    for seed in 1..=10 {
        let mut a = Sim::new::<G>(args, SEED, Identity::default()).map_err(text)?;
        let b = a.permuted(seed);
        if let Some(fault) = fault {
            a.inject(fault);
            b.inject(fault);
        }
        if let Some(OrderDependence {
            tick,
            difference: found,
        }) = first_order_dependence(
            &a,
            &b,
            &Script {
                events: script(),
                ticks: 120,
            },
        ) {
            ensure!(
                found.entity.is_some() && !found.field.is_empty(),
                "a difference that names no entity or no field: {found:?}"
            );
            let found = found.describe(&G::registration());
            return Err(format!("at seed {seed}, tick {}: {found}", tick.0));
        }
        ensure!(
            a.tick() == Tick(0) && b.tick() == Tick(0),
            "the order test stopped at tick {:?}",
            a.tick()
        );
    }
    Ok(())
}

#[test]
fn the_stationary_fixture_and_keyed_reductions_are_order_free_at_ten_seeds() {
    // With no body moving every reduction meets a tie at every tick.
    let still = Args {
        movers: 0,
        ..Args::default()
    };
    order_free::<Drift>(still, None).unwrap();
    order_free::<Chase<false>>(still, None).unwrap();
}

#[test]
fn seeded_a_tie_broken_by_the_order_of_a_loop_is_found() {
    let found = order_free::<Chase<true>>(Args::default(), None);
    refused(found.clone(), "component `Crown` of entity");
    refused(found.clone(), "field `least`");
    refused(found, "tick ");
}

#[test]
fn seeded_a_reduction_that_keeps_the_first_row_it_walked_is_found() {
    let found = order_free::<Chase<false>>(Args::default(), Some(Fault::TieByOrder));
    refused(found, "component `Crown` of entity");
}

#[test]
fn seeded_chance_from_one_stream_is_found() {
    let stream = Args {
        seeded: Seeded::Stream,
        ..Args::default()
    };
    refused(
        order_free::<Drift>(stream, None),
        "component `Body` of entity",
    );
}

#[test]
fn a_tie_is_named_once_a_call_site_however_often_it_is_met() {
    let still = Args {
        movers: 0,
        ..Args::default()
    };
    let mut sim = Sim::new::<Chase<false>>(still, SEED, Identity::default()).unwrap();
    sim.step(50);
    let warnings = sim.warnings();
    let ties: Vec<&Warning> = warnings
        .iter()
        .filter(|warning| warning.kind == WarningKind::Tie)
        .collect();
    assert_eq!(ties.len(), 3, "{warnings:?}");
    for (tie, call) in ties.iter().zip(["min_by_key", "max_by_key", "nearest"]) {
        assert_eq!(tie.count, 50, "{}", tie.text);
        assert!(line(tie.at).contains(call), "{} is not {call}", tie.at);
        assert!(tie.text.contains("extend the key"), "{}", tie.text);
    }
    // Bodies 47 and 48 are as near the origin as each other.
    assert!(ties[2].text.contains("47v0 and 48v0"), "{}", ties[2].text);
    // The lower index was taken, each time.
    let crown = |index| sim.world().require::<Crown>(sim_entity(index)).near;
    assert_eq!((crown(47), crown(48)), (50, 0));
}

fn sim_entity(index: u32) -> Entity {
    Entity {
        index,
        generation: 0,
    }
}

// 2. A watch on named rows.

/// Two gauges that every tick raises. The first is bumped, dropped, given back
/// and ended when the actions of those names are pressed.
pub struct Meter;

impl Game for Meter {
    type Args = ();
    fn registration() -> Registration {
        Registration::new().list(list())
    }
    fn setup(w: &mut World, _: &()) {
        for level in [0, 100] {
            w.spawn(Gauge { level, peak: level });
        }
    }
    fn tick(w: &mut World, input: &Input, _: &()) {
        let mut gauges = w.query::<&mut Gauge>(); // the tick's loop
        gauges.for_each(|mut gauge| {
            gauge.level += 1;
            gauge.peak = gauge.peak.max(gauge.level);
        });
        drop(gauges);
        let (player, first) = (input.player(Player(0)), sim_entity(0));
        if player.pressed("bump") {
            w.require_mut::<Gauge>(first).level += 10; // the bump
        }
        if player.pressed("drop") {
            w.remove::<Gauge>(first); // dropped
        }
        if player.pressed("give") {
            w.insert(first, Gauge { level: 1, peak: 1 }); // given
        }
        if player.pressed("end") {
            w.despawn(first); // ended
        }
    }
}

fn meter(script: &[(u64, &str)]) -> Sim {
    let mut sim = Sim::new::<Meter>((), 3, Identity::default()).unwrap();
    for (at, action) in script {
        sim.input(pressed(*at, action)).unwrap();
    }
    sim
}

fn gauge(level: u32, peak: u32) -> Option<String> {
    Some(format!("{{level: {level}, peak: {peak}}}"))
}

/// One expected entry of a watch's record: the tick, what happened, the values
/// before and after, and a mark on the source line it names.
type Entry = (u64, How, Option<String>, Option<String>, &'static str);

fn matches(record: &[RowChange], expected: &[Entry]) -> Check {
    for (i, entry) in expected.iter().enumerate() {
        let Some(found) = record.get(i) else {
            return Err(format!("the record ends before entry {i}: {entry:?}"));
        };
        let (tick, how, before, after, mark) = entry.clone();
        ensure!(
            (found.tick, found.how) == (Tick(tick), how)
                && (&found.before, &found.after) == (&before, &after),
            "entry {i} of the record is {found:?}, not {entry:?}"
        );
        ensure!(
            mark.is_empty() || line(found.at).contains(mark),
            "entry {i} names {}, which is not {mark:?}",
            found.at
        );
    }
    ensure!(
        record.len() == expected.len(),
        "the record goes on past its {} entries: {:?}",
        expected.len(),
        &record[expected.len()..]
    );
    Ok(())
}

const LOOP: &str = "// the tick's loop";

fn a_record_is_exact() -> Check {
    let mut sim = meter(&[(2, "bump"), (4, "drop"), (5, "give"), (7, "end")]);
    let (first, second) = (sim_entity(0), sim_entity(1));
    let watch = sim.watch::<Gauge>(first);
    let other = sim.watch::<Gauge>(second);
    sim.step(10);
    let changed = |tick, from: (u32, u32), to: (u32, u32), mark| {
        let (before, after) = (gauge(from.0, from.1), gauge(to.0, to.1));
        (tick, How::Changed, before, after, mark)
    };
    let expected = [
        changed(0, (0, 0), (1, 1), LOOP),
        changed(1, (1, 1), (2, 2), LOOP),
        changed(2, (2, 2), (3, 3), LOOP),
        // A second guard in one tick is a second change; two assignments in one
        // guard are one.
        changed(2, (3, 3), (13, 3), "// the bump"),
        changed(3, (13, 3), (14, 14), LOOP),
        changed(4, (14, 14), (15, 15), LOOP),
        (4, How::Removed, gauge(15, 15), None, "// dropped"),
        (5, How::Inserted, None, gauge(1, 1), "// given"),
        changed(6, (1, 1), (2, 2), LOOP),
        changed(7, (2, 2), (3, 3), LOOP),
        (7, How::Despawned, gauge(3, 3), None, "// ended"),
    ];
    matches(sim.watched(&watch), &expected)?;
    let all: Vec<Entry> = (0..10)
        .map(|t| {
            changed(
                t,
                (100 + t as u32, 100 + t as u32),
                (101 + t as u32, 101 + t as u32),
                LOOP,
            )
        })
        .collect();
    matches(sim.watched(&other), &all)?;
    // A watch that is ended records no more, and its id names nothing.
    sim.unwatch(&other);
    sim.step(1);
    let gone = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| sim.watched(&other).len()));
    ensure!(gone.is_err(), "a watch that was ended still has a record");
    matches(sim.watched(&watch), &expected)
}

#[test]
fn a_watch_records_the_tick_the_values_and_the_line_of_each_change() {
    a_record_is_exact().unwrap();
}

fn a_rollback_is_in_the_record(fault: Option<Fault>) -> Check {
    let mut sim = meter(&[(2, "bump")]);
    fault.into_iter().for_each(|fault| sim.inject(fault));
    let watch = sim.watch::<Gauge>(sim_entity(0));
    sim.hold_confirmation();
    sim.step(2);
    let checkpoint = sim.checkpoint();
    sim.step(2);
    sim.restore(&checkpoint).map_err(text)?; // the restore
    sim.step(2);
    // An edit between ticks is recorded at the tick that runs next.
    sim.edit(|w| w.require_mut::<Gauge>(sim_entity(0)).peak = 0); // the edit
    let changed = |tick, from: (u32, u32), to: (u32, u32), mark| {
        let (before, after) = (gauge(from.0, from.1), gauge(to.0, to.1));
        (tick, How::Changed, before, after, mark)
    };
    let second_writes = [
        changed(2, (2, 2), (3, 3), LOOP),
        changed(2, (3, 3), (13, 3), "// the bump"),
        changed(3, (13, 3), (14, 14), LOOP),
    ];
    let mut expected = vec![
        changed(0, (0, 0), (1, 1), LOOP),
        changed(1, (1, 1), (2, 2), LOOP),
    ];
    expected.extend(second_writes.clone());
    let restore = (
        2,
        How::Restored,
        gauge(14, 14),
        gauge(2, 2),
        "// the restore",
    );
    expected.push(restore);
    expected.extend(second_writes);
    expected.push(changed(4, (14, 14), (14, 0), "// the edit"));
    matches(sim.watched(&watch), &expected)
}

#[test]
fn a_watch_shows_a_restore_and_the_writes_that_follow_it() {
    a_rollback_is_in_the_record(None).unwrap();
}

#[test]
fn seeded_a_watch_that_forgets_a_restore_is_refused() {
    refused(
        a_rollback_is_in_the_record(Some(Fault::WatchForgetsRestore)),
        "Restored",
    );
}

#[test]
fn a_watch_is_in_no_save_no_hash_and_no_checkpoint() {
    let (mut watched, mut plain) = (meter(&[]), meter(&[]));
    let watch = watched.watch::<Gauge>(sim_entity(0));
    watched.step(3);
    plain.step(3);
    assert_eq!(watched.hash(), plain.hash());
    assert_eq!(watched.save(), plain.save());
    // A simulation opened from a checkpoint is another history, with no watches.
    let mut opened = watched.checkpoint().open();
    opened.step(1);
    assert_eq!(watched.watched(&watch).len(), 3);
    assert_ne!(opened.watch::<Gauge>(sim_entity(1)), watch);
}

#[test]
fn a_watch_refuses_an_entity_that_is_not_alive() {
    let mut sim = meter(&[]);
    let stale = Entity {
        index: 0,
        generation: 9,
    };
    let refused = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        sim.watch::<Gauge>(stale);
    }));
    let message = *refused.unwrap_err().downcast::<String>().unwrap();
    assert!(message.contains("0v9 is not alive"), "{message}");
}

/// A tick that writes the bodies that move, and none that is watched, counts the
/// same work with no watch, one and a hundred.
fn only_watched_rows_pay(fault: Option<Fault>) -> Check {
    for bodies in [512, 4_096] {
        let args = Args {
            bodies,
            ..Args::default()
        };
        let counted = |watches: u32, moving: bool| {
            let mut sim = started::<Drift>(args);
            fault.into_iter().for_each(|fault| sim.inject(fault));
            // The bodies at odd indexes do not move.
            for i in 0..watches {
                sim.watch::<Body>(sim_entity(2 * i + 1));
            }
            let mover = moving.then(|| sim.watch::<Body>(sim_entity(0)));
            sim.step(3);
            sim.reset_counters();
            sim.step(1);
            let recorded = mover.map_or(0, |id| sim.watched(&id).len());
            (sim.counters(), recorded)
        };
        let (none, _) = counted(0, false);
        // The law, stated before the run: the tick writes a body and a reach for
        // each body that moves, and a watch on another records nothing. A
        // development build encodes no unwatched row.
        ensure!(
            none.rows_written() == bodies as u64 && none.changes_recorded() == 0,
            "a tick of {bodies} bodies wrote {} rows and recorded {}",
            none.rows_written(),
            none.changes_recorded()
        );
        ensure!(
            none.rows_encoded() == 0,
            "a tick of {bodies} bodies encoded {} rows",
            none.rows_encoded()
        );
        for watches in [1, 100] {
            let (some, _) = counted(watches, false);
            ensure!(
                some.rows_written() == none.rows_written()
                    && some.rows_encoded() == 0
                    && some.changes_recorded() == 0,
                "{watches} watches elsewhere changed the counted work of a tick of {bodies} \
                 bodies: {some:?}, not {none:?}"
            );
        }
        // A watched row that is written pays for itself: one record a tick.
        let (one, recorded) = counted(100, true);
        ensure!(
            one.changes_recorded() == 1 && recorded == 4,
            "a watched body recorded {} changes in a tick, and {recorded} in four",
            one.changes_recorded()
        );
    }
    Ok(())
}

#[test]
fn a_tick_costs_the_same_with_a_hundred_watches_on_rows_it_does_not_write() {
    only_watched_rows_pay(None).unwrap();
}

#[test]
fn seeded_a_watch_that_records_unwatched_rows_is_refused_by_the_law() {
    refused(
        only_watched_rows_pay(Some(Fault::WatchEveryRow)),
        "watches elsewhere changed the counted work",
    );
}

// 3. Warnings at the call site, each beside the nearest correct code.

/// A mistake the types cannot refuse.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Data)]
pub enum Habit {
    #[default]
    None,
    /// A resource over 64 KiB is written every tick.
    BigResource,
    /// The same resource, written every other tick.
    BigResourceAtTimes,
    /// An action is read with `held` alone.
    HeldOnly,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Data)]
pub struct Probing {
    pub habit: Habit,
    /// The nearest correct code, in place of the mistake.
    pub fixed: bool,
}

/// Twenty gauges and a ledger, and a tick that has one habit.
pub struct Probe;

impl Game for Probe {
    type Args = Probing;
    fn registration() -> Registration {
        Registration::new().list(list())
    }
    fn setup(w: &mut World, args: &Probing) {
        for _ in 0..20 {
            w.spawn(Gauge {
                level: 10,
                peak: 10,
            });
        }
        // The fix for a large resource: what changes every tick is small.
        let small = args.habit == Habit::BigResource && args.fixed;
        let cells = vec![0; if small { 1_000 } else { 70_000 }];
        w.insert_resource(Ledger { cells });
    }
    fn tick(w: &mut World, input: &Input, args: &Probing) {
        let fire = input.player(Player(0));
        let mut total = 0;
        match (args.habit, args.fixed) {
            (Habit::None, _) => {}
            (Habit::BigResource, _) => {
                let mut ledger = w.resource_mut::<Ledger>(); // rewrites the ledger
                ledger.cells[0] = ledger.cells[0].wrapping_add(1);
            }
            (Habit::BigResourceAtTimes, _) => {
                if w.tick().0.is_multiple_of(2) {
                    w.resource_mut::<Ledger>().cells[0] = 1;
                }
            }
            (Habit::HeldOnly, false) => {
                let held = fire.held("fire"); // reads only held
                total += held as u32;
            }
            (Habit::HeldOnly, true) => {
                if fire.pressed("fire") || fire.held("fire") {
                    total += 1;
                }
            }
        }
        if total == 1 {
            w.emit("fired", total);
        }
    }
    fn present(w: &Read, p: &mut Present, _: &Settings) {
        p.each::<Gauge>(w, |_, gauge, out| {
            let track = Track {
                value: 0.0,
                target: 1.0,
                start: Tick(gauge.level as u64),
                phase: Default::default(),
                ticks: 6,
                curve: Curve::Linear,
            };
            out.look(Glint(track));
        });
    }
}

/// The warnings of forty ticks of a habit, or of the code that fixes it.
fn warnings_of(habit: Habit, fixed: bool, script: &[InputEvent]) -> Vec<Warning> {
    let args = Probing { habit, fixed };
    let mut sim = Sim::new::<Probe>(args, 5, Identity::default()).unwrap();
    for event in script {
        sim.input(event.clone()).unwrap();
    }
    sim.step(40);
    sim.warnings()
}

/// Requires one warning of a kind, counted `count` times, that names the marked
/// line and says each of `parts`.
#[track_caller]
fn one(warnings: &[Warning], kind: WarningKind, count: u64, mark: &str, parts: &[&str]) {
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    let warning = &warnings[0];
    assert_eq!((warning.kind, warning.count), (kind, count), "{warning:?}");
    assert!(
        line(warning.at).contains(mark),
        "{} is not {mark}",
        warning.at
    );
    let at = warning.at.to_string();
    for part in parts.iter().chain([&at.as_str()]) {
        assert!(
            warning.text.contains(part),
            "no {part:?} in: {}",
            warning.text
        );
    }
}

#[test]
fn a_large_resource_written_every_tick_is_named_and_a_small_one_is_not() {
    let warnings = warnings_of(Habit::BigResource, false, &[]);
    // Named at the second tick in a row, and counted at each one after.
    let parts = [
        "`Ledger`",
        "68 KiB",
        "PagedVec",
        "PagedMap",
        "Registration::paged",
    ];
    one(
        &warnings,
        WarningKind::ResourceWhole,
        39,
        "// rewrites the ledger",
        &parts,
    );
    assert_eq!(warnings_of(Habit::BigResource, true, &[]), vec![]);
    assert_eq!(warnings_of(Habit::BigResourceAtTimes, false, &[]), vec![]);
}

#[test]
fn a_tap_read_with_held_alone_is_named_and_one_read_with_pressed_is_not() {
    // A press and its release both arrive between ticks 4 and 5.
    let tap = [pressed(5, "fire"), released(5, "fire")];
    let warnings = warnings_of(Habit::HeldOnly, false, &tap);
    let parts = ["\"fire\"", "tick 5", "`pressed`"];
    one(
        &warnings,
        WarningKind::HeldOnly,
        1,
        "// reads only held",
        &parts,
    );
    assert_eq!(warnings_of(Habit::HeldOnly, true, &tap), vec![]);
    // A press that is held across a tick is seen by `held`.
    let hold = [pressed(5, "fire"), released(9, "fire")];
    assert_eq!(warnings_of(Habit::HeldOnly, false, &hold), vec![]);
}

#[test]
fn a_warning_is_never_an_error_and_the_fixture_has_none() {
    let mut sim = started::<Drift>(Args::default());
    sim.step(600);
    assert_eq!(sim.warnings(), vec![]);
    assert_eq!(sim.hash(), exact_game_drift::run(&Args::default(), 600));
}

// 4. Why a world has not come to rest.

fn settings() -> Settings {
    Settings::default()
}

/// The fixture with no body moving and no script: at rest once it is presented.
fn still() -> Sim {
    let args = Args {
        movers: 0,
        ..Args::default()
    };
    let mut sim = Sim::new::<Drift>(args, SEED, Identity::default()).unwrap();
    sim.advance(1, &settings());
    sim
}

#[test]
fn rows_marked_alone_are_reported_until_the_next_present() {
    let mut sim = still();
    assert_eq!(sim.why_awake(), Awake::default());
    assert!(sim.why_awake().is_empty());
    sim.edit(|w| {
        for index in 0..20 {
            w.require_mut::<Body>(sim_entity(index)).position.x += 1.0;
        }
    });
    let marked = Marked {
        name: "Body",
        rows: 20,
        entities: (0..8).map(sim_entity).collect(),
    };
    let expected = Awake {
        marked: vec![marked.clone()],
        ..Awake::default()
    };
    assert_eq!(sim.why_awake(), expected);
    // A tick alone has not presented the marks.
    sim.step(1);
    assert_eq!(sim.why_awake(), expected);
    sim.edit(|w| w.resource_mut::<Wind>().gusts += 1);
    sim.present(&settings());
    assert!(sim.why_awake().marked.is_empty());
    sim.advance(1, &settings());
    assert_eq!(sim.why_awake(), Awake::default());
}

#[test]
fn input_alone_and_arguments_alone_keep_a_world_awake_until_they_are_admitted() {
    let mut sim = still();
    for at in [4, 6, 4] {
        sim.input(pressed(at, "other")).unwrap();
    }
    let expected = Awake {
        input: vec![(Tick(4), 2), (Tick(6), 1)],
        ..Awake::default()
    };
    assert_eq!(sim.why_awake(), expected);
    sim.advance(6, &settings());
    assert_eq!(sim.why_awake(), Awake::default());
    let args = Args {
        movers: 0,
        ..Args::default()
    };
    sim.set_args(args);
    let expected = Awake {
        arguments: 1,
        ..Awake::default()
    };
    assert_eq!(sim.why_awake(), expected);
    sim.advance(1, &settings());
    assert_eq!(sim.why_awake(), Awake::default());
}

#[test]
fn what_was_emitted_alone_keeps_a_world_awake_until_it_is_confirmed_and_taken() {
    let mut sim = bell(&[]).unwrap();
    sim.hold_confirmation();
    sim.advance(1, &settings());
    assert_eq!(sim.why_awake(), Awake::default());
    ring(&mut sim, 1, 0).unwrap();
    sim.advance(1, &settings());
    let waiting = |unconfirmed, untaken| Waiting {
        unconfirmed,
        untaken,
    };
    let expected = |waiting: Waiting| Awake {
        messages: waiting,
        cues: waiting,
        ..Awake::default()
    };
    assert_eq!(sim.why_awake(), expected(waiting(1, 0)));
    sim.confirm(Tick(1)).unwrap();
    assert_eq!(sim.why_awake(), expected(waiting(0, 1)));
    let mut delivery = Delivery::new(sim.lifetime());
    assert_eq!(sim.deliver(&mut delivery, Policy::Live).unwrap().len(), 2);
    assert_eq!(sim.why_awake(), Awake::default());
}

#[test]
fn a_running_track_alone_keeps_a_world_awake_through_the_tick_it_ends() {
    let mut sim = Sim::new::<Probe>(Probing::default(), 5, Identity::default()).unwrap();
    sim.advance(1, &settings());
    let awake = sim.why_awake();
    // Each gauge's glint started at tick 10 and runs six ticks.
    let running: Vec<Running> = (0..20)
        .map(|index| Running {
            owner: Owner::Entity(sim_entity(index)),
            look: "Glint",
            ends: Tick(16),
        })
        .collect();
    let expected = Awake {
        tracks: running,
        ..Awake::default()
    };
    let mut awake = awake;
    awake.tracks.sort_by_key(|r| r.owner.clone());
    assert_eq!(awake, expected);
    assert!(!awake.is_empty());
    // A frame between ticks 15 and 16 still moves; one after tick 17 has run does not.
    sim.advance(16, &settings());
    assert_eq!((sim.tick(), sim.why_awake().tracks.len()), (Tick(17), 20));
    sim.advance(1, &settings());
    assert_eq!(sim.why_awake(), Awake::default());
}

#[test]
fn the_settled_fixture_preserves_every_saved_value_except_tick_count() {
    let mut sim = still();
    let before = sim.save();
    sim.advance(1, &settings());
    let after = sim.save();
    // Locate the saved tick using the public header's complete encoded length.
    // Identity, schema, seed, queues, components, resources and emissions stay compared.
    let mut reader = data::Reader::new(&before);
    assert_eq!(reader.take(8).unwrap(), b"EXACT3GS");
    reader.u32().unwrap(); // version
    Identity::decode(&mut reader).unwrap();
    reader.u32().unwrap(); // rate
    reader.u64().unwrap(); // chance algorithm
    data::Shape::decode(&mut reader).unwrap();
    for _ in 0..2 {
        // saved columns and resources
        for _ in 0..reader.count().unwrap() {
            reader.u64().unwrap();
            reader.u8().unwrap();
            data::Shape::decode(&mut reader).unwrap();
        }
    }
    let tick = reader.position();
    assert_eq!(reader.u64().unwrap(), 1);
    assert_eq!(&before[..tick], &after[..tick]);
    assert_eq!(&before[tick + 8..], &after[tick + 8..]);
    assert_eq!(
        first_difference(&before, &after).unwrap().unwrap().section,
        Section::Clock
    );
}

/// `why_awake` encodes and hashes no world value, at both stated sizes.
fn why_awake_encodes_no_world_values(fault: Option<Fault>) -> Check {
    for bodies in [512, 4_096] {
        let args = Args {
            bodies,
            movers: 0,
            ..Args::default()
        };
        let mut sim = Sim::new::<Drift>(args, SEED, Identity::default()).map_err(text)?;
        fault.into_iter().for_each(|fault| sim.inject(fault));
        sim.advance(1, &settings());
        sim.edit(|w| w.require_mut::<Body>(sim_entity(7)).position.x += 1.0);
        sim.reset_counters();
        let awake = sim.why_awake();
        ensure!(
            awake.marked.len() == 1 && awake.marked[0].rows == 1,
            "one body of {bodies} was written, and `why_awake` says {awake:?}"
        );
        // The law: no world value is encoded or hashed; metadata scans are unbounded.
        ensure!(
            sim.counters().rows_encoded() == 0 && sim.counters().bytes_hashed() == 0,
            "`why_awake` in a world of {bodies} bodies encoded or hashed world values: {:?}",
            sim.counters()
        );
    }
    Ok(())
}

#[test]
fn why_awake_encodes_and_hashes_no_world_values_at_two_sizes() {
    why_awake_encodes_no_world_values(None).unwrap();
}

#[test]
fn seeded_a_why_awake_that_hashes_world_values_is_refused() {
    refused(
        why_awake_encodes_no_world_values(Some(Fault::AwakeWalksWorld)),
        "encoded or hashed",
    );
}

/// The order test's twin is a twin: its saved state is the simulation's, and the
/// simulation it was made from goes on as it would have.
#[test]
fn a_permuted_twin_starts_from_the_same_saved_state() {
    let mut sim = started::<Drift>(Args::default());
    sim.step(30);
    let twin = sim.permuted(7);
    assert_eq!(twin.hash(), sim.hash());
    assert_eq!(first_difference(&twin.save(), &sim.save()), Ok(None));
    let found = first_order_dependence(
        &sim,
        &twin,
        &Script {
            events: vec![],
            ticks: 570,
        },
    )
    .unwrap();
    assert_eq!(found.tick, Tick(78));
    assert_eq!(found.difference.section, Section::Messages);
    assert_eq!(sim.tick(), Tick(30));
    sim.step(570);
    assert_eq!(sim.tick(), Tick(600));
    let found = first_difference(&sim.save(), &started_at_600().save()).unwrap();
    assert_eq!(found, None);
}

fn started_at_600() -> Sim {
    let mut sim = started::<Drift>(Args::default());
    sim.step(600);
    sim
}

fn foreign_watch(fault: bool) -> Check {
    let (mut a, mut b) = (meter(&[]), meter(&[]));
    let id = a.watch::<Gauge>(sim_entity(0));
    let own = b.watch::<Gauge>(sim_entity(0));
    if fault {
        b.inject(Fault::WatchOtherHistory);
    }
    let read = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| b.watched(&id)));
    ensure!(read.is_err(), "read accepted another simulation's watch");
    let end = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| b.unwatch(&id)));
    ensure!(end.is_err(), "unwatch accepted another simulation's watch");
    b.step(1);
    ensure!(
        b.watched(&own).len() == 1,
        "foreign token removed the local watch"
    );
    Ok(())
}
#[test]
fn a_watch_refuses_another_simulations_id() {
    foreign_watch(false).unwrap();
    refused(foreign_watch(true), "another simulation");
}

struct DebugInput;
impl Game for DebugInput {
    type Args = ();
    fn registration() -> Registration {
        Registration::new()
    }
    fn setup(_: &mut World, _: &()) {}
    fn tick(_: &mut World, input: &Input, _: &()) {
        let before = format!("{input:?}");
        input.player(Player(0)).held("tap");
        let after = format!("{input:?}");
        assert_eq!(before, after, "Input Debug exposes read history");
        assert!(!after.contains("taps"), "Input Debug exposes bookkeeping");
    }
}
#[test]
fn input_debug_contains_no_development_history() {
    let mut sim = Sim::new::<DebugInput>((), 1, Identity::default()).unwrap();
    sim.input(pressed(0, "tap")).unwrap();
    sim.input(released(0, "tap")).unwrap();
    sim.step(1);
}

struct FirstMessage;
impl Game for FirstMessage {
    type Args = ();
    fn registration() -> Registration {
        Meter::registration()
    }
    fn setup(w: &mut World, args: &()) {
        Meter::setup(w, args);
    }
    fn tick(w: &mut World, _: &Input, _: &()) {
        let entity = w.query::<&Gauge>().iter().next().unwrap().0;
        w.emit("first", entity);
    }
}
fn message_order(fault: bool) -> Check {
    let mut found = false;
    for seed in 1..=10 {
        let mut a = Sim::new::<FirstMessage>((), 1, Identity::default()).unwrap();
        if fault {
            a.inject(Fault::OrderSkipsEmitted);
        }
        let b = a.permuted(seed);
        found |= first_order_dependence(
            &a,
            &b,
            &Script {
                events: vec![],
                ticks: 1,
            },
        )
        .is_some();
    }
    ensure!(found, "order test discarded emitted state");
    Ok(())
}
#[test]
fn the_order_test_finds_a_message_only_difference() {
    message_order(false).unwrap();
    refused(message_order(true), "emitted state");
}

#[test]
fn marked_means_since_the_last_present() {
    let mut sim = meter(&[]);
    sim.advance(1, &settings());
    assert!(
        sim.why_awake().marked.is_empty(),
        "already presented marks are reported"
    );
}

#[test]
fn an_empty_report_does_not_promise_a_clock_driven_tick_is_idle() {
    struct ClockOnly;
    impl Game for ClockOnly {
        type Args = ();
        fn registration() -> Registration {
            Meter::registration()
        }
        fn setup(w: &mut World, args: &()) {
            Meter::setup(w, args);
        }
        fn tick(w: &mut World, _: &Input, _: &()) {
            if w.tick() == Tick(1) {
                w.require_mut::<Gauge>(sim_entity(0)).level += 1;
            }
        }
    }
    let mut sim = Sim::new::<ClockOnly>((), 1, Identity::default()).unwrap();
    sim.advance(1, &settings());
    assert!(sim.why_awake().is_empty());
    sim.advance(1, &settings());
    assert_eq!(sim.world().require::<Gauge>(sim_entity(0)).level, 1);
}

fn marks_since_present(fault: Fault) -> Check {
    let mut sim = still();
    sim.inject(fault);
    sim.edit(|w| w.require_mut::<Body>(sim_entity(0)).position.x += 1.0);
    ensure!(sim.why_awake().marked.len() == 1, "missing current mark");
    sim.present(&settings());
    ensure!(
        sim.why_awake().marked.is_empty(),
        "reported an already presented mark"
    );
    Ok(())
}
#[test]
fn seeded_missing_marks_and_stale_marks_are_refused() {
    refused(
        marks_since_present(Fault::AwakeSkipsMarks),
        "missing current mark",
    );
    refused(
        marks_since_present(Fault::AwakeBeforePresent),
        "already presented",
    );
}

fn look_deadlines(fault: bool) -> Check {
    let mut sim = Sim::new::<Probe>(Probing::default(), 5, Identity::default()).unwrap();
    if fault {
        sim.inject(Fault::LookSkipsUntil);
    }
    sim.present(&settings());
    ensure!(sim.looks_until() == Some(Tick(16)), "missing look deadline");
    sim.edit(|w| w.require_mut::<Gauge>(sim_entity(0)).level = 30);
    sim.present(&settings());
    ensure!(
        sim.looks_until() == Some(Tick(36)),
        "stale look deadline after replacement"
    );
    sim.edit(|w| w.remove::<Gauge>(sim_entity(0)));
    sim.present(&settings());
    ensure!(
        sim.looks_until() == Some(Tick(16)),
        "removed look kept the latest deadline"
    );
    Ok(())
}
#[test]
fn deadlines_follow_look_values_and_removal() {
    look_deadlines(false).unwrap();
    refused(look_deadlines(true), "look deadline");
}

#[test]
fn a_later_resource_site_names_the_current_size() {
    struct Sites;
    impl Game for Sites {
        type Args = ();
        fn registration() -> Registration {
            Probe::registration()
        }
        fn setup(w: &mut World, _: &()) {
            w.insert_resource(Ledger {
                cells: vec![0; 70_000],
            });
        }
        fn tick(w: &mut World, _: &Input, _: &()) {
            if w.tick().0 < 2 {
                w.resource_mut::<Ledger>().cells[0] = 1;
            } else {
                w.resource_mut::<Ledger>().cells.resize(90_000, 0);
            }
        }
    }
    let mut sim = Sim::new::<Sites>((), 1, Identity::default()).unwrap();
    sim.step(3);
    let warnings = sim.warnings();
    assert_eq!(warnings.len(), 2);
    assert!(warnings[0].text.contains("68 KiB"), "{:?}", warnings[0]);
    assert!(warnings[1].text.contains("87 KiB"), "{:?}", warnings[1]);
}

#[test]
fn a_watch_records_the_engine_owned_world_pose() {
    struct Moving;
    impl Game for Moving {
        type Args = ();
        fn registration() -> Registration {
            Registration::new()
        }
        fn setup(w: &mut World, _: &()) {
            w.spawn((Transform(math::Pose::IDENTITY),));
        }
        fn tick(w: &mut World, _: &Input, _: &()) {
            w.require_mut::<Transform>(sim_entity(0)).0.translation.x += 1.0;
        }
    }
    let mut sim = Sim::new::<Moving>((), 1, Identity::default()).unwrap();
    sim.hold_confirmation();
    sim.step(1);
    let checkpoint = sim.checkpoint();
    let id = sim.watch::<WorldPose>(sim_entity(0));
    sim.step(1);
    let records = sim.watched(&id);
    assert_eq!(records.len(), 1);
    assert_eq!(records[0].tick, Tick(1));
    assert!(records[0].before.as_ref().unwrap().contains("x: 1"));
    assert!(records[0].after.as_ref().unwrap().contains("x: 2"));
    sim.restore(&checkpoint).unwrap();
    assert_eq!(sim.watched(&id).len(), 2);
    assert_eq!(sim.watched(&id)[1].how, How::Restored);
    sim.step(1);
    assert_eq!(sim.watched(&id).len(), 3);
}

#[test]
fn permuted_queries_leave_hierarchy_attachment_order_fixed() {
    struct Tree;
    impl Game for Tree {
        type Args = ();
        fn registration() -> Registration {
            Registration::new().list(list())
        }
        fn setup(w: &mut World, _: &()) {
            for _ in 0..5 {
                w.spawn(Gauge { level: 0, peak: 0 });
            }
            for (child, parent) in [(3, 0), (1, 0), (4, 3), (2, 3)] {
                w.set_parent(sim_entity(child), Some(sim_entity(parent)))
                    .unwrap();
            }
        }
        fn tick(w: &mut World, _: &Input, _: &()) {
            let root = sim_entity(0);
            let children: Vec<_> = w.children(root).map(|e| e.index).collect();
            let descendants: Vec<_> = w.descendants(root).map(|e| e.index).collect();
            assert_eq!(children, [3, 1]);
            assert_eq!(descendants, [3, 4, 2, 1]);
            w.require_mut::<Gauge>(root).level = descendants.iter().fold(0, |v, e| v * 10 + e);
        }
    }
    let mut sim = Sim::new::<Tree>((), 1, Identity::default()).unwrap();
    let normal: Vec<_> = sim
        .world()
        .query::<&Gauge>()
        .iter()
        .map(|(e, _)| e)
        .collect();
    for seed in 0..10 {
        let twin = sim.permuted(seed);
        let shuffled: Vec<_> = twin
            .world()
            .query::<&Gauge>()
            .iter()
            .map(|(e, _)| e)
            .collect();
        assert_ne!(normal, shuffled);
        assert_eq!(
            twin.world()
                .children(sim_entity(0))
                .map(|e| e.index)
                .collect::<Vec<_>>(),
            [3, 1]
        );
        assert_eq!(
            twin.world()
                .descendants(sim_entity(0))
                .map(|e| e.index)
                .collect::<Vec<_>>(),
            [3, 4, 2, 1]
        );
        assert_eq!(
            first_order_dependence(
                &sim,
                &twin,
                &Script {
                    events: vec![],
                    ticks: 2
                }
            ),
            None
        );
    }
}

fn warning_restore(fault: Option<Fault>) -> Check {
    let args = Probing {
        habit: Habit::BigResource,
        fixed: false,
    };
    let mut sim = Sim::new::<Probe>(args, 5, Identity::default()).map_err(text)?;
    fault.into_iter().for_each(|f| sim.inject(f));
    sim.hold_confirmation();
    let zero = sim.checkpoint();
    sim.step(1);
    ensure!(
        sim.warnings().is_empty(),
        "one tick is not consecutive ticks"
    );
    sim.restore(&zero).map_err(text)?;
    sim.step(1);
    ensure!(sim.warnings().is_empty(), "restore kept the warning streak");
    sim.step(1);
    let reported = sim.warnings();
    ensure!(
        reported.len() == 1 && reported[0].count == 1,
        "missing consecutive-write warning"
    );
    sim.restore(&zero).map_err(text)?;
    ensure!(sim.warnings() == reported, "restore lost reported warnings");
    sim.step(1);
    ensure!(
        sim.warnings() == reported,
        "restored tick counted as consecutive"
    );
    sim.step(1);
    ensure!(sim.warnings()[0].count == 2, "new streak was not counted");
    Ok(())
}

#[test]
fn resource_warning_history_restarts_after_restore() {
    warning_restore(None).unwrap();
}

#[test]
fn seeded_a_restore_that_keeps_warning_streaks_is_refused() {
    let panic = std::panic::catch_unwind(|| warning_restore(Some(Fault::WatchForgetsRestore)))
        .expect_err("the restore kept streaks but the check accepted it");
    let message = panic
        .downcast_ref::<&str>()
        .copied()
        .or_else(|| panic.downcast_ref::<String>().map(String::as_str));
    assert!(
        message.is_some_and(|m| m.contains("subtract with overflow")),
        "unexpected panic: {message:?}"
    );
}

#[test]
fn a_refused_restore_keeps_warning_streaks() {
    let args = Probing {
        habit: Habit::BigResource,
        fixed: false,
    };
    let mut sim = Sim::new::<Probe>(args, 5, Identity::default()).unwrap();
    let checkpoint = sim.checkpoint();
    sim.step(1);
    assert!(sim.restore(&checkpoint).is_err());
    sim.step(1);
    assert_eq!(sim.warnings().len(), 1);
    assert_eq!(sim.warnings()[0].count, 1);
}

#[test]
fn retargeted_track_keeps_looks_running_and_why_awake_through_final_partial_tick() {
    struct Retargeted;
    impl Game for Retargeted {
        type Args = ();
        fn registration() -> Registration {
            Registration::new().list(list())
        }
        fn setup(w: &mut World, _: &()) {
            w.spawn(Gauge { level: 1, peak: 1 });
        }
        fn tick(_: &mut World, _: &Input, _: &()) {}
        fn present(w: &Read, p: &mut Present, _: &Settings) {
            let track = Track::constant(0.0).retarget(Tick(10), Phase::from_bits(32_768), 1.0, 5);
            p.each::<Gauge>(w, |_, _, out| {
                out.look(Glint(track));
            });
        }
    }
    let mut sim = Sim::new::<Retargeted>((), 1, Identity::default()).unwrap();
    sim.advance(15, &Settings::default());
    assert_eq!(sim.tick(), Tick(15));
    assert_eq!(sim.looks_until(), Some(Tick(16)));
    assert_eq!(sim.why_awake().tracks.len(), 1);
    // A frame shows the tick before the one it is in, so the track is waited
    // for through the tick after its end.
    sim.advance(2, &Settings::default());
    assert_eq!(sim.tick(), Tick(17));
    assert_eq!(sim.why_awake().tracks.len(), 1);
    sim.advance(1, &Settings::default());
    assert!(sim.why_awake().tracks.is_empty());
}
