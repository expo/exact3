/// The selected stack of a tabbed router, at the same commit as its retained visits.
#[derive(Clone, Copy, Debug)]
pub struct PresentedStack<'a> {
    /// The tab's declared root route, using the same one-based identity as `Entry::route`.
    pub route: u32,
    /// Visit identities in the selected stack, root first.
    pub visits: &'a [u64],
    /// The first visit in each retained tab stack.
    pub roots: &'a std::collections::BTreeSet<u64>,
}

/// Pre-indexed selected stack for O(1) per-visit selection lookup (LLP 1209 D3).
#[cfg(any(all(exact_native, feature = "kernel", not(exact_core_no_std)), test))]
pub(crate) struct PresentedIndex {
    route: u32,
    positions: std::collections::HashMap<u64, u32>,
}

#[cfg(any(all(exact_native, feature = "kernel", not(exact_core_no_std)), test))]
impl PresentedStack<'_> {
    pub(crate) fn index(&self) -> crate::Refused<PresentedIndex> {
        self.index_counted(|| {})
    }

    #[inline(always)]
    fn index_counted(&self, mut step: impl FnMut()) -> crate::Refused<PresentedIndex> {
        let mut positions = std::collections::HashMap::with_capacity(self.visits.len());
        for (order, &visit) in self.visits.iter().enumerate() {
            step();
            positions.insert(visit, crate::entry_order(order)?);
        }
        Ok(PresentedIndex { route: self.route, positions })
    }
}

impl crate::Entry {
    /// In a tabbed router's revision, a nonzero `presented_stack` names the selected
    /// stack and `order` orders its rows. A zero marks a retained, unpresented visit.
    /// Untabbed routers use zero throughout and group entries by their explicit outlet.
    pub fn stack(&self) -> Option<u32> {
        (self.presented_stack != 0).then_some(self.presented_stack)
    }

    #[cfg(any(all(exact_native, feature = "kernel", not(exact_core_no_std)), test))]
    pub(crate) fn with_indexed_selection(self, selection: Option<&PresentedIndex>) -> Self {
        self.select_indexed_counted(selection, || {})
    }

    #[cfg(any(all(exact_native, feature = "kernel", not(exact_core_no_std)), test))]
    #[inline(always)]
    fn select_indexed_counted(
        mut self,
        selection: Option<&PresentedIndex>,
        mut compared: impl FnMut(),
    ) -> Self {
        if let Some(index) = selection {
            self.order = 0;
            compared();
            if let Some(&order) = index.positions.get(&self.visit) {
                self.presented_stack = index.route;
                self.order = order;
            }
        }
        self
    }

    #[cfg(test)]
    fn select_linear(
        mut self,
        selection: Option<PresentedStack<'_>>,
        mut compared: impl FnMut(),
    ) -> crate::Refused<Self> {
        if let Some(stack) = selection {
            self.order = 0;
            if let Some(order) = stack.visits.iter().position(|visit| {
                compared();
                *visit == self.visit
            }) {
                self.presented_stack = stack.route;
                self.order = crate::entry_order(order)?;
            }
        }
        Ok(self)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{collections::BTreeSet, time::Instant};

    #[test]
    fn selection_comparisons_for_return_scale_with_retained_visits() {
        let mut readings = Vec::new();
        for count in [8_u64, 64] {
            let visits = (1..=count).collect::<Vec<_>>();
            let roots = BTreeSet::from([1]);
            let selected = PresentedStack { route: 1, visits: &visits, roots: &roots };
            let mut comparisons = 0;
            let start = Instant::now();
            let indexed = selected.index_counted(|| comparisons += 1).unwrap();
            for (order, &visit) in visits.iter().enumerate() {
                let entry = crate::Entry::new(visit, 1, 0, order as u32, 0, 1, 0, 0)
                    .select_indexed_counted(Some(&indexed), || comparisons += 1);
                assert_eq!((entry.stack(), entry.order), (Some(1), order as u32));
            }
            eprintln!(
                "{count} retained visits: {comparisons} selection comparisons in {:?}",
                start.elapsed()
            );
            readings.push((count, comparisons));
        }
        assert!(
            readings.iter().all(|&(visits, comparisons)| comparisons <= 2 * visits),
            "one Return spends at most two selection comparisons per retained visit: {readings:?}"
        );
    }

    #[test]
    fn seeded_linear_selection_exceeds_o_v_bound() {
        let visits = (1..=64_u64).collect::<Vec<_>>();
        let roots = BTreeSet::from([1]);
        let selected = PresentedStack { route: 1, visits: &visits, roots: &roots };
        let mut comparisons = 0u64;
        for (order, &visit) in visits.iter().enumerate() {
            let _ = crate::Entry::new(visit, 1, 0, order as u32, 0, 1, 0, 0)
                .select_linear(Some(selected), || comparisons += 1)
                .unwrap();
        }
        assert!(comparisons > 2 * 64, "linear scan should exceed O(V) bound: {comparisons}");
    }
}
