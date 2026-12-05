//! The window's display with no GPU and no window: what became of each
//! submission, a lost surface made again or not, and the surfaces given back. The
//! display's own code runs over a device double that answers each submission by
//! its identity. Each `seeded_` test is a failure a check refuses.
mod common;

use common::*;
use exact_game_native::Presented;
use exact_game_native::{Display, Event, Next, Note, Seed, Side, World, VIEW};
use exact_gpu_device::{Command as Do, Frame, Handle, Kind, PresentTarget, SurfaceId};
use std::sync::{mpsc, Arc, Mutex};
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

fn frame(commands: Vec<Do>) -> Frame {
    Frame {
        commands,
        bytes: vec![],
    }
}

fn present() -> Do {
    let (surface, texture) = (SurfaceId(0), Handle::new(0, 1));
    Do::Present {
        target: PresentTarget::Surface { surface, texture },
    }
}

/// A submission that presents nothing, as one that makes the next frame's target.
fn quiet() -> Do {
    Do::Destroy(Kind::Texture, Handle::new(1, 1))
}

// A submission's outcome is that submission's.

fn outcomes(seed: Option<Seed>) -> Check {
    let (mut gpu, board, notes, surfaces) = panel(0u32, seed);
    board.lock().unwrap().outcomes.extend([Presented::Again]);
    let steps = [
        (
            "a present the window did not take",
            frame(vec![present()]),
            "Again",
        ),
        (
            "a submission with no present after it",
            frame(vec![quiet()]),
            "Done(None)",
        ),
        (
            "a present the window took",
            frame(vec![quiet(), present()]),
            "Done(None)",
        ),
    ];
    for (what, frame, want) in steps {
        let shown = format!("{:?}", gpu.show(frame, false)?);
        ensure!(shown == want, "{what} was {shown}, not {want}");
    }
    // Pixels read back from a present the window lost are not a present.
    board.lock().unwrap().outcomes.extend([Presented::Lost]);
    let shown = format!("{:?}", gpu.show(frame(vec![present()]), true)?);
    ensure!(
        shown == "Again",
        "a readback of a present to a lost surface was {shown}"
    );
    ensure!(
        notes.try_iter().any(|n| n == Note::Renew),
        "a lost surface asked for none"
    );
    surfaces.lock().unwrap().made = Some(Ok(1));
    ensure!(gpu.ready()?, "a surface made again was not taken");
    let shown = format!("{:?}", gpu.show(frame(vec![present()]), true)?);
    ensure!(
        shown == "Done(Some([0, 0, 0, 0]))",
        "a readback of a present shown was {shown}"
    );
    Ok(())
}

#[test]
fn a_submissions_outcome_is_its_own_and_pixels_are_apart_from_it() {
    outcomes(None).unwrap();
}

#[cfg(debug_assertions)]
#[test]
fn seeded_an_outcome_read_from_an_earlier_present_is_refused() {
    refused(
        outcomes(Some(Seed::StaleOutcome)),
        "a submission with no present after it was Again",
    );
}

#[cfg(debug_assertions)]
#[test]
fn seeded_pixels_read_back_taken_as_a_present_is_refused() {
    refused(
        outcomes(Some(Seed::ReadbackDone)),
        "to a lost surface was Done",
    );
}

// A lost surface: nothing is presented until the new one arrives, retired
// surfaces are dropped as they are retired, and one that cannot be made stops
// the world with the reason.

const TICK: Duration = Duration::from_nanos(16_666_667);

/// The fixture at rest on `display`.
fn still(
    seed: Option<Seed>,
    display: Box<dyn exact_game_native::Display>,
) -> Result<World, String> {
    let options = drift(DriftArgs {
        rest: true,
        ..DriftArgs::default()
    });
    let mut session = options.start.session(seed)?;
    session.attach(VIEW, [544.0, 544.0], 1.0)?;
    Ok(World::new(session, options.bindings, display)?.seeded(seed))
}

fn settle(world: &mut World, now: &mut Duration) -> Check {
    for _ in 0..120 {
        *now += TICK;
        if world.turn(*now)? == Next::Wait {
            return Ok(());
        }
    }
    Err("the world did not come to rest".into())
}

/// Loses the surface at the next present, and turns until the world asks for one.
fn lose(
    world: &mut World,
    now: &mut Duration,
    board: &Arc<Mutex<Board>>,
    notes: &mpsc::Receiver<Note>,
) -> Check {
    world.apply(Event::Size([544, 544], 1.0))?;
    settle(world, now)?;
    let asked = notes.try_iter().filter(|n| *n == Note::Renew).count();
    ensure!(
        asked == 1 && board.lock().unwrap().lost,
        "a lost surface asked for {asked} surfaces"
    );
    Ok(())
}

fn renewals(seed: Option<Seed>) -> Check {
    let surface = Arc::new(());
    let (gpu, board, notes, surfaces) = panel(surface.clone(), seed);
    let (events, rx) = mpsc::channel();
    let mut side = Side::new(events, None, surfaces, ());
    side.seed = seed;
    let mut world = still(seed, Box::new(gpu))?;
    let mut now = Duration::ZERO;
    settle(&mut world, &mut now)?;
    for renewal in 1..=3 {
        board.lock().unwrap().outcomes.push_back(Presented::Lost);
        lose(&mut world, &mut now, &board, &notes)?;
        // An input between the loss and the new surface presents nothing.
        let presents = board.lock().unwrap().presents;
        world.apply(Event::Key("KeyD".into(), true))?;
        world.apply(Event::Key("KeyD".into(), false))?;
        settle(&mut world, &mut now)?;
        let after = board.lock().unwrap().presents;
        ensure!(
            after == presents,
            "{} frames were presented while the surface was made again",
            after - presents
        );
        // The main thread makes one; the frame owed is presented once.
        side.renewed(Ok(surface.clone()));
        for event in rx.try_iter() {
            world.apply(event)?;
        }
        let shown = board.lock().unwrap().shown;
        settle(&mut world, &mut now)?;
        let paid = board.lock().unwrap().shown - shown;
        ensure!(
            paid == 1,
            "a frame owed to a renewed surface was presented {paid} times"
        );
        for note in notes.try_iter() {
            side.note(&note);
        }
        // The panel's surface, this check's and the shared one's: no surface retired is kept.
        let held = Arc::strong_count(&surface) - 1;
        ensure!(
            held == 1,
            "after {renewal} renewals the main thread holds {held} surfaces"
        );
    }
    board.lock().unwrap().outcomes.push_back(Presented::Lost);
    lose(&mut world, &mut now, &board, &notes)?;
    side.renewed(Err("the window is gone; fix: open it again".into()));
    for event in rx.try_iter() {
        world.apply(event)?;
    }
    now += TICK;
    let stopped = world.turn(now);
    ensure!(
        stopped
            .as_ref()
            .is_err_and(|e| e.contains("the window is gone")),
        "a surface that could not be made left the world at {stopped:?}"
    );
    Ok(())
}

#[test]
fn a_lost_surface_presents_nothing_until_renewed_and_one_never_made_stops_the_world() {
    renewals(None).unwrap();
}

#[cfg(debug_assertions)]
#[test]
fn seeded_a_renewal_cleared_by_an_input_is_refused() {
    refused(
        renewals(Some(Seed::RenewsUnasked)),
        "a present to a surface being replaced",
    );
}

#[cfg(debug_assertions)]
#[test]
fn seeded_a_failed_renewal_kept_on_the_main_thread_is_refused() {
    refused(
        renewals(Some(Seed::RenewalFailureKept)),
        "could not be made left the world at Ok",
    );
}

#[cfg(debug_assertions)]
#[test]
fn seeded_retired_surfaces_kept_until_teardown_are_refused() {
    refused(
        renewals(Some(Seed::RetiredKept)),
        "after 1 renewals the main thread holds 2",
    );
}

// An acquire's outcome is kept and used once. A turn whose wait for the display
// came to nothing presents nothing, and the clock's due ticks still run, once: a
// frame shown later shows the ticks the clock owed at its turn. A surface lost
// at the acquire is asked for at once, nothing is presented until it comes, and
// a repaint is owed, moving or at rest. Every present is to a texture its turn
// acquired.

#[derive(Clone, Copy, Debug, PartialEq)]
enum Acquire {
    /// None came at the sixth acquire, of a moving world.
    Again,
    /// The surface was lost at the sixth acquire, of a moving world.
    LostMoving,
    /// The surface was lost at the acquire after a world at rest showed its frame.
    LostAtRest,
}

/// A world on a window's display over a panel whose acquire moves the time to
/// the next refresh, 50 a second, for a second; a main thread that makes a surface
/// asked for 30 ms later. The panel's board, the world's summary and the surfaces
/// asked for.
fn on_panel(
    args: DriftArgs,
    acquires: &[Presented],
    seed: Option<Seed>,
) -> Result<(Board, exact_game_native::Summary, u64), String> {
    let (gpu, board, notes, surfaces) = panel(0u32, seed);
    let time = Simulated::new(Duration::from_secs(1), vec![]);
    let period = Duration::from_millis(20);
    board.lock().unwrap().vsync = Some((time.now.clone(), period));
    board.lock().unwrap().acquires.extend(acquires);
    let main = Main::new(time, (notes, surfaces), || 1);
    let renews = main.renews.clone();
    let options = drift(args);
    let mut session = options.start.session(seed)?;
    session.attach(VIEW, [544.0, 544.0], 1.0)?;
    let mut world = World::new(session, options.bindings, Box::new(gpu))?.seeded(seed);
    world.apply(Event::Period(period))?;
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

fn acquires(case: Acquire, seed: Option<Seed>) -> Check {
    use Presented::{Again, Lost, Shown};
    let (args, outcomes) = match case {
        Acquire::Again => (
            DriftArgs::default(),
            vec![Shown, Shown, Shown, Shown, Shown, Again],
        ),
        Acquire::LostMoving => (
            DriftArgs::default(),
            vec![Shown, Shown, Shown, Shown, Shown, Lost],
        ),
        Acquire::LostAtRest => (
            DriftArgs {
                rest: true,
                ..DriftArgs::default()
            },
            vec![Shown, Lost],
        ),
    };
    let (board, summary, asked) = on_panel(args, &outcomes, seed)?;
    ensure!(
        board.unheld == 0 && board.acquires.is_empty(),
        "{case:?}: {} presents acquired their own texture",
        board.unheld
    );
    let lost = usize::from(case != Acquire::Again);
    ensure!(
        asked == lost as u64 && board.renewals == lost as u64,
        "{case:?}: {asked} surfaces were asked for and {} renewed",
        board.renewals
    );
    if case == Acquire::LostAtRest {
        ensure!(
            summary.frames == 2,
            "{case:?}: a world at rest showed {} frames, not its first and the repaint owed",
            summary.frames
        );
        return Ok(());
    }
    // The clock started at the first turn, after one tick was run by hand.
    let first = summary.times.first().map(|t| t.read).unwrap_or_default();
    for t in &summary.times {
        let owed = 1 + ((t.read - first).as_nanos() * 60 / 1_000_000_000) as u64;
        ensure!(
            t.ticks[1] == owed,
            "{case:?}: the frame drawn at {:?} shows tick {}, where the clock owed {owed}",
            t.read,
            t.ticks[1]
        );
    }
    ensure!(
        summary.frames >= 40,
        "{case:?}: a moving world showed {} frames in a second at 50 Hz",
        summary.frames
    );
    Ok(())
}

#[test]
fn an_acquire_that_comes_to_nothing_presents_nothing_and_its_ticks_run_once() {
    acquires(Acquire::Again, None).unwrap();
}

#[test]
fn a_surface_lost_at_the_acquire_is_asked_for_at_once_moving_or_at_rest() {
    acquires(Acquire::LostMoving, None).unwrap();
    acquires(Acquire::LostAtRest, None).unwrap();
}

#[cfg(debug_assertions)]
#[test]
fn seeded_an_acquires_outcome_dropped_is_refused() {
    let seed = Some(Seed::OutcomeDropped);
    refused(
        acquires(Acquire::Again, seed),
        "presents acquired their own texture",
    );
    refused(acquires(Acquire::LostAtRest, seed), "showed 1 frames");
}

#[cfg(debug_assertions)]
#[test]
fn seeded_ticks_run_twice_at_a_failed_acquire_are_refused() {
    refused(
        acquires(Acquire::Again, Some(Seed::TicksTwice)),
        "where the clock owed",
    );
}

#[cfg(debug_assertions)]
#[test]
fn seeded_ticks_skipped_at_a_failed_acquire_are_refused() {
    refused(
        acquires(Acquire::LostMoving, Some(Seed::TicksSkipped)),
        "where the clock owed",
    );
}

// A held run in a window draws again, after a present to a lost surface, only
// once the surface made again has come, and its held ticks wait for it; it gives
// up at a deadline on its own time, not after a count of tries.

fn held_window(after: Option<Duration>, seed: Option<Seed>) -> Result<Duration, String> {
    let (gpu, board, notes, surfaces) = panel(0u32, seed);
    board.lock().unwrap().outcomes.push_back(Presented::Lost);
    let mut main = Main::new(
        Simulated::new(Duration::from_secs(60), vec![]),
        (notes, surfaces),
        || 1,
    );
    main.after = after;
    let (options, mut command) = (drift(DriftArgs::default()), held(60));
    command.seed = seed;
    let (_events, rx) = mpsc::channel();
    let window = Some((Box::new(gpu) as Box<dyn Display>, &rx));
    let (_, drawn) = exact_game_native::held::run_on(&options, &command, window, &mut main)?;
    let (_, alone) = exact_game_native::held::run(&options, &command)?;
    let board = board.lock().unwrap();
    ensure!(
        drawn.hash == alone.hash && drawn.frames == alone.frames && board.renewals == 1,
        "a held run in a window whose surface was lost drew {:?} (hash {:016x}), where with none it drew {:?} (hash {:016x}); {} surfaces renewed",
        drawn.frames,
        drawn.hash,
        alone.frames,
        alone.hash,
        board.renewals
    );
    let now = *main.time.now.lock().unwrap();
    Ok(now)
}

#[test]
fn a_held_run_in_a_window_waits_for_a_renewed_surface_until_a_deadline() {
    let waited = held_window(Some(Duration::from_millis(30)), None).unwrap();
    assert!(
        waited >= Duration::from_millis(30),
        "the run ended at {waited:?}"
    );
    let error = held_window(None, None).expect_err("a surface never made was not refused");
    assert!(
        error.contains("not shown"),
        "refused for another reason: {error}"
    );
}

#[cfg(debug_assertions)]
#[test]
fn seeded_a_held_run_that_draws_before_its_surface_comes_is_refused() {
    let seed = Some(Seed::HeldSkipsReady);
    refused(
        held_window(Some(Duration::from_millis(30)), seed).map(drop),
        "a surface being replaced",
    );
}
