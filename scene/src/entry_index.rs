//! The retained part of navigation validation and input coverage, allocated when entries arrive.
//! Every relation is a range of one ordered set, tagged in the first word of its keys, so the
//! set's code is linked once for all of them.
use crate::*;
use std::collections::BTreeSet;
use std::ops::Range;

/// A relation's key: its tag and first field in one word, then two more.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Key(u64, u64, u64);

// Ordered by hand rather than as a tuple, so the comparison is linked as the scene's own code.
impl Ord for Key {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        self.0.cmp(&other.0).then(self.1.cmp(&other.1)).then(self.2.cmp(&other.2))
    }
}

impl PartialOrd for Key {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

/// (node, visit, 0): the entry names the node as its content or outlet.
const REF: u64 = 0;
/// (outlet, order, visit): the entry's place in its outlet.
const OUTLET: u64 = 1 << 56;
/// (outlet, order, 0): the outlet's top order.
const TOP: u64 = 2 << 56;
/// (0, visit, node << 1 | sheet): what the placed entry does to its content.
const EFFECT: u64 = 3 << 56;
/// (node, visit, 0): a covered entry shows the node.
const COVERED: u64 = 4 << 56;
/// (node, visit, 0): a top modal entry shows the node.
const MODAL: u64 = 5 << 56;
/// (order, visit, outlet): a selected tab's entry.
#[cfg(exact_native)]
const SELECTED: u64 = 6 << 56;
/// (order, visit, outlet): a placed entry.
#[cfg(not(exact_native))]
const BOUND: u64 = 6 << 56;
/// (order, visit, 0): an entry not yet placed.
#[cfg(not(exact_native))]
const UNBOUND: u64 = 7 << 56;
/// (selected << 55 | modal_group, order, visit): an entry belonging to a modal presentation group.
const MODAL_ENTRY: u64 = 8 << 56;
#[cfg(not(exact_native))]
const TAG: u64 = 0xff << 56;
/// Every key below the all-maximum one, which no relation holds: a walk over a whole set of
/// `Key(x, 0, 0)` through the range code the index already links.
const ALL: Range<Key> = Key(0, 0, 0)..Key(u64::MAX, u64::MAX, u64::MAX);

#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct EntryIndex(BTreeSet<Key>);

/// An entry's order in its outlet: stack order, then visit.
fn order(entry: Entry) -> (u64, u64) {
    (u64::from(entry.stack_order()), entry.visit)
}

/// Whether `entry` belongs to a modal presentation group (the modal root or a pushed descendant).
fn is_modal_group(entry: Entry) -> bool {
    entry.modal_group != 0
}

/// Whether `entry` acts as a modal root or descendant for inert escape and chrome blocking.
fn is_modal(entry: Entry) -> bool {
    entry.modal_group != 0 || entry.presentation == Presentation::Sheet as u32
}

/// An entry's `(outlet, column)` partition, and whether it sits in a selected tab's stack (`LLP 1212.000` D2).
fn outlet(entry: Entry) -> u64 {
    #[cfg(exact_native)]
    let selected = entry.stack().is_some();
    #[cfg(not(exact_native))]
    let selected = false;
    (u64::from(entry.outlet) << 3) | (u64::from(entry.column & 3) << 1) | u64::from(selected)
}

/// First word of a `MODAL_ENTRY` key for `entry`.
fn modal_entry_word(entry: Entry) -> u64 {
    #[cfg(exact_native)]
    let selected = u64::from(entry.stack().is_some()) << 55;
    #[cfg(not(exact_native))]
    let selected = 0u64;
    MODAL_ENTRY | selected | u64::from(entry.modal_group)
}

/// The keys whose first word is `a`, and whose second is `b` when given.
fn prefix(a: u64, b: Option<u64>) -> Range<Key> {
    match b {
        Some(b) if b < u64::MAX => Key(a, b, 0)..Key(a, b + 1, 0),
        _ => Key(a, b.unwrap_or(0), 0)..Key(a + 1, 0, 0),
    }
}

/// Every key of a relation.
fn relation(tag: u64) -> Range<Key> {
    Key(tag, 0, 0)..Key(tag + (1 << 56), 0, 0)
}

impl EntryIndex {
    fn set(&mut self, key: Key, present: bool) {
        if present {
            self.0.insert(key);
        } else {
            self.0.remove(&key);
        }
    }

    fn first(&self, keys: Range<Key>) -> Option<Key> {
        self.0.range(keys).next().copied()
    }

    fn last(&self, keys: Range<Key>) -> Option<Key> {
        self.0.range(keys).next_back().copied()
    }

    /// The visits whose entry names `node` as its content or outlet.
    pub(crate) fn referring(&self, node: u32) -> impl Iterator<Item = u64> + '_ {
        self.0.range(prefix(REF | u64::from(node), None)).map(|key| key.1)
    }

    /// The outlet of the last placed visit before `order`, in any outlet.
    #[cfg(not(exact_native))]
    fn previous_outlet(&self, (order, visit): (u64, u64)) -> u64 {
        self.last(Key(BOUND, 0, 0)..Key(BOUND | order, visit, 0)).map_or(0, |key| key.2 << 1)
    }

    /// Add or drop an entry's references and places, noting each outlet whose top can change.
    fn place(&mut self, entry: Entry, present: bool, affected: &mut BTreeSet<Key>) {
        let (order, visit) = order(entry);
        for node in references(entry) {
            self.set(Key(REF | u64::from(node), visit, 0), present);
        }
        if is_modal_group(entry) {
            self.set(Key(modal_entry_word(entry), order, visit), present);
        }
        #[cfg(not(exact_native))]
        {
            // An unplaced visit follows the last placed visit, even across outlets.
            affected.insert(Key(self.previous_outlet((order, visit)), 0, 0));
            if entry.node == 0 {
                return self.set(Key(UNBOUND | order, visit, 0), present);
            }
            self.set(
                Key(
                    BOUND | order,
                    visit,
                    (u64::from(entry.outlet) << 2) | u64::from(entry.column & 3),
                ),
                present,
            );
        }
        #[cfg(exact_native)]
        if entry.stack().is_some() {
            self.set(Key(SELECTED | order, visit, u64::from(entry.outlet)), present);
        }
        let outlet = outlet(entry);
        affected.insert(Key(outlet, 0, 0));
        self.set(Key(OUTLET | outlet, order, visit), present);
    }

    fn top(&self, outlet: u64) -> Option<u64> {
        let last = self.last(prefix(OUTLET | outlet, None)).map(|key| (key.1, key.2));
        #[cfg(not(exact_native))]
        if last.is_some() || outlet >> 3 == 0 {
            // The unplaced visits after the top and before the next placed visit join it.
            let from = |tag| last.map_or(Key(tag, 0, 0), |(o, v)| prefix(tag | o, Some(v)).end);
            let next = self.first(from(BOUND)..relation(BOUND).end);
            let until =
                next.map_or(relation(UNBOUND).end, |key| Key(key.0 & !TAG | UNBOUND, key.1, 0));
            if let Some(key) = self.last(from(UNBOUND)..until) {
                return Some(key.0 & !TAG);
            }
        }
        last.map(|(order, _)| order)
    }

    /// `(tabbed, pending, modal_top)`: whether any tab is selected, whether the selected top
    /// waits for its outlet, and the top `(modal_group, stack_order)` among active modal-group
    /// entries (`LLP 1212` D3).
    fn mode(&self) -> (bool, bool, Option<(u32, u64)>) {
        #[cfg(exact_native)]
        let (tabbed, pending) = {
            let selected = self.last(relation(SELECTED));
            selected.map_or((false, false), |key| (true, key.2 == 0))
        };
        #[cfg(not(exact_native))]
        let (tabbed, pending) = (false, false);
        let modal_range = if tabbed {
            Key(MODAL_ENTRY | (1 << 55), 0, 0)..Key(MODAL_ENTRY + (1 << 56), 0, 0)
        } else {
            relation(MODAL_ENTRY)
        };
        let modal_top = self.last(modal_range).map(|key| (key.0 as u32, key.1));
        (tabbed, pending, modal_top)
    }

    // Kept out of line: it touches no field whose place differs between the scene crates.
    #[inline(never)]
    pub(crate) fn update(
        &mut self,
        changes: impl IntoIterator<Item = (Option<Entry>, Option<Entry>)>,
        entries: &Rows<Entry>,
        covered: &mut Ids,
        modals: &mut Ids,
        #[cfg(test)] keep_empty_top: bool,
    ) {
        let previous_mode = self.mode();
        let mut affected = BTreeSet::<Key>::new();
        let mut visits = BTreeSet::<Key>::new();
        for (old, new) in changes {
            for (entry, present) in [(old, false), (new, true)] {
                if let Some(entry) = entry {
                    self.place(entry, present, &mut affected);
                    visits.insert(Key(entry.visit, 0, 0));
                }
            }
        }

        let mode = self.mode();
        for &Key(outlet, ..) in affected.range(ALL) {
            let previous = self.first(prefix(TOP | outlet, None)).map(|key| key.1);
            let next = self.top(outlet);
            if previous != next {
                for (order, present) in [(previous, false), (next, true)] {
                    if let Some(order) = order {
                        #[cfg(test)]
                        if !present && next.is_none() && keep_empty_top {
                            continue;
                        }
                        self.set(Key(TOP | outlet, order, 0), present);
                        let rows = self.0.range(prefix(OUTLET | outlet, Some(order)));
                        visits.extend(rows.map(|key| Key(key.2, 0, 0)));
                    }
                }
            }
        }
        if mode != previous_mode {
            // A tab change, pending top, or modal-group top change alters which outlet tops
            // or modal entries take input.
            for &Key(top, order, _) in self.0.range(relation(TOP)) {
                let rows = self.0.range(prefix(top - TOP + OUTLET, Some(order)));
                visits.extend(rows.map(|key| Key(key.2, 0, 0)));
            }
            for (modal_group, order) in [previous_mode.2, mode.2].into_iter().flatten() {
                let selected_bits =
                    if mode.0 || previous_mode.0 { [0u64, 1 << 55] } else { [0u64, 0u64] };
                for bit in selected_bits {
                    let rows = self
                        .0
                        .range(prefix(MODAL_ENTRY | bit | u64::from(modal_group), Some(order)));
                    visits.extend(rows.map(|key| Key(key.2, 0, 0)));
                }
            }
        }

        let (tabbed, pending, modal_top) = mode;
        for &Key(visit, ..) in visits.range(ALL) {
            if let Some(effect) = self.first(prefix(EFFECT, Some(visit))) {
                self.0.remove(&effect);
                let (node, sheet) = (effect.2 >> 1, effect.2 & 1 != 0);
                let (tag, ids) =
                    if sheet { (MODAL, &mut *modals) } else { (COVERED, &mut *covered) };
                self.0.remove(&Key(tag | node, visit, 0));
                if self.first(prefix(tag | node, None)).is_none() {
                    ids.remove(&(node as u32));
                }
            }
            #[cfg(test)]
            entries.count(|sample| sample.entry_reads += 1);
            let Some(&(entry, _)) = entries.get(&visit).filter(|(entry, _)| entry.node != 0) else {
                continue;
            };
            let outlet = outlet(entry);
            let order = u64::from(entry.stack_order());
            let covered_entry = if pending || (tabbed && outlet & 1 == 0) {
                true
            } else if let Some((top_group, top_order)) = modal_top {
                !(entry.modal_group == top_group && order == top_order)
            } else {
                self.first(prefix(TOP | outlet, None)).map(|key| key.1) != Some(order)
            };
            let sheet = if covered_entry {
                false
            } else if is_modal(entry) {
                true
            } else {
                continue;
            };
            let node = u64::from(entry.node);
            self.0.insert(Key(EFFECT, visit, node << 1 | u64::from(sheet)));
            let (tag, ids) = if sheet { (MODAL, &mut *modals) } else { (COVERED, &mut *covered) };
            self.0.insert(Key(tag | node, visit, 0));
            ids.insert(entry.node);
        }
    }

    /// Each node's referring visits.
    #[cfg(test)]
    pub(crate) fn refs(&self) -> BTreeMap<u32, BTreeSet<u64>> {
        let mut refs = BTreeMap::<u32, BTreeSet<u64>>::new();
        for &Key(node, visit, _) in self.0.range(relation(REF)) {
            refs.entry(node as u32).or_default().insert(visit);
        }
        refs
    }
}

fn references(entry: Entry) -> impl Iterator<Item = u32> {
    [entry.node, if entry.outlet == entry.node { 0 } else { entry.outlet }]
        .into_iter()
        .filter(|&node| node != 0)
}
