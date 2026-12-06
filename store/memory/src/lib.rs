//! The sorted-map reference for LLP 1172.026.004.

#![forbid(unsafe_code)]

use exact_store_api::{
    validate_key, Admission, Batch, Durability, EmptyStore, Epoch, OpenDecision, Range, Refusal,
    Space, Store, StoreDirectory, Value,
};
use std::cell::{Ref, RefCell, RefMut};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::rc::{Rc, Weak};

#[derive(Default)]
pub struct Directories {
    entries: RefCell<BTreeMap<PathBuf, Rc<RefCell<Directory>>>>,
    opened_durable: bool,
}

struct Directory {
    epoch: Epoch,
    values: BTreeMap<Vec<u8>, Value>,
    exclusive: Weak<()>,
}

pub struct Memory {
    epoch: Epoch,
    directory: Rc<RefCell<Directory>>,
    _lease: Option<Rc<()>>,
    opened_durable: bool,
}

impl Directories {
    /// Sets the simulated durability answer for handles opened by this registry.
    pub fn with_opened_durable(mut self, durable: bool) -> Self {
        self.opened_durable = durable;
        self
    }

    fn open_at(
        &self,
        dir: &Path,
        requested: Option<Epoch>,
        mut admit: Option<&mut Admission<'_>>,
    ) -> Result<Option<(Memory, Epoch)>, Refusal> {
        // The empty directory's admission runs with the registry released, so it may open
        // other directories; a store a competitor made during it is admitted on its own.
        let mut empty = None;
        if let Some(check) = admit.as_mut().filter(|_| !self.holds(dir)) {
            let decision = check(&EmptyStore);
            if !self.holds(dir) {
                if matches!(decision, OpenDecision::Reject) {
                    return Ok(None);
                }
                empty = Some(decision);
            }
        }
        let mut entries = write(&self.entries)?;
        let directory = entries.entry(dir.to_owned()).or_insert_with(|| {
            Rc::new(RefCell::new(Directory {
                epoch: 0,
                values: BTreeMap::new(),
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
        let handle = Memory {
            epoch,
            directory: directory.clone(),
            _lease: lease,
            opened_durable: self.opened_durable,
        };
        drop(state);
        drop(entries);
        let decision = match (empty, admit) {
            (Some(decision), _) => decision,
            (None, Some(check)) => check(&handle),
            (None, None) => OpenDecision::Accept,
        };
        let mut state = write(&handle.directory)?;
        match decision {
            OpenDecision::Reject => return Ok(None),
            OpenDecision::Accept => {}
            OpenDecision::Commit(batch) => state.apply(&batch),
        }
        state.epoch = epoch;
        drop(state);
        Ok(Some((handle, epoch)))
    }
}

impl Directories {
    /// Whether the registry holds `dir`; a registry borrowed by an open under way holds it.
    fn holds(&self, dir: &Path) -> bool {
        self.entries
            .try_borrow()
            .map_or(true, |entries| entries.contains_key(dir))
    }
}

impl StoreDirectory for Directories {
    type Handle = Memory;

    fn open(&self, dir: &Path, epoch: Epoch) -> Result<Memory, Refusal> {
        self.open_at(dir, Some(epoch), None)
            .map(|opened| opened.expect("an unchecked open cannot decline").0)
    }

    /// Refuses Busy while any handle in this registry holds the directory.
    fn open_next(&self, dir: &Path) -> Result<(Memory, Epoch), Refusal> {
        self.open_at(dir, None, None)
            .map(|opened| opened.expect("an unchecked open cannot decline"))
    }

    fn open_next_when(
        &self,
        dir: &Path,
        admit: &mut Admission<'_>,
    ) -> Result<Option<(Memory, Epoch)>, Refusal> {
        self.open_at(dir, None, Some(admit))
    }

    /// The caller closes all handles before destroying the directory.
    fn destroy(&self, dir: &Path) -> Result<(), Refusal> {
        let mut entries = write(&self.entries)?;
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
}

impl Store for Memory {
    fn opened_durable(&self) -> bool {
        self.opened_durable
    }

    fn get(&self, key: &[u8]) -> Result<Option<Value>, Refusal> {
        validate_key(key)?;
        Ok(self.read()?.values.get(key).cloned())
    }

    fn get_many(&self, keys: &[&[u8]]) -> Result<Vec<Option<Value>>, Refusal> {
        for key in keys {
            validate_key(key)?;
        }
        let state = self.read()?;
        Ok(keys
            .iter()
            .map(|key| state.values.get(*key).cloned())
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
        let entries = state.values.range::<[u8], _>((range.lo, range.hi));
        let mut deliver = |(key, value): (&Vec<u8>, &Value)| visit(key, value);
        if range.reverse {
            entries.rev().take(range.limit).all(&mut deliver);
        } else {
            entries.take(range.limit).all(&mut deliver);
        }
        Ok(())
    }

    fn commit(&mut self, batch: &Batch, _durability: Durability) -> Result<(), Refusal> {
        let mut state = write(&self.directory)?;
        if self.epoch != state.epoch {
            return Err(Refusal::Superseded {
                requested: self.epoch,
                recorded: state.epoch,
            });
        }
        state.apply(batch);
        Ok(())
    }

    fn maintain(&mut self) -> Result<bool, Refusal> {
        Ok(false)
    }

    fn space(&self) -> Result<Space, Refusal> {
        Ok(Space::default())
    }
}

impl Directory {
    fn apply(&mut self, batch: &Batch) {
        for (key, value) in batch.entries() {
            if let Some(value) = value {
                self.values.insert(key.to_vec(), value.to_vec());
            } else {
                self.values.remove(key);
            }
        }
    }
}

fn write<T>(directory: &RefCell<T>) -> Result<RefMut<'_, T>, Refusal> {
    directory.try_borrow_mut().map_err(|_| Refusal::Busy)
}

#[cfg(test)]
mod tests {
    use super::*;
    use exact_store_api::Operation;

    fn put(value: &[u8]) -> OpenDecision {
        let batch = Batch::new([Operation::Put(b"k".to_vec(), value.to_vec())]);
        OpenDecision::Commit(batch.expect("one small put"))
    }

    #[test]
    fn an_empty_admission_opens_another_directory() {
        let directories = Directories::default();
        let mut inner = None;
        let mut outer = |_: &dyn exact_store_api::StoreRead| {
            inner = Some(directories.open_next_when(Path::new("b"), &mut |_| put(b"b")));
            put(b"a")
        };
        let (a, epoch) = directories
            .open_next_when(Path::new("a"), &mut outer)
            .expect("the outer open")
            .expect("the outer admission commits");
        let (b, _) = inner
            .expect("the callback ran")
            .expect("the nested open of another directory")
            .expect("the nested admission commits");
        assert_eq!(epoch, 1);
        assert_eq!(a.get(b"k").unwrap(), Some(b"a".to_vec()));
        assert_eq!(b.get(b"k").unwrap(), Some(b"b".to_vec()));
    }

    #[test]
    fn a_store_made_during_the_empty_admission_is_admitted_on_its_own() {
        let directories = Directories::default();
        let mut seen = Vec::new();
        let mut first = true;
        let opened = directories.open_next_when(Path::new("a"), &mut |store| {
            seen.push(store.read(b"k").unwrap());
            if std::mem::take(&mut first) {
                let mut competitor = |_: &dyn exact_store_api::StoreRead| put(b"competitor");
                let made = directories.open_next_when(Path::new("a"), &mut competitor);
                assert!(matches!(made, Ok(Some((_, 1)))), "the competitor's open");
                return OpenDecision::Reject;
            }
            OpenDecision::Accept
        });
        let (a, epoch) = opened.expect("the open").expect("the competitor's store");
        assert_eq!(seen, [None, Some(b"competitor".to_vec())]);
        assert_eq!(epoch, 2);
        assert_eq!(a.get(b"k").unwrap(), Some(b"competitor".to_vec()));
    }

    #[test]
    fn a_rejected_empty_directory_stays_absent() {
        let directories = Directories::default();
        let opened = directories.open_next_when(Path::new("a"), &mut |_| OpenDecision::Reject);
        assert!(matches!(opened, Ok(None)));
        assert!(!directories.holds(Path::new("a")));
    }
}
