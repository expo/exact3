//! The worker's counted work (W10) at 1,000 and 8,000 rows on both stores, and a store
//! that is never left idle.
//!
//! Workload: a store of `n` rows; per turn one edit of one point, one window read of
//! e = 136 rows, an idle period, a quiet period and a relaunch. The bound, per kind and
//! independent of `n`, counts store calls by kind at the store interface, the owner's
//! wakes, channel sends (posts and reports) and answers pumped.

use crate::cost_tests::{filled, row, HOURLY, SIZES};
use crate::tests::*;
use crate::worker_tests::*;
use crate::worker_tests::{edit, read};
use crate::*;
use exact_collection_door::{CollectionReply, OperationId, OriginHead, Write};
use std::time::{Duration, Instant};

/// What one turn cost: store calls, wakes, sends and answers pumped.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Turn {
    store: Counts,
    wakes: u64,
    sends: u64,
    answers: u64,
}

#[derive(Debug, PartialEq, Eq)]
struct Law {
    relaunch: Turn,
    edit: Turn,
    idle: Counts,
    read: Turn,
    quiet: Turn,
}

/// The owner's counters and the directory's, before a turn.
struct Mark {
    store: Counts,
    wakes: u64,
    sends: u64,
    log: usize,
}

fn mark<B: Backing>(dir: &Dir<B>, owner: Option<&Owner>) -> Mark {
    let (wakes, sends) = owner.map_or((0, 0), |o| {
        (
            o.signal.wakes(),
            o.posts + o.sent.load(std::sync::atomic::Ordering::Relaxed),
        )
    });
    Mark {
        store: dir.counts(),
        wakes,
        sends,
        log: dir.log().len(),
    }
}

fn turn<B: Backing>(dir: &Dir<B>, owner: &Owner, before: &Mark, answers: u64) -> Turn {
    let after = mark(dir, Some(owner));
    Turn {
        store: after.store - before.store,
        wakes: after.wakes - before.wakes,
        sends: after.sends - before.sends,
        answers,
    }
}

fn law_at<B: Backing>(size: usize, twice: bool, mutation: Mutation) -> Result<Law, String> {
    let (_root, path) = directory();
    let dir = Dir::<B>::default();
    let notes = partition(&envelope(NOTES));
    // The store's first launch creates it; the fill then writes as that writer.
    drop(Writer::<_, ()>::launch(dir.clone(), &path, notes).map_err(|e| e.to_string())?);
    filled(&dir, &path, notes, size);
    dir.mutate(mutation);
    let started = Instant::now();
    let before = mark(&dir, None);
    let mut owner = Owner::new(&dir, &path, Seed::None).map_err(|e| e.to_string())?;
    let head = owner.opened()?;
    let relaunch = turn(&dir, &owner, &before, 1);
    owner
        .twice
        .store(twice, std::sync::atomic::Ordering::Release);
    let relaunched = started.elapsed();
    let started = Instant::now();
    let before = mark(&dir, Some(&owner));
    let point = vec![Write::Put(row(size / 2, "changed"))];
    let reply = owner.run(1, edit(head, owner.epoch, 1, point))?;
    committed(&reply).ok_or(format!("the edit: {reply:?}"))?;
    let mut edit = turn(&dir, &owner, &before, 1);
    let edited = started.elapsed();
    // The idle period is every call after the edit's commit.
    let log = dir.log();
    let tail = &log[before.log..][log[before.log..].rfind('c').map_or(0, |at| at + 1)..];
    let idle = Counts {
        maintains: tail.matches('m').count(),
        ..Counts::default()
    };
    edit.store.maintains -= idle.maintains;
    let started = Instant::now();
    let before = mark(&dir, Some(&owner));
    let CollectionReply::Read(Ok(window)) = owner.run(2, read(136))? else {
        return Err("the window was not read".into());
    };
    let read = turn(&dir, &owner, &before, 1);
    let windowed = started.elapsed();
    if window.rows.len() != 136 {
        return Err(format!("the window holds {} rows", window.rows.len()));
    }
    let before = mark(&dir, Some(&owner));
    owner.signal.after(before.wakes, Duration::from_millis(100));
    let pumped = owner.pump().len() as u64;
    let quiet = turn(&dir, &owner, &before, pumped);
    println!("{size} rows: relaunch {relaunched:?}, edit {edited:?}, read {windowed:?}");
    Ok(Law {
        relaunch,
        edit,
        idle,
        read,
        quiet,
    })
}

/// The bound, stated before it was read, and the same counts at both sizes. Every
/// violation is reported.
fn law<B: Backing>(sizes: [usize; 2], twice: bool, mutation: Mutation) -> Result<(), Vec<String>> {
    let none = Counts::default();
    let one = |store| Turn {
        store,
        wakes: 1,
        sends: 2,
        answers: 1,
    };
    // A relaunch: the take of the next epoch, the durability question, the open's
    // metadata gather and the slice a new engine owes, and one more on a store whose open
    // recovered its log; the launch report and the open's answer each wake once.
    let relaunch = Turn {
        store: Counts {
            nexts: 1,
            durables: 1,
            gathers: 1,
            gathered: 3,
            maintains: 1 + usize::from(B::RECOVERS_AT_OPEN),
            ..none
        },
        wakes: 2,
        sends: 3,
        answers: 1,
    };
    // One point: one head get, one gather of at most 1 + 2k keys, one strict commit;
    // the idle period after it, one slice.
    let edit = one(Counts {
        gets: 1,
        gathers: 1,
        gathered: 2,
        strict: 1,
        ..none
    });
    let idle = Counts {
        maintains: 1,
        ..none
    };
    // A window of e = 136 entering rows: one head get, two seeks, 2e entries.
    let read = one(Counts {
        gets: 1,
        ranges: 2,
        entries: 2 * 136,
        ..none
    });
    let expected = Law {
        relaunch,
        edit,
        idle,
        read,
        quiet: Turn::default(),
    };
    let mut failures = Vec::new();
    let mut laws = Vec::new();
    for size in sizes {
        match law_at::<B>(size, twice, mutation) {
            Ok(law) => {
                let Law {
                    relaunch,
                    edit,
                    idle,
                    read,
                    quiet,
                } = &law;
                let rows = [
                    ("relaunch", *relaunch == expected.relaunch),
                    ("edit", *edit == expected.edit),
                    ("idle period", *idle == expected.idle),
                    ("read", *read == expected.read),
                    ("quiet period", *quiet == expected.quiet),
                ];
                for (what, holds) in rows {
                    if !holds {
                        failures.push(format!("{size}: the {what} is off its bound: {law:?}"));
                    }
                }
                laws.push(law);
            }
            Err(why) => failures.push(format!("{size}: {why}")),
        }
    }
    if let [small, large] = &laws[..] {
        if small != large {
            failures.push(format!("the work grows with the rows: {small:?} {large:?}"));
        }
    }
    failures.is_empty().then_some(()).ok_or(failures)
}

#[test]
fn the_workers_work_is_bounded_and_equal_at_200_and_1600_rows() {
    law::<Lite>(SIZES, false, Mutation::None).unwrap();
    law::<Native>(SIZES, false, Mutation::None).unwrap();
}

/// Over fifty strict commits and 1 MB on a real store: hourly (`partition-writer-hourly`).
#[test]
#[ignore = "an 8,000-row fill on a real store: hourly"]
fn the_workers_work_is_bounded_and_equal_at_1000_and_8000_rows() {
    law::<Lite>(HOURLY, false, Mutation::None).unwrap();
    law::<Native>(HOURLY, false, Mutation::None).unwrap();
}

/// The mutation: a store whose commit reads the whole collection back.
#[test]
fn seeded_a_worker_whose_edit_reads_every_row() {
    let failures = law::<Lite>(SIZES, false, Mutation::ReadsAll).unwrap_err();
    for size in SIZES {
        let edit = format!("{size}: the edit is off its bound");
        assert!(
            failures.iter().any(|f| f.starts_with(&edit)),
            "{failures:?}"
        );
    }
    assert!(failures
        .last()
        .unwrap()
        .starts_with("the work grows with the rows"));
}

#[test]
fn seeded_a_worker_that_answers_twice() {
    let failures = law::<Lite>(SIZES, true, Mutation::None).unwrap_err();
    let twice = "200: capability 1 was answered twice";
    assert_eq!(failures.first().map(String::as_str), Some(twice));
}

/// Rule 1. 200 edits on SQLite's default handle, each posted as soon as the last is
/// answered, so the writer never steps idle between edits: a slice in the log follows
/// only a commit refused busy (`b`), as that edit's tending. Every edit saves. The
/// store's calls over the run, and its log's size at the end.
fn untended(seed: Seed) -> Result<(Counts, u64), String> {
    let (_root, path) = directory();
    let dir = <Dir>::default();
    let notes = partition(&envelope(NOTES));
    let mut writer = seeded(dir.clone(), &path, notes, seed).map_err(|e| e.to_string())?;
    let epoch = writer.epoch();
    writer
        .post(Posted::Origin(CollectionWork {
            capability: 0,
            op: open(),
        }))
        .unwrap();
    let head = match answer(&mut writer) {
        Some(Answer::Origin {
            reply: CollectionReply::Opened(Ok(head)),
            ..
        }) => head,
        other => return Err(format!("the origin did not open: {other:?}")),
    };
    let shape = shape();
    let op = |n: u64| {
        let at = OriginHead {
            seq: head.seq + n - 1,
            last_op: (n > 1).then_some(OperationId {
                epoch,
                counter: n - 1,
            }),
        };
        edit(at, epoch, n, vec![put(shape, &format!("k{n:04}"), "note")])
    };
    let before = dir.counts();
    let from = dir.log().len();
    for n in 1..=200u64 {
        let work = Posted::Origin(CollectionWork {
            capability: n as u32,
            op: op(n),
        });
        writer.post(work).map_err(|e| e.why.to_string())?;
        match answer(&mut writer) {
            Some(Answer::Origin { capability, reply }) if committed(&reply).is_some() => {
                ensure(capability as u64 == n, "an edit was answered out of order")?
            }
            other => return Err(format!("edit {n} was not saved: {other:?}")),
        }
    }
    let log = dir.log()[from..].to_owned();
    let mut tending = false;
    for (at, call) in log.char_indices() {
        match call {
            'b' => tending = true,
            'c' => tending = false,
            'm' if !tending => return Err(format!("an idle slice ran between edits at {at}")),
            _ => {}
        }
    }
    let spent = dir.counts() - before;
    let wal = std::fs::metadata(path.join("store.sqlite-wal")).map_or(0, |m| m.len());
    drop(writer);
    Ok((spent, wal))
}

/// Over fifty strict commits on a real store: hourly (`partition-writer-hourly`).
#[test]
#[ignore = "200 strict commits on a real store: hourly"]
fn an_untended_store_saves_every_edit() {
    let (spent, log) = untended(Seed::None).unwrap();
    println!("200 edits: {spent:?}; the log holds {log} bytes after the last");
    assert!(spent.strict > 200, "no commit was refused busy: {spent:?}");
}

#[test]
#[ignore = "200 strict commits on a real store: hourly"]
fn seeded_an_untended_store_without_the_retry() {
    let refused = untended(Seed::NoRetry).unwrap_err();
    assert!(
        refused.contains("was not saved") && refused.contains("RetryWhenAvailable"),
        "{refused}"
    );
}
