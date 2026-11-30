use exact_store_api::{
    Batch, Bound, Durability, Range, Refusal, Space, Store, Value, ENTRY_HEADER_BYTES,
};
use std::cell::Cell;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Counts {
    pub gets: usize,
    pub ranges: usize,
    pub open_answers: usize,
    pub seeks: usize,
    pub returned: usize,
    pub submitted: usize,
    pub order_submitted: usize,
    pub seek_bytes: usize,
    pub returned_bytes: usize,
    pub submitted_bytes: usize,
    pub commits: usize,
    pub strict_commits: usize,
    pub barriers: usize,
    pub maintenance: usize,
    pub space: usize,
    pub publication_attempts: usize,
    pub receipts: usize,
    pub receipt_bytes: usize,
    pub primary_seeks: usize,
    pub gathers: usize,
    pub primary_bytes: usize,
    pub cut_reads: usize,
    pub order_reads: usize,
    pub job_reads: usize,
}

pub struct Counted<S> {
    store: S,
    counts: Cell<Counts>,
    commit_reads: Cell<Counts>,
}

impl<S> Counted<S> {
    pub fn new(store: S) -> Self {
        Self {
            store,
            counts: Cell::default(),
            commit_reads: Cell::default(),
        }
    }

    #[allow(dead_code)]
    pub fn into_inner(self) -> S {
        self.store
    }

    pub fn store_ref(&self) -> &S {
        &self.store
    }

    pub fn counts(&self) -> Counts {
        self.counts.get()
    }

    fn count(&self, add: impl FnOnce(&mut Counts)) {
        let mut counts = self.counts.get();
        add(&mut counts);
        self.counts.set(counts);
    }

    fn returned(&self, key: &[u8], value: &[u8]) {
        self.count(|c| {
            c.returned += 1;
            c.returned_bytes += key.len() + value.len();
            match family(key) {
                Some(1) => c.primary_bytes += value.len(),
                Some(2) => c.order_reads += 1,
                Some(3) => c.cut_reads += 1,
                Some(4) => c.job_reads += 1,
                _ => {}
            }
        });
    }

    pub fn take(&self) -> Counts {
        self.counts.take()
    }

    pub fn delivery_reads(&self) -> Counts {
        let mut reads = self.counts();
        let at_commit = self.commit_reads.get();
        reads.seeks -= at_commit.seeks;
        reads.returned -= at_commit.returned;
        reads.primary_seeks -= at_commit.primary_seeks;
        reads.order_reads -= at_commit.order_reads;
        reads.gathers -= at_commit.gathers;
        reads
    }

    pub fn publication_attempt(&self) {
        self.count(|c| c.publication_attempts += 1);
    }

    pub fn receipt(&self, bytes: &[u8]) {
        self.count(|c| {
            c.receipts += 1;
            c.receipt_bytes += bytes.len();
        });
    }
}

impl<S: Store> Store for Counted<S> {
    fn opened_durable(&self) -> bool {
        self.count(|c| c.open_answers += 1);
        self.store.opened_durable()
    }

    fn get(&self, key: &[u8]) -> Result<Option<Value>, Refusal> {
        self.count(|c| {
            c.gets += 1;
            c.seeks += 1;
            c.seek_bytes += key.len();
            c.primary_seeks += usize::from(family(key) == Some(1));
        });
        let value = self.store.get(key)?;
        if let Some(value) = &value {
            self.returned(key, value);
        }
        Ok(value)
    }

    fn get_many(&self, keys: &[&[u8]]) -> Result<Vec<Option<Value>>, Refusal> {
        self.count(|c| {
            c.seeks += keys.len();
            c.gathers += 1;
            c.seek_bytes += keys.iter().map(|key| key.len()).sum::<usize>();
            c.primary_seeks += keys.iter().filter(|key| family(key) == Some(1)).count();
        });
        let values = self.store.get_many(keys)?;
        for (key, value) in keys.iter().zip(&values) {
            if let Some(value) = value {
                self.returned(key, value);
            }
        }
        Ok(values)
    }

    fn range(
        &self,
        range: Range<'_>,
        visit: &mut dyn FnMut(&[u8], &[u8]) -> bool,
    ) -> Result<(), Refusal> {
        let bytes = |bound| match bound {
            Bound::Included(key) | Bound::Excluded(key) => <[u8]>::len(key),
            Bound::Unbounded => 0,
        };
        self.count(|c| {
            c.ranges += 1;
            c.seeks += 1;
            c.seek_bytes += bytes(range.lo) + bytes(range.hi);
            if let Bound::Included(key) | Bound::Excluded(key) = range.lo {
                c.primary_seeks += usize::from(family(key) == Some(1));
            }
        });
        self.store.range(range, &mut |key, value| {
            self.returned(key, value);
            visit(key, value)
        })
    }

    /// Counts entries crossing the Store trait, after the byte-store batch coalesces duplicate keys.
    fn commit(&mut self, batch: &Batch, durability: Durability) -> Result<(), Refusal> {
        self.count(|c| {
            c.commits += 1;
            c.strict_commits += usize::from(durability == Durability::Strict);
            if batch.entries().next().is_none() && durability == Durability::Strict {
                c.barriers += 1;
            }
            for (key, value) in batch.entries() {
                c.submitted += 1;
                c.order_submitted +=
                    usize::from(key.starts_with(b"C\x01") && key.get(6) == Some(&2));
                c.submitted_bytes += ENTRY_HEADER_BYTES + key.len() + value.map_or(0, <[u8]>::len);
            }
        });
        let result = self.store.commit(batch, durability);
        self.commit_reads.set(self.counts());
        result
    }

    fn maintain(&mut self) -> Result<bool, Refusal> {
        self.count(|c| c.maintenance += 1);
        self.store.maintain()
    }

    fn space(&self) -> Result<Space, Refusal> {
        self.count(|c| c.space += 1);
        self.store.space()
    }
}

fn family(key: &[u8]) -> Option<u8> {
    key.starts_with(b"C\x01")
        .then(|| key.get(6).copied())
        .flatten()
}
