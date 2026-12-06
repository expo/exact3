use super::*;
use exact_store_api::{Bound, Durability, Range, Space, Value};

#[derive(Clone, Copy, Debug)]
enum Defect {
    Reverse,
    Limit,
    Inclusive,
    NoDeletes,
    FirstWrite,
    SortedMany,
    RefusedPrefix,
    Superseded,
    NestedMany,
    TruncatedValue,
    IndependentMany,
    OwesForever,
    GrowsReclaimable,
}

use exact_store_memory::Memory;
use std::cell::Cell;

type AfterGet<'a> = Box<dyn FnOnce() -> Result<(), Refusal> + 'a>;

struct Wrong<'a> {
    defect: Defect,
    directories: &'a Directories,
    dir: std::path::PathBuf,
    memory: Memory,
    visiting: Cell<bool>,
    after_get: std::cell::RefCell<Option<AfterGet<'a>>>,
    reclaimed: Cell<u64>,
}

impl Store for Wrong<'_> {
    fn get(&self, key: &[u8]) -> Result<Option<Value>, Refusal> {
        let value = self.memory.get(key)?;
        if let Some(after_get) = self.after_get.borrow_mut().take() {
            after_get()?;
        }
        Ok(value)
    }

    fn get_many(&self, keys: &[&[u8]]) -> Result<Vec<Option<Value>>, Refusal> {
        if let Defect::SortedMany = self.defect {
            let mut keys = keys.to_vec();
            keys.sort();
            return self.memory.get_many(&keys);
        }
        if matches!(self.defect, Defect::NestedMany) && self.visiting.get() {
            return Err(Refusal::Busy);
        }
        if matches!(self.defect, Defect::IndependentMany) {
            return keys.iter().map(|key| self.get(key)).collect();
        }
        let mut values = self.memory.get_many(keys)?;
        if matches!(self.defect, Defect::TruncatedValue) {
            for value in values.iter_mut().flatten() {
                value.truncate(4096);
            }
        }
        Ok(values)
    }

    fn range(
        &self,
        range: Range<'_>,
        visit: &mut dyn FnMut(&[u8], &[u8]) -> bool,
    ) -> Result<(), Refusal> {
        let Range {
            mut lo,
            mut hi,
            mut limit,
            mut reverse,
        } = range;
        match self.defect {
            Defect::Reverse => reverse = false,
            Defect::Limit => limit = limit.saturating_add(1),
            Defect::Inclusive => {
                if let Bound::Excluded(key) = lo {
                    lo = Bound::Included(key);
                }
                if let Bound::Excluded(key) = hi {
                    hi = Bound::Included(key);
                }
            }
            _ => {}
        }
        self.memory.range(
            Range {
                lo,
                hi,
                limit,
                reverse,
            },
            &mut |key, value| {
                self.visiting.set(true);
                let keep_going = visit(key, value);
                self.visiting.set(false);
                keep_going
            },
        )
    }

    fn commit(&mut self, batch: &Batch, durability: Durability) -> Result<(), Refusal> {
        let operation = |(key, value): (&[u8], Option<&[u8]>)| match value {
            Some(value) => Operation::Put(key.to_vec(), value.to_vec()),
            None => Operation::Delete(key.to_vec()),
        };
        if let Defect::NoDeletes = self.defect {
            let kept = Batch::new(
                batch
                    .entries()
                    .filter(|(_, value)| value.is_some())
                    .map(operation),
            )?;
            return self.memory.commit(&kept, durability);
        }
        let outcome = self.memory.commit(batch, durability);
        if let Err(Refusal::Superseded {
            requested,
            recorded,
        }) = outcome
        {
            match self.defect {
                Defect::RefusedPrefix => {
                    let mut current = self.directories.open(&self.dir, recorded)?;
                    current.commit(
                        &Batch::new(batch.entries().take(1).map(operation))?,
                        durability,
                    )?;
                    return Err(Refusal::Superseded {
                        requested,
                        recorded,
                    });
                }
                Defect::Superseded => {
                    let mut current = self.directories.open(&self.dir, recorded)?;
                    return current.commit(batch, durability);
                }
                _ => {}
            }
        }
        outcome
    }

    fn maintain(&mut self) -> Result<bool, Refusal> {
        match self.defect {
            Defect::OwesForever => Ok(true),
            Defect::GrowsReclaimable => {
                self.reclaimed.set(self.reclaimed.get() + 1);
                Ok(false)
            }
            _ => self.memory.maintain(),
        }
    }

    fn space(&self) -> Result<Space, Refusal> {
        let reclaimable = self.reclaimed.get();
        Ok(Space {
            disk: reclaimable,
            reclaimable,
            allowance: None,
        })
    }
}

struct WrongFactory {
    defect: Defect,
    directories: Directories,
}

// The store receives an already resolved batch. A first-write defect lives in its builder.
impl WrongFactory {
    fn batch(&self, mut operations: Vec<Operation>) -> Result<Batch, Refusal> {
        if let Defect::FirstWrite = self.defect {
            operations.reverse();
        }
        Batch::new(operations)
    }
}

impl<'a> StoreDirectory for &'a WrongFactory {
    type Handle = Wrong<'a>;

    fn open(&self, dir: &Path, epoch: Epoch) -> Result<Self::Handle, Refusal> {
        Ok(Wrong {
            defect: self.defect,
            directories: &self.directories,
            dir: dir.to_owned(),
            memory: self.directories.open(dir, epoch)?,
            visiting: Cell::new(false),
            after_get: Default::default(),
            reclaimed: Cell::new(0),
        })
    }

    fn open_next(&self, dir: &Path) -> Result<(Self::Handle, Epoch), Refusal> {
        let (memory, epoch) = self.directories.open_next(dir)?;
        Ok((
            Wrong {
                defect: self.defect,
                directories: &self.directories,
                dir: dir.to_owned(),
                memory,
                visiting: Cell::new(false),
                after_get: Default::default(),
                reclaimed: Cell::new(0),
            },
            epoch,
        ))
    }

    fn open_next_when(
        &self,
        dir: &Path,
        admit: &mut exact_store_api::Admission<'_>,
    ) -> Result<Option<(Self::Handle, Epoch)>, Refusal> {
        Ok(self
            .directories
            .open_next_when(dir, admit)?
            .map(|(memory, epoch)| {
                (
                    Wrong {
                        defect: self.defect,
                        directories: &self.directories,
                        dir: dir.to_owned(),
                        memory,
                        visiting: Cell::new(false),
                        after_get: Default::default(),
                        reclaimed: Cell::new(0),
                    },
                    epoch,
                )
            }))
    }

    fn close(&self, store: Self::Handle) -> Result<(), Refusal> {
        self.directories.close(store.memory)
    }

    fn destroy(&self, dir: &Path) -> Result<(), Refusal> {
        self.directories.destroy(dir)
    }
}

fn refuses(defect: Defect, expected_operations: &[&str]) {
    let mismatch = (0..4)
        .find_map(|seed| {
            let wrong = WrongFactory {
                defect,
                directories: Directories::default(),
            };
            drive_with_batch(&&wrong, Path::new("test"), seed, 400, false, |ops| {
                wrong.batch(ops)
            })
            .err()
        })
        .expect("driver accepted the seeded defect at all four seeds");
    assert!(mismatch.step < 400, "{mismatch}");
    assert!(
        expected_operations.contains(&mismatch.operation),
        "{mismatch}"
    );
    println!(
        "seeded {defect:?}: seed {}, generated step {} ({})",
        mismatch.seed, mismatch.step, mismatch.operation
    );
}

#[test]
fn seeded_ignores_reverse() {
    refuses(Defect::Reverse, &["range with reads"]);
}
#[test]
fn seeded_limit_off_by_one() {
    refuses(Defect::Limit, &["range with reads"]);
}
#[test]
fn seeded_bound_is_inclusive() {
    refuses(Defect::Inclusive, &["range with reads"]);
}
#[test]
fn seeded_drops_deletes() {
    refuses(Defect::NoDeletes, &["get", "get_many", "range with reads"]);
}
#[test]
fn seeded_first_write_wins() {
    refuses(Defect::FirstWrite, &["get", "get_many", "range with reads"]);
}
#[test]
fn seeded_sorts_get_many() {
    refuses(Defect::SortedMany, &["get_many", "range with reads"]);
}
#[test]
fn seeded_refusal_leaves_prefix() {
    refuses(Defect::RefusedPrefix, &["after refused commit"]);
}
#[test]
fn seeded_superseded_handle_commits() {
    refuses(Defect::Superseded, &["superseded commit"]);
}
#[test]
fn seeded_visitor_cannot_read() {
    refuses(Defect::NestedMany, &["range with reads"]);
}
#[test]
fn seeded_long_value_is_truncated() {
    refuses(Defect::TruncatedValue, &["get_many"]);
}

#[test]
fn generated_keys_and_values_cross_the_byte_and_page_boundaries() {
    for seed in 0..4 {
        let mut generator = Generator::new(seed);
        let Step::Commit(operations, _) = generator.next(0) else {
            panic!("the first generated step must populate the store");
        };
        let batch = Batch::new(operations).unwrap();
        let mut bytes = [false; 256];
        let mut lengths = Vec::new();
        for (key, value) in batch.entries() {
            if let [byte] = key {
                bytes[*byte as usize] = true;
            }
            lengths.push(value.unwrap().len());
        }
        assert!(bytes.into_iter().all(|present| present));
        assert!(lengths.contains(&5_003));
        assert!(lengths.contains(&99_987));
    }
}

#[test]
fn reference_against_itself() {
    let memory = Directories::default();
    for seed in 0..200 {
        drive(&memory, Path::new("reference"), seed, 400)
            .unwrap_or_else(|difference| panic!("{difference}"));
        memory.destroy(Path::new("reference")).unwrap();
    }
    println!("reference: 200 seeds, 80,000 generated and 800 scripted steps");
}

#[test]
fn engine_uses_the_store_interface() {
    fn partition<D: StoreDirectory>(directory: &D, path: &Path) {
        let mut store = directory.open(path, 4).unwrap();
        let Space {
            disk,
            reclaimable,
            allowance: _,
        } = store.space().unwrap();
        assert!(reclaimable <= disk);
        assert!(!store.maintain().unwrap());
        directory.close(store).unwrap();
        directory.destroy(path).unwrap();
        let store = directory.open(path, 0).unwrap();
        assert_eq!(store.get(&[1]), Ok(None));
    }

    partition(&Directories::default(), Path::new("partition"));
}

#[test]
fn seeded_independent_get_many() {
    let wrong = WrongFactory {
        defect: Defect::IndependentMany,
        directories: Directories::default(),
    };
    let dir = Path::new("interleave");
    let mut reader = (&wrong).open(dir, 1).unwrap();
    let writer = (&wrong).open(dir, 1).unwrap();
    let mismatch =
        drive_interleaved_many(&mut reader, writer, |reader, keys, mut writer, changes| {
            reader.after_get.replace(Some(Box::new(move || {
                writer.commit(&changes, Durability::Strict)
            })));
            reader.get_many(keys)
        })
        .unwrap_err();
    assert_eq!(mismatch.operation, "interleaved get_many", "{mismatch}");
    assert!(
        mismatch
            .detail
            .contains("found [Some([11]), Some([42]), Some([41])]"),
        "{mismatch}"
    );
    println!("seeded independent reads: {mismatch}");
}

#[test]
fn seeded_maintenance_never_finishes() {
    refuses(Defect::OwesForever, &["maintenance settles"]);
}

#[test]
fn seeded_maintenance_adds_reclaimable_bytes() {
    refuses(Defect::GrowsReclaimable, &["maintenance reclaimable"]);
}
