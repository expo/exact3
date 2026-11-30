use exact_store_api::{Batch, Durability, Range, Refusal, Space, Store, Value};

pub(crate) struct Handle<S> {
    store: S,
    tending: Option<Refusal>,
}

impl<S> Handle<S> {
    pub(crate) fn new(store: S) -> Self {
        Self {
            store,
            tending: None,
        }
    }

    pub(crate) fn tending(&self) -> Option<Refusal> {
        self.tending.clone()
    }
}

impl<S: Store> Store for Handle<S> {
    fn opened_durable(&self) -> bool {
        self.store.opened_durable()
    }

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
        self.store.commit(batch, durability)
    }

    fn maintain(&mut self) -> Result<bool, Refusal> {
        let result = self.store.maintain();
        self.tending = result.as_ref().err().cloned();
        result
    }

    fn space(&self) -> Result<Space, Refusal> {
        self.store.space()
    }
}
