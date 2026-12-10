//! A bounded history, the one recording rule and crash capture (LLP 1183.008.000 W1 to
//! W3), each check with the seeded failure it refuses.
use super::*;
use crate::Fault;
use crate::Policy;
use exact_game_core::*;

#[derive(Clone, Copy, Data)]
pub(crate) struct Pos(u64);
#[derive(Clone, Copy, Default, Data)]
struct Seen(u64);
components! { saved: [Pos], resources: [Seen] }

#[derive(Clone, Copy, Default, Data)]
pub(crate) struct Args {
    pub(crate) count: u32,
    pub(crate) write: u32,
    pub(crate) paused: bool,
}

/// A field of `count` rows, the first `write` written each tick, whose input is folded
/// into `Seen`; a message `boom` panics the tick that admits it.
pub(crate) struct Field;
impl Game for Field {
    type Args = Args;
    fn registration() -> Registration {
        Registration::new().list(list()).pause("paused")
    }
    fn setup(w: &mut World, a: &Args) {
        for i in 0..a.count {
            w.spawn((Pos(u64::from(i)),));
        }
        w.insert_resource(Seen(0));
    }
    fn tick(w: &mut World, input: &Input, a: &Args) {
        let mut seen = 0u64;
        let mix = |s: u64, v: u64| s.rotate_left(5) ^ v.wrapping_mul(0x9e37_79b9_7f4a_7c15);
        for m in input.messages() {
            assert!(m.topic != "boom", "boom at tick {}", w.tick().0);
            seen = mix(seen, m.payload.len() as u64);
        }
        for p in input.player(Player(0)).pointers() {
            seen = mix(seen, p.position[0] as u64 ^ (p.phase as u64) << 40);
        }
        if input.player(Player(0)).pressed("jump") {
            seen = mix(seen, 7);
        }
        if seen != 0 {
            w.resource_mut::<Seen>().0 ^= seen;
        }
        let mut left = a.write;
        w.query::<&mut Pos>().for_each(|mut p| {
            if left > 0 {
                left -= 1;
                p.0 += 1;
            }
        });
    }
}

pub(crate) fn field(count: u32, write: u32) -> Sim {
    let args = Args {
        count,
        write,
        paused: false,
    };
    Sim::new::<Field>(args, 3, Identity::default()).unwrap()
}
pub(crate) fn event(at: u64, kind: InputKind) -> InputEvent {
    InputEvent {
        at: Tick(at),
        player: Player(0),
        kind,
    }
}
pub(crate) fn pointer(at: u64, view: u32, phase: PointerPhase, x: i32) -> InputEvent {
    let p = Pointer {
        position: [x, 0],
        view_size: [64, 64],
        view,
        phase,
        ray: None,
    };
    event(at, InputKind::Pointer(p))
}
pub(crate) fn message(topic: &str, payload: Vec<u8>) -> InputKind {
    let topic = topic.into();
    InputKind::Message(Inbound { topic, payload })
}
pub(crate) fn text(e: Error) -> String {
    format!("{}: {e}", e.code())
}

/// Anything that records a tick a call: a recorder under a policy, or a history.
trait Tape {
    fn input(&mut self, sim: &mut Sim, e: InputEvent) -> Result<(), Error>;
    fn before(&mut self, sim: &mut Sim) -> Result<(), Error>;
    fn after(&mut self, sim: &mut Sim) -> Result<(), Error>;
}
impl Tape for Recorder {
    fn input(&mut self, sim: &mut Sim, e: InputEvent) -> Result<(), Error> {
        Recorder::input(self, sim, e)
    }
    fn before(&mut self, sim: &mut Sim) -> Result<(), Error> {
        Recorder::before(self, sim)
    }
    fn after(&mut self, sim: &mut Sim) -> Result<(), Error> {
        self.observe(sim)
    }
}
impl Tape for History {
    fn input(&mut self, sim: &mut Sim, e: InputEvent) -> Result<(), Error> {
        History::input(self, sim, e)
    }
    fn before(&mut self, sim: &mut Sim) -> Result<(), Error> {
        History::before(self, sim)
    }
    fn after(&mut self, sim: &mut Sim) -> Result<(), Error> {
        History::after(self, sim)
    }
}

/// The session every policy records: a press, a contact's moves, a message and a pause
/// and resume, at ticks spread over `ticks`.
fn play(tape: &mut dyn Tape, sim: &mut Sim, ticks: u64) -> Result<(), Error> {
    let paused = |on| {
        let args = Args {
            count: 8,
            write: 2,
            paused: on,
        };
        InputKind::Arguments(data::encode(&args))
    };
    for t in 0..ticks {
        let now = sim.tick().0;
        let events = match t % 97 {
            5 => vec![event(now, InputKind::Pressed("jump".into()))],
            6 => vec![event(now, InputKind::Released("jump".into()))],
            20 => vec![pointer(now, 0, PointerPhase::Down, 1)],
            21 | 22 => vec![pointer(now, 0, PointerPhase::Move, t as i32)],
            23 => vec![pointer(now, 0, PointerPhase::Up, 9)],
            40 => vec![event(now, message("ping", vec![1]))],
            60 => vec![event(now, paused(true))],
            _ => vec![],
        };
        for e in events {
            tape.input(sim, e)?;
        }
        tape.before(sim)?;
        sim.step(1);
        if sim.is_paused() {
            tape.input(sim, event(sim.tick().0, paused(false)))?;
        }
        tape.after(sim)?;
    }
    Ok(())
}

/// A capsule through its bytes, replayed to its end against every recorded boundary: the
/// world's hash there.
pub(crate) fn replayed(capsule: &Capsule) -> Result<u64, String> {
    let read = Capsule::decode(&capsule.encode()).map_err(text)?;
    let mut replay = Replay::open::<Field>(&read, Identity::default()).map_err(text)?;
    replay.step_to(read.end_tick()).map_err(text)?;
    Ok(replay.sim().hash())
}

/// Stated before the run: at 4,000 and 64,000 ticks a history holds at most 256
/// checkpoints, and reaching any tick steps at most one spacing from the checkpoint it
/// opens, to the hash a replay of its capsule reaches there.
fn bounded(fault: Fault) -> Result<(), String> {
    for ticks in [4_000, 64_000] {
        let mut sim = field(8, 2);
        let mut history = History::start(&mut sim, None).map_err(text)?;
        history.fault = fault;
        for t in 0..ticks {
            if t % 500 == 3 {
                let e = event(t, InputKind::Pressed("jump".into()));
                history.input(&mut sim, e).map_err(text)?;
            }
            history.before(&mut sim).map_err(text)?;
            sim.step(1);
            history.after(&mut sim).map_err(text)?;
        }
        let held = history.held().checkpoints;
        if held > HISTORY_CAP {
            return Err(format!("{held} checkpoints at {ticks} ticks"));
        }
        let capsule = history.capsule().map_err(text)?;
        let mut replay = Replay::open::<Field>(&capsule, Identity::default()).map_err(text)?;
        for at in (0..=ticks).step_by(ticks as usize / 7 - 13) {
            let (world, steps) = history.at(Tick(at)).map_err(text)?;
            replay.seek(Tick(at)).map_err(text)?;
            if steps > history.spacing() || world.hash() != replay.sim().hash() {
                let spacing = history.spacing();
                return Err(format!(
                    "tick {at}: {steps} steps at a spacing of {spacing}"
                ));
            }
        }
    }
    Ok(())
}

#[test]
fn a_history_is_bounded_and_reaches_any_tick_within_a_spacing() {
    assert_eq!(bounded(Fault::None), Ok(()));
}

#[cfg(debug_assertions)]
#[test]
fn seeded_a_keeper_that_never_thins_is_refused() {
    assert!(bounded(Fault::NeverThin).is_err_and(|e| e.contains("checkpoints at 64000")));
}

/// One session recorded under each policy replays to the live world's hash, through every
/// recorded boundary; a history holds the frames and a checkpoint for any span.
fn policies(fault: Fault) -> Result<(), String> {
    let claim = Policy::claim::<Field>(Some("paused"));
    for policy in [Policy::History, claim, Policy::Rolling { every: 256 }] {
        let mut sim = field(8, 2);
        let capsule = match policy {
            Policy::History => {
                let mut history = History::start(&mut sim, None).map_err(text)?;
                play(&mut history, &mut sim, 700).map_err(text)?;
                for from in [0, 63, 64, 300, 640, sim.tick().0] {
                    let (world, steps) = history.at(Tick(from)).map_err(text)?;
                    let mut replay = Replay::open::<Field>(
                        &history.capsule().map_err(text)?,
                        Identity::default(),
                    )
                    .map_err(text)?;
                    replay.seek(Tick(from)).map_err(text)?;
                    if steps > 64 || world.hash() != replay.sim().hash() {
                        return Err(format!("from {from}: {steps} steps"));
                    }
                }
                history.capsule().map_err(text)?
            }
            _ => {
                let mut recorder = Recorder::under(&sim, policy).map_err(text)?;
                recorder.fault = fault;
                play(&mut recorder, &mut sim, 700).map_err(text)?;
                recorder.finish().unwrap()
            }
        };
        let start = capsule.header().start_tick;
        match policy {
            Policy::Claim { .. } if capsule.starting_save.is_some() || start != Tick(0) => {
                return Err("a claim kept a starting save".into())
            }
            Policy::Rolling { .. } if start != Tick(256) => {
                return Err(format!("a rolling recording starts at {start:?}"))
            }
            _ => {}
        }
        if replayed(&capsule)? != sim.hash() {
            return Err(format!("{policy:?} replays to another hash"));
        }
    }
    Ok(())
}

#[test]
fn a_session_recorded_under_each_policy_replays_to_its_hash() {
    assert_eq!(policies(Fault::None), Ok(()));
}

#[cfg(debug_assertions)]
#[test]
fn seeded_a_rolling_window_that_keeps_its_old_chain_is_refused() {
    assert!(policies(Fault::RollingKeepsChain).is_err());
}

/// A claim refuses a content frame and arguments that change more than pause, each with
/// its row and before the world queues it, and keeps a pause-only frame.
fn claim(fault: Fault) -> Result<(), String> {
    let mut sim = field(8, 2);
    let mut recorder =
        Recorder::under(&sim, Policy::claim::<Field>(Some("paused"))).map_err(text)?;
    recorder.fault = fault;
    let args = |write, paused| {
        let args = Args {
            count: 8,
            write,
            paused,
        };
        event(0, InputKind::Arguments(data::encode(&args)))
    };
    let content = event(
        0,
        InputKind::Content {
            resource: 1,
            digest: 2,
        },
    );
    let refused = |r: Result<(), Error>| r.err().map(|e| e.code());
    if refused(recorder.input(&mut sim, content)) != Some("E0512") {
        return Err("a content frame was not refused with E0512".into());
    }
    if refused(recorder.input(&mut sim, args(5, false))) != Some("E0513") {
        return Err("arguments changing more than pause were not refused with E0513".into());
    }
    recorder.input(&mut sim, args(2, true)).map_err(text)?;
    recorder.input(&mut sim, args(2, false)).map_err(text)?;
    recorder.before(&mut sim).map_err(text)?;
    sim.step(1);
    recorder.observe(&sim).map_err(text)?;
    let capsule = recorder.finish().unwrap();
    match capsule.records().first().map(|r| &r.frames[..]) {
        Some([Frame::Arguments { events, .. }]) if *events == [args(2, true), args(2, false)] => {
            Ok(())
        }
        _ => Err("the pause-only frames were not kept alone".into()),
    }
}

#[test]
fn a_claim_refuses_content_and_arguments_but_pause_with_their_rows() {
    assert_eq!(claim(Fault::None), Ok(()));
    let mut sim = field(8, 2);
    sim.step(1);
    let late = Recorder::under(&sim, Policy::claim::<Field>(Some("paused")));
    assert_eq!(late.err().map(|e| e.code()), Some("E0511"));
}

#[cfg(debug_assertions)]
#[test]
fn seeded_a_claim_that_keeps_any_arguments_is_refused() {
    assert!(claim(Fault::ClaimAnyArguments).is_err());
}

/// The world's tick panics on a message after 150 turns of the script, which pause holds
/// still once (149 ticks); the history's capsule ends there, starts at its last checkpoint
/// (128) and carries the message. Hexadecimal, for a fresh process to replay.
fn crashed(fault: Fault) -> Result<(Capsule, String), String> {
    let mut sim = field(8, 2);
    let mut history = History::start(&mut sim, None).map_err(text)?;
    history.fault = fault;
    play(&mut history, &mut sim, 150).map_err(text)?;
    let boom = event(sim.tick().0, message("boom", vec![]));
    history.input(&mut sim, boom).map_err(text)?;
    history.before(&mut sim).map_err(text)?;
    let stepped = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| sim.step(1)));
    if stepped.is_ok() {
        return Err("the tick did not panic".into());
    }
    drop(sim);
    let capsule = history.crashed().map_err(text)?;
    let hex = capsule
        .encode()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    Ok((capsule, hex))
}

/// Replays the capsule `CRASH_CAPSULE` holds, in a process of its own.
#[test]
fn crash_replayed_in_a_fresh_process() {
    let Ok(hex) = std::env::var("CRASH_CAPSULE") else {
        return;
    };
    let byte = |i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap();
    let bytes: Vec<u8> = (0..hex.len()).step_by(2).map(byte).collect();
    let capsule = Capsule::decode(&bytes).unwrap();
    let mut replay = Replay::open::<Field>(&capsule, Identity::default()).unwrap();
    let refused = replay.step_pending().unwrap_err();
    println!("refused {}: {refused}", refused.code());
}

fn panic_replayed(fault: Fault) -> Result<(), String> {
    let (capsule, hex) = crashed(fault)?;
    let start = capsule.header().start_tick;
    if (start, capsule.end_tick()) != (Tick(128), Tick(149)) {
        return Err(format!(
            "the capsule runs {start:?} to {:?}",
            capsule.end_tick()
        ));
    }
    let child = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "history_checks::crash_replayed_in_a_fresh_process",
        ])
        .args(["--nocapture", "--test-threads", "1"])
        .env("CRASH_CAPSULE", hex)
        .output()
        .unwrap();
    let (out, err) = (
        String::from_utf8_lossy(&child.stdout),
        String::from_utf8_lossy(&child.stderr),
    );
    let reached = out.contains("refused E0980: playback callback panicked at tick 149");
    match reached && err.contains("boom at tick 149") {
        true => Ok(()),
        false => Err(format!("the fresh process read:\n{out}\n{err}")),
    }
}

#[test]
fn a_panic_leaves_a_capsule_that_replays_to_it_in_a_fresh_process() {
    assert_eq!(panic_replayed(Fault::None), Ok(()));
}

#[cfg(debug_assertions)]
#[test]
fn seeded_a_crash_capsule_without_its_pending_frames_is_refused() {
    assert!(panic_replayed(Fault::CrashDropsPending).is_err());
}

/// A sink that writes half of its `fail`th write and refuses it.
pub(crate) struct Failing(Vec<u8>, usize);
impl Sink for Failing {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<()> {
        self.1 -= 1;
        if self.1 == 0 {
            self.0.extend_from_slice(&bytes[..bytes.len() / 2]);
            return Err(std::io::ErrorKind::WriteZero.into());
        }
        self.0.extend_from_slice(bytes);
        Ok(())
    }
    fn read(&mut self, at: u64, out: &mut [u8]) -> std::io::Result<usize> {
        self.0.read(at, out)
    }
}

/// Past 1 MiB of inputs the archive is in the sink and the history's capsule, read back
/// from it, replays to the world's hash; with a sink that fails its second write mid-way,
/// the history refuses the tick (E0516) and what it holds still replays; with none it
/// refuses the spill (E0515).
fn spills(fault: Fault) -> Result<(), String> {
    for (writes, refusal) in [
        (Some(9), None),
        (Some(2), Some("E0516")),
        (None, Some("E0515")),
    ] {
        let mut sim = field(8, 2);
        let sink = writes.map(|n| Box::new(Failing(vec![], n)) as Box<dyn Sink>);
        let mut history = History::start(&mut sim, sink).map_err(text)?;
        history.fault = fault;
        let payload = vec![1u8; 1024];
        let mut refused = None;
        for t in 0..2_500 {
            let e = event(t, message("load", payload.clone()));
            history.input(&mut sim, e).map_err(text)?;
            history.before(&mut sim).map_err(text)?;
            sim.step(1);
            if let Err(e) = history.after(&mut sim) {
                refused = Some(e.code());
                break;
            }
        }
        if refused != refusal {
            return Err(format!("refused {refused:?}, not {refusal:?}"));
        }
        let capsule = history.capsule().map_err(text)?;
        let spilled = history.held().spilled;
        if writes.is_none() != (spilled == 0) || replayed(&capsule)? != sim.hash() {
            return Err(format!(
                "{spilled} bytes spilled; the capsule replays elsewhere"
            ));
        }
    }
    Ok(())
}

#[test]
fn an_archive_past_a_mebibyte_spills_and_replays_from_its_sink() {
    assert_eq!(spills(Fault::None), Ok(()));
}

#[cfg(debug_assertions)]
#[test]
fn seeded_a_failed_write_counted_as_spilled_is_refused() {
    assert!(spills(Fault::SpillCountsFailed).is_err());
}

/// Counted over the third spacing of a history of `count` rows, each written each tick:
/// the pages a held checkpoint made the world copy, the hashes the recording took, and
/// the bytes they encoded; and of a field writing one row a tick, the bytes a hash encodes.
#[cfg(debug_assertions)]
fn counted(count: u32, write: u32, fault: Fault) -> Result<[u64; 3], String> {
    let mut sim = field(count, write);
    let mut history = History::start(&mut sim, None).map_err(text)?;
    (history.fault, history.recorder.fault) = (fault, fault);
    let mut at = [0; 3];
    for t in 0..192 {
        if t == 128 {
            let work = history.hash_work();
            at = [sim.counters().pages_copied(), work[0], work[1]];
        }
        history.before(&mut sim).map_err(text)?;
        sim.step(1);
        history.after(&mut sim).map_err(text)?;
    }
    let work = history.hash_work();
    Ok([
        sim.counters().pages_copied() - at[0],
        work[0] - at[1],
        work[1] - at[2],
    ])
}

/// Stated before the run, at 1,000 and 8,000 rows (2 and 16 pages of 512): a held
/// checkpoint copies each written page once a spacing, a spacing takes one hash, and a
/// hash after a spacing that wrote one row encodes that row's page alone (512 rows of 8
/// bytes) where every row was written once before.
#[cfg(debug_assertions)]
fn costs(fault: Fault) -> Result<(), String> {
    for count in [1_000, 8_000] {
        let pages = u64::from(count).div_ceil(512);
        let [copied, hashes, _] = counted(count, count, fault)?;
        if (copied, hashes) != (pages, 1) {
            return Err(format!(
                "{count} rows: {copied} pages copied, {hashes} hashes"
            ));
        }
        let [_, _, bytes] = counted(count, 1, fault)?;
        if bytes != 512 * 8 {
            return Err(format!("{count} rows: a hash encoded {bytes} bytes"));
        }
    }
    Ok(())
}

#[cfg(debug_assertions)]
#[test]
fn a_spacing_copies_each_written_page_once_and_a_hash_encodes_what_was_written() {
    assert_eq!(costs(Fault::None), Ok(()));
}

#[cfg(debug_assertions)]
#[test]
fn seeded_a_checkpoint_each_tick_and_an_uncached_hash_are_refused() {
    assert!(costs(Fault::CheckpointEachTick).is_err_and(|e| e.contains("pages copied")));
    assert!(costs(Fault::HashUncached).is_err_and(|e| e.contains("encoded")));
}

/// One checkpoint that alone holds more than the limit leaves the history its first, and
/// it says which.
#[cfg(debug_assertions)]
#[test]
fn a_checkpoint_over_its_limit_leaves_the_first_alone() {
    let mut sim = field(8_000, 8_000);
    let mut history = History::start(&mut sim, None).unwrap();
    history.limit = 16 * 1024;
    for _ in 0..200 {
        history.before(&mut sim).unwrap();
        sim.step(1);
        history.after(&mut sim).unwrap();
    }
    let held = history.held();
    assert_eq!((held.checkpoints, held.over), (1, Some(Tick(0))));
    assert_eq!(history.at(Tick(190)).unwrap().1, 190);
}

/// A capsule that supplies a world's inputs refuses each live event with E0518 and plays
/// the world to the recorded hash at every boundary and at its end.
fn supplied(fault: Fault) -> Result<(), String> {
    let mut sim = field(8, 2);
    let mut history = History::start(&mut sim, None).map_err(text)?;
    play(&mut history, &mut sim, 300).map_err(text)?;
    let capsule = history.capsule().map_err(text)?;
    let mut world = field(8, 2);
    let mut supply = Supply::new(capsule, &world).map_err(text)?;
    supply.fault = fault;
    while world.tick() < sim.tick() {
        let live = event(world.tick().0, InputKind::Pressed("jump".into()));
        match supply.input(&mut world, live) {
            Err(e) if e.code() == "E0518" => {}
            _ => return Err(format!("a live event was admitted at {:?}", world.tick())),
        }
        supply.before(&mut world).map_err(text)?;
        world.step(1);
        supply.after(&mut world).map_err(text)?;
    }
    match world.hash() == sim.hash() {
        true => Ok(()),
        false => Err("the supplied world ends at another hash".into()),
    }
}

#[test]
fn a_capsule_that_supplies_a_world_refuses_live_events() {
    assert_eq!(supplied(Fault::None), Ok(()));
}

#[cfg(debug_assertions)]
#[test]
fn seeded_a_supply_that_admits_live_events_is_refused() {
    assert!(supplied(Fault::SupplyAdmitsLive).is_err());
}
