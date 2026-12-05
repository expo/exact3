//! A turn presents to the texture it acquired before it read input, on the
//! surface as it is when it draws. A size that came during the wait for the
//! texture is followed and the texture acquired again before input is read; a
//! surface replaced after the acquire is not drawn to by that turn, which owes
//! the repaint, and the next turn acquires on the new surface. A repaint owed
//! keeps the loop from resting. A device lost at the acquire is recovered by
//! the draw, as one lost at a present is, and the frame owed is shown once.
mod common;

use common::*;
use exact_game_native::Presented;
use exact_game_native::{Event, Note, Seed, Summary, World, VIEW};
use std::sync::mpsc;
use std::time::Duration;

type Check = Result<(), String>;

macro_rules! ensure {
    ($cond:expr, $($why:tt)+) => {
        if !$cond {
            return Err(format!($($why)+));
        }
    };
}

#[cfg(debug_assertions)]
fn refused(check: Check, why: &str) {
    let error = check.expect_err("the seeded failure was not refused");
    assert!(error.contains(why), "refused for another reason: {error}");
}

const PERIOD: Duration = Duration::from_millis(20);

/// What a run on a panel is given: the game's args, what its acquires come to,
/// the events and when, and when the main thread makes a surface asked for.
struct Run {
    rest: bool,
    acquires: Vec<Presented>,
    script: Vec<(Duration, Event)>,
    at_wait: Option<u64>,
}

impl Run {
    fn new(rest: bool, acquires: &[Presented]) -> Self {
        let (acquires, script) = (acquires.to_vec(), vec![]);
        Run {
            rest,
            acquires,
            script,
            at_wait: None,
        }
    }
}

/// A world on a window's display over a panel whose acquire moves the time to
/// the next refresh, 50 a second, for a second. The panel's board, the world's
/// summary and the surfaces asked for.
fn on_panel(run: Run, seed: Option<Seed>) -> Result<(Board, Summary, u64), String> {
    let (gpu, board, notes, surfaces) = panel(0u32, seed);
    let time = Simulated::new(Duration::from_secs(1), run.script);
    board.lock().unwrap().vsync = Some((time.now.clone(), PERIOD));
    board.lock().unwrap().acquires.extend(run.acquires);
    let mut main = Main::new(time, (notes, surfaces), || 1);
    main.at_wait = run.at_wait;
    let renews = main.renews.clone();
    let options = drift(DriftArgs {
        rest: run.rest,
        ..DriftArgs::default()
    });
    let mut session = options.start.session(seed)?;
    session.attach(VIEW, [544.0, 544.0], 1.0)?;
    let mut world = World::new(session, options.bindings, Box::new(gpu))?.seeded(seed);
    world.apply(Event::Period(PERIOD))?;
    world.timing = true;
    world.session.advance(1)?;
    let (_events, rx) = mpsc::channel();
    let summary = match world.run_by(rx, main) {
        Note::Closed(summary) => summary,
        note => return Err(format!("the world ended with {note:?}")),
    };
    let board = std::mem::take(&mut *board.lock().unwrap());
    Ok((
        board,
        summary,
        renews.load(std::sync::atomic::Ordering::SeqCst),
    ))
}

/// Every present is to a texture acquired before its turn read input, and not
/// discarded since; it is presented after the read.
fn ordered(board: &Board, summary: &Summary) -> Check {
    ensure!(
        board.unheld == 0,
        "{} presents acquired their own texture",
        board.unheld
    );
    let (mut acquired, mut frames) = (None, summary.times.iter());
    for (at, step) in &board.steps {
        match step {
            Step::Acquire => acquired = Some(*at),
            Step::Discard => acquired = None,
            Step::Present => {
                let read = frames
                    .next()
                    .ok_or("a present the world did not count")?
                    .read;
                let held = acquired.take();
                let held = held.ok_or(format!("a present at {at:?} to a texture discarded"))?;
                ensure!(
                    held <= read && read <= *at,
                    "acquired at {held:?}, input read at {read:?}, presented at {at:?}"
                );
            }
            Step::Unheld => {}
        }
    }
    Ok(())
}

/// The frames of a moving world show the ticks its clock owed when they were
/// drawn: the clock started at the first turn, after one tick was run by hand.
fn ticks_owed(summary: &Summary) -> Check {
    let first = summary.times.first().map(|t| t.read).unwrap_or_default();
    for t in &summary.times {
        let owed = 1 + ((t.read - first).as_nanos() * 60 / 1_000_000_000) as u64;
        ensure!(
            t.ticks[1] == owed,
            "the frame drawn at {:?} shows tick {}, where the clock owed {owed}",
            t.read,
            t.ticks[1]
        );
    }
    ensure!(
        summary.frames >= 40,
        "a moving world showed {} frames in a second at 50 Hz",
        summary.frames
    );
    Ok(())
}

// 1. A size during the wait for the texture, on a window's display over a panel.

fn resized(seed: Option<Seed>) -> Check {
    use Presented::Shown;
    let mut run = Run::new(false, &[Shown]);
    // Between refreshes: it comes during the wait that ends at 120 ms.
    run.script
        .push((Duration::from_millis(105), Event::Size([400, 300], 1.0)));
    let (board, summary, _) = on_panel(run, seed)?;
    let discards = board.steps.iter().filter(|s| s.1 == Step::Discard).count();
    ensure!(
        discards == 1,
        "the size discarded {discards} textures held, not one"
    );
    ordered(&board, &summary)?;
    ticks_owed(&summary)
}

#[test]
fn a_size_during_the_wait_is_followed_and_the_texture_acquired_again_before_input() {
    resized(None).unwrap();
}

#[cfg(debug_assertions)]
#[test]
fn seeded_a_texture_used_after_a_size_discarded_it_is_refused() {
    refused(
        resized(Some(Seed::StaleAcquire)),
        "presents acquired their own texture",
    );
}

// 2. A size during the wait, on the display that counts (two textures at a
// frame latency of one).

fn resized_count(seed: Option<Seed>) -> Check {
    let count = Count {
        vsync: Some(PERIOD),
        ..Count::default()
    };
    let size = (Duration::from_millis(105), Event::Size([400, 300], 1.0));
    let time = Simulated::new(Duration::from_secs(1), vec![size]);
    let count = Count {
        now: Some(time.now.clone()),
        ..count
    };
    let options = drift(DriftArgs::default());
    let mut session = options.start.session(seed)?;
    session.attach(VIEW, [544.0, 544.0], 1.0)?;
    let mut world = World::new(session, options.bindings, Box::new(count.clone()))?.seeded(seed);
    world.apply(Event::Period(PERIOD))?;
    world.session.advance(1)?;
    let (_events, rx) = mpsc::channel();
    if let note @ (Note::Stopped(_) | Note::Renew | Note::Retired) = world.run_by(rx, time) {
        return Err(format!("the world ended with {note:?}"));
    }
    let (unheld, resized) = (
        count.unheld.load(std::sync::atomic::Ordering::SeqCst),
        count.resized.lock().unwrap().len(),
    );
    ensure!(resized == 1, "the surface was resized {resized} times");
    ensure!(unheld == 0, "{unheld} presents acquired their own texture");
    ensure!(
        count.presented() >= 40,
        "{} frames were shown in a second at 50 Hz",
        count.presented()
    );
    Ok(())
}

#[test]
fn a_size_during_the_wait_on_two_textures_is_followed_before_input() {
    resized_count(None).unwrap();
}

#[cfg(debug_assertions)]
#[test]
fn seeded_a_texture_used_after_a_size_discarded_it_on_two_textures_is_refused() {
    refused(
        resized_count(Some(Seed::StaleAcquire)),
        "presents acquired their own texture",
    );
}

// 3. A surface made again that arrives after an acquire found none ready: the
// surface is lost at the sixth acquire of a moving world, a key wakes the world
// while it is made, and it arrives in the drain after that key's acquire.

fn renewed_between(seed: Option<Seed>) -> Check {
    use Presented::{Lost, Shown};
    let mut run = Run::new(false, &[Shown, Shown, Shown, Shown, Shown, Lost]);
    run.script
        .push((Duration::from_millis(130), Event::Key("KeyD".into(), true)));
    run.at_wait = Some(AT_WAIT);
    let (board, summary, asked) = on_panel(run, seed)?;
    ensure!(
        asked == 1 && board.renewals == 1,
        "{asked} surfaces were asked for and {} renewed",
        board.renewals
    );
    ordered(&board, &summary)?;
    ensure!(
        summary.frames >= 40,
        "a moving world showed {} frames in a second at 50 Hz",
        summary.frames
    );
    Ok(())
}

/// The waits from the one that reads the ask: the drain after the acquire that
/// lost the surface, the rest's wait that the key ends, the drain after the key,
/// and the drain after the acquire that found no surface ready.
const AT_WAIT: u64 = 4;

#[test]
fn a_surface_made_again_after_an_acquire_found_none_is_not_drawn_to_by_that_turn() {
    renewed_between(None).unwrap();
}

#[cfg(debug_assertions)]
#[test]
fn seeded_an_acquire_used_on_a_surface_replaced_since_is_refused() {
    refused(
        renewed_between(Some(Seed::StaleAcquire)),
        "presents acquired their own texture",
    );
}

// 4. A world at rest whose surface is lost at the acquire after its first
// frame, and made again during the drain that follows: its repaint is shown
// with no further event.

fn repaint(seed: Option<Seed>) -> Check {
    use Presented::{Lost, Shown};
    let mut run = Run::new(true, &[Shown, Lost]);
    run.at_wait = Some(1);
    let (board, summary, asked) = on_panel(run, seed)?;
    ensure!(
        asked == 1 && board.renewals == 1,
        "{asked} surfaces were asked for and {} renewed",
        board.renewals
    );
    ensure!(
        summary.frames == 2,
        "a world at rest showed {} frames, not its first and the repaint owed",
        summary.frames
    );
    ordered(&board, &summary)
}

#[test]
fn a_repaint_owed_after_a_renewal_in_the_drain_is_shown_with_no_further_event() {
    repaint(None).unwrap();
}

#[cfg(debug_assertions)]
#[test]
fn seeded_a_world_that_rests_with_a_repaint_owed_is_refused() {
    refused(repaint(Some(Seed::RestsOwed)), "showed 1 frames");
}

// 5. A device lost at the acquire, of a moving world and of one at rest.

fn device_lost(rest: bool, seed: Option<Seed>) -> Check {
    use Presented::{Device, Shown};
    let acquires: &[Presented] = match rest {
        true => &[Shown, Device],
        false => &[Shown, Shown, Shown, Shown, Shown, Device],
    };
    let (board, summary, _) = on_panel(Run::new(rest, acquires), seed)?;
    ensure!(
        board.restores == 1,
        "the device was recovered {} times",
        board.restores
    );
    ordered(&board, &summary)?;
    if !rest {
        return ticks_owed(&summary);
    }
    ensure!(
        summary.frames == 2 && board.carried.windows(2).all(|w| w[0] == w[1]),
        "a world at rest showed {} frames carrying {:?}, not its first and the same repaint once",
        summary.frames,
        board.carried
    );
    Ok(())
}

#[test]
fn a_device_lost_at_the_acquire_is_recovered_and_the_frame_owed_shown_once() {
    device_lost(true, None).unwrap();
    device_lost(false, None).unwrap();
}

#[cfg(debug_assertions)]
#[test]
fn seeded_a_device_lost_at_the_acquire_that_stops_the_world_is_refused() {
    let seed = Some(Seed::AcquireLossStops);
    refused(device_lost(true, seed), "the device is lost");
    refused(device_lost(false, seed), "the device is lost");
}

#[cfg(debug_assertions)]
#[test]
fn seeded_a_device_lost_at_the_acquire_recovered_without_a_rebuild_is_refused() {
    refused(
        device_lost(true, Some(Seed::RebuildSkipped)),
        "stale generation",
    );
}
