#![forbid(unsafe_code)]

use exact_store_api::{
    Batch, Bound, Durability, Epoch, Operation, Range, Refusal, Store, StoreDirectory, Value,
    MAX_BATCH_BYTES, MAX_KEY_BYTES, RESERVED_PREFIX,
};
use exact_store_memory::Directories;
use generate::{Generator, Step};
#[path = "../tests/named/mod.rs"]
mod answers;
mod generate;
#[path = "../tests/next/checks.rs"]
pub mod next;

pub use answers::{named_answers, same_epoch_answers};

use std::fmt::{self, Debug};
use std::path::Path;

#[derive(Debug)]
pub struct Difference {
    pub seed: u64,
    pub step: usize,
    pub operation: &'static str,
    pub detail: String,
}

impl fmt::Display for Difference {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "seed {} step {} ({}): {}",
            self.seed, self.step, self.operation, self.detail
        )
    }
}

pub fn drive(
    factory: &impl StoreDirectory,
    dir: &Path,
    seed: u64,
    steps: usize,
) -> Result<(), Difference> {
    drive_with_batch(factory, dir, seed, steps, true, Batch::new)
}

/// Runs a two-handle read check. The adapter performs a batched read and commits
/// the supplied change on the writer after observing the first lookup.
pub fn drive_interleaved_many<R: Store, W: Store>(
    reader: &mut R,
    writer: W,
    read: impl FnOnce(&mut R, &[&[u8]], W, Batch) -> Result<Vec<Option<Value>>, Refusal>,
) -> Result<(), Difference> {
    let check = Check { seed: 0, step: 0 };
    let batch = |a, b| {
        Batch::new([
            Operation::Put(vec![1], vec![a]),
            Operation::Put(vec![2], vec![b]),
        ])
    };
    let before = check.accept("batch", batch(11, 12))?;
    let after = check.accept("batch", batch(41, 42))?;
    check.accept(
        "write before read",
        reader.commit(&before, Durability::Strict),
    )?;
    let keys: [&[u8]; 3] = [&[1], &[2], &[1]];
    let found = check.accept("snapshot read", read(reader, &keys, writer, after))?;
    check.equal(
        "after interleaved write",
        Ok(vec![Some(vec![41]), Some(vec![42]), Some(vec![41])]),
        reader.get_many(&keys),
    )?;
    check.equal(
        "interleaved get_many",
        vec![Some(vec![11]), Some(vec![12]), Some(vec![11])],
        found,
    )
}

fn drive_with_batch(
    factory: &impl StoreDirectory,
    dir: &Path,
    seed: u64,
    steps: usize,
    scripted: bool,
    build: impl Fn(Vec<Operation>) -> Result<Batch, Refusal>,
) -> Result<(), Difference> {
    let reference = Directories::default();
    let mut check = Check { seed, step: 0 };
    let mut epoch = 42;
    let mut expected = check.accept("reference open", reference.open(dir, epoch))?;
    let mut found = check.accept("open", factory.open(dir, epoch))?;
    let mut generator = Generator::new(seed);
    let mut visitor_reads = 0;
    let mut takeovers = 0;
    for step in 0..steps {
        check.step = step;
        match generator.next(step) {
            Step::Commit(ops, durability) => {
                let want = check.accept("reference batch", Batch::new(ops.clone()))?;
                let have = check.accept("batch", build(ops))?;
                check.accept("reference commit", expected.commit(&want, durability))?;
                check.accept("commit", found.commit(&have, durability))?;
            }
            Step::Get(key) => check.answers("get", expected.get(key), found.get(key))?,
            Step::Many(keys) => {
                check.answers("get_many", expected.get_many(&keys), found.get_many(&keys))?
            }
            Step::Range(range, visit_limit) => {
                let want = range_read(&expected, range, visit_limit);
                visitor_reads += want.as_ref().map_or(0, |answers| answers.len());
                check.answers(
                    "range with reads",
                    want,
                    range_read(&found, range, visit_limit),
                )?;
            }
            Step::Maintain => {
                check.maintain(&mut expected)?;
                check.maintain(&mut found)?;
            }
            Step::Space => {
                check.space(&expected)?;
                check.space(&found)?;
            }
            Step::Takeover(operations) => {
                let recorded = epoch + 1;
                let mut actual = check.accept("new writer", factory.open(dir, recorded))?;
                let mut model =
                    check.accept("reference new writer", reference.open(dir, recorded))?;
                let stale = check.accept("stale batch", build(operations))?;
                let refusal = Refusal::Superseded {
                    requested: epoch,
                    recorded,
                };
                check.equal(
                    "reference stale commit",
                    Err(refusal.clone()),
                    expected.commit(&stale, Durability::Strict),
                )?;
                check.equal(
                    "superseded commit",
                    Err(refusal.clone()),
                    found.commit(&stale, Durability::Strict),
                )?;
                check.equal(
                    "repeated superseded commit",
                    Err(refusal),
                    found.commit(&stale, Durability::Strict),
                )?;
                let keys: Vec<_> = stale.entries().map(|(key, _)| key).collect();
                check.answers(
                    "after refused commit",
                    model.get_many(&keys),
                    actual.get_many(&keys),
                )?;
                if takeovers == 0 {
                    check.stale_reads(&found, &mut actual, &mut model, &keys, &stale)?;
                }
                check.accept("close stale writer", factory.close(found))?;
                check.accept("close reference writer", reference.close(expected))?;
                found = actual;
                expected = model;
                epoch = recorded;
                takeovers += 1;
            }
        }
    }
    check.equal("accepted writer takeovers", steps / 64, takeovers)?;
    check.equal("accepted visitor reads", true, visitor_reads >= steps / 16)?;
    if !scripted {
        return check.accept("close", factory.close(found));
    }

    check.step = steps;
    for (operation, refusal) in [
        (
            Operation::Delete(Vec::new()),
            Refusal::KeyOutOfBounds { bytes: 0 },
        ),
        (
            Operation::Delete(vec![0; MAX_KEY_BYTES + 1]),
            Refusal::KeyOutOfBounds {
                bytes: MAX_KEY_BYTES + 1,
            },
        ),
        (
            Operation::Delete(RESERVED_PREFIX.to_vec()),
            Refusal::ReservedKey,
        ),
        (
            Operation::Put(vec![0], vec![0; MAX_BATCH_BYTES - 6]),
            Refusal::BatchOutOfBounds,
        ),
    ] {
        check.equal("invalid batch", Err(refusal), build(vec![operation]))?;
    }
    let invalid = Err(Refusal::KeyOutOfBounds { bytes: 0 });
    check.equal("invalid get", invalid.clone(), found.get(&[]))?;
    check.equal(
        "invalid get_many",
        invalid.map(|value| vec![value]),
        found.get_many(&[&[0], &[]]),
    )?;
    let invalid_range = Range {
        lo: Bound::Unbounded,
        hi: Bound::Excluded(&[]),
        ..ALL
    };
    check.equal(
        "invalid range",
        Err(Refusal::KeyOutOfBounds { bytes: 0 }),
        rows(&found, invalid_range, usize::MAX),
    )?;

    check.step = check.step.saturating_add(1);
    check.answers(
        "before close",
        rows(&expected, ALL, usize::MAX),
        rows(&found, ALL, usize::MAX),
    )?;
    check.accept("close", factory.close(found))?;
    check.accept("reference close", reference.close(expected))?;
    let found = check.accept("reopen", factory.open(dir, epoch))?;
    let expected = check.accept("reference reopen", reference.open(dir, epoch))?;
    let live = check.accept("reference after reopen", rows(&expected, ALL, usize::MAX))?;
    check.equal(
        "after reopen",
        &live,
        &check.accept("range after reopen", rows(&found, ALL, usize::MAX))?,
    )?;
    let mut probes: Vec<_> = live.iter().rev().map(|(key, _)| key.as_slice()).collect();
    probes.push(&[11]);
    for key in &probes {
        check.answers("get after reopen", expected.get(key), found.get(key))?;
    }
    check.answers(
        "get_many after reopen",
        expected.get_many(&probes),
        found.get_many(&probes),
    )?;
    check.space(&expected)?;
    check.space(&found)?;

    check.step = check.step.saturating_add(1);
    let recorded = Epoch::MAX;
    let current = check.accept("open maximal epoch", factory.open(dir, recorded))?;
    let older = epoch - 1;
    check.equal(
        "lower epoch open",
        Some(Refusal::Superseded {
            requested: older,
            recorded,
        }),
        factory.open(dir, older).err(),
    )?;
    check.accept("close previous writer", factory.close(found))?;
    check.accept("close current writer", factory.close(current))?;

    check.step = check.step.saturating_add(1);
    check.accept("destroy", factory.destroy(dir))?;
    let empty = check.accept("open after destroy", factory.open(dir, 0))?;
    let entries = check.accept("read after destroy", rows(&empty, ALL, usize::MAX))?;
    check.equal("destroy empties store", Vec::new(), entries)?;
    check.equal("get after destroy", Ok(None), empty.get(&[0]))?;
    check.space(&empty)?;
    check.accept("close after destroy", factory.close(empty))
}

const ALL: Range<'static> = Range {
    lo: Bound::Unbounded,
    hi: Bound::Unbounded,
    limit: usize::MAX,
    reverse: false,
};

type Rows = Vec<(Vec<u8>, Vec<u8>)>;

fn rows(store: &impl Store, range: Range<'_>, visit_limit: usize) -> Result<Rows, Refusal> {
    let mut rows = Vec::new();
    store.range(range, &mut |key, value| {
        rows.push((key.to_vec(), value.to_vec()));
        rows.len() < visit_limit
    })?;
    Ok(rows)
}

type VisitorReads = Vec<(Vec<u8>, Vec<u8>, Vec<Option<Vec<u8>>>)>;

fn range_read(store: &impl Store, range: Range<'_>, limit: usize) -> Result<VisitorReads, Refusal> {
    let mut seen = Vec::new();
    let mut answers = Vec::new();
    store.range(range, &mut |key, value| {
        seen.push(key.to_vec());
        let keys: Vec<_> = seen.iter().map(Vec::as_slice).collect();
        let read = store.get_many(&keys);
        let keep_going = read.is_ok() && answers.len() + 1 < limit;
        answers.push(read.map(|values| (key.to_vec(), value.to_vec(), values)));
        keep_going
    })?;
    answers.into_iter().collect()
}

struct Check {
    seed: u64,
    step: usize,
}

impl Check {
    fn stale_reads(
        &self,
        stale: &impl Store,
        current: &mut impl Store,
        model: &mut impl Store,
        keys: &[&[u8]],
        batch: &Batch,
    ) -> Result<(), Difference> {
        let before = self.accept("read before successor commit", model.get_many(keys))?;
        self.accept(
            "reference successor commit",
            model.commit(batch, Durability::Strict),
        )?;
        self.accept(
            "successor commit",
            current.commit(batch, Durability::Strict),
        )?;
        let after = self.accept("reference successor read", model.get_many(keys))?;
        self.equal("successor changes the probe keys", true, before != after)?;
        let found = self.accept("stale get_many", stale.get_many(keys))?;
        let sees_latest = found == after;
        self.equal(
            "stale read sees one committed state",
            true,
            found == before || sees_latest,
        )?;
        for (key, value) in keys.iter().zip(&found) {
            self.equal("stale get", Ok(value.clone()), stale.get(key))?;
        }
        let range = Range {
            lo: Bound::Included(keys[0]),
            hi: Bound::Included(keys[1]),
            ..ALL
        };
        let wanted = keys
            .iter()
            .zip(found)
            .filter_map(|(key, value)| value.map(|value| (key.to_vec(), value)))
            .collect();
        self.equal("stale range", Ok(wanted), rows(stale, range, usize::MAX))?;
        if self.seed == 0 {
            let view = if sees_latest { "live" } else { "retained" };
            println!("stale get, get_many and range see the {view} committed state");
        }
        Ok(())
    }

    fn maintain(&self, store: &mut impl Store) -> Result<(), Difference> {
        // A flush is five calls under a slice that holds its run: the freeze, the slice,
        // the run's flush, the publication and the take-back. A store that joins runs
        // may owe one merge behind it, five more.
        const SLICES: usize = 10;
        let mut before = self
            .accept("space before maintenance", store.space())?
            .reclaimable;
        for _ in 0..SLICES {
            let owed = self.accept("maintain", store.maintain())?;
            let after = self
                .accept("space after maintenance", store.space())?
                .reclaimable;
            self.equal("maintenance reclaimable", true, after <= before)?;
            if !owed {
                return Ok(());
            }
            before = after;
        }
        Err(self.difference(
            "maintenance settles",
            format!("work still owed after {SLICES} slices"),
        ))
    }

    fn space(&self, store: &impl Store) -> Result<(), Difference> {
        let space = self.accept("space", store.space())?;
        self.equal(
            "reclaimable fits disk",
            true,
            space.reclaimable <= space.disk,
        )
    }

    fn accept<T>(
        &self,
        operation: &'static str,
        answer: Result<T, Refusal>,
    ) -> Result<T, Difference> {
        answer.map_err(|error| self.difference(operation, error.to_string()))
    }

    fn answers<T: Debug + Eq>(
        &self,
        operation: &'static str,
        expected: Result<T, Refusal>,
        found: Result<T, Refusal>,
    ) -> Result<(), Difference> {
        self.equal(
            operation,
            self.accept("reference read", expected)?,
            self.accept(operation, found)?,
        )
    }

    fn equal<T: Debug + Eq>(
        &self,
        operation: &'static str,
        expected: T,
        found: T,
    ) -> Result<(), Difference> {
        if expected == found {
            return Ok(());
        }
        Err(self.difference(
            operation,
            format!("expected {}, found {}", preview(&expected), preview(&found)),
        ))
    }

    fn difference(&self, operation: &'static str, detail: String) -> Difference {
        Difference {
            seed: self.seed,
            step: self.step,
            operation,
            detail,
        }
    }
}

fn preview(value: &impl Debug) -> String {
    let mut detail = format!("{value:?}");
    if detail.len() > 512 {
        detail.truncate(detail.floor_char_boundary(512));
        detail.push_str(" …");
    }
    detail
}

#[cfg(test)]
mod tests;
