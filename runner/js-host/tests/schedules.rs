//! A drawn family of schedules over the turn at which each reply, frame and
//! timer arrives (LLP 1189 §5.12), each run live, forked at every turn
//! boundary, restored from its image at every turn boundary and replayed
//! from the live run's own record: all four give one log, entry for entry.
mod support;
use exact_js_vm_api::{JsRealm, Limits, SessionInput, Shape};
use exact_runner::{Outcome, SocketOp};
use exact_runner_js_host::{Bounds, Clocked, ModuleHost, ModuleTurns, Work};
use std::collections::{BTreeMap, VecDeque};
use support::*;

const GRANTS: &str = "net.fetch https://api.test\nnet.websocket wss://feed.test";

/// Each program reaches fetches, a socket and timers whose arrivals the
/// schedule orders. Every one ends once its replies, frames and timers have
/// all arrived, whatever the order.
const PROGRAMS: [&str; 3] = [
    r#"export async function run() {
        const seen = [];
        const log = x => { seen.push(String(x)); };
        const socket = new WebSocket("wss://feed.test/live");
        const closed = new Promise(resolve => {
            socket.onopen = () => socket.send("hello");
            socket.onmessage = event => { log("frame " + event.data); if (event.data === "last") socket.close(1000, "done"); };
            socket.onclose = event => { log("closed " + event.reason); resolve(); };
        });
        setTimeout(log, 7, "t7");
        setTimeout(() => { log("t0"); setTimeout(log, 0, "t0.0"); }, 0);
        const a = fetch("https://api.test/a").then(r => r.text()).then(t => log("a " + t));
        const b = fetch("https://api.test/b", { method: "POST", body: "x" }).then(r => r.json()).then(j => log("b " + j.n));
        console.log("asked", Date.now());
        await Promise.all([a, b, closed]);
        console.info("done", seen.length, Date.now());
        return seen.join(",");
    }"#,
    r#"export async function run() {
        const seen = [];
        let ticks = 0;
        const done = new Promise(resolve => {
            const id = setInterval(() => { seen.push("tick " + Date.now()); if (++ticks === 3) { clearInterval(id); resolve(); } }, 4);
        });
        const later = setTimeout(() => seen.push("never"), 9);
        const reply = await fetch("https://api.test/c");
        clearTimeout(later);
        seen.push("c " + reply.status + " " + performance.now());
        await done;
        return seen.join(",");
    }"#,
    r#"export async function run() {
        const seen = [];
        const heard = url => new Promise(resolve => {
            const socket = new WebSocket(url);
            socket.onmessage = event => { seen.push(url.slice(-3) + " " + event.data); resolve(); };
        });
        const timer = new Promise(resolve => setTimeout(() => { seen.push("t3 " + Date.now()); resolve(); }, 3));
        await Promise.all([heard("wss://feed.test/one"), heard("wss://feed.test/two"), timer]);
        return seen.join(",");
    }"#,
];

/// A small deterministic stream of draws.
struct Draws(u64);

impl Draws {
    fn below(&mut self, n: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 % n as u64) as usize
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Mode {
    Live,
    Forked,
    Restored,
    /// Replayed from the live run's own record.
    Replayed,
    /// Seeded: forked with a fresh host, as if the host's state were lost.
    ForkedWithoutHost,
}

/// The runner faked at its seams: what each token will receive, in order,
/// once it is asked, and the timers it keeps back.
#[derive(Default)]
struct Runner {
    now: i64,
    waiting: BTreeMap<u64, VecDeque<Outcome>>,
    held: Vec<(i64, u64)>,
}

impl Runner {
    fn work(&mut self, work: &Work) {
        match work {
            Work::Run { token, request } if request.continuation.is_some() => {
                self.held.push((request.due_ms.unwrap() as i64, *token));
            }
            Work::Run { token, request } if request.socket => {
                let path = request.url.rsplit('/').next().unwrap_or_default();
                let frames = match path {
                    "live" => vec![message("open", "")],
                    _ => vec![
                        message("open", ""),
                        message("", "x"),
                        Outcome::Closed {
                            code: 1001,
                            reason: String::new(),
                            was_clean: true,
                        },
                    ],
                };
                self.waiting.entry(*token).or_default().extend(frames);
            }
            Work::Run { token, request } => {
                let body = match request.url.as_str() {
                    "https://api.test/b" => r#"{"n":2}"#,
                    _ => "A",
                };
                let queue = self.waiting.entry(*token).or_default();
                queue.push_back(response(200, &[], body));
            }
            Work::Send { token, op } => {
                let queue = self.waiting.entry(*token).or_default();
                match op {
                    SocketOp::Text(_) => {
                        queue.push_back(message("", "one"));
                        queue.push_back(message("", "last"));
                    }
                    SocketOp::Close { code, reason } => queue.push_back(Outcome::Closed {
                        code: *code,
                        reason: reason.clone(),
                        was_clean: true,
                    }),
                    _ => {}
                }
            }
            Work::Cancel { token } => {
                self.held.retain(|(_, t)| t != token);
                self.waiting.remove(token);
            }
        }
    }
}

/// `program`, compiled, loaded and evaluated once; each schedule starts
/// from a fork of it.
fn evaluated(program: &str) -> ModuleTurns<Engine> {
    start(
        &compile(program),
        GRANTS,
        Bounds::default(),
        Limits::default(),
    )
}

/// What a schedule chose at one point: a turn, an outcome arriving on a
/// token at a time, or the runner's clock reaching a time with the timers
/// due by then.
#[derive(Clone, Debug)]
enum Choice {
    Turn,
    Arrived {
        token: u64,
        at: i64,
        outcome: Outcome,
    },
    Timers {
        at: i64,
        tokens: Vec<u64>,
    },
}

/// A run's own record: every choice, in order, and the clock inputs the
/// realm was given, each with its turn.
#[derive(Clone, Debug)]
struct Recorded {
    choices: Vec<Choice>,
    clock: Vec<Clocked>,
}

/// Where a run's choices come from: drawn from a seed, or a record.
enum Source<'a> {
    Draws(Draws),
    Record(std::slice::Iter<'a, Choice>, &'a [Clocked]),
}

/// One schedule of `program` drawn from `seed`, run in `mode`: its log and
/// its record.
fn run(program: &ModuleTurns<Engine>, seed: u64, mode: Mode) -> Vec<String> {
    let draws = Draws(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1);
    drive(program, Source::Draws(draws), mode).0
}

/// `recorded` replayed from its own record alone: each arrival at its time
/// and turn, and each turn given its recorded time.
fn replay(program: &ModuleTurns<Engine>, recorded: &Recorded) -> Vec<String> {
    let source = Source::Record(recorded.choices.iter(), &recorded.clock);
    drive(program, source, Mode::Live).0
}

fn drive(program: &ModuleTurns<Engine>, mut source: Source, mode: Mode) -> (Vec<String>, Recorded) {
    let limits = Limits::default();
    let mut turns = program.fork().unwrap();
    let mut runner = Runner::default();
    let mut choices = Vec::new();
    let mut log = Vec::new();
    let answer = turns.start_call(0, "run", &[], &[], &Shape::String);
    log.push(format!("call {answer:?}"));
    let boundary = |turns: ModuleTurns<Engine>| match mode {
        Mode::Live | Mode::Replayed => turns,
        Mode::Forked => turns.fork().unwrap(),
        Mode::Restored => turns.restore(limits).unwrap(),
        Mode::ForkedWithoutHost => {
            let mut fork = turns.fork().unwrap();
            fork.host = ModuleHost::new(GRANTS, Bounds::default(), 1).unwrap();
            fork
        }
    };
    let mut turns = boundary(turns);
    for _ in 0..400 {
        for work in turns.host.take_work() {
            log.push(format!("work {work:?}"));
            runner.work(&work);
        }
        log.extend(turns.host.take_logs());
        let choice = match &mut source {
            Source::Draws(draws) => match draw(&turns, &mut runner, draws) {
                Some(choice) => choice,
                None => break,
            },
            Source::Record(choices, _) => match choices.next() {
                Some(choice) => choice.clone(),
                None => break,
            },
        };
        choices.push(choice.clone());
        match choice {
            Choice::Turn => {
                if let Source::Record(_, clock) = &source {
                    let at = clock.iter().find(|c| c.turn == turns.turns());
                    if let Some(Clocked {
                        input: SessionInput::ClockMs(ms),
                        ..
                    }) = at
                    {
                        turns.host.clock(*ms);
                    }
                }
                let turn = turns.step().unwrap();
                log.push(format!(
                    "turn {:?} {:?} {:?}",
                    turn.settled, turn.posted, turn.failed
                ));
                turns = boundary(turns);
            }
            Choice::Arrived { token, at, outcome } => {
                runner.waiting.get_mut(&token).unwrap().pop_front();
                runner.now = at;
                let arrived = turns.host.arrived(at, token, outcome);
                log.push(format!("arrived {token} at {at} {arrived:?}"));
            }
            Choice::Timers { at, tokens } => {
                runner.now = at;
                runner.held.retain(|(_, t)| !tokens.contains(t));
                for token in tokens {
                    let arrived = turns.host.arrived(at, token, Outcome::Storage(Vec::new()));
                    log.push(format!("timer {token} at {at} {arrived:?}"));
                }
            }
        }
    }
    log.push(format!(
        "fuel {} record {:?}",
        turns.realm.fuel_spent(),
        turns.record()
    ));
    let clock = turns.record().to_vec();
    (log, Recorded { choices, clock })
}

/// What may happen next, drawn: a turn, an arrival on any token that has
/// one waiting, or the clock reaching the earliest timer kept back, with
/// every timer due by then.
fn draw(turns: &ModuleTurns<Engine>, runner: &mut Runner, draws: &mut Draws) -> Option<Choice> {
    let ready = turns.host.peek().is_some();
    let tokens: Vec<u64> = (runner.waiting.iter())
        .filter(|(_, q)| !q.is_empty())
        .map(|(t, _)| *t)
        .collect();
    let timer = runner.held.iter().map(|(due, _)| *due).min();
    let choices = usize::from(ready) + tokens.len() + usize::from(timer.is_some());
    if choices == 0 {
        return None;
    }
    let mut pick = draws.below(choices);
    if ready {
        if pick == 0 {
            return Some(Choice::Turn);
        }
        pick -= 1;
    }
    if let Some(&token) = tokens.get(pick) {
        let outcome = runner.waiting[&token].front().unwrap().clone();
        let at = runner.now + draws.below(3) as i64;
        return Some(Choice::Arrived { token, at, outcome });
    }
    let at = runner.now.max(timer.unwrap());
    let tokens = (runner.held.iter())
        .filter(|(due, _)| *due <= at)
        .map(|(_, token)| *token)
        .collect();
    Some(Choice::Timers { at, tokens })
}

/// Each program under each seed's schedule, live, forked and restored:
/// the schedules run, their log entries and the distinct answers.
fn family(seeds: std::ops::RangeInclusive<u64>) -> (usize, usize, usize) {
    let (mut schedules, mut entries, mut answers) = (0, 0, std::collections::BTreeSet::new());
    for program in PROGRAMS {
        let program = evaluated(program);
        for seed in seeds.clone() {
            let live = run(&program, seed, Mode::Live);
            let settled = live.iter().filter(|l| l.starts_with("turn [(")).count();
            assert_eq!(settled, 1, "seed {seed}: {live:#?}");
            answers.extend(live.iter().filter(|l| l.starts_with("turn [(")).cloned());
            let draws = Draws(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1);
            let (_, recorded) = drive(&program, Source::Draws(draws), Mode::Live);
            for mode in [Mode::Forked, Mode::Restored, Mode::Replayed] {
                let other = match mode {
                    Mode::Replayed => replay(&program, &recorded),
                    mode => run(&program, seed, mode),
                };
                let first = live.iter().zip(&other).position(|(a, b)| a != b);
                assert!(
                    first.is_none() && live.len() == other.len(),
                    "seed {seed}: first difference at {first:?}: {:?} / {:?}",
                    first.map(|i| &live[i]),
                    first.map(|i| &other[i])
                );
            }
            schedules += 1;
            entries += live.len();
        }
    }
    println!(
        "{schedules} schedules, {entries} log entries, {} distinct answers",
        answers.len()
    );
    (schedules, entries, answers.len())
}

#[test]
fn every_drawn_schedule_gives_one_log_live_forked_restored_and_replayed() {
    let (schedules, _, answers) = family(1..=6);
    assert_eq!(schedules, 18);
    assert!(
        answers > PROGRAMS.len(),
        "the draws reached one order a program"
    );
}

#[test]
#[ignore = "the wider family, run hourly in release"]
fn every_schedule_of_the_wider_family_gives_one_log() {
    let (schedules, _, answers) = family(1..=64);
    assert_eq!(schedules, 192);
    assert!(answers > 3 * PROGRAMS.len());
}

#[test]
fn seeded_a_fork_that_loses_the_hosts_state_is_refused() {
    let program = evaluated(PROGRAMS[0]);
    let differs = (1..=8).filter(|seed| {
        run(&program, *seed, Mode::Live) != run(&program, *seed, Mode::ForkedWithoutHost)
    });
    assert_eq!(differs.count(), 8);
}

#[test]
fn a_call_that_settles_has_its_answer_in_the_log() {
    let live = run(&evaluated(PROGRAMS[1]), 3, Mode::Live);
    assert!(
        live.iter()
            .any(|l| l.starts_with("turn [(") && l.contains("tick")),
        "{live:#?}"
    );
}

#[test]
fn seeded_a_record_without_its_turns_does_not_replay() {
    let program = evaluated(PROGRAMS[0]);
    let differs = (1..=8u64).filter(|&seed| {
        let draws = Draws(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1);
        let (live, recorded) = drive(&program, Source::Draws(draws), Mode::Live);
        // Without its turns, a record can only give its times to the
        // turns in order, from the call's first delivered turn.
        let mut unturned = recorded.clone();
        let first = program.turns() + 1;
        for (i, clocked) in unturned.clock.iter_mut().enumerate() {
            clocked.turn = first + i as u64;
        }
        replay(&program, &unturned) != live
    });
    assert_eq!(differs.count(), 8);
}
