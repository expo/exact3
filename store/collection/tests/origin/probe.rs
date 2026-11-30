use super::*;
use exact_collection::storage::collection_prefix;
use exact_store_api::{Batch, Bound, Durability, Operation, Range, Refusal, Space, Value};
use std::cell::{Cell, RefCell};

pub(super) const CATALOG: &[u8] = b"O\x01\x01";

pub(super) fn head_key(id: u32) -> Vec<u8> {
    [collection_prefix(id).as_slice(), &[8]].concat()
}

#[derive(Clone, Copy, Default)]
pub(super) enum Seed {
    #[default]
    None,
    MissingLocator,
    MissingPublishedHead,
    StaticAbsentRemove,
    SplitCreation,
    SplitEdit,
    ReadBeforeCatalog,
    ChangeCatalog,
    ChangeHeadZero,
    ChangeHeadOne,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Stop {
    Before,
    After,
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Call {
    Get(Vec<u8>),
    Gather(Vec<Vec<u8>>),
    Seek(Vec<u8>, usize),
    Commit(Durability, usize),
    Maintain,
    Space,
}

pub(super) struct Probe<S> {
    store: S,
    pub(super) seed: Seed,
    stop: Cell<Option<(usize, Stop)>>,
    commit_failure: Option<Refusal>,
    pub(super) calls: RefCell<Vec<Call>>,
}

impl<S: Store> Probe<S> {
    pub(super) fn new(store: S, seed: Seed) -> Self {
        Self {
            store,
            seed,
            stop: Default::default(),
            commit_failure: None,
            calls: Default::default(),
        }
    }

    pub(super) fn stop_at(&self, call: usize, phase: Stop) {
        self.calls.borrow_mut().clear();
        self.stop.set(Some((call, phase)));
    }

    fn through<T>(
        &self,
        call: Call,
        effect: impl FnOnce() -> Result<T, Refusal>,
    ) -> Result<T, Refusal> {
        let index = self.log(call);
        self.cut(index, Stop::Before)?;
        let value = effect()?;
        self.cut(index, Stop::After)?;
        Ok(value)
    }

    fn log(&self, call: Call) -> usize {
        let mut calls = self.calls.borrow_mut();
        let index = calls.len();
        calls.push(call);
        index
    }

    fn cut(&self, index: usize, phase: Stop) -> Result<(), Refusal> {
        if self.stop.get() == Some((index, phase)) {
            self.stop.set(None);
            return Err(lost());
        }
        Ok(())
    }

    fn commit_seed(&mut self, batch: &Batch, durability: Durability) -> Result<(), Refusal> {
        let creation = batch.entries().any(|(key, _)| key == CATALOG);
        let head = head_key(ID);
        let change = match (self.seed, creation) {
            (Seed::ChangeCatalog, true) => Some(CATALOG),
            (Seed::ChangeHeadZero, true) | (Seed::ChangeHeadOne, false) => Some(head.as_slice()),
            _ => None,
        };
        if let Some(change) = change {
            let mut changed = false;
            let batch = Batch::new(batch.entries().map(|(key, value)| match value {
                Some(value) => {
                    let mut value = value.to_vec();
                    if key == change {
                        value[0] ^= 1;
                        changed = true;
                    }
                    Operation::Put(key.to_vec(), value)
                }
                None => Operation::Delete(key.to_vec()),
            }))?;
            assert!(changed, "the metadata seed must change an entry");
            return self.store.commit(&batch, durability);
        }
        let select: fn(&[u8]) -> bool = match self.seed {
            Seed::MissingLocator if !creation => |key: &[u8]| key.get(6) != Some(&2),
            Seed::MissingPublishedHead if !creation => |key: &[u8]| key.get(6) != Some(&8),
            Seed::StaticAbsentRemove if !creation && batch.entries().count() == 1 => |_| false,
            Seed::SplitCreation if creation => |key: &[u8]| key == CATALOG,
            Seed::SplitEdit if !creation => |key: &[u8]| key.get(6) != Some(&8),
            _ => return self.store.commit(batch, durability),
        };
        let subset = Batch::new(batch.entries().filter(|(key, _)| select(key)).map(
            |(key, value)| match value {
                Some(value) => Operation::Put(key.to_vec(), value.to_vec()),
                None => Operation::Delete(key.to_vec()),
            },
        ))?;
        assert!(
            subset.entries().count() < batch.entries().count(),
            "the seed did not remove an entry at {head:?}"
        );
        self.store.commit(&subset, durability)?;
        if matches!(self.seed, Seed::SplitCreation | Seed::SplitEdit) {
            return Err(lost());
        }
        Ok(())
    }
}

fn lost() -> Refusal {
    Refusal::HostFailure("stopped at the store boundary".into())
}

impl<S: Store> Store for Probe<S> {
    fn get(&self, key: &[u8]) -> Result<Option<Value>, Refusal> {
        self.through(Call::Get(key.into()), || self.store.get(key))
    }

    fn get_many(&self, keys: &[&[u8]]) -> Result<Vec<Option<Value>>, Refusal> {
        if matches!(self.seed, Seed::ReadBeforeCatalog) && keys.contains(&CATALOG) {
            let mut primary = collection_prefix(ID).to_vec();
            primary.push(1);
            let mut next = primary.clone();
            next[6] = 2;
            self.range(
                Range {
                    lo: Bound::Included(&primary),
                    hi: Bound::Excluded(&next),
                    reverse: false,
                    limit: 1,
                },
                &mut |_, _| false,
            )?;
        }
        self.through(
            Call::Gather(keys.iter().map(|key| key.to_vec()).collect()),
            || self.store.get_many(keys),
        )
    }

    fn range(
        &self,
        range: Range<'_>,
        visit: &mut dyn FnMut(&[u8], &[u8]) -> bool,
    ) -> Result<(), Refusal> {
        let key = match range.lo {
            Bound::Included(key) | Bound::Excluded(key) => key,
            Bound::Unbounded => &[],
        };
        self.through(Call::Seek(key.to_vec(), range.limit), || {
            self.store.range(range, visit)
        })
    }

    fn commit(&mut self, batch: &Batch, durability: Durability) -> Result<(), Refusal> {
        let index = self.log(Call::Commit(durability, batch.entries().count()));
        if let Some(error) = &self.commit_failure {
            return Err(error.clone());
        }
        let result = self
            .cut(index, Stop::Before)
            .and_then(|()| self.commit_seed(batch, durability))
            .and_then(|()| self.cut(index, Stop::After));
        if let Err(error @ Refusal::HostFailure(_)) = &result {
            self.commit_failure = Some(error.clone());
        }
        result
    }

    fn maintain(&mut self) -> Result<bool, Refusal> {
        let index = self.log(Call::Maintain);
        self.cut(index, Stop::Before)?;
        let owed = self.store.maintain()?;
        self.cut(index, Stop::After)?;
        Ok(owed)
    }

    fn space(&self) -> Result<Space, Refusal> {
        self.through(Call::Space, || self.store.space())
    }
}
