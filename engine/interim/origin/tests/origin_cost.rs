//! The origin collection's cost law (LLP 1177.010 W10; LLP 1172.026.006 §9, "Projection and
//! credit"), counted at 1,000 and 8,000 rows, equal at both.
//!
//! Workload: `n` rows at the origin, a window of `w` rows (the viewport's rows at the pitch
//! and a 128-row lead: 136 here), `q` admitted edits waiting, `p` points in an edit (one
//! here). Every add below sorts first, so it enters the mounted rows and pushes the
//! window's last row out: the costliest place for the list.
//!
//! - **An admission** changes the presented run once, from its own points: each point reads
//!   at most one binary search's rows (`p × (⌊log2 w⌋ + 2)`, 9 here), whatever `n` and `q`.
//!   One row enters and one leaves; the binder evaluates one row's bindings (6) over its
//!   nodes (8). The list keys the rows from the insertion point onwards (`w` at most: the
//!   run keeps its length, and the keyed list re-keys an equal-length list by position).
//!   It reads no port. With nothing waiting it posts the edit (one head use); behind
//!   seven it posts nothing.
//! - **A reply** (`Committed`) changes no row: no projection update, no row read, keyed or
//!   bound. It publishes the site's status and demands one read for its receipt; with an
//!   edit waiting it posts it (one head use).
//! - **A covering window** is one port read of at most `w` rows. The projection reads each
//!   row of the old base, each row of the edits it covers and each incoming row once
//!   (`2w + p`); every row keeps its object, so nothing is keyed or bound.
//! - **A refusal** folds the base again over the surviving edits: one search per
//!   surviving point, the base's references copied once for the fold and the presented
//!   rows once for the slot; the list keys at most `w` and binds the one row that enters
//!   from past the limit.
//! - **A quiet frame** does no collection work and publishes nothing.
//!
//! Each column is named for what it counts: binary-search probes, row references copied
//! (an admission copies the run once for the fold and the presented rows once for the slot,
//! `2w + q + p`; a window copies the old base into its diff, the new base, the fold's run
//! and the slot, `4w + p`), keys visited to validate (a window's `w`, once, at the door),
//! rows a window's diff visited, rows keyed and rows bound.
//!
//! Time is recorded beside the counts.
mod support;
use exact_collection_door::Collections;
use exact_engine_api::*;
use exact_runner::runner::OriginCounts;
use support::*;

#[derive(Debug, PartialEq, Eq, Clone, Copy, Default)]
struct Phase {
    updates: usize,
    /// Rows a point's binary search read.
    probes: usize,
    /// Row references copied.
    copied: usize,
    /// Keys a window's validation visited.
    validated: usize,
    /// Rows a window's diff visited.
    diffed: usize,
    moved: (usize, usize, usize),
    rows_keyed: usize,
    /// Rows the binder evaluated: bindings over one row's six.
    rows_bound: usize,
    nodes: usize,
    bindings: usize,
    posted: usize,
    head_uses: usize,
    reads: usize,
    port_edits: usize,
    port_reads: usize,
    port_rows: usize,
    publications: usize,
}

#[derive(Debug, PartialEq, Eq, Clone, Copy)]
struct Reading {
    admission: Phase,
    queued_admission: Phase,
    reply: Phase,
    queued_reply: Phase,
    window: Phase,
    refusal: Phase,
    quiet: (usize, usize, usize),
}

struct Before {
    counts: OriginCounts,
    port: (usize, usize, usize),
    turn: u64,
}

fn before(world: &World) -> Before {
    Before {
        counts: world.engine.counts(),
        port: (world.port_edits, world.port_reads, world.port_rows),
        turn: world.engine.next_turn_index(),
    }
}

/// What the world did since `then`; the instance work is the latest turn's, when the
/// phase recorded one.
fn phase(world: &World, then: Before) -> Phase {
    let (a, b) = (then.counts, world.engine.counts());
    let work = (world.engine.next_turn_index() > then.turn)
        .then(|| world.engine.runner().unwrap().last_instance_work());
    Phase {
        updates: b.updates - a.updates,
        probes: b.probes - a.probes,
        copied: b.copied - a.copied,
        validated: b.validated - a.validated,
        diffed: b.diffed - a.diffed,
        moved: (
            b.entering - a.entering,
            b.changed - a.changed,
            b.leaving - a.leaving,
        ),
        rows_keyed: work.as_ref().map_or(0, |w| w.rows_keyed),
        rows_bound: work.as_ref().map_or(0, |w| w.bindings_evaluated / 6),
        nodes: work.as_ref().map_or(0, |w| w.nodes_visited),
        bindings: work.as_ref().map_or(0, |w| w.bindings_evaluated),
        posted: b.edits - a.edits,
        head_uses: b.head_uses - a.head_uses,
        reads: b.reads - a.reads,
        port_edits: world.port_edits - then.port.0,
        port_reads: world.port_reads - then.port.1,
        port_rows: world.port_rows - then.port.2,
        publications: b.publications - a.publications,
    }
}

/// Notes whose add is named or not, over `rows` origin rows.
fn world(rows: usize, named: bool) -> World {
    let source = match named {
        true => once(
            &notes(true),
            "    write notes.add(",
            "    write added = notes.add(",
        ),
        false => notes(false),
    };
    let mut world = World::with_rows(&source, counting(0), rows);
    world.open();
    world.serve();
    world
}

fn reading(rows: usize, worker: Worker) -> (Reading, usize, Vec<std::time::Duration>) {
    reading_of(rows, worker, true)
}

fn reading_of(
    rows: usize,
    worker: Worker,
    named: bool,
) -> (Reading, usize, Vec<std::time::Duration>) {
    let mut times = Vec::new();
    let mut world = world(rows, named);
    world.worker = worker;
    let limit = world.engine.window_limit().unwrap();
    world.type_draft("first");
    // One admission with nothing waiting, its reply, and its covering window.
    let then = before(&world);
    let start = std::time::Instant::now();
    assert_eq!(world.press("add"), Verdict::Accepted);
    times.push(start.elapsed());
    let admission = phase(&world, then);
    world.take();
    let edit = world.held.pop_front().expect("the edit is posted");
    let reply_answer = world.perform(&edit.op);
    let then = before(&world);
    let start = std::time::Instant::now();
    assert_eq!(
        world
            .engine
            .deliver_collection(&edit.capability, reply_answer),
        Verdict::Accepted
    );
    world.present();
    times.push(start.elapsed());
    let mut reply = phase(&world, then);
    reply.port_edits = 1;
    world.take();
    let read = world.held.pop_front().expect("the receipt's read");
    let then = before(&world);
    let start = std::time::Instant::now();
    let window_answer = world.perform(&read.op);
    let verdict = world
        .engine
        .deliver_collection(&read.capability, window_answer);
    world.present();
    times.push(start.elapsed());
    let mut window = phase(&world, then);
    if verdict != Verdict::Accepted {
        window.updates = usize::MAX;
    }
    // A quiet frame.
    let quiet = (world.port_reads + world.port_edits, world.engine.counts());
    assert_eq!(world.engine.run(), Verdict::Idle);
    world.present();
    let released = world.take();
    let quiet = (
        world.port_reads + world.port_edits - quiet.0,
        released,
        world.engine.counts().publications - quiet.1.publications,
    );
    // An admission behind seven waiting edits, then the posted edit's reply.
    world.worker = Worker::Faithful;
    world.serve();
    for n in 0..7 {
        world.type_draft(&format!("queued {n}"));
        assert_eq!(world.press("add"), Verdict::Accepted);
    }
    world.take();
    let posted = world.held.pop_front().expect("the first is posted");
    assert!(world.held.is_empty(), "one posted at a time");
    world.type_draft("eighth");
    let then = before(&world);
    let start = std::time::Instant::now();
    assert_eq!(world.press("add"), Verdict::Accepted);
    times.push(start.elapsed());
    let queued_admission = phase(&world, then);
    let answer = world.perform(&posted.op);
    let then = before(&world);
    let start = std::time::Instant::now();
    assert_eq!(
        world.engine.deliver_collection(&posted.capability, answer),
        Verdict::Accepted
    );
    world.present();
    times.push(start.elapsed());
    let mut queued_reply = phase(&world, then);
    queued_reply.port_edits = 1;
    // The port refuses the next posted edit: it leaves the fold at once.
    world.take();
    let next = world.held.pop_front().expect("the next is posted");
    let exact_collection_door::CollectionOp::Edit(edit) = &next.op else {
        panic!("an edit")
    };
    let refused = exact_collection_door::CollectionReply::Edited(
        exact_collection_door::EditDelivery::Answer(exact_collection_door::EditReply::Refused {
            op: edit.op,
            why: exact_collection_door::OriginRefusal::Damaged,
        }),
    );
    let then = before(&world);
    let start = std::time::Instant::now();
    assert_eq!(
        world.engine.deliver_collection(&next.capability, refused),
        Verdict::Accepted
    );
    world.present();
    times.push(start.elapsed());
    let refusal = phase(&world, then);
    let reading = Reading {
        admission,
        queued_admission,
        reply,
        queued_reply,
        window,
        refusal,
        quiet,
    };
    (reading, limit, times)
}

/// The rows one point's binary search reads, at most, over a run of `limit` rows.
fn search(limit: usize) -> usize {
    (usize::BITS - limit.leading_zeros()) as usize + 1
}

fn within_law(r: &Reading, limit: usize) -> Result<(), String> {
    // An edit has one point here; `q` edits wait in the fold.
    let admission = |a: &Phase, posted: usize, q: usize| {
        [
            (a.updates == 1, "an admission updates the run once"),
            (
                a.probes <= search(limit + 64),
                "an admission reads one search",
            ),
            (
                a.copied <= 2 * limit + q + 1,
                "an admission copies the run once for the fold and once for the slot",
            ),
            (
                a.validated == 0 && a.diffed == 0,
                "an admission validates and diffs nothing",
            ),
            (a.moved.0 == 1 && a.moved.1 == 0, "one row enters"),
            (
                a.rows_keyed <= limit,
                "an admission keys at most the window",
            ),
            (a.nodes <= 8, "an admission visits one row's nodes"),
            (
                a.bindings <= 6 && a.rows_bound <= 1,
                "an admission binds one row",
            ),
            (
                a.posted == posted,
                "an admission posts only with none waiting",
            ),
            (a.head_uses == posted, "a head use per posting"),
            (
                a.reads == 0 && a.port_reads == 0,
                "an admission reads no port",
            ),
            (
                a.publications == 0,
                "an admission publishes in its own turn",
            ),
        ]
    };
    let reply = |a: &Phase, posted: usize| {
        [
            (
                a.updates == 0 && a.probes == 0 && a.copied == 0,
                "a reply reads no row",
            ),
            (
                a.validated == 0 && a.diffed == 0,
                "a reply validates and diffs nothing",
            ),
            (
                a.rows_keyed == 0 && a.rows_bound == 0,
                "a reply keys and binds no row",
            ),
            (a.reads == 1, "a reply demands its receipt's read"),
            (
                a.posted == posted && a.head_uses == posted,
                "a reply posts the next",
            ),
            (a.publications == 1, "a reply publishes its status once"),
        ]
    };
    let w = &r.window;
    let window = [
        (w.updates == 1, "a window updates the run once"),
        (w.port_reads == 1, "one window read"),
        (w.port_rows <= limit, "at most the limit read"),
        (
            w.validated == w.port_rows,
            "a window validates each key once",
        ),
        (w.diffed <= 2 * limit + 1, "a window diffs each row once"),
        (
            w.copied <= 4 * limit + 1,
            "a window copies the old base, the new base, the fold's run and the slot once each",
        ),
        (w.probes <= search(limit), "a window folds no waiting edit"),
        (
            w.moved.0 == 0 && w.moved.1 == 0,
            "a window's rows keep their objects",
        ),
        (
            w.rows_keyed == 0 && w.rows_bound == 0,
            "a window keys and binds no row",
        ),
        (w.publications == 1, "a window publishes once"),
    ];
    // Six edits wait and one committed edit stays in the fold when the next is refused.
    let f = &r.refusal;
    let refusal = [
        (f.updates == 1, "a refusal updates the run once"),
        (
            f.probes <= 7 * search(limit + 64),
            "a refusal folds each surviving point with one search",
        ),
        (
            f.copied <= 2 * limit + 2 * 7,
            "a refusal copies the base once for the fold and once for the slot",
        ),
        (
            f.validated == 0 && f.diffed == 0,
            "a refusal validates and diffs nothing",
        ),
        (f.rows_keyed <= limit, "a refusal keys at most the window"),
        (
            f.rows_bound <= 1,
            "a refusal binds at most the row that enters",
        ),
        (f.reads == 0 && f.port_reads == 0, "a refusal reads no port"),
        (f.publications == 1, "a refusal publishes once"),
    ];
    let checks = admission(&r.admission, 1, 0)
        .into_iter()
        .chain(admission(&r.queued_admission, 0, 7))
        .chain(reply(&r.reply, 0))
        .chain(reply(&r.queued_reply, 1))
        .chain(window)
        .chain(refusal)
        .chain([(r.quiet == (0, 0, 0), "nothing on a quiet frame")]);
    let failed: Vec<&str> = checks.filter(|(ok, _)| !ok).map(|(_, what)| what).collect();
    if failed.is_empty() {
        Ok(())
    } else {
        Err(format!("{failed:?} in {r:#?}"))
    }
}

#[test]
fn origin_queue_cost_is_bounded_and_equal_at_two_sizes() {
    for named in [true, false] {
        let mut readings = Vec::new();
        for rows in [1_000, 8_000] {
            let (reading, limit, times) = reading_of(rows, Worker::Faithful, named);
            println!("named {named}, {rows} rows: {reading:?}, limit {limit}, times {times:?}");
            assert_eq!(limit, 136);
            within_law(&reading, limit).unwrap();
            readings.push(reading);
        }
        assert_eq!(
            readings[0], readings[1],
            "the counts depend on the origin's size"
        );
    }
}

#[test]
fn the_cost_law_refuses_a_worker_that_reads_twice() {
    let (reading, limit, _) = reading(1_000, Worker::ReadsTwice);
    let refused = within_law(&reading, limit).unwrap_err();
    assert!(refused.contains("one window read"), "{refused}");
}

#[test]
fn the_cost_law_refuses_a_worker_that_reads_everything() {
    let (reading, limit, _) = reading(1_000, Worker::ReadsAll);
    let refused = within_law(&reading, limit).unwrap_err();
    assert!(refused.contains("at most the limit read"), "{refused}");
}

/// A fold that rescans every admitted edit per row reads the whole run for each of the
/// seven waiting edits at an admission (the fold's own law refuses that implementation in
/// `runner/src/runner/origin/fold_tests.rs`).
#[test]
fn the_cost_law_refuses_an_admission_that_rescans_the_fold() {
    let (mut reading, limit, _) = reading(1_000, Worker::Faithful);
    reading.queued_admission.probes += 8 * limit;
    let refused = within_law(&reading, limit).unwrap_err();
    assert!(
        refused.contains("an admission reads one search"),
        "{refused}"
    );
}

/// An admission that reads the port: one read demanded and performed in its turn.
#[test]
fn the_cost_law_refuses_an_admission_that_reads_the_port() {
    let (mut reading, limit, _) = reading(1_000, Worker::Faithful);
    reading.admission.reads += 1;
    reading.admission.port_reads += 1;
    let refused = within_law(&reading, limit).unwrap_err();
    assert!(refused.contains("an admission reads no port"), "{refused}");
}

/// A reply that republishes unchanged rows: the run folded again as new objects, so the
/// list keys and binds every row.
#[test]
fn the_cost_law_refuses_a_reply_that_republishes_unchanged_rows() {
    let (mut reading, limit, _) = reading(1_000, Worker::Faithful);
    reading.reply.updates += 1;
    reading.reply.rows_keyed += limit;
    reading.reply.rows_bound += limit;
    reading.reply.bindings += 6 * limit;
    let refused = within_law(&reading, limit).unwrap_err();
    assert!(
        refused.contains("a reply keys and binds no row"),
        "{refused}"
    );
}
