//! The player's clock, native: held output is the offline render's bits; the live
//! clock stretches, holds and skips by its rule and never stops the output.
#[path = "../../audio/tests/common/stream.rs"]
mod stream;

use exact_game_audio::*;
use exact_game_audio_player::{Count, Player, RESYNC, SKIP};
use exact_game_core::{CueKey, Tick};
use stream::{HZ, RATE, TICKS};

const TICK: u64 = (RATE / HZ) as u64;

fn opened(held: bool, delay: u32) -> Player {
    let mut p = Player::new(RATE, HZ, delay, held);
    p.input = stream::sounds().encode();
    assert_eq!(p.open(), 0, "{}", p.sentence());
    p
}

fn push(p: &mut Player, batch: &Batch, arrived: u64) {
    p.input = encode(batch);
    assert_eq!(p.push(arrived), 0, "{}", p.sentence());
}

/// The fixed stream, one batch a tick, each holding the commands stamped at it.
fn batches() -> Vec<Batch> {
    let mut s = Stream::begin(1, Tick(0), RATE, HZ);
    let all = stream::commands();
    (0..TICKS)
        .map(|t| s.batch(all.iter().filter(|c| c.at.0 == t).copied()))
        .collect()
}

#[test]
fn held_output_is_the_offline_render() {
    let mut p = opened(true, 0);
    for (t, batch) in batches().iter().enumerate() {
        push(&mut p, batch, t as u64 + 1);
    }
    let mut frames = 0;
    while frames < TICKS * TICK {
        p.render(128);
        frames += 128;
    }
    assert_eq!(p.counter(Count::Frames), TICKS * TICK);
    assert_eq!(
        p.counter(Count::Digest),
        stream::digest(),
        "held output is Mixer::render's"
    );
    // A tick not advanced is not rendered: the held clock waits, in silence.
    p.render(128);
    assert_eq!(
        (p.counter(Count::Idle), p.counter(Count::Ticks)),
        (128 + frames - TICKS * TICK, TICKS)
    );
}

#[test]
fn sounds_cross_as_bytes_and_bad_ones_are_refused() {
    let bytes = stream::sounds().encode();
    assert_eq!(Audio::decode(&bytes).unwrap().encode(), bytes);
    let mut p = Player::new(RATE, HZ, 2, false);
    p.input = bytes[..bytes.len() - 1].to_vec();
    assert_eq!(p.open(), 1);
    assert!(
        p.sentence().contains("the sounds' bytes are refused"),
        "{}",
        p.sentence()
    );
}

/// A worker that sends one tick per tick of frames, as live play does, then
/// stalls for `stall` ticks and returns with at most four ticks at once.
fn live(stall: u64, burst: u64) -> (Player, Vec<i64>) {
    let mut p = opened(false, 3);
    let all = batches();
    let (mut sent, mut leads) = (0u64, Vec::new());
    let mut stalled = 0;
    for tick in 0..TICKS {
        let due = if (40..40 + stall).contains(&tick) {
            stalled += 1;
            0
        } else if stalled > 0 {
            stalled = 0;
            burst
        } else {
            1
        };
        for _ in 0..due.min(TICKS - sent) {
            push(&mut p, &all[sent as usize], sent + 1);
            sent += 1;
        }
        for _ in 0..TICK / 160 {
            p.render(160);
        }
        leads.push(p.counter(Count::Arrived) as i64 - p.counter(Count::Next) as i64 + 1);
    }
    (p, leads)
}

#[test]
fn a_steady_worker_is_followed_without_stretching() {
    let (p, leads) = live(0, 1);
    let idle = p.counter(Count::Idle);
    assert!(
        idle <= 3 * TICK,
        "the output stops only to fill the delay: {idle}"
    );
    assert_eq!(p.counter(Count::Frames) + idle, TICKS * TICK);
    assert_eq!(
        (p.counter(Count::Starved), p.counter(Count::Resyncs)),
        (0, 0)
    );
    assert!(leads[10..].iter().all(|l| (2..=4).contains(l)), "{leads:?}");
}

#[test]
fn a_stall_holds_and_resynchronizes_and_late_batches_are_counted() {
    let (p, leads) = live(12, 4);
    assert!(
        p.counter(Count::Idle) <= 3 * TICK,
        "the output does not stop"
    );
    assert!(
        p.counter(Count::LateBatches) >= 1,
        "the batches that missed are late"
    );
    assert!(p.counter(Count::Resyncs) >= 1 && p.counter(Count::Held) > 0);
    let back = leads[60..]
        .iter()
        .position(|l| (2..=4).contains(l))
        .expect("it resynchronizes");
    assert!(back <= 30, "within half a second of the return: {leads:?}");
    // Every frame rendered is a tick's, held or shrunk by the rule; the rest wait.
    let rendered =
        p.counter(Count::Ticks) * TICK + p.counter(Count::Held) - p.counter(Count::Shrunk);
    let out = p.counter(Count::Frames);
    assert!(
        out <= rendered && rendered - out < 2 * TICK,
        "{out} of {rendered}"
    );
}

#[test]
fn a_burst_past_the_resync_bound_is_skipped_unheard() {
    let (p, _) = live(1, 4 + RESYNC as u64 + 3);
    assert!(p.counter(Count::Skipped) > 0 && p.counter(Count::Idle) <= 3 * TICK);
}

#[test]
fn a_pause_is_silence_that_resumes_from_where_it_was() {
    let mut p = opened(true, 0);
    for (t, batch) in batches().iter().enumerate() {
        push(&mut p, batch, t as u64 + 1);
    }
    p.render(128 * 100);
    let ticks = p.counter(Count::Ticks);
    p.paused = 1;
    p.render(128 * 50);
    assert_eq!(
        p.counter(Count::Ticks),
        ticks,
        "nothing is rendered while paused"
    );
    assert!(p.output[48..128 * 50].iter().all(|x| *x == 0.0));
    p.paused = 0;
    p.render(128);
    assert!(p.output[..48].iter().any(|x| *x != 0.0) && p.counter(Count::Ticks) >= ticks);
}

#[test]
fn a_history_begun_late_or_anew_plays_from_its_first_tick() {
    let mut p = opened(false, 2);
    let mut first = Stream::begin(1, Tick(7), RATE, HZ);
    for arrived in 8..12 {
        push(&mut p, &first.batch([]), arrived);
    }
    p.render(4 * TICK as usize);
    assert_eq!(p.counter(Count::Refusals), 0, "{}", p.sentence());
    assert!(p.counter(Count::Next) > 7 && p.counter(Count::Frames) > 0);
    // A load begins another history, at an earlier tick.
    let mut second = Stream::begin(2, Tick(3), RATE, HZ);
    push(&mut p, &second.batch([]), 4);
    assert_eq!(p.counter(Count::Next), 3);
    for arrived in 5..9 {
        push(&mut p, &second.batch([]), arrived);
    }
    p.render(4 * TICK as usize);
    assert_eq!(p.counter(Count::Refusals), 0, "{}", p.sentence());
}

type Check = Result<(), String>;

macro_rules! ensure {
    ($cond:expr, $($why:tt)+) => {
        let holds: bool = $cond;
        if !holds {
            return Err(format!($($why)+));
        }
    };
}

/// Requires a check to refuse a seeded failure, for the reason named.
#[cfg(debug_assertions)]
fn refused(check: Check, why: &str) {
    let found = check.expect_err("the check passed a seeded failure");
    println!("refused: {found}");
    assert!(
        found.contains(why),
        "refused, but not because {why:?}: {found}"
    );
}

fn seeded(held: bool, delay: u32, seed: Option<Fault>) -> Player {
    let mut p = match seed {
        #[cfg(debug_assertions)]
        Some(seed) => Player::seeded(RATE, HZ, delay, held, seed),
        _ => Player::new(RATE, HZ, delay, held),
    };
    p.input = stream::sounds().encode();
    assert_eq!(p.open(), 0, "{}", p.sentence());
    p
}

/// A voice that sounds throughout, from tick 0: a triangle at 196 Hz.
fn drone() -> AudioCommand {
    let voice = VoiceState {
        sound: SoundId::named("triangle"),
        bus: BusId::named("music"),
        gain: exact_game_core::Track::constant(0.8),
        pitch: exact_game_core::Track::constant(1.0),
        place: None,
    };
    let start = AudioKind::Start {
        key: VoiceKey::Instance(1),
        voice,
    };
    AudioCommand::at(Tick(0), start)
}

/// A history's first batch pushed again sets nothing back: the clock begins when
/// the history does, not at its first batch; and the key ledger is the history's.
fn first_again(seed: Option<Fault>) -> Check {
    let mut p = seeded(true, 0, seed);
    let mut s = Stream::begin(1, Tick(0), RATE, HZ);
    let first = encode(&s.batch([]));
    for (bytes, arrived) in [(first.clone(), 1), (first, 1)] {
        p.input = bytes;
        p.push(arrived);
        p.render(TICK as usize);
    }
    for arrived in 2..5 {
        p.input = encode(&s.batch([]));
        p.push(arrived);
    }
    p.render(3 * TICK as usize);
    let (refusals, ticks) = (p.counter(Count::Refusals), p.counter(Count::Ticks));
    ensure!(
        refusals == 0 && ticks == 4,
        "a repeated first batch leaves the clock where it was: {ticks} ticks; {}",
        p.sentence()
    );
    let shot = |n| AudioCommand::at(Tick(4), play(4, n));
    p.input = encode(&s.batch([shot(0)]));
    p.push(5);
    p.render(TICK as usize);
    let mut next = Stream::begin(2, Tick(5), RATE, HZ);
    p.input = encode(&next.batch([AudioCommand::at(Tick(5), play(5, 1))]));
    p.push(6);
    p.render(TICK as usize);
    let keys = p.ledger.keys();
    ensure!(
        keys == [cue(5, 1)],
        "the key ledger holds this history's keys alone: {keys:?}"
    );
    Ok(())
}

#[test]
fn a_repeated_first_batch_does_not_reset_the_clock() {
    first_again(None).unwrap();
}

#[cfg(debug_assertions)]
#[test]
fn seeded_first_batch_restarting_the_clock_is_refused() {
    refused(
        first_again(Some(Fault::FirstBatchRestarts)),
        "leaves the clock",
    );
}

#[cfg(debug_assertions)]
#[test]
fn seeded_ledger_kept_across_histories_is_refused() {
    refused(
        first_again(Some(Fault::LedgerKeepsHistory)),
        "this history's keys alone",
    );
}

fn cue(tick: u64, n: u32) -> CueKey {
    CueKey {
        tick: Tick(tick),
        kind: PLAY.id,
        source: None,
        n,
    }
}

fn play(tick: u64, n: u32) -> AudioKind {
    let play = Play {
        sound: SoundId::named("sine"),
        bus: BusId::MASTER,
        gain: Gain::new(0.001),
        pitch: Pitch::UNITY,
        place: None,
    };
    AudioKind::Play {
        key: cue(tick, n),
        play,
    }
}

/// A live player fed one tick a tick of frames, with `burst` ticks pushed at once
/// after tick 40: the left channel it output, and the most ticks one quantum rendered.
fn burst(burst: u64, seed: Option<Fault>) -> (Player, Vec<f32>, u64) {
    let mut p = seeded(false, 2, seed);
    let mut s = Stream::begin(1, Tick(0), RATE, HZ);
    let (mut sent, mut left, mut most) = (0, Vec::new(), 0);
    let mut send = |p: &mut Player, n: u64| {
        for _ in 0..n {
            let at = if sent == 0 { vec![drone()] } else { vec![] };
            p.input = encode(&s.batch(at));
            sent += 1;
            assert_eq!(p.push(sent), 0, "{}", p.sentence());
        }
    };
    for tick in 0..60 + burst / SKIP {
        send(&mut p, if tick == 40 { burst } else { 1 });
        for _ in 0..TICK / 160 {
            let before = p.counter(Count::Ticks);
            p.render(160);
            most = most.max(p.counter(Count::Ticks) - before);
            left.extend_from_slice(&p.output[..160]);
        }
    }
    (p, left, most)
}

/// A skip that begins while a voice sounds falls to silence over a millisecond and
/// rises again: no step between frames is a cut. The drone's own step is under 0.02.
fn skip_fades(seed: Option<Fault>) -> Check {
    let (p, left, _) = burst(12, seed);
    ensure!(p.counter(Count::Skipped) > 0, "the burst is skipped");
    let step = left
        .windows(2)
        .map(|w| (w[1] - w[0]).abs())
        .fold(0f32, f32::max);
    ensure!(step <= 0.05, "a skip fades out and in: a step of {step}");
    Ok(())
}

#[test]
fn a_skip_fades_out_and_in() {
    skip_fades(None).unwrap();
}

#[cfg(debug_assertions)]
#[test]
fn seeded_skip_that_cuts_is_refused() {
    refused(skip_fades(Some(Fault::SkipCuts)), "fades out and in");
}

/// Catching up is bounded a quantum, after a backlog of half a second and of five:
/// at most SKIP ticks unheard and the tick heard, stated before the run as SKIP + 2.
fn catch_up(seed: Option<Fault>) -> Check {
    for backlog in [30, 300] {
        let (p, _, most) = burst(backlog, seed);
        ensure!(
            most <= SKIP + 2,
            "a quantum renders at most SKIP + 2 ticks: {most} after a backlog of {backlog}"
        );
        let (skipped, lead) = (
            p.counter(Count::Skipped),
            p.counter(Count::Arrived) - p.counter(Count::Next),
        );
        ensure!(
            skipped >= backlog - RESYNC as u64 - 2 && (1..=4).contains(&lead),
            "the backlog of {backlog} is skipped ({skipped}) and the lead is back ({lead})"
        );
    }
    Ok(())
}

#[test]
fn catching_up_is_bounded_a_quantum() {
    catch_up(None).unwrap();
}

#[cfg(debug_assertions)]
#[test]
fn seeded_whole_gap_in_one_call_is_refused() {
    refused(catch_up(Some(Fault::SkipWhole)), "at most SKIP + 2 ticks");
}

/// A thousand cues in one tick: 256 start, the rest are dropped and counted, and the
/// keys started and dropped are the thousand sent.
fn crowded(seed: Option<Fault>) -> Check {
    let mut p = seeded(true, 0, seed);
    let mut s = Stream::begin(1, Tick(0), RATE, HZ);
    let cues = (0..1000).map(|n| AudioCommand::at(Tick(0), play(0, n)));
    p.input = encode(&s.batch(cues));
    p.push(1);
    p.render(TICK as usize);
    let (starts, dropped) = (p.counter(Count::Starts), p.counter(Count::Dropped));
    ensure!(
        starts == 256 && dropped == 744,
        "starts and drops are every cue: {starts} and {dropped}"
    );
    let mut sent: Vec<CueKey> = (0..1000).map(|n| cue(0, n)).collect();
    sent.sort();
    ensure!(
        p.ledger.keys() == sent,
        "the keys started and dropped are those sent"
    );
    Ok(())
}

#[test]
fn dropped_voices_are_counted_by_key() {
    crowded(None).unwrap();
}

#[cfg(debug_assertions)]
#[test]
fn seeded_drop_uncounted_is_refused() {
    refused(
        crowded(Some(Fault::DropSilently)),
        "starts and drops are every cue",
    );
}

/// Two ledgers of one history agree when they hold the same keys, in key order, and
/// count the same rest: each cue once is claimed for the keys they hold.
fn same(sent: &Ledger, played: &Ledger) -> Check {
    let (a, b) = (sent.keys(), played.keys());
    ensure!(
        a == b,
        "the keys held differ: {} sent and {} played, first apart {:?}",
        a.len(),
        b.len(),
        a.iter().zip(b).find(|(x, y)| x != y)
    );
    let (a, b) = (sent.beyond(), played.beyond());
    ensure!(a == b, "the counts beyond what is held differ: {a} and {b}");
    Ok(())
}

/// The keys of `cues` played by a player with `seed`, and the sent ledger of `sent`.
fn ledgers(cues: &[CueKey], sent: &[CueKey], seed: Option<Fault>) -> (Ledger, Ledger) {
    let mut p = seeded(true, 0, seed);
    let mut s = Stream::begin(1, Tick(0), RATE, HZ);
    let last = cues.iter().map(|k| k.tick.0).max().unwrap_or(0);
    for t in 0..=last {
        let at = cues.iter().filter(|k| k.tick.0 == t);
        let commands = at.map(|k| {
            let AudioKind::Play { play, .. } = play(t, 0) else {
                unreachable!()
            };
            AudioCommand::at(Tick(t), AudioKind::Play { key: *k, play })
        });
        p.input = encode(&s.batch(commands));
        assert_eq!(p.push(t + 1), 0, "{:?}", p.sentence());
        p.render(TICK as usize);
    }
    let mut ledger = match seed {
        #[cfg(debug_assertions)]
        Some(seed) => Ledger::seeded(seed),
        _ => Ledger::new(),
    };
    sent.iter().for_each(|k| ledger.push(*k));
    (ledger, p.ledger)
}

/// A one-shot with no source and one from the first entity spawned (index 0,
/// generation 0) are two keys: a player that started the one is not taken for having
/// started the other.
fn substituted(seed: Option<Fault>) -> Check {
    let unplaced = cue(0, 0);
    let first = exact_game_core::Entity {
        index: 0,
        generation: 0,
    };
    let placed = CueKey {
        source: Some(first),
        ..unplaced
    };
    let (sent, played) = ledgers(&[placed], &[unplaced], seed);
    ensure!(
        same(&sent, &played).is_err(),
        "a cue with no source is not the first entity's"
    );
    let (sent, played) = ledgers(&[placed, unplaced], &[unplaced, placed], seed);
    same(&sent, &played)
}

#[test]
fn substituted_sources_are_told_apart() {
    substituted(None).unwrap();
}

#[cfg(debug_assertions)]
#[test]
fn seeded_ledger_aliasing_a_source_is_refused() {
    refused(
        substituted(Some(Fault::LedgerAliasesSource)),
        "a cue with no source is not the first entity's",
    );
}

/// Five thousand cues of one history, a thousand a tick, sent in reverse within each
/// tick: both ledgers hold the least 4,096 keys and count 904 beyond them, and agree.
#[test]
fn a_history_past_the_bound_counts_what_it_does_not_hold() {
    let cues: Vec<CueKey> = (0..5000)
        .map(|i| cue(i / 1000, (i % 1000) as u32))
        .collect();
    let mut sent = cues.clone();
    sent.reverse();
    let (sent, played) = ledgers(&cues, &sent, None);
    assert_eq!((played.keys().len(), played.beyond()), (LEDGER, 904));
    assert_eq!(
        played.keys().last(),
        Some(&cue(4, 95)),
        "the least keys are held"
    );
    same(&sent, &played).unwrap();
    // A cue played twice past what is held is counted, and the ledgers disagree.
    let (_, twice) = ledgers(&[cues.clone(), vec![cue(4, 999)]].concat(), &[], None);
    assert_eq!(twice.beyond(), 905);
}

#[test]
fn live_startup_shrink_does_not_mark_tick_zero_command_late() {
    let mut p = opened(false, 2);
    let mut stream = Stream::begin(1, Tick(0), RATE, HZ);
    let mut cmd = drone();
    cmd.offset = 760;
    push(&mut p, &stream.batch([cmd]), 4);
    p.render(1600);
    assert_eq!(p.counter(Count::Refusals), 0, "{}", p.sentence());
    assert!(p.counter(Count::Shrunk) > 0);
    assert_eq!(p.counter(Count::LateCommands), 0);
}

#[test]
fn live_player_resync_at_large_tick_does_not_overflow() {
    let mut p = opened(false, 2);
    let origin = 400_000_000_000_000u64;
    let mut stream = Stream::begin(1, Tick(origin), RATE, HZ);
    push(&mut p, &stream.batch([]), origin + 2);
    p.render(TICK as usize * 6);
    assert_eq!(p.counter(Count::Refusals), 0, "{}", p.sentence());
    assert!(p.counter(Count::Resyncs) > 0);
}

/// One channel carries a long hit, the other a much shorter repeating voice.
fn playing(rate: u32) -> Player {
    let pcm = |frame: [i16; 2], n| Source::Samples(Samples::stereo(rate, frame.repeat(n)));
    let bank = Audio::new()
        .sound("sine", pcm([16384, 0], rate as usize))
        .bus("music")
        .sound("triangle", pcm([0, -8192], 127));
    let mut p = Player::new(rate, HZ, 0, true);
    p.input = bank.encode();
    assert_eq!(p.open(), 0);
    let mut stream = Stream::begin(1, Tick(0), rate, HZ);
    let mut hit = play(0, 0);
    if let AudioKind::Play { play, .. } = &mut hit {
        play.gain = Gain::new(0.5);
    }
    push(
        &mut p,
        &stream.batch([AudioCommand::at(Tick(0), hit), drone()]),
        30,
    );
    p
}

fn buffered_master(rate: u32, stale: bool) {
    let mut player = playing(rate);
    let mut reference = playing(rate);
    let ramp = rate as usize / 200;
    let mut block = |p: &mut Player, frames, expected: &dyn Fn(usize) -> f32| {
        reference.paused = p.paused;
        reference.render(frames);
        p.render(frames);
        assert_eq!(
            p.all(),
            reference.all(),
            "output gain changed the mix or its clock"
        );
        for (i, (&before, &after)) in reference.output.iter().zip(&p.output).enumerate() {
            let gain = expected(i % frames);
            assert!(
                (before * gain - after).abs() < 1e-6,
                "sample {i} at {rate} Hz, {before} at {gain} became {after}"
            );
        }
    };
    block(&mut player, ramp, &|_| 1.0);
    assert!(player.output[ramp - 1] > 0.0 && player.output[2 * ramp - 1] < 0.0);
    let tick = player.counter(Count::Ticks);
    if !stale {
        player.set_master_volume(0).unwrap();
    }
    let split = ramp / 3;
    block(&mut player, split, &|i| 1.0 - (i + 1) as f32 / ramp as f32);
    player.set_master_volume(0).unwrap();
    block(&mut player, ramp - split, &|i| {
        1.0 - (split + i + 1) as f32 / ramp as f32
    });
    assert_eq!(
        player.counter(Count::Ticks),
        tick,
        "changes must reach already rendered samples"
    );
    block(&mut player, ramp * 8, &|_| 0.0);
    assert!(player.output.iter().all(|&v| v == 0.0));
    assert!(
        player.counter(Count::Ticks) > tick,
        "muted playback still advances"
    );
    player.set_master_volume(1000).unwrap();
    block(&mut player, split, &|i| (i + 1) as f32 / ramp as f32);
    player.set_master_volume(700).unwrap();
    assert!(player.set_master_volume(1001).is_err());
    let from = split as f32 / ramp as f32;
    block(&mut player, ramp, &|i| {
        from + (0.7 - from) * ((i + 1) as f32 / ramp as f32)
    });
    player.paused = 1;
    block(&mut player, ramp, &|_| 0.7);
    player.set_master_volume(0).unwrap();
    player.set_master_volume(350).unwrap();
    player.paused = 0;
    block(&mut player, ramp * 2, &|_| 0.35);
    assert_eq!(player.counter(Count::Starts), 1);
}

#[test]
fn master_reaches_buffered_hits_and_loops_without_a_tick_or_a_digest_change() {
    for rate in [8_000, 44_100, 48_000, 192_000] {
        buffered_master(rate, false);
    }
}

#[test]
#[should_panic(expected = "sample ")]
fn seeded_stale_gain_on_buffered_samples_is_refused() {
    buffered_master(RATE, true);
}
