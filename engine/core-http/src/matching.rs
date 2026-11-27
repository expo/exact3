use super::IngestionCounters;
use alloc::{
    collections::{BTreeSet, VecDeque},
    vec,
    vec::Vec,
};
use core::iter::{Enumerate, Peekable};
use exact_core::{
    codec::KeyedIndex,
    keyed::{KeyedCollection, KeyedEdit, Scalar},
    order_tree::OrderCursor,
    CoreFault, SlotId,
};

type Old = (usize, SlotId);
#[derive(Clone, Copy)]
struct Run {
    start: usize,
    len: usize,
}
pub(super) struct Matcher<'a> {
    old: &'a KeyedCollection,
    cursor: Peekable<Enumerate<OrderCursor<'a>>>,
    keys: KeyedIndex,
    queues: Vec<VecDeque<Old>>,
    unconsumed: BTreeSet<SlotId>,
    runs: Vec<Run>,
    budget: usize,
    #[cfg(debug_assertions)]
    pub counts: IngestionCounters,
}
impl<'a> Matcher<'a> {
    pub fn new(old: &'a KeyedCollection, budget: usize) -> Self {
        Self {
            old,
            cursor: old.iter().enumerate().peekable(),
            keys: KeyedIndex::new(old.base().session),
            queues: Vec::new(),
            unconsumed: BTreeSet::new(),
            runs: Vec::new(),
            budget,
            #[cfg(debug_assertions)]
            counts: Default::default(),
        }
    }
    fn charge(&mut self) -> Result<(), CoreFault> {
        self.budget = self
            .budget
            .checked_sub(1)
            .ok_or(CoreFault::BudgetExceeded)?;
        #[cfg(debug_assertions)]
        {
            self.counts.fallback_entries += 1;
        }
        Ok(())
    }
    fn matched(
        &mut self,
        (i, id): Old,
        sink: &mut impl FnMut(KeyedEdit) -> Result<(), CoreFault>,
    ) -> Result<Option<SlotId>, CoreFault> {
        if !self.unconsumed.is_empty() || !self.runs.is_empty() {
            if let Some(r) = self.runs.last_mut().filter(|r| r.start + r.len == i) {
                r.len += 1
            } else {
                self.charge()?;
                self.runs.push(Run { start: i, len: 1 })
            }
            if self.unconsumed.is_empty() {
                self.moves(sink)?
            }
        }
        Ok(Some(id))
    }
    pub fn resolve(
        &mut self,
        key: &Scalar,
        sink: &mut impl FnMut(KeyedEdit) -> Result<(), CoreFault>,
    ) -> Result<Option<SlotId>, CoreFault> {
        if !self.unconsumed.is_empty() {
            if let Some(v) = key
                .with_bytes(|b| self.keys.lookup(b))
                .and_then(|q| self.queues[q].pop_front())
            {
                self.unconsumed.remove(&v.1);
                return self.matched(v, sink);
            }
        }
        let field = self.old.schema().key_field;
        let mut in_index = None;
        while let Some(&v) = self.cursor.peek() {
            let old_key = &self.old.row(v.1).ok_or(CoreFault::StaleBase)?.fields()[field];
            #[cfg(debug_assertions)]
            {
                self.counts.old_rows += 1;
            }
            #[cfg(debug_assertions)]
            {
                self.counts.comparisons += 1;
            }
            if old_key == key {
                self.cursor.next();
                return self.matched(v, sink);
            }
            if !*in_index.get_or_insert_with(|| self.old.has_key(key)) {
                return Ok(None);
            }
            self.charge()?;
            let q = old_key.with_bytes(|b| {
                if let Some(q) = self.keys.lookup(b) {
                    return Ok(q);
                }
                let q = self.queues.len();
                self.queues.try_reserve(1)?;
                self.queues.push(VecDeque::new());
                self.keys.insert(b, q)?;
                Ok::<_, CoreFault>(q)
            })?;
            self.queues[q].try_reserve(1)?;
            self.queues[q].push_back(v);
            self.unconsumed.insert(v.1);
            self.cursor.next();
        }
        Ok(None)
    }
    fn moves(
        &mut self,
        sink: &mut impl FnMut(KeyedEdit) -> Result<(), CoreFault>,
    ) -> Result<(), CoreFault> {
        if self.runs.windows(2).all(|w| w[0].start < w[1].start) {
            self.runs.clear();
            return Ok(());
        }
        // Disjoint runs of consecutive old ranks have a weighted LIS. Keeping
        // the longest subsequence minimizes moves even for a rotation by one.
        let n = self.runs.len();
        let mut starts: Vec<_> = self.runs.iter().map(|r| r.start).collect();
        starts.sort_unstable();
        let mut sums = vec![(0, 0); n + 1];
        let mut prev = Vec::with_capacity(n);
        let mut best = (0, 0);
        for (i, r) in self.runs.iter().enumerate() {
            let rank = starts.binary_search(&r.start).unwrap() + 1;
            let mut p = rank - 1;
            let mut prior = (0, 0);
            while p > 0 {
                prior = prior.max(sums[p]);
                p &= p - 1;
            }
            prev.push(prior.1);
            let here = (prior.0 + r.len, i + 1);
            best = best.max(here);
            let mut p = rank;
            while p <= n {
                sums[p] = sums[p].max(here);
                p += p & p.wrapping_neg();
            }
        }
        let mut keep = best.1;
        let mut anchor = self.cursor.peek().map(|v| v.1);
        for (i, r) in self.runs.drain(..).enumerate().rev() {
            if i + 1 == keep {
                keep = prev[i];
                anchor = Some(self.old.order().select_logical(r.start as u32)?);
            } else {
                for j in (r.start..r.start + r.len).rev() {
                    let id = self.old.order().select_logical(j as u32)?;
                    sink(KeyedEdit::MoveBefore { id, anchor })?;
                    anchor = Some(id);
                }
            }
        }
        Ok(())
    }
    pub fn finish(
        mut self,
        sink: &mut impl FnMut(KeyedEdit) -> Result<(), CoreFault>,
    ) -> Result<IngestionCounters, CoreFault> {
        self.moves(sink)?;
        for id in self.unconsumed.into_iter().chain(self.cursor.map(|v| v.1)) {
            sink(KeyedEdit::Delete(id))?
        }
        #[cfg(debug_assertions)]
        {
            self.counts.key_operations = self.keys.operations();
        }
        #[cfg(debug_assertions)]
        return Ok(self.counts);
        #[cfg(not(debug_assertions))]
        Ok(IngestionCounters::default())
    }
}
