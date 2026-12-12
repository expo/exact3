//! A 120 Hz simulation takes at most two catch-up ticks. Its host measures eligible time on
//! a monotonic clock and carries it across frames with zero ticks. On the next due tick it
//! submits one stamped elapsed duration. After a 750 ms stall the timer reads 00:00.75 and
//! movement advances two steps. Hiding the tab or pausing samples through the transition.
//! Resuming establishes a fresh baseline. Five seconds hidden and ten milliseconds of
//! resumed play bring the timer to 00:00.76.
//!
//! The pickup frame counts. The reveal and the frame that opens the gate are excluded.
//! Entering the exit freezes the split. Next level and restart reset only the current time.
//! The save pairs the simulation with the duration awaiting its next tick. Playback uses
//! the stamped inputs at a different display cadence and checks the splits and final hash.
use exact_game_core::*;
use exact_game_session::Clock;

#[derive(Clone, Copy, PartialEq, Data)]
enum Phase {
    Playing,
    Reveal,
    Results,
}

#[derive(Clone, Data)]
struct Level {
    phase: Phase,
    elapsed_ns: u64,
    position: u32,
    #[data(owned)]
    splits: Vec<u64>,
}
components! { resources: [Level] }

struct Course;
impl Game for Course {
    type Args = ();
    fn registration() -> Registration {
        Registration::new().hz(120).list(list())
    }
    fn setup(world: &mut World, _: &()) {
        world.insert_resource(Level {
            phase: Phase::Playing,
            elapsed_ns: 0,
            position: 0,
            splits: Vec::new(),
        });
    }
    fn tick(world: &mut World, input: &Input, _: &()) {
        let mut level = world.resource_mut::<Level>();
        // The frame belongs to the phase at the start of this tick, including its exit frame.
        if level.phase == Phase::Playing {
            level.position = (level.position + 1).min(9);
            for msg in input.messages().iter().filter(|m| m.topic == "elapsed") {
                level.elapsed_ns += msg.value::<u64>().unwrap();
            }
        }
        for msg in input.messages() {
            match (level.phase, msg.topic.as_str()) {
                (Phase::Playing, "last-pickup") => level.phase = Phase::Reveal,
                (Phase::Reveal, "gate-open") => level.phase = Phase::Playing,
                (Phase::Playing, "enter-exit") => {
                    let split = level.elapsed_ns;
                    level.splits.push(split);
                    level.phase = Phase::Results;
                }
                (Phase::Results, "next") | (Phase::Playing, "restart") => {
                    level.elapsed_ns = 0;
                    level.position = 0;
                    level.phase = Phase::Playing;
                }
                _ => {}
            }
        }
    }
}

struct Host {
    clock: Clock,
    previous: Option<u64>,
    pending_ns: u64,
    log: Vec<InputEvent>,
}
impl Host {
    fn new() -> Self {
        Self {
            clock: Clock::live(120, 2),
            previous: None,
            pending_ns: 0,
            log: Vec::new(),
        }
    }
    fn send(&mut self, sim: &mut Sim, topic: &str, value: impl Data) {
        let event = InputEvent {
            at: sim.tick(),
            player: Player(0),
            kind: InputKind::Message(Inbound {
                topic: topic.into(),
                payload: data::encode(&value),
            }),
        };
        sim.input(event.clone()).unwrap();
        self.log.push(event);
    }
    fn frame(&mut self, sim: &mut Sim, now_ns: u64) {
        if let Some(previous) = self.previous.replace(now_ns) {
            if sim.world().resource::<Level>().phase == Phase::Playing {
                self.pending_ns += now_ns - previous;
            }
        }
        let (ticks, _) = self.clock.due(now_ns);
        if ticks > 0 {
            if self.pending_ns != 0 {
                let elapsed = std::mem::take(&mut self.pending_ns);
                self.send(sim, "elapsed", elapsed);
            }
            sim.step(ticks);
        }
    }
    fn suspend(&mut self, sim: &mut Sim, now_ns: u64) {
        self.frame(sim, now_ns);
        self.previous = None;
        self.clock.stop();
    }
}

fn main() {
    const MS: u64 = 1_000_000;
    let fresh = || Sim::new::<Course>((), 7, Identity::default()).unwrap();
    let mut sim = fresh();
    let mut host = Host::new();
    let frame = |h: &mut Host, s: &mut Sim, ms| h.frame(s, ms * MS);
    frame(&mut host, &mut sim, 0);
    frame(&mut host, &mut sim, 750);
    assert_eq!(sim.tick().0, 2);
    assert_eq!(sim.world().resource::<Level>().position, 2);
    assert_eq!(sim.world().resource::<Level>().elapsed_ns, 750 * MS);
    host.suspend(&mut sim, 750 * MS);
    for ms in [5750, 5752, 5754, 5756, 5760] {
        frame(&mut host, &mut sim, ms);
    }
    assert_eq!(sim.world().resource::<Level>().elapsed_ns, 760 * MS);
    host.send(&mut sim, "last-pickup", ());
    frame(&mut host, &mut sim, 5770);
    host.send(&mut sim, "gate-open", ());
    frame(&mut host, &mut sim, 6770);
    assert_eq!(sim.world().resource::<Level>().elapsed_ns, 770 * MS);
    // Saving between ticks keeps the unsubmitted fraction beside the simulation save.
    frame(&mut host, &mut sim, 6771);
    let checkpoint = (sim.save(), host.pending_ns);
    sim = Sim::load::<Course>(&checkpoint.0).unwrap();
    host.clock.stop();
    host.previous = None;
    host.pending_ns = checkpoint.1;
    frame(&mut host, &mut sim, 8000);
    host.send(&mut sim, "enter-exit", ());
    frame(&mut host, &mut sim, 8010);
    frame(&mut host, &mut sim, 8100);
    assert_eq!(sim.world().resource::<Level>().splits, [781 * MS]);
    host.send(&mut sim, "next", ());
    frame(&mut host, &mut sim, 8110);
    host.send(&mut sim, "restart", ());
    frame(&mut host, &mut sim, 8120);
    assert_eq!(sim.world().resource::<Level>().elapsed_ns, 0);
    host.send(&mut sim, "enter-exit", ());
    frame(&mut host, &mut sim, 8130);
    assert_eq!(sim.world().resource::<Level>().splits, [781 * MS, 10 * MS]);

    // Playback can advance in different batches. It never samples the host clock.
    let mut replay = fresh();
    for event in host.log {
        replay.input(event).unwrap();
    }
    while replay.tick() < sim.tick() {
        replay.step((sim.tick().0 - replay.tick().0).min(3));
    }
    assert_eq!(replay.hash(), sim.hash());
    println!(
        "Splits in milliseconds: {:?}",
        sim.world()
            .resource::<Level>()
            .splits
            .iter()
            .map(|n| n / MS)
            .collect::<Vec<_>>()
    );
}
