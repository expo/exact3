//! No allocation on the audio thread after a warm-up: the player takes the
//! script's batches and renders them a quantum at a time, as the worklet does, and
//! ten steady seconds after the first call nothing reaches this binary's allocator.
//! It counts the calls each thread makes, so the harness's own do not count.
use exact_game_audio::Fault;
use exact_game_audio_player::{Count, Player};
use exact_game_core::data;
use exact_game_web::Session;
use exact_game_web_sound::Sound;
use exact_game_web_sounding::{sounds, Args, Sounding, PERIOD};
use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;

thread_local! {
    static CALLS: Cell<u64> = const { Cell::new(0) };
}

struct Counting;

// SAFETY: every call is passed to the system allocator unchanged, so the caller's
// obligations and what is returned are the system allocator's; the count is a
// thread-local cell with a constant initializer, which itself allocates nothing.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        CALLS.with(|c| c.set(c.get() + 1));
        // SAFETY: as above.
        unsafe { System.alloc(layout) }
    }
    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        // SAFETY: `ptr` came from the system allocator with this layout.
        unsafe { System.dealloc(ptr, layout) }
    }
    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, size: usize) -> *mut u8 {
        CALLS.with(|c| c.set(c.get() + 1));
        // SAFETY: as above.
        unsafe { System.realloc(ptr, layout, size) }
    }
}

#[global_allocator]
static ALLOCATOR: Counting = Counting;

fn calls() -> u64 {
    CALLS.with(Cell::get)
}

const RATE: u32 = 48_000;

/// The worker's batches for two periods of the script, one a tick.
fn batches() -> Vec<Vec<u8>> {
    let mut session = Session::new(1, 1);
    session.bytes = data::encode(&Args {
        bodies: 64,
        ..Args::default()
    });
    session.bytes.extend(exact_game_drift::SEED.to_le_bytes());
    assert_eq!(session.make::<Sounding>(), 0, "{}", session.message);
    let mut sound = Sound::new(&sounds(), session.reader());
    sound.open(RATE);
    let mut out = vec![];
    for t in 0..=2 * PERIOD + 20 {
        if t > 0 {
            assert_eq!(session.advance(1), 0, "{}", session.message);
        }
        assert_eq!(exact_game_web_sound::take_from(&mut sound, &mut session), 0);
        out.push(sound.output.clone());
    }
    out
}

/// The allocator's calls in the second period, the first having warmed the player.
fn steady(seed: Option<Fault>) -> u64 {
    let batches = batches();
    let mut p = match seed {
        #[cfg(debug_assertions)]
        Some(seed) => Player::seeded(RATE, 60, 0, true, seed),
        _ => Player::new(RATE, 60, 0, true),
    };
    p.input = sounds().encode();
    assert_eq!(p.open(), 0, "{}", p.sentence());
    let mut warm = 0;
    for (t, bytes) in batches.iter().enumerate() {
        if t as u64 == PERIOD + 1 {
            warm = calls();
        }
        // Change gain on the audio thread with samples still in the queue.
        p.set_master_volume([0, 350, 1000][t % 3]).unwrap();
        p.input.resize(bytes.len(), 0);
        p.input.copy_from_slice(bytes);
        assert_eq!(p.push(t as u64), 0, "{}", p.sentence());
        while p.counter(Count::Frames) + 128 <= t as u64 * 800 {
            p.render(128);
        }
    }
    let played = batches.len() as u64 - 1;
    assert_eq!(p.counter(Count::Ticks), played, "the script played");
    calls() - warm
}

#[test]
fn ten_steady_seconds_with_volume_changes_allocate_nothing() {
    assert_eq!(steady(None), 0, "the audio thread allocates nothing");
}

#[cfg(debug_assertions)]
#[test]
fn seeded_allocation_each_render_is_refused() {
    let calls = steady(Some(Fault::AllocatePerRender));
    println!("refused: {calls} calls in ten steady seconds");
    assert!(calls >= PERIOD, "{calls}");
}

/// A refusal the player is made to take after its run: of a batch's bytes, of a
/// render (a history at 30 ticks a second), and of a command, which nests another.
#[derive(Clone, Copy, Debug)]
enum Refusal {
    Bytes,
    Render,
    Command,
}

impl Refusal {
    /// The bytes pushed, as the sounding page's refusal check posts them.
    fn bytes(self) -> Vec<u8> {
        let head = |hz: u32, count: u32| {
            let mut b = vec![];
            for part in [
                &1u32.to_le_bytes()[..],
                &99u64.to_le_bytes(),
                &RATE.to_le_bytes(),
            ] {
                b.extend_from_slice(part);
            }
            b.extend(hz.to_le_bytes());
            b.extend(0u64.to_le_bytes());
            b.extend(count.to_le_bytes());
            b
        };
        let history = [&5u64.to_le_bytes()[..], &0u32.to_le_bytes(), &[8]].concat();
        match self {
            Refusal::Bytes => vec![1, 2, 3],
            Refusal::Render => [head(30, 1), history].concat(),
            Refusal::Command => [head(60, 2), history.clone(), history].concat(),
        }
    }
}

/// A live clock, two ticks behind, fed by a worker that runs ahead (the clock
/// shrinks its ticks), falls behind (it stretches them), and jumps ahead (it
/// skips), the script played twice; then the refusal. The allocator's calls from
/// the second time through, the first having warmed the player, as the worklet's
/// exports call it.
fn live(refusal: Refusal, seed: Option<Fault>) -> u64 {
    let batches = batches();
    let mut p = match seed {
        #[cfg(debug_assertions)]
        Some(seed) => Player::seeded(RATE, 60, 2, false, seed),
        _ => Player::new(RATE, 60, 2, false),
    };
    p.input = sounds().encode();
    assert_eq!(p.open(), 0, "{}", p.sentence());
    // The ticks the worker is ahead of the clock's time, by the tick of that time.
    let ahead = |t: u64| match t % 300 {
        0..60 => 2,
        60..120 => 6,
        120..180 => 0,
        180..200 => 16,
        _ => 2,
    };
    // As `player_input`, then `player_push`.
    let push = |p: &mut Player, bytes: &[u8], arrived: u64| {
        p.input.resize(bytes.len(), 0);
        p.input.copy_from_slice(bytes);
        p.push(arrived)
    };
    let (mut sent, mut warm, refused) = (0, 0, refusal.bytes());
    assert_eq!(push(&mut p, &batches[0], 0), 0, "{}", p.sentence());
    for quantum in 0..2 * PERIOD * 800 / 128 {
        let time = quantum * 128 / 800;
        if time == PERIOD && warm == 0 {
            warm = calls();
        }
        while sent < time + ahead(time) {
            sent += 1;
            assert_eq!(
                push(&mut p, &batches[sent as usize], sent),
                0,
                "{}",
                p.sentence()
            );
        }
        // As `player_render`.
        p.render(128);
    }
    let code = push(&mut p, &refused, sent);
    assert_eq!(
        code,
        !matches!(refusal, Refusal::Render) as u32,
        "{refusal:?}"
    );
    for _ in 0..20 {
        p.render(128);
    }
    let used = calls() - warm;
    let counted = [Count::Shrunk, Count::Held, Count::Skipped, Count::Refusals];
    let [shrunk, held, skipped, refusals] = counted.map(|c| p.counter(c));
    assert!(
        shrunk > 0 && held > 0 && skipped > 0,
        "{shrunk} {held} {skipped}"
    );
    assert_eq!(refusals, 1, "{refusal:?}");
    assert_eq!(
        p.receipt.bytes[0],
        0,
        "the receipt holds a code: {}",
        p.sentence()
    );
    used
}

#[test]
fn a_live_run_with_shifts_a_skip_and_refusals_allocates_nothing() {
    for refusal in [Refusal::Bytes, Refusal::Render, Refusal::Command] {
        let used = live(refusal, None);
        println!("{refusal:?}: {used} calls");
        assert_eq!(used, 0, "the audio thread allocates nothing: {refusal:?}");
    }
}

#[cfg(debug_assertions)]
#[test]
fn seeded_a_refusal_that_allocates_is_refused() {
    let used = live(Refusal::Command, Some(Fault::RefusalAllocates));
    println!("refused: {used} calls");
    assert!(used > 0, "{used}");
}
