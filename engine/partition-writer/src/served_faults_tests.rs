//! Every point at which the store can refuse a served collection's work, walked: from the
//! launch's take of the next epoch (and the durability it reports) through the open, the
//! first window read, the idle maintenance, the reply's replace and the window that shows
//! it, each store call is failed once (busy, a host failure, another writer taking the
//! directory, and at a commit also a host failure after the batch was written, and a full
//! store; at a durability answer, false), then each call and the call that follows it are
//! failed in a row. Each walk runs under three schedules: the first window's read and the
//! reply's replace posted one by one, and posted together with both answers outstanding,
//! delivered in either order. Against the model (a fault that passes changes nothing a user
//! sees once it has passed: the reply's rows are committed and shown; another writer
//! settles the request by name; a full store settles it refused, the rows as they were and
//! current; a refused launch shows nothing), every run is checked for four properties:
//!
//! 1. Nothing landed is settled as refused: a refused settlement only while the store does
//!    not hold the reply.
//! 2. Nothing unattempted is settled as a success: a success only while it does.
//! 3. Nothing stale is left at rest: when no work is posted or released, no request is
//!    pending.
//! 4. After every answer delivered (a read the writer retired and the source's reply
//!    included), while `current(items)` is true the rows shown, keys and fields, are the
//!    store's at its head; and the reply lands once.
//!
//! The law (W10): one fault costs at most one more run of the unit it hit (the replace, or
//! one window read) and one reopen of at most eight calls; time is not asserted.
//!
//! Seeds: the earlier forms of the three defects the walk was first for (an unchanged head
//! answered as a replace's after a failed lookup, an unknown outcome settled at once after
//! a failed recovery, a read the store refused for now answered with that refusal), a read
//! asked twice after it waited, the same replace committed twice, a window that shows each
//! stored key as another with the same title, and an open the store refused for now
//! answered with that refusal; the walk refuses each. A superseded writer that forgets it
//! was gives the same answers one reopen later, so its seed is checked by its call count
//! (`served_lost_tests`).

use super::served_tests::*;
use crate::tests::*;
use crate::*;
use exact_collection_door::{CollectionKind, Collections};
use exact_plan::Value as PlanValue;

/// The rows stored before the walk and the rows the reply serves.
const OLD: usize = 1;
const NEW: usize = 3;

/// Steps one answer may take before the walk calls it lost.
const STEPS: usize = 64;

/// Idle steps the walk runs after each settled unit: the maintenance a fresh engine owes.
const IDLE: usize = 4;

/// The first `n` rows, as the screen shows them: key and title.
fn rows(n: usize) -> Vec<(f64, String)> {
    (1..=n)
        .map(|i| (i as f64, format!("Product {i:05}")))
        .collect()
}

fn slot(served: &Served, subject: &str) -> bool {
    let runner = served.engine.runner().expect("open");
    runner.slot(&format!("#collection:{subject}:items")) == Some(&PlanValue::Bool(true))
}

/// One walk run: what its store calls were, and what it broke.
struct Run {
    trace: String,
    /// The index of the first store call each posted unit could make.
    units: Vec<usize>,
    broken: Vec<String>,
    /// The read and the replace were out together.
    together: bool,
}

/// The most store calls a reopen makes before the unit runs again: the open and the
/// catalog's reads.
const REOPEN: usize = 8;

/// The faults the walk injects at a call of letter `kind`.
fn faults(kind: char) -> &'static [Injected] {
    use Injected::*;
    match kind {
        'c' => &[Busy, Lost, Written, Superseded, Full],
        'n' => &[Busy, Lost],
        'd' => &[NotDurable],
        _ => &[Busy, Lost, Superseded],
    }
}

/// Post what the engine releases and step the writer to each answer, checking properties
/// 1, 2 and 4 after each delivery, until nothing is released; then the idle maintenance.
fn settle(served: &mut Served, dir: &Dir, run: &mut Run) {
    loop {
        let work = served.engine.take_collection_work();
        if work.is_empty() {
            break;
        }
        for item in work {
            run.units.push(dir.meter.lock().unwrap().calls);
            if let Ok(Some(Answer::Origin { capability, reply })) =
                served.writer.post(Posted::Origin(item))
            {
                served.engine.deliver_collection(&capability, reply);
                present(&mut served.engine);
                let landed = dir.meter.lock().unwrap().landed;
                current_shows_the_store(served, landed, run);
                continue;
            }
            let mut steps = 0;
            let answered = loop {
                steps += 1;
                match served.writer.step() {
                    Step::Answered(answer) => break Some(answer),
                    Step::Idle => break None,
                    _ if steps == STEPS => break None,
                    _ => {}
                }
            };
            let Some(Answer::Origin { capability, reply }) = answered else {
                run.broken.push(format!("no answer after {steps} steps"));
                return;
            };
            let reply = shifted(served, reply);
            served.engine.deliver_collection(&capability, reply);
            present(&mut served.engine);
            properties_at_settlement(served, dir, run);
        }
    }
    run.units.push(dir.meter.lock().unwrap().calls);
    for _ in 0..IDLE {
        match served.writer.step() {
            Step::Owed => {}
            Step::Idle => break,
            other => {
                let other = matches!(other, Step::Answered(_));
                run.broken.push(format!("an idle step answered: {other}"));
            }
        }
    }
}

/// The launch's open alone, answered and delivered: the first window's read it releases is
/// left unposted. A refused open releases nothing.
fn open_only(served: &mut Served, dir: &Dir, run: &mut Run) {
    let work = served.engine.take_collection_work();
    let [open] = <[_; 1]>::try_from(work).expect("the open");
    run.units.push(dir.meter.lock().unwrap().calls);
    assert!(served.writer.post(Posted::Origin(open)).unwrap().is_none());
    for _ in 0..STEPS {
        if let Step::Answered(Answer::Origin { capability, reply }) = served.writer.step() {
            served.engine.deliver_collection(&capability, reply);
            present(&mut served.engine);
            properties_at_settlement(served, dir, run);
            return;
        }
    }
    run.broken.push(format!("no answer after {STEPS} steps"));
}

/// Under [`Seed::KeyShifted`], a window's keys each one past the stored key.
fn shifted(served: &Served, mut reply: CollectionReply) -> CollectionReply {
    let seed = served.writer.served.as_ref().expect("served").seed;
    if let (Seed::KeyShifted, CollectionReply::Read(Ok(window))) = (seed, &mut reply) {
        for presented in &mut window.rows {
            if let Some(exact_collection_api::Value::Signed(key)) = presented.row.fields.first_mut()
            {
                *key += 1;
            }
        }
    }
    reply
}

/// What the store holds at its head, by the strict commits that wrote since the schedule.
fn held(landed: usize) -> Vec<(f64, String)> {
    rows(if landed > 0 { NEW } else { OLD })
}

/// Properties 1, 2 and 4, after an answer was delivered.
fn properties_at_settlement(served: &Served, dir: &Dir, run: &mut Run) {
    let landed = dir.meter.lock().unwrap().landed;
    let (pending, failure) = (slot(served, "pending"), served.failure());
    let refused = failure
        .as_deref()
        .is_some_and(|f| f.contains("collection-served"));
    if !pending && refused && landed > 0 {
        run.broken
            .push(format!("1: settled refused while landed ({failure:?})"));
    }
    // Before the reply `pending` holds; it clears with no failure only at the window that
    // shows a replace's rows.
    if !pending && failure.is_none() && landed == 0 {
        run.broken
            .push("2: settled as a success with nothing landed".into());
    }
    current_shows_the_store(served, landed, run);
}

/// Property 4: `current` only over the store's rows, keys and fields; the reply lands once.
fn current_shows_the_store(served: &Served, landed: usize, run: &mut Run) {
    if landed > 1 {
        run.broken
            .push(format!("4: the reply landed {landed} times"));
    }
    let shown = served.shown_rows();
    if slot(served, "current") && shown != held(landed) {
        run.broken.push(format!(
            "4: current with {shown:?} shown and {:?} stored",
            held(landed)
        ));
    }
}

/// Property 3 and the model, at rest: nothing posted, nothing released. A commit refused
/// full settles the request refused by name, and the rows stay as they were, shown and
/// current at the head that stood.
fn properties_at_rest(served: &Served, dir: &Dir, run: &mut Run, last: bool, full: bool) {
    let (landed, superseded) = {
        let meter = dir.meter.lock().unwrap();
        (meter.landed, meter.taken)
    };
    current_shows_the_store(served, landed, run);
    if last && slot(served, "pending") {
        run.broken
            .push("3: pending at rest, nothing scheduled".into());
    }
    let failure = served.failure();
    let named = failure
        .as_deref()
        .is_some_and(|f| f.contains("open as the current writer"));
    let served_all = landed > 0 && served.shown_rows() == rows(NEW) && failure.is_none();
    let refused_full = full
        && landed == 0
        && served.shown_rows() == rows(OLD)
        && slot(served, "current")
        && failure.as_deref().is_some_and(|f| f.contains("make room"));
    if last && !served_all && !(superseded && named) && !refused_full {
        run.broken.push(format!(
            "model: landed {landed}, shown {:?}, failure {failure:?}",
            served.shown()
        ));
    }
}

/// How the walk posts the first window's read and the reply's replace.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Schedule {
    /// Each released unit is posted and answered before the next: the reply after the
    /// first window.
    OneByOne,
    /// The reply is delivered while the first window's read is out: the read and the
    /// replace are posted together, both answered, and their answers delivered, the
    /// replace's first when `replace_first`.
    Together { replace_first: bool },
}

/// The schedules every walk runs.
const SCHEDULES: [Schedule; 3] = [
    Schedule::OneByOne,
    Schedule::Together {
        replace_first: false,
    },
    Schedule::Together {
        replace_first: true,
    },
];

/// What the engine released, the first window's read and the replace when the read was
/// out at the reply, posted together and stepped to their answers, which are delivered in
/// the schedule's order with properties 1, 2 and 4 after each. Whether both were out.
fn together(served: &mut Served, dir: &Dir, run: &mut Run, replace_first: bool) -> bool {
    let work = served.engine.take_collection_work();
    let both = work.len() == 2;
    let posted = work.len();
    for item in work {
        run.units.push(dir.meter.lock().unwrap().calls);
        assert!(served.writer.post(Posted::Origin(item)).unwrap().is_none());
    }
    let mut answers = Vec::new();
    for _ in 0..posted * STEPS {
        if answers.len() == posted {
            break;
        }
        match served.writer.step() {
            Step::Answered(Answer::Origin { capability, reply }) => {
                answers.push((capability, shifted(served, reply)));
            }
            Step::Idle => break,
            _ => {}
        }
    }
    if answers.len() < posted {
        run.broken
            .push(format!("no answer: {} of {posted} together", answers.len()));
        return both;
    }
    let replace_at = (answers.iter()).position(|(c, _)| c.kind() == CollectionKind::Replace);
    if replace_first && replace_at == Some(1) {
        answers.swap(0, 1);
    }
    for (capability, reply) in answers {
        served.engine.deliver_collection(&capability, reply);
        present(&mut served.engine);
        properties_at_settlement(served, dir, run);
    }
    both
}

/// The walk's run with `faults` (by call index, from the launch's take of the next epoch),
/// the writer seeded with `seed`, the first window's read and the reply posted one by one.
fn run(faults: &[(usize, Injected)], seed: Seed) -> Run {
    run_as(faults, seed, Schedule::OneByOne)
}

/// [`run`] under `schedule`.
fn run_as(faults: &[(usize, Injected)], seed: Seed, schedule: Schedule) -> Run {
    let full = faults.iter().any(|(_, fault)| *fault == Injected::Full);
    let (dir, (_root, path)) = (Dir::default(), directory());
    let mut first = launch(&dir, &path, Door::Posts);
    first.answer(&reply(OLD));
    drop(first);
    dir.schedule(faults);
    let mut run = Run {
        trace: String::new(),
        units: vec![0],
        broken: Vec::new(),
        together: false,
    };
    let launched = try_launch_held(&dir, &path, Door::Posts, PRODUCTS);
    let trace = || dir.meter.lock().unwrap().trace.clone();
    let Ok(mut served) = launched else {
        // The session's start is refused: nothing is shown and nothing asked.
        if dir.meter.lock().unwrap().landed > 0 {
            run.broken.push("a refused launch wrote".into());
        }
        run.trace = trace();
        return run;
    };
    served.writer.seed = seed;
    served.writer.served.as_mut().expect("served").seed = seed;
    let replace_first = match schedule {
        Schedule::OneByOne => None,
        Schedule::Together { replace_first } => Some(replace_first),
    };
    match replace_first {
        None => settle(&mut served, &dir, &mut run),
        Some(_) => open_only(&mut served, &dir, &mut run),
    }
    if !run.broken.is_empty() {
        run.trace = trace();
        return run;
    }
    if replace_first.is_none() || slot(&served, "pending") {
        properties_at_rest(&served, &dir, &mut run, false, full);
    }
    let work = served.request();
    let reply = exact_engine_api::Reply::Response {
        status: 200,
        headers: vec![],
        body: reply(NEW),
    };
    exact_engine_api::Engine::deliver(&mut served.engine, &work.capability, reply);
    present(&mut served.engine);
    let landed = dir.meter.lock().unwrap().landed;
    current_shows_the_store(&served, landed, &mut run);
    if let Some(replace_first) = replace_first {
        run.together = together(&mut served, &dir, &mut run, replace_first);
    }
    settle(&mut served, &dir, &mut run);
    properties_at_rest(&served, &dir, &mut run, true, full);
    run.trace = trace();
    run
}

/// Every single fault, then every fault followed by one at the next call, or at every
/// later call (`all`); the runs, the calls of the clean run and the broken runs, each with
/// its faults. A fault that lets another writer take the directory is final, so no second
/// follows it. The law: one fault costs at most one more run of the unit it hit and one
/// reopen, so a single-fault run makes at most that many store calls more than the clean
/// run. `only` keeps the walk to the calls of one kind.
fn walk(seed: Seed, all: bool, only: Option<char>) -> (usize, usize, Vec<String>) {
    walk_over(seed, all, only, &SCHEDULES, &[])
}

/// [`walk`] under each of `schedules`, injecting no fault in `spared`.
fn walk_over(
    seed: Seed,
    all: bool,
    only: Option<char>,
    schedules: &[Schedule],
    spared: &[Injected],
) -> (usize, usize, Vec<String>) {
    let mut total = (0, 0, Vec::new());
    for &schedule in schedules {
        let (runs, calls, broken) = walk_as(seed, all, only, schedule, spared);
        let named = broken.into_iter().map(|why| format!("{schedule:?} {why}"));
        total = (
            total.0 + runs,
            total.1.max(calls),
            total.2.into_iter().chain(named).collect(),
        );
    }
    total
}

/// [`walk`] under one schedule. A schedule that posts the read and the replace together
/// does so in its clean run, or the walk says it did not.
fn walk_as(
    seed: Seed,
    all: bool,
    only: Option<char>,
    schedule: Schedule,
    spared: &[Injected],
) -> (usize, usize, Vec<String>) {
    let run = |faults: &[(usize, Injected)], seed| run_as(faults, seed, schedule);
    let clean = run(&[], seed);
    if schedule != Schedule::OneByOne && !clean.together {
        let why = "the clean run did not post the read and the replace together".into();
        return (1, clean.trace.len(), vec![why]);
    }
    let mut broken: Vec<String> = (clean.broken.iter())
        .map(|why| format!("no fault: {why}"))
        .collect();
    let mut runs = 1;
    let mut most = 0;
    for (at, kind) in clean.trace.chars().enumerate() {
        if only.is_some_and(|only| only != kind) {
            continue;
        }
        let start = clean.units.iter().rev().find(|&&start| start <= at);
        let end = clean.units.iter().find(|&&start| start > at);
        let unit = end.unwrap_or(&clean.trace.len()) - start.unwrap_or(&0);
        for &first in faults(kind).iter().filter(|f| !spared.contains(f)) {
            let once = run(&[(at, first)], seed);
            runs += 1;
            for why in &once.broken {
                broken.push(format!("{kind}{at} {first:?}: {why}"));
            }
            let extra = once.trace.len().saturating_sub(clean.trace.len());
            most = most.max(extra);
            if extra > unit + REOPEN {
                broken.push(format!(
                    "{kind}{at} {first:?}: law: {extra} calls more, over {unit} + {REOPEN}"
                ));
            }
            let later = match (all, first) {
                (_, Injected::Superseded) => vec![],
                (true, _) => (at + 1..once.trace.len()).collect::<Vec<_>>(),
                (false, _) => vec![at + 1],
            };
            for next in later {
                let Some(then) = once.trace.chars().nth(next) else {
                    continue;
                };
                for &second in faults(then).iter().filter(|f| !spared.contains(f)) {
                    let twice = run(&[(at, first), (next, second)], seed);
                    runs += 1;
                    for why in &twice.broken {
                        broken.push(format!(
                            "{kind}{at} {first:?}, {then}{next} {second:?}: {why}"
                        ));
                    }
                }
            }
        }
    }
    println!("{seed:?} {schedule:?}: at most {most} store calls more for one fault");
    (runs, clean.trace.len(), broken)
}

/// The walk at the replace's commit alone, which every landing runs: each fault there but a
/// full store, and each followed by one at the next call, the first window's read and the
/// reply posted one by one. A full store, and the schedules that post the read and the
/// reply together, are walked hourly, with the whole walk.
#[test]
fn a_failure_at_the_commit_leaves_the_request_out_or_settled_with_what_the_store_holds() {
    let (schedules, spared) = ([Schedule::OneByOne], [Injected::Full]);
    let (runs, _, broken) = walk_over(Seed::None, false, Some('c'), &schedules, &spared);
    println!("runs: {runs}, broken: {}", broken.len());
    assert!(runs > 1 && broken.is_empty(), "{broken:#?}");
}

/// The walk over single faults and faults at consecutive calls, from the launch on: no run
/// breaks a property, and every run ends as the model says. Hourly
/// (`partition-writer-faults-hourly`).
#[test]
#[ignore = "about 400 launches: hourly"]
fn every_store_failure_point_leaves_the_request_out_or_settled_with_what_the_store_holds() {
    let clean = run(&[], Seed::None);
    println!("calls: {} ({})", clean.trace.len(), clean.trace);
    assert!(clean.broken.is_empty(), "{:?}", clean.broken);
    for kind in ['n', 'd', 'g', 'G', 'r', 'm', 'c'] {
        assert!(clean.trace.contains(kind), "{kind} in {}", clean.trace);
    }
    let (runs, calls, broken) = walk(Seed::None, false, None);
    println!(
        "runs: {runs}, calls walked: {calls}, broken: {}",
        broken.len()
    );
    assert!(broken.is_empty(), "{broken:#?}");
}

/// The walk over every pair of a fault and any later one.
#[test]
#[ignore = "every pair of points: about ten times the default walk"]
fn every_pair_of_store_failure_points_leaves_the_request_out_or_settled() {
    let (runs, calls, broken) = walk(Seed::None, true, None);
    println!(
        "runs: {runs}, calls walked: {calls}, broken: {}",
        broken.len()
    );
    assert!(broken.is_empty(), "{broken:#?}");
}

/// The two seeds every landing runs, on the clean run alone: the same replace committed
/// twice, and a window that shows each stored key as another, the titles as they are. Each
/// breaks property 4.
#[test]
fn seeded_a_second_commit_and_a_shifted_key_fail_the_clean_run() {
    for (seed, reason) in [
        (Seed::CommitTwice, "4: the reply landed 2 times"),
        (
            Seed::KeyShifted,
            "4: current with [(2.0, \"Product 00001\")] shown",
        ),
    ] {
        let broken = run(&[], seed).broken;
        println!("{seed:?}: {broken:?}");
        assert!(
            broken.iter().any(|why| why.starts_with(reason)),
            "{seed:?}: {broken:#?}"
        );
    }
}

/// Whether the broken run `why` fails for `reason`. A reason that begins with a call's
/// letter alone (`G Busy: …`) names a fault at a call of that kind, whatever its index.
fn fails_for(why: &str, reason: &str) -> bool {
    let Some((kind, rest)) = reason.split_once(' ').filter(|(kind, _)| kind.len() == 1) else {
        return why.contains(reason);
    };
    why.split(", ").any(|part| {
        let token = part.split(' ').find(|t| t.starts_with(kind));
        let at = token.and_then(|t| t[1..].parse::<usize>().ok());
        at.is_some() && part.contains(&format!("{} {rest}", token.unwrap()))
    })
}

/// The seeded defect breaks the walk for its own reason, and for want of an answer in no
/// run. The first broken run's reason is printed beside the expected one.
fn seed_fails_the_walk(seed: Seed, reason: &str) {
    let (runs, _, broken) = walk(seed, false, None);
    let matching = broken.iter().filter(|why| fails_for(why, reason)).count();
    println!(
        "{seed:?}: expected {reason:?}; {} of {runs} runs broken, {matching} for it; first: {:?}",
        broken.len(),
        broken.first()
    );
    assert!(matching > 0, "{seed:?}: {broken:#?}");
    assert!(
        !broken.iter().any(|why| why.contains("no answer")),
        "{seed:?}"
    );
}

/// Seed: a replace whose head lookup failed holds sequence 0 as unknown, so its recovery
/// takes the unchanged head for the replace's and settles it as a success: property 2.
/// One walk each: hourly (`partition-writer-faults-hourly`).
#[test]
#[ignore = "a walk of about 1,200 launches: hourly"]
fn seeded_defects_fail_the_walk_unattempted_ack() {
    seed_fails_the_walk(
        Seed::UnattemptedAck,
        "2: settled as a success with nothing landed",
    );
}

/// Seed: a replace whose handle is gone settles as unknown (`collection-recovery`), so a
/// passing fault settles unknown where the model says it lands.
#[test]
#[ignore = "a walk of about 1,200 launches: hourly"]
fn seeded_defects_fail_the_walk_settle_unknown() {
    seed_fails_the_walk(Seed::SettleUnknown, "model: landed 0");
}

#[test]
#[ignore = "a walk of about 1,200 launches: hourly"]
fn seeded_defects_fail_the_walk_answer_failed_read() {
    seed_fails_the_walk(Seed::AnswerFailedRead, "model: landed 1");
}

#[test]
#[ignore = "a walk of about 1,200 launches: hourly"]
fn seeded_defects_fail_the_walk_double_attempt() {
    seed_fails_the_walk(Seed::DoubleAttempt, "law:");
}

#[test]
#[ignore = "a walk of about 1,200 launches: hourly"]
fn seeded_defects_fail_the_walk_commit_twice() {
    seed_fails_the_walk(Seed::CommitTwice, "4: the reply landed 2 times");
}

#[test]
#[ignore = "a walk of about 1,200 launches: hourly"]
fn seeded_defects_fail_the_walk_key_shifted() {
    seed_fails_the_walk(Seed::KeyShifted, "4: current with");
}

#[test]
#[ignore = "a walk of about 1,200 launches: hourly"]
fn seeded_defects_fail_the_walk_answer_failed_open() {
    seed_fails_the_walk(Seed::AnswerFailedOpen, "G Busy: model: landed 0");
}

/// The real worker, on its thread with its rest: a served read the store refuses busy and
/// then fails is answered once, unasked, with the stored rows, after the thread rested and
/// reopened its handle.
fn worker_reads_again(seed: Seed) -> Result<(), String> {
    use exact_plan::collection::{Admission, CollectionPlan};
    let (dir, (_root, path)) = (Dir::default(), directory());
    let mut first = launch(&dir, &path, Door::Posts);
    first.answer(&reply(OLD));
    drop(first);
    let bytes = envelope(PRODUCTS);
    let opened = CollectionPlan::decode(&bytes, Admission::Open).unwrap();
    let app_id = "dev.exact.products";
    let start = Start {
        origin_links: None,
        directory: dir.fresh(),
        path: path.clone(),
        schema: exact_core_origin::descriptor(&opened, app_id).unwrap(),
        app_id: app_id.into(),
        name: "items".into(),
    };
    let (send, reports) = std::sync::mpsc::channel();
    let send = std::sync::Mutex::new(send);
    let reply = move |report| drop(send.lock().unwrap().send(report));
    let worker: Worker<u32> = Worker::start(start, reply, || {}).unwrap();
    // An answer returns at once; the seed's missing answer is waited for in full, twenty of
    // the worker's rests.
    let wait = if matches!(seed, Seed::BlockOwed) {
        1
    } else {
        5
    };
    let bound = std::time::Duration::from_secs(wait);
    let next = || {
        reports
            .recv_timeout(bound)
            .map_err(|e| format!("no report: {e}"))
    };
    assert!(matches!(next()?, Report::Launched(Ok(_))));
    worker.seed(seed);
    let post = |op| worker.post(Posted::Origin(CollectionWork { capability: 1, op }));
    post(CollectionOp::Open {
        app_id: app_id.into(),
        name: "items".into(),
    })
    .unwrap();
    let Report::Answered(Answer::Origin { reply, .. }) = next()? else {
        panic!("an answer")
    };
    assert!(matches!(reply, CollectionReply::Opened(Ok(_))), "{reply:?}");
    let (rests, opens) = (worker.rests(), dir.counts().opens);
    dir.schedule(&[(0, Injected::Busy), (1, Injected::Lost)]);
    post(CollectionOp::Read {
        from: exact_collection_api::Cut::Low,
        limit: 8,
    })
    .unwrap();
    let Report::Answered(Answer::Origin { reply, .. }) = next()? else {
        panic!("an answer")
    };
    let CollectionReply::Read(Ok(window)) = reply else {
        return Err(format!("the read is answered with the rows: {reply:?}"));
    };
    assert_eq!(window.rows.len(), OLD);
    assert!(
        worker.rests() >= rests + 2,
        "the thread rested before each attempt"
    );
    assert_eq!(
        dir.counts().opens,
        opens + 1,
        "it reopened the failed handle"
    );
    let again = reports.recv_timeout(std::time::Duration::from_millis(200));
    assert!(again.is_err(), "one answer: {again:?}");
    Ok(())
}

#[test]
fn the_worker_reads_again_after_a_rest() {
    worker_reads_again(Seed::None).unwrap();
}

/// Seed: the thread waits for the next post instead of resting: the read is never answered.
#[test]
fn seeded_a_worker_that_waits_for_a_post_never_reads_again() {
    let refused = worker_reads_again(Seed::BlockOwed).unwrap_err();
    assert!(refused.contains("no report"), "{refused}");
}
