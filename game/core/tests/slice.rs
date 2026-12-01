//! The acceptance check of the engine's first slice: the fixture `drift`, built,
//! ticked, hashed, saved, restored, rolled back, forked and presented with no host.
//!
//! Each of the fourteen checks is a function that returns what it found wrong. Its
//! test runs it on the engine as it is; a `seeded_` test breaks one behaviour and
//! requires the same function to refuse it, for the stated reason.

use exact_game_core::data::{OwnedField, SavedField};
use exact_game_core::math::Vec2;
use exact_game_core::*;
use exact_game_drift::{start, Args, Body, Drift, Drifter, Glow, Reach, Seeded, Tint, Wind};
use std::panic::{catch_unwind, AssertUnwindSafe};

mod games;
use games::{
    bell, first, mislisted, other, ring, second, strict, text, Check, Counted, Double, Leaky,
};

macro_rules! ensure {
    ($cond:expr, $($why:tt)+) => {
        if !$cond {
            return Err(format!($($why)+));
        }
    };
}

/// Requires a check to refuse a seeded failure, and for the reason named.
#[track_caller]
fn refused(check: Check, why: &str) {
    let found = check.expect_err("the check passed a seeded failure");
    assert!(
        found.contains(why),
        "refused, but not because {why:?}: {found}"
    );
}

/// Breaks a behaviour of a simulation, where the build can.
fn inject(_sim: &Sim, _fault: Option<Fault>) {
    #[cfg(debug_assertions)]
    match _fault {
        // SAFETY: the one check that turns the hold check off (check 10) makes a
        // guard on a row its query holds and drops it without a dereference.
        Some(Fault::NoHoldCheck) => unsafe { _sim.inject_unsound(Fault::NoHoldCheck) },
        Some(fault) => _sim.inject(fault),
        None => {}
    }
}

fn bodies(sim: &Sim) -> Vec<(Entity, Body)> {
    sim.world()
        .query::<&Body>()
        .iter()
        .map(|(e, body)| (e, *body))
        .collect()
}

/// A world of `n` bodies of which one in a hundred moves, the movers first.
fn sparse(n: u32, clustered: bool, seeded: Seeded) -> Args {
    Args {
        bodies: n,
        movers: 100,
        clustered,
        drifters: 4,
        extra_roll: 0,
        seeded,
    }
}

// 1. One hash on three architectures.

/// The hash of the pinned run after 600 ticks. The same value is printed by the
/// wasm32 and x86-64 builds (`scripts/three-architectures`).
const PINNED: u64 = 0x7efc_745c_7cd2_ed23;

fn one_hash(seeded: Seeded) -> Check {
    let run = || {
        let mut sim = start(Args {
            seeded,
            ..Args::default()
        });
        sim.step(600);
        sim.hash()
    };
    let (first, second) = (run(), run());
    ensure!(
        first == second,
        "two runs of one script differ: {first:#018x} and {second:#018x}"
    );
    ensure!(
        first == PINNED,
        "the hash after 600 ticks is {first:#018x}, not the pinned one"
    );
    Ok(())
}

#[test]
fn the_hash_after_600_ticks_is_pinned() {
    one_hash(Seeded::None).unwrap();
}

/// The pinned run, which the architecture script compares, steps the tick a
/// page ships: the body that reads no seed, so two runs given the seed of a hash
/// map's order agree.
fn pinned_run(run: impl Fn(&Args) -> u64) -> Check {
    let found = run(&Args::default());
    ensure!(
        found == PINNED,
        "the pinned run hashes to {found:#018x}, not the pinned one"
    );
    let seeded = Args {
        seeded: Seeded::HashOrder,
        ..Args::default()
    };
    let (first, second) = (run(&seeded), run(&seeded));
    ensure!(
        first == second,
        "two pinned runs given a hash map's order differ ({first:#018x} and {second:#018x}): \
         the run steps a tick that reads a seed, which a page does not ship"
    );
    Ok(())
}

#[test]
fn the_pinned_run_steps_the_tick_a_page_ships() {
    pinned_run(|args| exact_game_drift::run(args, 600)).unwrap();
}

#[test]
fn seeded_pinned_run_through_the_seeded_tick_is_refused() {
    let seeded = |args: &Args| {
        let mut sim = start(*args);
        sim.step(600);
        sim.hash()
    };
    refused(pinned_run(seeded), "steps a tick that reads a seed");
}

#[test]
fn seeded_iterating_in_hash_map_order_moves_the_hash() {
    refused(one_hash(Seeded::HashOrder), "two runs of one script differ");
}

// 2. A save continues.

fn a_save_continues(fault: Option<Fault>) -> Check {
    let mut continuous = start(Args::default());
    continuous.step(300);
    inject(&continuous, fault);
    let bytes = continuous.save();
    let mut loaded = Sim::load::<Drift>(&bytes).map_err(text)?;
    ensure!(
        loaded.tick() == Tick(300),
        "a loaded save is at tick {:?}",
        loaded.tick()
    );
    ensure!(
        loaded.save() == bytes,
        "a loaded save does not save to the bytes it was loaded from"
    );
    continuous.step(300);
    loaded.step(300);
    ensure!(
        loaded.hash() == continuous.hash(),
        "a loaded save continues to another hash"
    );
    ensure!(
        loaded.save() == continuous.save(),
        "a loaded save continues to other bytes"
    );
    let before = (loaded.hash(), loaded.save());
    loaded.rebuild_derived();
    ensure!(
        before == (loaded.hash(), loaded.save()),
        "rebuilding derived state changed a save"
    );
    // The tick reads the derived cache, so a wrong rebuild would move the hash.
    let mut rebuilt = start(Args::default());
    rebuilt.step(300);
    let reach = |sim: &Sim| -> Vec<Reach> {
        sim.world()
            .query::<&Reach>()
            .iter()
            .map(|(_, r)| *r)
            .collect()
    };
    let kept = reach(&rebuilt);
    rebuilt.rebuild_derived();
    ensure!(
        reach(&rebuilt) == kept,
        "a rebuilt cache differs from the one the tick kept"
    );
    rebuilt.step(300);
    ensure!(
        rebuilt.hash() == continuous.hash(),
        "a rebuilt world continues to another hash"
    );
    Ok(())
}

#[test]
fn a_save_loaded_at_tick_300_continues_as_the_run_it_left() {
    a_save_continues(None).unwrap();
}

#[cfg(debug_assertions)]
#[test]
fn seeded_a_save_without_its_queued_input_is_refused() {
    refused(
        a_save_continues(Some(Fault::SaveDropsInput)),
        "continues to another hash",
    );
}

// 3. A rollback is exact and shares pages.

/// The pages of `C` that hold a row marked after `since`.
fn pages_written<C: Stored>(w: Read, since: Revision) -> u64 {
    let mut pages: Vec<u32> = w.changed::<C>(since).map(|e| e.index / 512).collect();
    pages.dedup();
    pages.len() as u64
}

fn a_rollback_is_exact(fault: Option<Fault>) -> Check {
    let mut sim = start(sparse(2_000, true, Seeded::None));
    sim.hold_confirmation();
    sim.step(300);
    sim.confirm(Tick(295)).map_err(text)?;
    inject(&sim, fault);
    sim.reset_counters();
    let checkpoint = sim.checkpoint();
    let since = sim.world().revision();
    let copied = sim.counters().pages_copied();
    ensure!(copied == 0, "taking a checkpoint copied {copied} pages");
    let mut hashes = Vec::new();
    for _ in 0..8 {
        sim.step(1);
        hashes.push(sim.hash());
    }
    if Counters::COUNTED {
        let w = sim.world();
        let written = pages_written::<Body>(w, since)
            + pages_written::<Reach>(w, since)
            + pages_written::<Drifter>(w, since);
        let copied = sim.counters().pages_copied();
        ensure!(
            copied == written,
            "eight ticks wrote {written} pages and copied {copied}"
        );
        ensure!(
            written > 0,
            "the ticks wrote nothing, so the check shows nothing"
        );
    }
    sim.confirm(Tick(298)).map_err(text)?;
    sim.restore(&checkpoint).map_err(text)?;
    let through = sim.confirmed_through();
    ensure!(
        through == Some(Tick(298)),
        "a restore moved confirmation to {through:?}"
    );
    ensure!(
        sim.tick() == Tick(300),
        "a restore went to tick {:?}",
        sim.tick()
    );
    for (i, expected) in hashes.iter().enumerate() {
        sim.step(1);
        ensure!(
            sim.hash() == *expected,
            "tick {} hashes otherwise the second time",
            301 + i
        );
        ensure!(
            sim.hash() == sim.hash_uncached(),
            "a cached page hash is stale after a restore"
        );
    }
    drop(checkpoint);
    sim.reset_counters();
    sim.step(8);
    let copied = sim.counters().pages_copied();
    ensure!(
        copied == 0,
        "with no checkpoint alive, eight ticks copied {copied} pages"
    );
    Ok(())
}

#[test]
fn a_rollback_of_eight_ticks_is_exact_and_copies_only_written_pages() {
    a_rollback_is_exact(None).unwrap();
}

#[cfg(debug_assertions)]
#[test]
fn seeded_a_checkpoint_that_copies_every_page_is_refused() {
    refused(
        a_rollback_is_exact(Some(Fault::CopyOnCapture)),
        "taking a checkpoint copied",
    );
}

// 4. A fork is separate.

fn a_fork_is_separate(fault: Option<Fault>) -> Check {
    let mut parent = start(Args {
        movers: 1,
        ..Args::default()
    });
    parent.step(300);
    let mut delivery = Delivery::new(parent.lifetime());
    parent.deliver(&mut delivery, Policy::Live).map_err(text)?;
    let (hash, digest) = (parent.hash(), parent.emitted_digest());
    let mut child = parent
        .fork(ForkBudget {
            ticks: 100,
            bytes: 0,
        })
        .map_err(text)?;
    inject(&child, fault);
    ensure!(
        child.hash() == hash,
        "a fork starts from another state than its parent"
    );
    child.step(100);
    ensure!(
        child.emitted_digest() != digest,
        "the fork emitted nothing, so the check shows nothing"
    );
    ensure!(
        parent.hash() == hash,
        "stepping a fork moved its parent's hash"
    );
    ensure!(
        parent.hash_uncached() == hash,
        "stepping a fork wrote its parent's pages"
    );
    ensure!(
        child.lifetime() != parent.lifetime(),
        "a fork has its parent's lifetime"
    );
    let other = child.deliver(&mut delivery, Policy::Live);
    ensure!(
        other == Err(Refused::DeliveryOtherHistory),
        "a fork took its parent's delivery"
    );
    let left = child
        .deliver(&mut Delivery::new(child.lifetime()), Policy::Live)
        .map_err(text)?;
    ensure!(
        left.is_empty(),
        "a fork delivered {} messages and cues",
        left.len()
    );
    let past = catch_unwind(AssertUnwindSafe(|| child.step(1)));
    ensure!(past.is_err(), "a fork stepped past the ticks of its budget");
    parent.step(300);
    let mut alone = start(Args {
        movers: 1,
        ..Args::default()
    });
    alone.step(600);
    ensure!(
        parent.hash() == alone.hash(),
        "a parent that forked continues to another hash"
    );

    let loaded = Sim::load::<Drift>(&parent.save()).map_err(text);
    let other = loaded?.deliver(&mut delivery, Policy::Live);
    ensure!(
        other == Err(Refused::DeliveryOtherHistory),
        "a loaded save took the old delivery"
    );

    let mut counted = Sim::new::<Counted>(Args::default(), 7, Identity::default()).map_err(text)?;
    counted.hold_confirmation();
    counted.step(5);
    let refusal = counted.fork(ForkBudget { ticks: 1, bytes: 7 }).err();
    let named = refusal.as_ref().map(|r| (r.capability, r.bytes, r.budget));
    ensure!(
        named == Some(("double", 8, 7)),
        "a fork over its byte budget gave {refusal:?}"
    );
    let count = |sim: &mut Sim| sim.edit(|w| w.capability::<Double>().count);
    let checkpoint = counted.checkpoint();
    let mut forked = counted
        .fork(ForkBudget { ticks: 3, bytes: 8 })
        .map_err(text)?;
    forked.step(3);
    counted.step(4);
    ensure!(
        (count(&mut forked), count(&mut counted)) == (8, 9),
        "a capability is shared with a fork"
    );
    counted.restore(&checkpoint).map_err(text)?;
    ensure!(
        count(&mut counted) == 5,
        "a restore left a capability at {}",
        count(&mut counted)
    );
    let mut reloaded = Sim::load::<Counted>(&counted.save()).map_err(text)?;
    ensure!(
        count(&mut reloaded) == 5,
        "a save lost a capability's state"
    );
    ensure!(
        reloaded.hash() == counted.hash(),
        "a capability's state is not in the hash it saves"
    );
    Ok(())
}

#[test]
fn a_fork_leaves_its_parent_alone_and_delivers_nothing() {
    a_fork_is_separate(None).unwrap();
}

#[cfg(debug_assertions)]
#[test]
fn seeded_a_fork_that_delivers_is_refused() {
    refused(
        a_fork_is_separate(Some(Fault::ForkDelivers)),
        "a fork delivered",
    );
}

// 5. Work follows change.

// Work counters and the laws that read them exist only in development builds.
#[cfg(debug_assertions)]
fn work_follows_change(seeded: Seeded, fault: Option<Fault>) -> Check {
    for n in [1_000u32, 8_000, 64_000] {
        let movers = (n / 100) as u64;
        let mut sim = start(sparse(n, true, seeded));
        sim.step(3);
        inject(&sim, fault);
        sim.hash();
        sim.reset_counters();
        sim.step(1);
        let c = sim.counters();
        // The bounds, stated before the run: a mover's tick writes its `Body` and its
        // `Reach`, and nothing else is written.
        let rows = 2 * movers;
        ensure!(
            c.rows_written() <= rows,
            "N = {n}: a tick wrote {} rows; the bound is {rows}",
            c.rows_written()
        );
        ensure!(
            c.rows_marked() == c.rows_written(),
            "N = {n}: rows marked are not rows written"
        );
        ensure!(
            c.pages_copied() == 0,
            "N = {n}: a tick copied a page with no checkpoint alive"
        );
        ensure!(
            c.bytes_hashed() == 0,
            "N = {n}: a step hashed {} bytes",
            c.bytes_hashed()
        );
        // The movers are the first bodies, so they fill this many pages of each column.
        let pages = movers.div_ceil(512);
        sim.reset_counters();
        sim.hash();
        let hashed = sim.counters().bytes_hashed();
        let bound = pages * 512 * 16;
        ensure!(
            hashed > 0 && hashed <= bound,
            "N = {n}: the hash after a tick encoded {hashed} bytes; the bound is {bound}"
        );
        let checkpoint = sim.checkpoint();
        sim.reset_counters();
        sim.step(1);
        let c = sim.counters();
        ensure!(
            c.pages_copied() <= 2 * pages,
            "N = {n}: a tick under a checkpoint copied {} pages; the bound is {}",
            c.pages_copied(),
            2 * pages
        );
        ensure!(
            c.bytes_copied() <= pages * 512 * (16 + 4),
            "N = {n}: bytes copied are over"
        );
        drop(checkpoint);
    }
    let mut idle = start(Args {
        bodies: 1_000,
        movers: 0,
        ..Args::default()
    });
    idle.step(2);
    idle.hash();
    idle.reset_counters();
    idle.step(1);
    idle.hash();
    let c = idle.counters();
    ensure!(
        c.rows_written() == 0,
        "an idle tick wrote {} rows",
        c.rows_written()
    );
    ensure!(
        c.bytes_hashed() == 0,
        "the hash after an idle tick encoded {} bytes",
        c.bytes_hashed()
    );
    Ok(())
}

#[cfg(debug_assertions)]
#[test]
fn a_ticks_work_follows_what_moved_at_three_sizes() {
    work_follows_change(Seeded::None, None).unwrap();
}

#[cfg(debug_assertions)]
#[test]
fn seeded_a_tick_that_writes_every_body_is_refused() {
    refused(work_follows_change(Seeded::WriteAll, None), "a tick wrote");
}

#[cfg(debug_assertions)]
#[test]
fn seeded_a_step_that_hashes_is_refused() {
    refused(
        work_follows_change(Seeded::None, Some(Fault::HashInStep)),
        "a step hashed",
    );
}

// 6. Presentation follows change.

fn presentation_follows_change(fault: Option<Fault>) -> Check {
    let settings = Settings::default();
    for n in [1_000u32, 8_000, 64_000] {
        let mut sim = start(sparse(n, false, Seeded::None));
        inject(&sim, fault);
        let (movers, all) = ((n as u64).div_ceil(100), n as u64);
        let drifters = movers.div_ceil(4);
        let first = sim.present(&settings);
        ensure!(
            first.scopes_rerun == all + drifters + 1,
            "the first present ran {first:?}"
        );
        // Moving bodies rerun; the unchanged drifter and wind inputs do not.
        for ticks in [1, 3] {
            sim.step(ticks);
            let report = sim.present(&settings);
            ensure!(
                report.scopes_rerun == movers,
                "N = {n}: {movers} entities changed in {ticks} ticks, and present reran {} scopes",
                report.scopes_rerun
            );
            ensure!(
                report.scopes_always == 0,
                "N = {n}: {} always scopes ran",
                report.scopes_always
            );
        }
        let again = sim.present(&settings);
        ensure!(
            again.scopes_rerun == 0 && again.added + again.changed + again.removed == 0,
            "N = {n}: a second present with no tick between did {again:?}"
        );
    }

    let mut sim = start(Args::default());
    let (count, drifters) = (
        sim.world().len() as u64,
        sim.world().query::<&Drifter>().iter().count() as u64,
    );
    sim.present(&settings);
    let dark = Settings {
        dark: true,
        ..settings
    };
    let report = sim.present(&dark);
    ensure!(
        report.scopes_rerun == count + drifters + 1,
        "a change of settings reran {report:?}"
    );
    ensure!(
        report.changed >= count,
        "a change of settings changed {} rows",
        report.changed
    );
    sim.edit(|w| w.resource_mut::<Wind>().gusts += 1);
    let report = sim.present(&dark);
    ensure!(
        report.scopes_rerun == drifters + 1,
        "a write to a declared resource reran {report:?}"
    );

    // A body at rest to the right of the line has a marker instance.
    let still = bodies(&sim)
        .into_iter()
        .find(|(_, b)| b.velocity == Vec2::ZERO && b.position.x > 1.0);
    let (still, _) = still.ok_or("the fixture has no body at rest right of the line")?;
    let markers = |sim: &Sim| sim.looks().instances::<Tint>().count();
    let (before, entities) = (markers(&sim), sim.world().len());
    sim.edit(|w| w.require_mut::<Body>(still).position.x = -5.0);
    let report = sim.present(&dark);
    ensure!(
        (report.removed, markers(&sim)) == (1, before - 1),
        "a scope that stopped declaring an instance left it: {report:?}"
    );
    ensure!(
        sim.world().len() == entities,
        "a look instance took an entity index"
    );
    sim.edit(|w| w.despawn(still));
    let report = sim.present(&dark);
    ensure!(
        sim.looks().get::<Tint>(still).is_none(),
        "a despawned entity kept a look"
    );
    ensure!(
        report.removed == 1,
        "a despawned entity's scope removed {} rows",
        report.removed
    );

    let saved = sim.save();
    let mut view = View::new(
        ViewId(0),
        Size {
            width: 390.0,
            height: 844.0,
        },
        3.0,
    )
    .with_anchor(
        "wallet",
        Rect {
            x: 300.0,
            y: 20.0,
            width: 40.0,
            height: 40.0,
        },
    );
    sim.present(&dark);
    let shown = sim.view(&mut view, &Settings::default());
    ensure!(shown.added > 1, "a view with an anchor declared {shown:?}");
    ensure!(
        view.looks().len() as u64 == shown.added,
        "a view's overlay is not what it declared"
    );
    ensure!(sim.save() == saved, "presenting or viewing changed a save");
    ensure!(
        sim.view(&mut view, &Settings::default()).kept == shown.added,
        "a view run again did not keep its rows"
    );

    // After a restore every scope runs, and nothing of the abandoned ticks remains.
    let mut sim = start(Args::default());
    sim.hold_confirmation();
    sim.step(20);
    sim.present(&settings);
    let then = sim.looks().clone();
    let checkpoint = sim.checkpoint();
    sim.step(40);
    sim.present(&settings);
    ensure!(
        *sim.looks() != then,
        "forty ticks changed no look, so the check shows nothing"
    );
    sim.restore(&checkpoint).map_err(text)?;
    let report = sim.present(&settings);
    ensure!(
        report.scopes_rerun == count + drifters + 1,
        "after a restore present ran {report:?}"
    );
    ensure!(
        *sim.looks() == then,
        "a look of abandoned ticks remains after a restore"
    );
    sim.step(5);
    sim.present_all(&settings).map_err(text)?;

    let (mut once, mut thrice) = (start(Args::default()), start(Args::default()));
    once.advance(3, &settings);
    for _ in 0..3 {
        thrice.advance(1, &settings);
    }
    ensure!(
        *once.looks() == *thrice.looks(),
        "`advance(3)` and three `advance(1)` differ"
    );
    let glowing = once.looks().before::<Tint>(bodies(&once)[0].0).is_some();
    ensure!(
        glowing,
        "a row the last present changed has no value before"
    );
    Ok(())
}

#[test]
fn present_reruns_the_scopes_of_what_changed_at_three_sizes() {
    presentation_follows_change(None).unwrap();
}

#[cfg(debug_assertions)]
#[test]
fn seeded_a_present_that_reruns_every_scope_is_refused() {
    refused(
        presentation_follows_change(Some(Fault::RerunEveryScope)),
        "present reran",
    );
}

#[test]
fn direct_resource_reads_rerun_their_scopes() {
    let mut sim = Sim::new::<Leaky>(Args::default(), 3, Identity::default()).unwrap();
    let settings = Settings::default();
    sim.present_all(&settings).unwrap();
    sim.edit(|w| w.resource_mut::<Wind>().gusts += 1);
    assert!(sim.present_all(&settings).unwrap().scopes_rerun > 0);
}

#[cfg(debug_assertions)]
#[test]
fn seeded_a_scope_that_reads_what_it_does_not_declare_is_found() {
    let mut sim = Sim::new::<Leaky>(Args::default(), 3, Identity::default()).unwrap();
    sim.inject_present(PresentFault::MissResource);
    let settings = Settings::default();
    sim.present_all(&settings).unwrap();
    sim.edit(|w| w.resource_mut::<Wind>().gusts += 1);
    let found = sim.present_all(&settings).unwrap_err();
    assert_eq!(found.look, "Tint");
    assert!(found.to_string().contains("Read"), "{found}");
}

// 7. The boundaries do not compile. The compile-fail doc tests are on the crate's
// root; these read the same facts from the traits.

/// Whether a type implements a trait, decided when the test is compiled.
macro_rules! implements {
    ($ty:ty: $($bound:tt)+) => {{
        #[allow(dead_code)]
        trait No {
            const YES: bool = false;
        }
        impl<T: ?Sized> No for T {}
        struct Probe<T: ?Sized>(std::marker::PhantomData<T>);
        #[allow(dead_code)]
        impl<T: ?Sized + $($bound)+> Probe<T> {
            const YES: bool = true;
        }
        <Probe<$ty>>::YES
    }};
}

fn the_boundaries(look_is_stored: bool, host_fact_is_saved: bool, growing_is_saved: bool) -> Check {
    ensure!(!look_is_stored, "a look can be inserted through the world");
    ensure!(
        !host_fact_is_saved,
        "a fact of the host can be a saved field"
    );
    ensure!(
        !growing_is_saved,
        "a growing container can be a saved field unmarked"
    );
    Ok(())
}

#[test]
fn a_look_a_host_fact_and_a_growing_container_are_not_saved_state() {
    let look = implements!(Tint: Stored) || implements!(Glow: Stored);
    let host =
        implements!(Rect: SavedField) || implements!(Size: SavedField) || implements!(Insets: Data);
    the_boundaries(
        look,
        host,
        implements!(Vec<u32>: SavedField) || implements!(String: SavedField),
    )
    .unwrap();
    assert!(
        implements!(Body: Stored) && implements!(Tint: Look) && implements!(Vec<u32>: OwnedField)
    );
    assert!(
        !implements!(std::cell::Cell<u32>: SavedField),
        "interior mutability is a saved field"
    );
}

#[test]
fn seeded_a_look_listed_as_saved_is_refused() {
    refused(
        the_boundaries(implements!(mislisted::Flash: Stored), false, false),
        "a look can be",
    );
    refused(
        the_boundaries(false, implements!(Vec2: SavedField), false),
        "a fact of the host",
    );
    refused(
        the_boundaries(false, false, implements!([u32; 4]: SavedField)),
        "a growing container",
    );
}

// 8. Messages and cues leave once.

fn at_tick(out: &[Outbound], tick: u64) -> (usize, usize) {
    let messages = out
        .iter()
        .filter(|o| matches!(o, Outbound::Message(m) if m.tick.0 == tick));
    let cues = out
        .iter()
        .filter(|o| matches!(o, Outbound::Cue(c) if c.key.tick.0 == tick));
    (messages.count(), cues.count())
}

fn leaves_once(fault: Option<Fault>) -> Check {
    let rings = [(305, 0), (308, 1)];
    let mut live = bell(&rings)?;
    let (mut delivery, mut heard) = (Delivery::new(live.lifetime()), Vec::new());
    for _ in 0..310 {
        live.step(1);
        heard.extend(live.deliver(&mut delivery, Policy::Live).map_err(text)?);
    }
    ensure!(
        at_tick(&heard, 305) == (1, 1),
        "a continuous run delivered tick 305 {heard:?}"
    );
    ensure!(
        live.deliver(&mut delivery, Policy::Live) == Ok(vec![]),
        "a delivery repeated itself"
    );

    let mut sim = bell(&rings)?;
    inject(&sim, fault);
    let (mut delivery, mut again) = (Delivery::new(sim.lifetime()), Vec::new());
    sim.step(300);
    sim.hold_confirmation();
    let checkpoint = sim.checkpoint();
    // An input the second pass does not have: its cue must never leave.
    ring(&mut sim, 308, 0)?;
    for _ in 300..310 {
        sim.step(1);
        again.extend(sim.deliver(&mut delivery, Policy::Live).map_err(text)?);
    }
    ensure!(
        again.is_empty(),
        "{} entries left before their ticks were confirmed",
        again.len()
    );
    sim.restore(&checkpoint).map_err(text)?;
    sim.step(10);
    ensure!(
        sim.deliver(&mut delivery, Policy::Staged) == Ok(vec![]),
        "a staged delivery left"
    );
    sim.confirm(Tick(309)).map_err(text)?;
    again.extend(sim.deliver(&mut delivery, Policy::Live).map_err(text)?);
    ensure!(
        again == heard,
        "a rolled-back run delivered {again:?}, not {heard:?}"
    );
    let absent = again.iter().any(|o| matches!(o, Outbound::Cue(c) if c.key.source.map(|e| e.index) == Some(0) && c.key.tick.0 == 308));
    ensure!(!absent, "a cue absent on the second pass was delivered");
    let refused = sim.restore(&checkpoint);
    ensure!(
        matches!(refused, Err(Refused::RestoreConfirmed { .. })),
        "a restore to before the confirmed tick gave {refused:?}"
    );
    ensure!(
        sim.emitted_digest() == live.emitted_digest(),
        "the two runs' emitted digests differ"
    );
    let mut replay = bell(&rings)?;
    replay.step(310);
    let replayed = replay
        .deliver(&mut Delivery::new(replay.lifetime()), Policy::Replay)
        .map_err(text)?;
    let labelled = replayed.iter().all(|o| matches!(o, Outbound::Replayed(_)));
    ensure!(
        replayed.len() == 2 && labelled,
        "a replay delivered {replayed:?}"
    );
    for other in [&[(305, 0)][..], &[(305, 0), (308, 1), (309, 1)]] {
        let mut run = bell(other)?;
        run.step(310);
        ensure!(
            run.emitted_digest() != live.emitted_digest(),
            "a dropped or doubled cue kept the digest"
        );
    }
    Ok(())
}

#[test]
fn a_message_and_a_cue_leave_once_across_a_rollback() {
    leaves_once(None).unwrap();
}

#[cfg(debug_assertions)]
#[test]
fn seeded_delivering_what_is_simulated_is_refused() {
    refused(
        leaves_once(Some(Fault::DeliverUnconfirmed)),
        "left before their ticks were confirmed",
    );
}

#[test]
fn a_cue_absent_on_a_second_pass_does_not_shift_anothers_key() {
    let key = |rings: &[(u64, u8)]| {
        let mut sim = bell(rings).unwrap();
        sim.step(310);
        let out = sim
            .deliver(&mut Delivery::new(sim.lifetime()), Policy::Live)
            .unwrap();
        out.into_iter().find_map(|o| match o {
            Outbound::Cue(cue) if cue.key.source.map(|e| e.index) == Some(1) => Some(cue.key),
            _ => None,
        })
    };
    assert_eq!(key(&[(308, 0), (308, 1)]), key(&[(308, 1)]));
    assert_eq!(key(&[(308, 1)]).unwrap().n, 0);
}

// 9. Chance is an address.

fn chance_is_an_address(seeded: Seeded) -> Check {
    let args = Args {
        bodies: 64,
        movers: 1,
        clustered: false,
        drifters: 0,
        extra_roll: 0,
        seeded,
    };
    let (mut plain, mut extra) = (
        start(args),
        start(Args {
            extra_roll: 8,
            ..args
        }),
    );
    plain.step(50);
    extra.step(50);
    let moved = bodies(&plain)
        .iter()
        .zip(bodies(&extra))
        .filter(|(a, b)| **a != *b)
        .count();
    ensure!(
        moved == 0,
        "one more roll on one entity moved {moved} other bodies"
    );
    let (first, other) = (bodies(&plain)[0].0, bodies(&plain)[1].0);
    let rolls = plain.edit(|w| {
        [
            w.roll(first, "aim"),
            w.roll(first, "dodge"),
            w.roll(other, "aim"),
            w.roll_n(first, "aim", 1),
            w.roll(first.index as u64, "aim"),
            w.roll("aim", "aim"),
        ]
    });
    ensure!(
        plain.edit(|w| w.roll(first, "aim")) == rolls[0],
        "one address gave two values"
    );
    let mut distinct = rolls.to_vec();
    distinct.sort_unstable();
    distinct.dedup();
    ensure!(
        distinct.len() == rolls.len(),
        "two addresses gave one value: {rolls:?}"
    );
    plain.step(1);
    ensure!(
        plain.edit(|w| w.roll(first, "aim")) != rolls[0],
        "a roll does not depend on the tick"
    );
    Ok(())
}

#[test]
fn a_roll_with_a_new_purpose_moves_no_other_roll() {
    chance_is_an_address(Seeded::None).unwrap();
}

#[test]
fn seeded_one_random_stream_is_refused() {
    refused(chance_is_an_address(Seeded::Stream), "moved");
}

// 10. Borrows.

fn message(panic: Box<dyn std::any::Any + Send>) -> String {
    let text = panic.downcast_ref::<String>().cloned();
    text.or(panic.downcast_ref::<&str>().map(|s| s.to_string()))
        .unwrap_or_default()
}

fn borrows(fault: Option<Fault>) -> Check {
    let mut sim = start(Args::default());
    inject(&sim, fault);
    sim.edit(borrows_in)
}

fn borrows_in(w: &mut World) -> Check {
    let bodies: Vec<Entity> = w.query::<&Body>().iter().map(|(e, _)| e).collect();
    let plain = bodies.into_iter().find(|e| !w.has::<Drifter>(*e));
    let plain = plain.ok_or("the fixture has no body that is not a drifter")?;
    let drifter = w.query::<&Drifter>().iter().next().map(|(e, _)| e);
    let drifter = drifter.ok_or("the fixture has no drifter")?;
    let mut read = 0;
    for (_, (mut body, _)) in w.query::<(&mut Body, &Drifter)>().iter() {
        // Outside the query's rows: this entity has no `Drifter`.
        body.velocity.x += w.require::<Body>(plain).position.x * 0.0;
        read += 1;
    }
    ensure!(
        read > 0,
        "the query matched nothing, so the check shows nothing"
    );
    let inside = catch_unwind(AssertUnwindSafe(|| {
        for _ in w.query::<(&mut Body, &Drifter)>().iter() {
            let _ = w.get::<Body>(drifter);
        }
    }));
    let Err(panic) = inside else {
        return Err("reading a row a mutable query holds did not panic".into());
    };
    let found = message(panic);
    let named = found.contains("`Body`") && found.contains(&format!("entity {drifter}"));
    ensure!(
        named,
        "the conflict does not name the component and the entity: {found}"
    );
    let lines = found.matches("tests/slice.rs:").count();
    ensure!(
        lines == 2,
        "the conflict names {lines} source lines, not both: {found}"
    );
    ensure!(
        w.get::<Body>(drifter).is_some(),
        "a refused borrow left its row held"
    );
    Ok(())
}

#[test]
fn a_row_outside_a_mutable_query_is_read_and_one_inside_is_refused_by_line() {
    borrows(None).unwrap();
}

#[cfg(debug_assertions)]
#[test]
fn seeded_a_row_access_that_scans_no_hold_is_refused() {
    refused(borrows(Some(Fault::NoHoldCheck)), "did not panic");
}

// 11. Marks.

fn marks(fault: Option<Fault>) -> Check {
    let mut sim = games::started::<games::Opened>(Args::default());
    sim.step(3);
    inject(&sim, fault);
    let entity = bodies(&sim)[5].0;
    sim.edit(|w| marks_in(w, entity))?;
    ensure!(
        sim.hash() == sim.hash_uncached(),
        "a write left a cached page hash"
    );

    let mut sim = start(sparse(2_000, true, Seeded::None));
    sim.hold_confirmation();
    sim.step(5);
    let checkpoint = sim.checkpoint();
    sim.step(3);
    let since = sim.world().revision();
    sim.restore(&checkpoint).map_err(text)?;
    let reread: Vec<Entity> = sim.world().changed::<Body>(since).collect();
    // The movers are the first twenty bodies: the restore replaced their page alone.
    let page = reread.iter().all(|e| e.index < 512);
    ensure!(
        reread.len() == 512 && page,
        "after a restore {} rows read as changed",
        reread.len()
    );
    Ok(())
}

fn marks_in(w: &mut World, entity: Entity) -> Check {
    let key = w.capability::<games::Door>().0;
    let marks = engine::marks(w, &key);
    let changed = |since| marks.changed::<Body>(since).collect::<Vec<Entity>>();
    let since = marks.revision();
    let mut sum = 0.0;
    for (_, body) in w.query::<&mut Body>().iter() {
        sum += body.position.x;
    }
    let marked = changed(since).len();
    ensure!(
        marked == 0,
        "a `&mut` loop that wrote nothing marked {marked} rows (sum {sum})"
    );
    let same = *w.require::<Body>(entity);
    ensure!(
        !w.require_mut::<Body>(entity).set_if_neq(same),
        "`set_if_neq` wrote an equal value"
    );
    ensure!(
        changed(since).is_empty(),
        "`set_if_neq` with an equal value marked a row"
    );
    w.require_mut::<Body>(entity).position.x += 1.0;
    ensure!(
        changed(since) == [entity],
        "a write marked {:?}",
        changed(since)
    );
    // A consumer that reads, sees a write and reads again within one tick.
    let read = marks.revision();
    ensure!(
        changed(read).is_empty(),
        "a row reads as changed with no write since"
    );
    ensure!(
        w.require_mut::<Body>(entity).set_if_neq(Body {
            position: Vec2::ONE,
            ..same
        }),
        "unequal"
    );
    ensure!(
        changed(read) == [entity],
        "a second write in one tick was not seen"
    );
    Ok(())
}

#[test]
fn a_mark_is_made_by_a_write_and_by_nothing_else() {
    marks(None).unwrap();
}

#[cfg(debug_assertions)]
#[test]
fn seeded_marking_on_borrow_is_refused() {
    refused(marks(Some(Fault::MarkOnBorrow)), "wrote nothing marked");
}

// 12. A divergence is named.

type Compare = fn(&[u8], &[u8]) -> Result<Option<Difference>, LoadError>;

fn a_divergence_is_named(compare: Compare) -> Check {
    let (mut a, mut b) = (start(Args::default()), start(Args::default()));
    a.step(100);
    b.step(100);
    ensure!(
        compare(&a.save(), &b.save()) == Ok(None),
        "equal runs differ"
    );
    let entity = bodies(&b)[9].0;
    b.edit(|w| w.require_mut::<Body>(entity).velocity.y += 0.5);
    let found = compare(&a.save(), &b.save())
        .map_err(text)?
        .ok_or("no difference was found")?;
    ensure!(
        found.section == Section::Component(Body::ID),
        "the section is {:?}",
        found.section
    );
    ensure!(
        found.entity == Some(entity),
        "the entity is {:?}, not {entity}",
        found.entity
    );
    ensure!(found.field == [1, 1], "the field is {:?}", found.field);
    let said = found.describe(&Drift::registration());
    let named = said.contains("component `Body`") && said.contains("field `velocity.y`");
    ensure!(
        named && said.contains(&entity.to_string()),
        "the report reads: {said}"
    );
    ensure!(said.len() < 4096, "the report is {} bytes", said.len());
    b.edit(|w| w.resource_mut::<Wind>().gusts = 9);
    a.edit(|w| w.require_mut::<Body>(entity).velocity.y += 0.5);
    let found = compare(&a.save(), &b.save())
        .map_err(text)?
        .ok_or("no difference was found")?;
    let said = found.describe(&Drift::registration());
    ensure!(
        said.contains("resource `Wind`, field `gusts`: 1 against 9"),
        "the report reads: {said}"
    );
    Ok(())
}

#[test]
fn two_runs_that_differ_by_one_field_are_told_apart_by_name() {
    a_divergence_is_named(first_difference).unwrap();
}

#[test]
fn seeded_a_difference_that_stops_at_the_section_is_refused() {
    refused(
        a_divergence_is_named(first_difference_shallow),
        "the entity is None",
    );
}

// 13. A save evolves.

fn a_save_evolves<New: Game>(read: fn(&Sim) -> Vec<(u32, u32)>) -> Check {
    let old = Sim::new::<first::Ship>((), 1, Identity::default()).map_err(text)?;
    let loaded =
        Sim::load::<New>(&old.save()).map_err(|e| format!("the old save is refused: {e}"))?;
    ensure!(
        read(&loaded) == [(0, 0), (1, 0), (2, 0)],
        "the old save loaded as {:?}",
        read(&loaded)
    );
    Ok(())
}

#[test]
fn a_save_without_a_defaulted_field_loads_and_an_unknown_component_is_refused() {
    let read = |sim: &Sim| -> Vec<(u32, u32)> {
        sim.world()
            .query::<&second::Hull>()
            .iter()
            .map(|(_, h)| (h.armor, h.plating))
            .collect()
    };
    a_save_evolves::<second::Ship>(read).unwrap();
    let old = Sim::new::<first::Ship>((), 1, Identity::default()).unwrap();
    let refused = Sim::load::<other::Ship>(&old.save()).err();
    assert_eq!(
        refused,
        Some(LoadError::UnknownComponent {
            id: first::Hull::ID
        })
    );
    assert!(refused
        .unwrap()
        .to_string()
        .contains(&format!("{:#018x}", first::Hull::ID)));
}

#[test]
fn seeded_a_new_field_without_a_default_is_refused() {
    let read = |sim: &Sim| -> Vec<(u32, u32)> {
        sim.world()
            .query::<&strict::Hull>()
            .iter()
            .map(|(_, h)| (h.armor, h.plating))
            .collect()
    };
    refused(
        a_save_evolves::<strict::Ship>(read),
        "the old save is refused",
    );
}

// 14. Entities have generations.

fn entities_have_generations(fault: Option<Fault>) -> Check {
    let mut sim = start(Args::default());
    inject(&sim, fault);
    let old = bodies(&sim)[3].0;
    let body = Body {
        position: Vec2::ONE,
        velocity: Vec2::ZERO,
    };
    let new = sim.edit(|w| {
        w.despawn(old);
        w.spawn(body)
    });
    ensure!(
        new.index == old.index,
        "the lowest free index was not reused: {new} for {old}"
    );
    let w = sim.world();
    ensure!(
        w.get::<Body>(old).is_none() && !w.alive(old),
        "a stale handle resolves: {old} as {new}"
    );
    ensure!(
        w.get::<Body>(new).map(|b| *b) == Some(body),
        "the new entity has no body"
    );
    ensure!(
        !sim.edit(|w| w.despawn(old)),
        "a stale handle despawned the entity in its place"
    );
    ensure!(
        sim.hash() == sim.hash_uncached(),
        "a reused index left a cached page hash"
    );
    let reloaded = Sim::load::<Drift>(&sim.save()).map_err(text)?;
    ensure!(
        reloaded.world().alive(new) && !reloaded.world().alive(old),
        "a save lost a generation"
    );
    Ok(())
}

#[test]
fn a_handle_to_a_despawned_entity_does_not_resolve_after_reuse() {
    entities_have_generations(None).unwrap();
}

#[cfg(debug_assertions)]
#[test]
fn seeded_a_freed_row_that_keeps_its_generation_is_refused() {
    refused(
        entities_have_generations(Some(Fault::KeepGeneration)),
        "a stale handle resolves",
    );
}
