//! The sorted-map reference and durability-honest simulator double for
//! LLP 1172.026.004 and LLP 1201 D3.

#![forbid(unsafe_code)]

use exact_store_api::{
    validate_key, Batch, Durability, Epoch, Range, Refusal, Space, Store, StoreDirectory, Value,
};
use std::cell::{Ref, RefCell, RefMut};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::rc::{Rc, Weak};

/// Deterministic snapshot of live, durable, and un-flushed relaxed state (LLP 1201 D3).
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DurabilitySnapshot {
    pub epoch: Epoch,
    pub live: BTreeMap<Vec<u8>, Value>,
    pub durable: BTreeMap<Vec<u8>, Value>,
    pub pending_relaxed: usize,
}

#[derive(Default)]
pub struct Directories {
    entries: RefCell<BTreeMap<PathBuf, Rc<RefCell<Directory>>>>,
    opened_durable: bool,
}

struct Directory {
    epoch: Epoch,
    live: BTreeMap<Vec<u8>, Value>,
    durable: BTreeMap<Vec<u8>, Value>,
    pending_relaxed: Vec<BTreeMap<Vec<u8>, Option<Value>>>,
    exclusive: Weak<()>,
}

pub struct Memory {
    epoch: Epoch,
    directory: Rc<RefCell<Directory>>,
    failed: Option<Refusal>,
    _lease: Option<Rc<()>>,
    opened_durable: bool,
}

impl Directories {
    /// Sets the simulated durability answer for handles opened by this registry.
    pub fn with_opened_durable(mut self, durable: bool) -> Self {
        self.opened_durable = durable;
        self
    }

    /// Captures live, durable, and un-flushed relaxed counts without mutating the store.
    pub fn snapshot(&self, dir: &Path) -> Result<DurabilitySnapshot, Refusal> {
        let directory = self.lookup(dir)?;
        let state = directory.try_borrow().map_err(|_| Refusal::Busy)?;
        Ok(snapshot_of(&state))
    }

    /// Promotes all accepted relaxed batches into the durable watermark.
    pub fn flush(&self, dir: &Path) -> Result<(), Refusal> {
        let directory = self.lookup(dir)?;
        let mut state = write(&directory)?;
        state.durable = state.live.clone();
        state.pending_relaxed.clear();
        Ok(())
    }

    /// Models a crash that preserves every `Durability::Strict` commit and at most
    /// `keep_relaxed_prefix` subsequent `Durability::Relaxed` batches (LLP 1201 D3).
    pub fn crash(
        &self,
        dir: &Path,
        keep_relaxed_prefix: usize,
    ) -> Result<DurabilitySnapshot, Refusal> {
        let directory = self.lookup(dir)?;
        let mut state = write(&directory)?;
        let mut recovered = state.durable.clone();
        let kept = keep_relaxed_prefix.min(state.pending_relaxed.len());
        for batch in state.pending_relaxed.iter().take(kept) {
            apply_map(&mut recovered, batch);
        }
        state.live = recovered.clone();
        state.durable = recovered;
        state.pending_relaxed.clear();
        Ok(snapshot_of(&state))
    }

    fn lookup(&self, dir: &Path) -> Result<Rc<RefCell<Directory>>, Refusal> {
        self.entries
            .borrow()
            .get(dir)
            .cloned()
            .ok_or(Refusal::NotAByteStore)
    }

    fn open_at(&self, dir: &Path, requested: Option<Epoch>) -> Result<(Memory, Epoch), Refusal> {
        let mut entries = self.entries.borrow_mut();
        let directory = entries.entry(dir.to_owned()).or_insert_with(|| {
            Rc::new(RefCell::new(Directory {
                epoch: 0,
                live: BTreeMap::new(),
                durable: BTreeMap::new(),
                pending_relaxed: Vec::new(),
                exclusive: Weak::new(),
            }))
        });
        if requested.is_none() && Rc::strong_count(directory) > 1 {
            return Err(Refusal::Busy);
        }
        let mut state = write(directory)?;
        if state.exclusive.strong_count() != 0 {
            return Err(Refusal::Busy);
        }
        let (epoch, lease) = match requested {
            Some(epoch) if epoch < state.epoch => {
                return Err(Refusal::Superseded {
                    requested: epoch,
                    recorded: state.epoch,
                });
            }
            Some(epoch) => (epoch, None),
            None => {
                let epoch = state
                    .epoch
                    .checked_add(1)
                    .ok_or_else(|| Refusal::CannotRecover("the epoch cannot advance".into()))?;
                let lease = Rc::new(());
                state.exclusive = Rc::downgrade(&lease);
                (epoch, Some(lease))
            }
        };
        state.epoch = epoch;
        Ok((
            Memory {
                epoch,
                directory: directory.clone(),
                failed: None,
                _lease: lease,
                opened_durable: self.opened_durable,
            },
            epoch,
        ))
    }
}

impl StoreDirectory for Directories {
    type Handle = Memory;

    fn open(&self, dir: &Path, epoch: Epoch) -> Result<Memory, Refusal> {
        self.open_at(dir, Some(epoch)).map(|(store, _)| store)
    }

    /// Refuses Busy while any handle in this registry holds the directory.
    fn open_next(&self, dir: &Path) -> Result<(Memory, Epoch), Refusal> {
        self.open_at(dir, None)
    }

    /// The caller closes all handles before destroying the directory.
    fn destroy(&self, dir: &Path) -> Result<(), Refusal> {
        let mut entries = self.entries.borrow_mut();
        if entries
            .get(dir)
            .is_some_and(|directory| Rc::strong_count(directory) > 1)
        {
            return Err(Refusal::Busy);
        }
        entries.remove(dir);
        Ok(())
    }
    fn close(&self, _store: Memory) -> Result<(), Refusal> {
        Ok(())
    }
}

impl Memory {
    fn read(&self) -> Result<Ref<'_, Directory>, Refusal> {
        self.directory.try_borrow().map_err(|_| Refusal::Busy)
    }

    /// Models an indeterminate `Store::commit` host failure (`store/api/src/lib.rs`):
    /// leaves the whole batch either present (`persisted = true`) or absent (`false`),
    /// and poisons this handle so subsequent commits fail with the same refusal until reopen.
    pub fn indeterminate_commit(
        &mut self,
        batch: &Batch,
        durability: Durability,
        persisted: bool,
        reason: impl Into<String>,
    ) -> Result<(), Refusal> {
        if let Some(refusal) = &self.failed {
            return Err(refusal.clone());
        }
        let mut state = write(&self.directory)?;
        if self.epoch != state.epoch {
            return Err(Refusal::Superseded {
                requested: self.epoch,
                recorded: state.epoch,
            });
        }
        if persisted {
            commit_into(&mut state, batch, durability);
        }
        let refusal = Refusal::HostFailure(reason.into());
        self.failed = Some(refusal.clone());
        Err(refusal)
    }
}

impl Store for Memory {
    fn opened_durable(&self) -> bool {
        self.opened_durable
    }

    fn get(&self, key: &[u8]) -> Result<Option<Value>, Refusal> {
        validate_key(key)?;
        Ok(self.read()?.live.get(key).cloned())
    }

    fn get_many(&self, keys: &[&[u8]]) -> Result<Vec<Option<Value>>, Refusal> {
        for key in keys {
            validate_key(key)?;
        }
        let state = self.read()?;
        Ok(keys
            .iter()
            .map(|key| state.live.get(*key).cloned())
            .collect())
    }

    fn range(
        &self,
        range: Range<'_>,
        visit: &mut dyn FnMut(&[u8], &[u8]) -> bool,
    ) -> Result<(), Refusal> {
        if !range.has_entries()? {
            return Ok(());
        }
        let state = self.read()?;
        let entries = state.live.range::<[u8], _>((range.lo, range.hi));
        let mut deliver = |(key, value): (&Vec<u8>, &Value)| visit(key, value);
        if range.reverse {
            entries.rev().take(range.limit).all(&mut deliver);
        } else {
            entries.take(range.limit).all(&mut deliver);
        }
        Ok(())
    }

    fn commit(&mut self, batch: &Batch, durability: Durability) -> Result<(), Refusal> {
        if let Some(refusal) = &self.failed {
            return Err(refusal.clone());
        }
        let mut state = write(&self.directory)?;
        if self.epoch != state.epoch {
            return Err(Refusal::Superseded {
                requested: self.epoch,
                recorded: state.epoch,
            });
        }
        commit_into(&mut state, batch, durability);
        Ok(())
    }

    fn maintain(&mut self) -> Result<bool, Refusal> {
        Ok(false)
    }

    fn space(&self) -> Result<Space, Refusal> {
        Ok(Space::default())
    }
}

fn commit_into(state: &mut Directory, batch: &Batch, durability: Durability) {
    let mut record = BTreeMap::new();
    for (key, value) in batch.entries() {
        record.insert(key.to_vec(), value.map(ToOwned::to_owned));
        match value {
            Some(value) => {
                state.live.insert(key.to_vec(), value.to_vec());
            }
            None => {
                state.live.remove(key);
            }
        }
    }
    match durability {
        Durability::Strict => {
            state.durable = state.live.clone();
            state.pending_relaxed.clear();
        }
        Durability::Relaxed => {
            state.pending_relaxed.push(record);
        }
    }
}

fn apply_map(target: &mut BTreeMap<Vec<u8>, Value>, batch: &BTreeMap<Vec<u8>, Option<Value>>) {
    for (key, value) in batch {
        match value {
            Some(value) => {
                target.insert(key.clone(), value.clone());
            }
            None => {
                target.remove(key);
            }
        }
    }
}

fn snapshot_of(state: &Directory) -> DurabilitySnapshot {
    DurabilitySnapshot {
        epoch: state.epoch,
        live: state.live.clone(),
        durable: state.durable.clone(),
        pending_relaxed: state.pending_relaxed.len(),
    }
}

fn write(directory: &RefCell<Directory>) -> Result<RefMut<'_, Directory>, Refusal> {
    directory.try_borrow_mut().map_err(|_| Refusal::Busy)
}

#[cfg(test)]
mod tests {
    use super::*;
    use exact_store_api::Operation;

    fn put(k: &[u8], v: &[u8]) -> Batch {
        Batch::new([Operation::Put(k.to_vec(), v.to_vec())]).unwrap()
    }

    #[test]
    fn strict_commit_survives_crash_and_flushes_prior_relaxed_prefix() {
        let dirs = Directories::default();
        let path = Path::new("app/main");
        let mut store = dirs.open(path, 1).unwrap();
        store.commit(&put(b"a", b"1"), Durability::Relaxed).unwrap();
        store.commit(&put(b"b", b"2"), Durability::Strict).unwrap();
        let snap = dirs.snapshot(path).unwrap();
        assert_eq!(snap.pending_relaxed, 0);
        assert_eq!(snap.live, snap.durable);

        let after = dirs.crash(path, 0).unwrap();
        assert_eq!(after.live.get(b"a".as_slice()), Some(&b"1".to_vec()));
        assert_eq!(after.live.get(b"b".as_slice()), Some(&b"2".to_vec()));
    }

    #[test]
    fn seeded_relaxed_commit_is_lost_on_crash_zero_prefix_and_preserved_by_prefix() {
        let dirs = Directories::default();
        let path = Path::new("app/crash");
        let mut store = dirs.open(path, 1).unwrap();
        store.commit(&put(b"s", b"ok"), Durability::Strict).unwrap();
        store
            .commit(&put(b"r1", b"one"), Durability::Relaxed)
            .unwrap();
        store
            .commit(&put(b"r2", b"two"), Durability::Relaxed)
            .unwrap();

        let before = dirs.snapshot(path).unwrap();
        assert_eq!(before.pending_relaxed, 2);
        assert_ne!(before.live, before.durable);

        // Crash dropping all un-flushed relaxed batches loses r1 and r2, keeps strict s.
        dirs.crash(path, 0).unwrap();
        assert_eq!(store.get(b"s").unwrap(), Some(b"ok".to_vec()));
        assert_eq!(store.get(b"r1").unwrap(), None);
        assert_eq!(store.get(b"r2").unwrap(), None);

        // Crash keeping a prefix of 1 preserves r1 and drops r2.
        store
            .commit(&put(b"r1", b"one"), Durability::Relaxed)
            .unwrap();
        store
            .commit(&put(b"r2", b"two"), Durability::Relaxed)
            .unwrap();
        dirs.crash(path, 1).unwrap();
        assert_eq!(store.get(b"r1").unwrap(), Some(b"one".to_vec()));
        assert_eq!(store.get(b"r2").unwrap(), None);
    }

    #[test]
    fn seeded_indeterminate_commit_poisons_handle_and_branches_persisted_or_absent() {
        for persisted in [false, true] {
            let dirs = Directories::default();
            let path = Path::new("app/indet");
            let mut handle = dirs.open(path, 1).unwrap();
            let err = handle
                .indeterminate_commit(&put(b"op", b"v"), Durability::Strict, persisted, "io-cut")
                .unwrap_err();
            assert_eq!(err, Refusal::HostFailure("io-cut".into()));
            // Poisoned handle refuses subsequent commits with the identical refusal.
            assert_eq!(
                handle.commit(&put(b"next", b"1"), Durability::Strict),
                Err(Refusal::HostFailure("io-cut".into()))
            );
            dirs.close(handle).unwrap();
            dirs.crash(path, 0).unwrap();
            let reopened = dirs.open(path, 2).unwrap();
            let expected = persisted.then(|| b"v".to_vec());
            assert_eq!(reopened.get(b"op").unwrap(), expected);
        }
    }
}
