//! Cuts inside a job whose appends span calls (LLP 1172.026.004.002.003 §9, C6). Calls
//! end at 1 KiB here, as the explorers scale seal and part size, so a flush, a merge and
//! a relocation each append over at least three calls: files are appended past their
//! published ends across calls, a sync call is done and its root call not, and a holder
//! is discarded after a definite `Full`. The cut explorer judges every image of every
//! call (the readers instrument judges the same history, `readers_tests`): the reader
//! finds the acknowledged prefix and a restart from it counts each tail dead at its
//! physical length, recovers the rows and rests with no file its root does not name.
use super::cuts_tests::{explore, Base};
use super::explore_tests::Defect;
use super::*;
use exact_store_api::Operation;
use exact_store_faults::NativeOp;
use exact_store_web::native::runs::Seed;
use std::collections::BTreeSet;

/// The most one call appends in this history.
pub(super) const CALL: u64 = 1 << 10;

/// One call of the history.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Call {
    /// A strict commit of the next row.
    Commit,
    /// Maintenance calls until one reports nothing owed.
    Rest,
    /// Maintenance calls until a job holds appends it made in a call, then one with no
    /// free space, on a host whose failed run write is definite: it discards the holder.
    Full,
}

/// Twenty commits of five keys in four key families, each followed by maintenance to rest,
/// but the ninth's flush, which a call refused for space discards after its first append
/// call and the next rest makes again.
pub(super) fn history() -> Vec<Call> {
    use Call::*;
    (1..=20)
        .flat_map(|n| match n {
            9 => vec![Commit, Full, Rest],
            _ => vec![Commit, Rest],
        })
        .collect()
}

/// Commit `n`'s key: five keys, rewritten four times, across the four families.
pub(super) fn key(n: usize) -> u8 {
    [1, 6, 11, 16, 21][(n - 1) % 5]
}

/// Commit `n`'s value: every odd commit's 6,000 bytes, kept apart and relocated once dead;
/// every even commit's 1,500 bytes in its part.
pub(super) fn value(n: usize) -> Vec<u8> {
    vec![n as u8; if n % 2 == 1 { 6_000 } else { 1_500 }]
}

/// The history's host: a small level size, seal and part size, four families, calls of 1
/// KiB, and a failed run write answered `Full`.
pub(super) fn host() -> NativeDirectory {
    let options = Options {
        freeze_bytes: 1,
        level_bytes: 200,
        level_ratio: std::num::NonZeroU64::new(2).unwrap(),
        ..Default::default()
    };
    let starts = [6u8, 11, 16].map(|n| vec![n]).to_vec();
    let limits = exact_store_web::native::parts::Limits {
        cap: 1 << 10,
        floor: 256,
    };
    let host = NativeDirectory::new(explore_tests::PARTITION, options)
        .with_seal(32 << 10)
        .with_families(starts)
        .with_parts(limits, 0)
        .with_calls(CALL);
    host.medium.borrow_mut().defect = Defect::RunWriteAbsorbed;
    host
}

/// What one engine call did, by the counts it moved.
#[derive(Clone, Copy, Default)]
pub(super) struct Did {
    appended: bool,
    synced: bool,
    rooted: bool,
    discarded: bool,
    /// Whether the job the call began first used a staged spare.
    first_used: bool,
}

fn events(h: &Handle) -> Vec<NativeOp> {
    let Disk::Two(v) = &h.disk else {
        unreachable!()
    };
    v.borrow().names.events.take()
}

/// One maintenance call: what it did, and its answer.
fn one(h: &mut Handle) -> (Did, Result<bool, Refusal>) {
    let before = h.layout_counts();
    let answer = h.maintain();
    let after = h.layout_counts();
    let did = Did {
        appended: after.steps[0] > before.steps[0],
        synced: after.steps[1] > before.steps[1],
        rooted: after.steps[2] > before.steps[2],
        discarded: after.discarded > before.discarded,
        first_used: after.first_uses > before.first_uses,
    };
    (did, answer)
}

/// The `Full` call: maintenance calls until a job holds appends it made in a call, then
/// calls without free space until one is refused and discards the holder; appends within
/// units the medium has charged need no space. `each` sees every call and what it did.
pub(super) fn refuse(
    h: &mut Handle,
    host: &NativeDirectory,
    mut each: impl FnMut(&Handle, Did),
) -> Result<(), String> {
    loop {
        let (did, answer) = one(h);
        answer.map_err(|e| format!("a maintenance call refused: {e:?}"))?;
        each(h, did);
        if did.appended && h.layout_counts().holds == 1 {
            break;
        }
    }
    loop {
        host.medium.borrow_mut().free = Some(0);
        let (did, answer) = one(h);
        host.medium.borrow_mut().free = None;
        let counts = h.layout_counts();
        match answer {
            Ok(_) if counts.holds == 1 => each(h, did),
            Err(Refusal::Full) if did.discarded && counts.holds == 0 => {
                each(h, did);
                return Ok(());
            }
            other => {
                return Err(format!(
                    "a call without space answered {other:?}; {} holding, {} discarded",
                    counts.holds, counts.discarded
                ))
            }
        }
    }
}

/// Where cuts fell, carried across the history's calls.
#[derive(Default, Debug)]
struct Places {
    /// The current holder's append calls so far, its number, and whether the last call
    /// appended or synced.
    appends: u64,
    holder: u64,
    last: Option<&'static str>,
    /// The holder whose append last preceded a cut, until a root.
    after: Option<u64>,
    discarded: BTreeSet<u64>,
    by_holder: BTreeMap<u64, usize>,
    /// The holders whose job first used a staged spare.
    first_used: BTreeSet<u64>,
    /// Cuts at the start of an append call after the holder's first, of the sync call
    /// after an append call, and of the root call after a sync call.
    across: usize,
    before_sync: usize,
    before_root: usize,
}

impl Places {
    fn cut(&mut self, did: Did, k: usize, images: usize) {
        let first = k == 0;
        if first && did.appended && self.appends > 0 {
            self.across += images;
        }
        if first && did.synced && !did.appended && self.last == Some("append") {
            self.before_sync += images;
        }
        if first && did.rooted && !did.synced && self.last == Some("sync") {
            self.before_root += images;
        }
        if let Some(h) = self.after {
            *self.by_holder.entry(h).or_default() += images;
        }
    }
    fn begin(&mut self, did: Did) {
        if did.appended && self.appends == 0 {
            self.holder += 1;
            if did.first_used {
                self.first_used.insert(self.holder);
            }
        }
    }
    fn stepped(&mut self, did: Did) {
        if did.appended && !did.synced && !did.rooted {
            self.after = Some(self.holder);
        }
    }
    fn end(&mut self, did: Did) {
        self.last = None;
        if did.appended {
            (self.appends, self.last) = (self.appends + 1, Some("append"));
        }
        if did.synced {
            self.last = Some("sync");
        }
        if did.rooted {
            (self.appends, self.after, self.last) = (0, None, None);
        }
        if did.discarded {
            self.discarded.insert(self.holder);
            self.appends = 0;
        }
    }
    fn in_discarded(&self) -> usize {
        (self.discarded.iter())
            .filter_map(|h| self.by_holder.get(h))
            .sum()
    }
    /// `refusal`, placed: the call after commit `n`, and the holder a cut is inside.
    fn at(&self, refusal: String, n: usize, call: Call) -> String {
        let holder = self
            .after
            .map_or("no holder".into(), |h| format!("holder {h}"));
        format!("{refusal}, in a {call:?} call after commit {n}, inside {holder}")
    }
    /// Images cut inside a discarded holder that first used a staged spare.
    fn in_discarded_spare(&self) -> usize {
        (self.discarded.intersection(&self.first_used))
            .filter_map(|h| self.by_holder.get(h))
            .sum()
    }
}

/// The cut explorer over the history under `seed`, with `defect` seeded in each restart's
/// open: every image of every call's cuts, with `early` the seeded mutation of the order
/// calls reach the model: each sync call's barriers after the root call that follows it.
/// Answers its counts.
pub(super) fn held_cuts(seed: Seed, defect: Defect, early: bool) -> Result<String, String> {
    let root = tempfile::tempdir().unwrap();
    let host = host().with_seed(seed);
    let mut h = host.create(root.path(), 11, 1).unwrap();
    while h.maintain().map_err(|e| format!("{e:?}"))? {}
    let (mut images, mut seen, mut places, mut n) = (0, BTreeSet::new(), Places::default(), 0);
    let started = std::time::Instant::now();
    for call in history() {
        let base = Base::take(root.path().to_owned());
        events(&h);
        let mut calls = Vec::new();
        match call {
            Call::Commit => {
                n += 1;
                let row = Operation::Put(vec![key(n)], value(n));
                h.commit(&Batch::new([row]).unwrap(), Durability::Strict)
                    .unwrap();
                calls.push((events(&h), Did::default()));
            }
            Call::Full => refuse(&mut h, &host, |h, did| calls.push((events(h), did)))?,
            Call::Rest => loop {
                let (did, answer) = one(&mut h);
                let more = answer.map_err(|e| format!("a maintenance call refused: {e:?}"))?;
                calls.push((events(&h), did));
                if !more {
                    break;
                }
            },
        }
        if early {
            for i in 1..calls.len() {
                if calls[i - 1].1.synced && !calls[i - 1].1.rooted && calls[i].1.rooted {
                    let syncs = std::mem::take(&mut calls[i - 1].0);
                    calls[i].0.extend(syncs);
                }
            }
        }
        let lo = if call == Call::Commit { n - 1 } else { n };
        let mut m = base.model();
        for (ops, did) in &calls {
            places.begin(*did);
            for (k, op) in ops.iter().filter(|op| op.changes()).enumerate() {
                let count = explore(
                    &m,
                    root.path(),
                    lo..=n,
                    &mut seen,
                    (key, value),
                    seed,
                    defect,
                )
                .map_err(|e| places.at(e, n, call))?;
                places.cut(*did, k, count);
                images += count;
                m.step(op);
                places.stepped(*did);
            }
            places.end(*did);
        }
        images += explore(
            &m,
            root.path(),
            n..=n,
            &mut seen,
            (key, value),
            seed,
            defect,
        )
        .map_err(|e| places.at(e, n, call))?;
    }
    let c = h.layout_counts();
    let reading = format!(
        "{images} images, {} restarts; append calls a job at most by kind (flush, merge, cleaning, relocation) {:?}; calls {:?}; {} holders discarded; images cut at an append call after the first {}, between an append call and the sync call {}, between the sync and the root {}, inside a discarded holder {} ({} of them one that first used a staged spare); {:?}",
        seen.len(),
        c.spans,
        c.steps,
        c.discarded,
        places.across,
        places.before_sync,
        places.before_root,
        places.in_discarded(),
        places.in_discarded_spare(),
        started.elapsed()
    );
    let spans = [c.spans[0], c.spans[1], c.spans[3]];
    if spans.iter().any(|&s| s < 3) {
        return Err(format!(
            "{reading}: a flush, merge or relocation appended in under three calls"
        ));
    }
    let places = [
        places.across,
        places.before_sync,
        places.before_root,
        places.in_discarded(),
        places.in_discarded_spare(),
    ];
    if places.contains(&0) || c.discarded == 0 {
        return Err(format!("{reading}: a place has no cut"));
    }
    Ok(reading)
}

#[test]
#[ignore = "every cut of twenty commits whose jobs append over calls, hourly"]
fn every_cut_inside_a_job_appended_across_calls_keeps_each_acknowledged_row() {
    println!("{}", held_cuts(Seed::None, Defect::None, false).unwrap());
}

#[test]
#[ignore = "every cut of twenty commits whose jobs append over calls, hourly"]
fn seeded_root_before_its_sync_calls_barriers_is_refused() {
    let refusal = held_cuts(Seed::None, Defect::None, true).unwrap_err();
    assert!(refusal.contains("the reader"), "{refusal}");
    println!("root before its sync call's barriers: {refusal}");
}

#[test]
#[ignore = "every cut of twenty commits whose jobs append over calls, hourly"]
fn seeded_root_naming_a_discarded_holders_unsynced_tails_is_refused() {
    let refusal = held_cuts(Seed::UnsyncedTails, Defect::None, false).unwrap_err();
    assert!(refusal.contains("invalid data"), "{refusal}");
    println!("seed UnsyncedTails: {refusal}");
}

/// A restart whose open certifies a root over a frozen log that the newer valid head named
/// while it was live, inside this history's jobs, names that log to its chain's end; the
/// seeded certification that names it to that head's end writes a head the reader in
/// another process refuses.
#[test]
#[ignore = "every cut of twenty commits whose jobs append over calls, hourly"]
fn seeded_certification_short_of_a_frozen_logs_chain_is_refused() {
    let refusal = held_cuts(Seed::None, Defect::FrozenAtHeadEnd, false).unwrap_err();
    assert!(refusal.contains("reader in another process"), "{refusal}");
    println!("certification short of the frozen log: {refusal}");
}
