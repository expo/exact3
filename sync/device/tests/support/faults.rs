use std::{cell::Cell, rc::Rc};

use exact_store_api::{Batch, Durability, Range, Refusal, Space, Store, Value};
use exact_sync_search::store::Fate;

pub struct FaultStore<S> {
    pub store: S,
    pub fate: Rc<Cell<Fate>>,
}

impl<S: Store> Store for FaultStore<S> {
    fn get(&self, key: &[u8]) -> Result<Option<Value>, Refusal> {
        self.store.get(key)
    }
    fn get_many(&self, keys: &[&[u8]]) -> Result<Vec<Option<Value>>, Refusal> {
        self.store.get_many(keys)
    }
    fn range(
        &self,
        range: Range<'_>,
        visit: &mut dyn FnMut(&[u8], &[u8]) -> bool,
    ) -> Result<(), Refusal> {
        self.store.range(range, visit)
    }
    fn commit(&mut self, batch: &Batch, durability: Durability) -> Result<(), Refusal> {
        match self.fate.take() {
            Fate::Returned => self.store.commit(batch, durability),
            Fate::Failed => Err(Refusal::Full),
            Fate::Busy => Err(Refusal::Busy),
            Fate::NotAppliedLost => Err(Refusal::HostFailure("reply lost before commit".into())),
            Fate::AppliedLost => {
                self.store.commit(batch, durability)?;
                Err(Refusal::HostFailure("reply lost after commit".into()))
            }
        }
    }
    fn maintain(&mut self) -> Result<bool, Refusal> {
        self.store.maintain()
    }
    fn space(&self) -> Result<Space, Refusal> {
        self.store.space()
    }
}
