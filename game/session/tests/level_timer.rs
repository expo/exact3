//! Run from the repository root with
//! cargo test --manifest-path game/Cargo.toml -p exact-game-session --test level_timer
use exact_game_core::*;
use exact_game_replay::{Recorder, Replay};
use exact_game_session::Clock;

const HZ: u32 = 120;
const MS: u64 = 1_000_000;

struct Timer {
    movement: Clock,
    last: Option<u64>,
    pending: u64,
}

impl Timer {
    fn new() -> Self {
        Self {
            movement: Clock::live(HZ, 2),
            last: None,
            pending: 0,
        }
    }

    // Call on pause, menu entry, tab hide or a mandatory reveal. Stop sending
    // frames until active again. Keep the uncharged fraction of the last frame.
    fn suspend(&mut self) {
        self.last = None;
        self.movement.stop();
    }

    // Pass nanoseconds since a fixed monotonic origin (Instant on native).
    fn frame(&mut self, sim: &mut Sim, now: u64, log: &mut Recorder) {
        if let Some(last) = self.last.replace(now) {
            self.pending += now - last;
        }
        let (ticks, _) = self.movement.due(now);
        for _ in 0..ticks {
            // Charge the entire active interval to its first tick, even if
            // that tick finds the pickup or crosses the finish line.
            if self.pending != 0 {
                sim.send("elapsed", std::mem::take(&mut self.pending))
                    .unwrap();
            }
            sim.step(1);
            log.observe(sim).unwrap();
            if run(sim).revealing || run(sim).finished {
                self.suspend();
                break;
            }
        }
    }
}

fn display(ns: u64) -> String {
    let cs = ns / (10 * MS);
    format!("{:02}:{:02}.{:02}", cs / 6000, cs / 100 % 60, cs % 100)
}

#[derive(Clone, Copy, Default, Data)]
struct Run {
    cell: u8,
    revealing: bool,
    finished: bool,
    elapsed: u64,
    level: u8,
    splits: [u64; 2],
}
components! { resources: [Run] }

fn run(sim: &Sim) -> Run {
    *sim.world().resource::<Run>()
}

struct Race;
impl Game for Race {
    type Args = ();
    fn registration() -> Registration {
        Registration::new().hz(HZ).list(list())
    }
    fn setup(world: &mut World, _: &()) {
        world.insert_resource(Run::default());
    }
    fn tick(world: &mut World, input: &Input, _: &()) {
        let mut run = world.resource_mut::<Run>();
        for message in input.messages() {
            match message.topic.as_str() {
                "next" if run.finished && run.level == 0 => {
                    *run = Run {
                        level: 1,
                        splits: run.splits,
                        ..Run::default()
                    };
                    return;
                }
                "restart" if !run.finished => {
                    *run = Run {
                        level: run.level,
                        splits: run.splits,
                        ..Run::default()
                    };
                    return;
                }
                "gate-open" => run.revealing = false,
                "elapsed" if !run.finished && !run.revealing => {
                    run.elapsed += message.value::<u64>().unwrap();
                }
                _ => {}
            }
        }
        if run.finished || run.revealing {
            return;
        }
        run.cell += 1; // Move exactly one cell per tick, checking each cell.
        match run.cell {
            2 => run.revealing = true, // Last pickup. The gate is still shut.
            3 => {
                let level = usize::from(run.level);
                run.splits[level] = run.elapsed;
                run.finished = true;
            }
            _ => {}
        }
    }
}

#[test]
fn a_stall_costs_time_but_never_skips_the_gate() {
    let mut sim = Sim::new::<Race>((), 7, Identity::default()).unwrap();
    let mut host = Timer::new();
    let mut recording = Recorder::start(&sim, 1).unwrap();
    host.frame(&mut sim, 0, &mut recording);
    host.frame(&mut sim, 750 * MS, &mut recording);
    assert_eq!(sim.tick(), Tick(2));
    assert!(run(&sim).revealing);
    assert_eq!(display(run(&sim).elapsed), "00:00.75");
    let save = sim.save();

    // No play during the gate reveal. The first reading on return costs zero.
    sim.send("gate-open", ()).unwrap();
    host.frame(&mut sim, 5750 * MS, &mut recording);
    for ms in [5752, 5755, 5758] {
        host.frame(&mut sim, ms * MS, &mut recording);
        assert_eq!(sim.tick(), Tick(2));
    }
    host.frame(&mut sim, 5760 * MS, &mut recording);
    assert_eq!(run(&sim).splits, [760 * MS, 0]);
    assert_eq!(display(run(&sim).elapsed), "00:00.76");
    let capsule = recording.finish().unwrap();

    // Restore at the gate with a fresh host clock and a different time origin.
    let mut loaded = Sim::load::<Race>(&save).unwrap();
    let mut resumed = Timer::new();
    let mut log = Recorder::start(&loaded, 1).unwrap();
    loaded.send("gate-open", ()).unwrap();
    resumed.frame(&mut loaded, 0, &mut log);
    resumed.frame(&mut loaded, 10 * MS, &mut log);
    assert_eq!(loaded.hash(), sim.hash());

    // Playback can draw once for all three ticks. No clock is sampled.
    let mut replay = Replay::open::<Race>(&capsule, Identity::default()).unwrap();
    replay.step_to(sim.tick()).unwrap();
    assert_eq!(replay.sim().hash(), sim.hash());
    assert_eq!(run(replay.sim()).splits, [760 * MS, 0]);

    sim.step(120); // Results are frozen.
    assert_eq!(run(&sim).elapsed, 760 * MS);
    for event in ["next", "restart"] {
        sim.send(event, ()).unwrap();
        sim.step(1);
        assert_eq!(run(&sim).elapsed, 0);
        assert_eq!(run(&sim).splits, [760 * MS, 0]);
        sim.send("elapsed", 12 * MS).unwrap();
        sim.step(1);
        assert_eq!(run(&sim).elapsed, 12 * MS);
    }
    sim.step(1);
    sim.send("gate-open", ()).unwrap();
    sim.send("elapsed", 9 * MS).unwrap();
    sim.step(1);
    assert_eq!(run(&sim).splits, [760 * MS, 21 * MS]);
}

#[test]
fn suspension_preserves_active_time_waiting_for_a_tick() {
    let mut sim = Sim::new::<Race>((), 7, Identity::default()).unwrap();
    let mut recording = Recorder::start(&sim, 1).unwrap();
    let mut host = Timer::new();
    host.frame(&mut sim, 0, &mut recording);
    host.frame(&mut sim, 4 * MS, &mut recording);
    host.suspend();
    host.frame(&mut sim, 5004 * MS, &mut recording);
    host.frame(&mut sim, 5014 * MS, &mut recording);
    assert_eq!(sim.tick(), Tick(1));
    assert_eq!(run(&sim).elapsed, 14 * MS);
}
