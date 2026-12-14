use std::cell::Cell;

type Entry = (&'static str, usize);

#[derive(Clone, Default)]
pub(super) struct Work {
    counts: Cell<[u64; 2]>,
    fault: Cell<u8>,
}

#[inline(always)]
pub(super) fn find(work: &Work, values: &[Entry], name: &str) -> Result<usize, usize> {
    if work.fault.get() == 1 {
        return values
            .iter()
            .position(|(held, _)| {
                work.comparison();
                *held == name
            })
            .ok_or_else(|| values.partition_point(|(held, _)| *held < name));
    }
    values.binary_search_by(|(held, _)| {
        work.comparison();
        (*held).cmp(name)
    })
}

#[inline(always)]
pub(super) fn insert(work: &Work, values: &mut Vec<Entry>, at: usize, value: Entry) {
    work.shift(values.len() - at);
    values.insert(at, value);
}

#[inline(always)]
pub(super) fn remove(work: &Work, values: &mut Vec<Entry>, at: usize) -> usize {
    work.shift(values.len() - at - 1);
    let removed = values.remove(at).1;
    if work.fault.get() == 2 {
        let rebuilt = values.clone();
        work.shift(rebuilt.len());
        *values = rebuilt;
    }
    removed
}

impl Work {
    #[inline(always)]
    fn comparison(&self) {
        let [comparisons, shifted] = self.counts.get();
        self.counts.set([comparisons + 1, shifted]);
    }

    #[inline(always)]
    fn shift(&self, entries: usize) {
        let [comparisons, shifted] = self.counts.get();
        let entries = u64::try_from(entries).expect("publication name count exceeds u64");
        self.counts.set([comparisons, shifted + entries]);
    }
}

impl super::Names {
    pub fn get(&self, name: &str) -> Option<usize> {
        self.find(name).ok().map(|i| self.0[i].1)
    }

    pub fn insert(&mut self, name: &'static str, at: usize) {
        match self.find(name) {
            Ok(i) => self.0[i].1 = at,
            Err(i) => insert(&self.1, &mut self.0, i, (name, at)),
        }
    }

    pub fn remove(&mut self, name: &str) -> Option<usize> {
        self.find(name)
            .ok()
            .map(|i| remove(&self.1, &mut self.0, i))
    }

    pub fn reserve(&mut self, additional: usize) {
        self.0.reserve(additional);
    }

    fn find(&self, name: &str) -> Result<usize, usize> {
        find(&self.1, &self.0, name)
    }

    /// String comparisons and entries shifted by this development table.
    pub fn work(&self) -> [u64; 2] {
        self.1.counts.get()
    }

    /// Makes this development table search linearly for its seeded cost check.
    #[doc(hidden)]
    pub fn seed_linear_search(&self) {
        self.1.fault.set(1);
    }

    /// Makes this development table rebuild after removal for its seeded cost check.
    #[doc(hidden)]
    pub fn seed_withdrawal_rebuild(&self) {
        self.1.fault.set(2);
    }
}

impl crate::Looks {
    /// The projection table's string comparisons and shifted entries.
    pub fn publication_name_work(&self) -> [u64; 2] {
        self.publication_rows()
            .map_or([0; 2], |rows| rows.names.work())
    }

    /// Starts the projection table's cumulative counters for its overflow check.
    #[doc(hidden)]
    pub fn seed_publication_name_work(&self, counts: [u64; 2]) {
        self.publication_rows()
            .expect("publication work needs a presented publication")
            .names
            .1
            .counts
            .set(counts);
    }
}
