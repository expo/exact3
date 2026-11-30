//! The sorted-map reference for LLP 1172.026.004.

#![forbid(unsafe_code)]

use exact_store_api::{
    validate_key, Batch, Durability, Epoch, Range, Refusal, Space, Store, StoreDirectory, Value,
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

    fn open_at(&self, dir: &Path, requested: Option<Epoch>) -> Result<(Memory, Epoch), Refusal> {
        let mut entries = self.entries.borrow_mut();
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
        state.epoch = epoch;
        Ok((
            Memory {
                epoch,
                directory: directory.clone(),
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
        for (key, value) in batch.entries() {
            if let Some(value) = value {
                state.values.insert(key.to_vec(), value.to_vec());
            } else {
                state.values.remove(key);
            }
        }
        Ok(())
    }

    fn maintain(&mut self) -> Result<bool, Refusal> {
        Ok(false)
    }

    fn space(&self) -> Result<Space, Refusal> {
        Ok(Space::default())
    }
}

fn write(directory: &RefCell<Directory>) -> Result<RefMut<'_, Directory>, Refusal> {
    directory.try_borrow_mut().map_err(|_| Refusal::Busy)
}
