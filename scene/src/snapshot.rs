//! A consumer's copy: the last revision it applied, never a model of its own. It applies a
//! revision whole or not at all; `read.rs` answers from what it applied.
#[cfg(exact_core_no_std)]
#[allow(unused_imports)]
use crate::no_std_prelude::*;
use crate::sides::{decode, Pass};
use crate::*;
#[cfg(exact_core_no_std)]
type IdMap<K, V> = alloc::collections::BTreeMap<K, V>;
#[cfg(not(exact_core_no_std))]
type IdMap<K, V> =
    std::collections::HashMap<K, V, std::hash::BuildHasherDefault<exact_schema::IdHasher>>;

/// Test-only mutation seeds for W1 (refusal isolation) and W10 (excess work).
#[cfg(test)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum ApplySeed {
    #[default]
    None,
    /// Reference clone path: clones every retained side table before mutating.
    CloneReference,
    CopySides,
    RebuildCoverage,
    WalkUnchangedParents,
    /// Membership seed: tests each referring visit against the change's entry removals by a
    /// scan of the list, as the code before the removals were indexed did.
    ScanRemovals,
    /// Copy seed: clones only the retained text table.
    CopyTexts,
    /// Leave an outlet's top behind when its last visit leaves.
    KeepEmptyTop,
    /// Refusal seed: omits ahead-validation for `Label`, validating it mid-commit after `Text`.
    DeferLabelCheckToCommit,
}

#[cfg(not(test))]
pub(crate) type NavigationChanges = Vec<(Option<Entry>, Option<Entry>)>;
#[cfg(test)]
pub(crate) struct NavigationChanges {
    entries: Vec<(Option<Entry>, Option<Entry>)>,
    keep_empty_top: bool,
}

#[derive(Clone, Debug, Default)]
pub struct Snapshot {
    /// The last applied revision's header; revision 0 before the first.
    pub header: Header,
    pub(crate) roots: Vec<u32>,
    pub(crate) items: IdMap<u32, Item>,
    /// Each non-root node's parent.
    pub(crate) parents: BTreeMap<u32, u32>,
    pub(crate) sides: Sides,
    /// The content nodes of entries covered by a later entry in their outlet: inert.
    pub(crate) covered: Ids,
    pub(crate) authored_inert: u32,
    pub(crate) modals: Ids,
    /// Navigation references, outlet order and sheet membership, allocated with the first entry.
    #[cfg(all(not(exact_core_no_std), any(not(target_os = "ios"), exact_native)))]
    pub(crate) entry_index: Option<Box<crate::entry_index::EntryIndex>>,
    /// Side rows touched or copied by delta applies in the selected development build.
    #[cfg(any(test, exact_canvas_measure))]
    pub copied_side_rows: usize,
    #[cfg(test)]
    pub(crate) work: crate::apply_work::Counter,
}

impl Snapshot {
    /// Apply a revision entirely or not at all: a change whose base is the held revision, or
    /// a whole snapshot newer than it.
    pub fn apply(&mut self, r: &Revision) -> Refusal {
        self.apply_inner(
            r,
            #[cfg(test)]
            ApplySeed::None,
        )
    }

    #[cfg(test)]
    pub(crate) fn apply_seeded(&mut self, r: &Revision, seed: ApplySeed) -> Refusal {
        if seed == ApplySeed::CloneReference {
            return self.apply_reference::<true, false>(r);
        }
        self.apply_inner(r, seed)
    }

    fn apply_inner(&mut self, r: &Revision, #[cfg(test)] seed: ApplySeed) -> Refusal {
        let (h, held, whole) = (&r.header, &self.header, r.header.whole != 0);
        if h.schema != SCHEMA {
            return Err(format!("schema {} is not {SCHEMA}; rebuild the host's readers", h.schema));
        }
        if held.revision == 0 && !whole {
            return Err("a change before any whole snapshot; publish whole first".into());
        }
        if held.revision != 0 && (h.session, h.generation) != (held.session, held.generation) {
            return Err("another session or generation's revision; restart this consumer".into());
        }
        if !(whole || h.base == held.revision) || h.revision <= held.revision {
            let (n, b, at) = (h.revision, h.base, held.revision);
            return Err(format!("revision {n} on base {b} does not follow the held {at}; publish against the last acknowledged"));
        }
        if whole && !r.removals.is_empty() {
            return Err("a whole snapshot removes nothing; send removals in a change".into());
        }
        let mut removal_mask = 0u64;
        for x in &r.removals {
            if Table::of(x.table).is_none() {
                return Err(format!("removes {} from table {}, which the scene does not name; rebuild the host's readers", x.key, x.table));
            }
            removal_mask |= 1u64 << x.table;
        }
        let empty_delta = !whole
            && h.roots as usize == self.roots.len()
            && r.children == self.roots
            && r.size() == size_of::<Header>() + size_of_val(r.children.as_slice());
        if empty_delta {
            self.header = *h;
            return Ok(());
        }
        let (roots, items, rows) = decode(r)?;
        let gone = self.removed(&r.removals)?;
        self.generations(&items, &gone, whole)?;
        // A whole snapshot is checked and installed against an empty scene; a refusal puts the
        // held one back.
        let held = whole.then(|| core::mem::take(self));
        #[cfg(test)]
        if let Some(held) = &held {
            self.work = held.work.clone();
            self.sides.track_work(&self.work);
        }
        let result = self.change(
            r,
            (roots, items, rows),
            &gone,
            removal_mask,
            #[cfg(test)]
            seed,
        );
        if let (Err(_), Some(held)) = (&result, held) {
            *self = held;
        }
        result
    }

    /// Check a decoded revision against what is held, then commit it: nothing held changes
    /// before every check has passed, and the commit moves the revision's rows in place.
    fn change(
        &mut self,
        r: &Revision,
        (roots, items, mut rows): crate::sides::Decoded,
        gone: &Ids,
        removal_mask: u64,
        #[cfg(test)] seed: ApplySeed,
    ) -> Refusal {
        let h = &r.header;
        #[cfg(test)]
        let walk_all = seed == ApplySeed::WalkUnchangedParents;
        #[cfg(not(test))]
        let walk_all = false;
        let parents = match self.tree(&roots, &items, gone, walk_all) {
            Ok(parents) => parents,
            // A refusal names what a walk of every listed node names.
            Err(e) => return Err(self.tree(&roots, &items, gone, true).err().unwrap_or(e)),
        };
        let ids: Ids = items.iter().map(|i| i.node.node).collect();
        let after =
            |n: u32| ids.contains(&n) || (self.items.contains_key(&n) && !gone.contains(&n));
        #[cfg(any(test, exact_canvas_measure))]
        let mut touched = 0usize;
        #[cfg(test)]
        let _copied = (seed == ApplySeed::CopySides).then(|| self.sides.clone());
        #[cfg(test)]
        let _texts = (seed == ApplySeed::CopyTexts).then(|| self.sides.texts.clone());
        #[cfg(test)]
        rows.track_work(&self.work);
        let pass =
            |held: &mut Sides,
             rows: &mut Sides,
             commit: bool,
             #[cfg(any(test, exact_canvas_measure))] touched: &mut usize| {
                let mut pass = Pass {
                    held,
                    rows,
                    removals: &r.removals,
                    removal_mask,
                    gone,
                    after: &after,
                    commit,
                    result: Ok(()),
                    #[cfg(any(test, exact_canvas_measure))]
                    touched,
                    #[cfg(test)]
                    defer_label: seed == ApplySeed::DeferLabelCheckToCommit,
                };
                each_side(&mut pass);
                pass.result
            };
        pass(
            &mut self.sides,
            &mut rows,
            false,
            #[cfg(any(test, exact_canvas_measure))]
            &mut touched,
        )?;
        if let Some(visit) = self.unbound_entry(
            &rows.entries,
            &r.removals,
            removal_mask,
            gone,
            &ids,
            &after,
            #[cfg(any(test, exact_canvas_measure))]
            &mut touched,
            #[cfg(test)]
            seed,
        ) {
            return Err(format!("entry {visit} names a node with no record; publish it"));
        }
        let entry_changes = self.navigation_changes(&rows.entries, &r.removals, removal_mask);
        #[cfg(test)]
        let entry_changes =
            NavigationChanges { keep_empty_top: seed == ApplySeed::KeepEmptyTop, ..entry_changes };
        pass(
            &mut self.sides,
            &mut rows,
            true,
            #[cfg(any(test, exact_canvas_measure))]
            &mut touched,
        )?;
        self.update_navigation(entry_changes);
        for g in gone {
            self.remove_item(g);
            self.parents.remove(g);
        }
        for item in items {
            self.put_item(item);
        }
        self.parents.extend(parents);
        roots.iter().for_each(|r| _ = self.parents.remove(r));
        (self.roots, self.header) = (roots, *h);
        #[cfg(test)]
        if seed == ApplySeed::RebuildCoverage {
            self.cover_reference();
        }
        // Only a change's work is counted; a whole snapshot installs everything.
        #[cfg(any(test, exact_canvas_measure))]
        if h.whole == 0 {
            self.copied_side_rows += touched;
            #[cfg(test)]
            self.work.count(|work| work.side_rows += touched);
        }
        Ok(())
    }

    /// Smallest visit id of any post-apply `Entry` whose nonzero `node` or `outlet` has no node.
    #[allow(clippy::too_many_arguments)]
    fn unbound_entry(
        &self,
        new_entries: &Rows<Entry>,
        removals: &[Removal],
        removal_mask: u64,
        gone: &Ids,
        ids: &Ids,
        after: &dyn Fn(u32) -> bool,
        #[cfg(any(test, exact_canvas_measure))] touched: &mut usize,
        #[cfg(test)] seed: ApplySeed,
    ) -> Option<u64> {
        let mut first = None::<u64>;
        let mut note = |visit: u64| first = Some(first.map_or(visit, |best| best.min(visit)));
        for (&visit, (e, _)) in new_entries {
            #[cfg(test)]
            self.work.count(|work| work.entry_reads += 1);
            #[cfg(any(test, exact_canvas_measure))]
            {
                *touched += 1;
            }
            if [e.node, e.outlet].iter().any(|&n| n != 0 && !after(n)) {
                note(visit);
                break;
            }
        }
        if self.sides.entries.is_empty() || gone.is_empty() {
            return first;
        }
        // The entries this change removes. A held entry that names a removed node must be among
        // them or sent again. They are indexed once, in the entry table's own map type, so each
        // test is one search and links no B-tree code the table does not already link.
        let mut removed = Rows::<Entry>::new();
        if removal_mask & (1u64 << Table::Entry as u32) != 0 {
            for r in removals {
                if r.table == Table::Entry as u32 {
                    removed.insert(r.key, Default::default());
                }
            }
        }
        #[cfg(test)]
        let scanned: Vec<u64> = removed.keys().copied().collect();
        let kept = |visit: &u64| {
            #[cfg(test)]
            if seed == ApplySeed::ScanRemovals {
                let at = scanned.iter().position(|v| v == visit);
                self.work.count(|work| work.removal_probes += at.map_or(scanned.len(), |i| i + 1));
                return at.is_none() && !new_entries.contains_key(visit);
            }
            #[cfg(test)]
            self.work.count(|work| work.removal_probes += 1);
            !removed.contains_key(visit) && !new_entries.contains_key(visit)
        };
        #[cfg(all(not(exact_core_no_std), any(not(target_os = "ios"), exact_native)))]
        if let Some(index) = &self.entry_index {
            for g in gone.iter().filter(|g| !ids.contains(g)) {
                for visit in index.referring(*g) {
                    #[cfg(test)]
                    self.work.count(|work| work.entry_reads += 1);
                    #[cfg(any(test, exact_canvas_measure))]
                    {
                        *touched += 1;
                    }
                    if kept(&visit) {
                        note(visit);
                        break;
                    }
                }
            }
        }
        // Portable Entry rows are also accepted in the core iOS / no_std catalogue.
        #[cfg(any(exact_core_no_std, all(target_os = "ios", not(exact_native))))]
        if let Some(visit) = self.held_unbound(gone, ids, kept) {
            note(visit);
        }
        first
    }

    /// The core iOS / no_std catalogue keeps no entry index, so it finds a held entry that names a
    /// removed node, and is neither removed nor sent again, by reading every held entry.
    #[cfg(any(test, exact_core_no_std, all(target_os = "ios", not(exact_native))))]
    fn held_unbound(&self, gone: &Ids, ids: &Ids, kept: impl Fn(&u64) -> bool) -> Option<u64> {
        let (&visit, _) = self.sides.entries.iter().find(|&(visit, (entry, _))| {
            #[cfg(test)]
            self.work.count(|work| work.entry_reads += 1);
            [entry.node, entry.outlet]
                .iter()
                .any(|n| *n != 0 && gone.contains(n) && !ids.contains(n))
                && kept(visit)
        })?;
        Some(visit)
    }

    pub(crate) fn navigation_changes(
        &self,
        incoming: &Rows<Entry>,
        removals: &[Removal],
        removal_mask: u64,
    ) -> NavigationChanges {
        let changes = navigation_changes(&self.sides.entries, incoming, removals, removal_mask);
        #[cfg(test)]
        let changes = NavigationChanges { entries: changes, keep_empty_top: false };
        changes
    }

    pub(crate) fn update_navigation(&mut self, changes: NavigationChanges) {
        #[cfg(test)]
        let NavigationChanges { entries: changes, keep_empty_top: _keep_empty_top } = changes;
        if changes.is_empty() {
            return;
        }
        if self.sides.entries.is_empty() {
            self.clear_navigation();
            return;
        }
        #[cfg(all(not(exact_core_no_std), any(not(target_os = "ios"), exact_native)))]
        self.entry_index.get_or_insert_with(Default::default).update(
            changes,
            &self.sides.entries,
            &mut self.covered,
            &mut self.modals,
            #[cfg(test)]
            _keep_empty_top,
        );
        #[cfg(any(exact_core_no_std, all(target_os = "ios", not(exact_native))))]
        self.cover_reference();
    }

    fn clear_navigation(&mut self) {
        #[cfg(all(not(exact_core_no_std), any(not(target_os = "ios"), exact_native)))]
        {
            self.entry_index = None;
        }
        self.covered.clear();
        self.modals.clear();
    }

    /// Whether this revision carries any authored inert flags.
    #[inline]
    pub fn has_authored_inert(&self) -> bool {
        self.authored_inert != 0
    }

    /// Whether this revision carries any platform-covered side rows.
    #[inline]
    pub fn has_covered(&self) -> bool {
        #[cfg(exact_native)]
        {
            !Covered::of(&self.sides).is_empty()
        }
        #[cfg(not(exact_native))]
        {
            false
        }
    }

    pub(crate) fn put_item(&mut self, item: Item) {
        let inert = item.node.flags & flag::AUTHOREDINERT != 0;
        let previous = self.items.insert(item.node.node, item);
        let was_inert = previous.is_some_and(|item| item.node.flags & flag::AUTHOREDINERT != 0);
        self.authored_inert = self.authored_inert - u32::from(was_inert) + u32::from(inert);
    }

    pub(crate) fn remove_item(&mut self, id: &u32) -> Option<Item> {
        let previous = self.items.remove(id);
        self.authored_inert -= u32::from(
            previous.as_ref().is_some_and(|item| item.node.flags & flag::AUTHOREDINERT != 0),
        );
        previous
    }

    /// Advance a Canvas-only publication. The producer keeps the held root
    /// identities and sends no scene mutations with the drawing rows.
    #[cfg(exact_apple_canvas)]
    pub fn advance_drawing(&mut self, r: &Revision) -> Refusal {
        let h = &r.header;
        check_header(&self.header, h)?;
        let roots = h.roots as usize;
        if h.whole != 0
            || h.tables != 0
            || h.roots != self.header.roots
            || r.children.len() != roots
            || r.size() != size_of::<Header>() + size_of::<u32>() * roots
        {
            return Err(
                "a drawing-only publication changes the scene; apply its scene rows first".into()
            );
        }
        self.header = *h;
        Ok(())
    }

    /// The nodes a change removes, each held at the generation it names.
    fn removed(&self, removals: &[Removal]) -> Refused<Ids> {
        let mut gone = Ids::new();
        for r in removals.iter().filter(|r| r.table == Table::Node as u32) {
            let (node, generation) = (r.key as u32, (r.key >> 32) as u32);
            let held = self.items.get(&node).is_some_and(|i| i.node.generation == generation);
            if !held || !gone.insert(node) {
                return Err(format!("removes node {node} generation {generation}, which is not held; republish whole"));
            }
        }
        Ok(gone)
    }

    /// A node's generation never goes back. A greater one replaces the held node: a whole
    /// snapshot replaces everything, and a change removes the old node in the same revision.
    fn generations(&self, items: &[Item], gone: &Ids, whole: bool) -> Refusal {
        let holds = |n: &Node| Some((*n, self.items.get(&n.node)?.node.generation));
        for (n, held) in items.iter().filter_map(|i| holds(&i.node)) {
            let (at, removed) = (n.generation, gone.contains(&n.node));
            if at < held || (removed && at == held) {
                return Err(format!("node {} generation {at} is stale against the held {held}; publish from the settled kernel", n.node));
            }
            if at > held && !removed && !whole {
                return Err(format!("node {} generation {at} replaces the held {held} without removing it; remove the old node in the same change", n.node));
            }
        }
        Ok(())
    }

    /// Whether these records leave one tree once applied: every node that exists is listed
    /// exactly once, by a parent or as a root, and reaches a root. Only the nodes whose
    /// listing can change are visited. Each listed node's new parent, if so.
    fn tree(
        &self,
        roots: &[u32],
        items: &[Item],
        gone: &Ids,
        walk_all: bool,
    ) -> Refused<BTreeMap<u32, u32>> {
        tree(
            (&self.items, &self.parents, &self.roots),
            roots,
            items,
            gone,
            walk_all,
            #[cfg(test)]
            &self.work,
        )
    }

    /// In each outlet only the top entry takes input; the content of the others is covered.
    /// When the selected top has no outlet yet, its previous content stays inert until placement.
    #[cfg(test)]
    pub(crate) fn cover(&mut self) {
        self.clear_navigation();
        if self.sides.entries.is_empty() {
            return;
        }
        #[cfg(all(not(exact_core_no_std), any(not(target_os = "ios"), exact_native)))]
        self.entry_index.get_or_insert_with(Default::default).update(
            self.sides.entries.values().map(|&(entry, _)| (None, Some(entry))),
            &self.sides.entries,
            &mut self.covered,
            &mut self.modals,
            false,
        );
        #[cfg(any(exact_core_no_std, all(target_os = "ios", not(exact_native))))]
        self.cover_reference();
    }

    #[cfg(any(test, exact_core_no_std, all(target_os = "ios", not(exact_native))))]
    fn cover_reference(&mut self) {
        self.modals.clear();
        self.collect_coverage::<true>(true);
    }

    #[cfg(any(test, exact_core_no_std, all(target_os = "ios", not(exact_native))))]
    fn collect_coverage<const COUNT: bool>(&mut self, track_sheets: bool) {
        self.covered.clear();
        let (mut top, mut outlet) = (BTreeMap::new(), 0);
        #[cfg(exact_native)]
        let tabbed = self.sides.entries.values().any(|(entry, _)| {
            #[cfg(test)]
            if COUNT {
                self.work.count(|work| work.entry_reads += 1);
            }
            entry.stack().is_some()
        });
        #[cfg(exact_native)]
        let mut pending = false;
        for (e, _) in self.ordered_entries::<COUNT>(
            #[cfg(all(test, exact_native))]
            (None, false),
        ) {
            #[cfg(test)]
            if COUNT {
                self.work.count(|work| work.entry_reads += 1);
            }
            #[cfg(exact_native)]
            if tabbed {
                if e.stack().is_none() {
                    continue;
                }
                pending = e.outlet == 0;
            }
            outlet = coverage_outlet(outlet, e);
            top.insert(outlet, e.stack_order());
        }
        for (entry, _) in self.sides.entries.values() {
            #[cfg(test)]
            if COUNT {
                self.work.count(|work| work.entry_reads += 1);
            }
            if entry.node == 0 {
                continue;
            }
            let order = entry.stack_order();
            let covered = top.get(&entry.outlet) != Some(&order);
            #[cfg(exact_native)]
            let covered = covered || pending || (tabbed && entry.stack().is_none());
            if covered {
                self.covered.insert(entry.node);
            } else if track_sheets && entry.presentation == Presentation::Sheet as u32 {
                self.modals.insert(entry.node);
            }
        }
    }
}

/// [`Snapshot::tree`] over the fields it reads, out of line at its one call site. A product
/// that links both scene crates carries two copies: they differ slightly, and the navigation
/// product's link map shows both.
#[inline(never)]
fn tree(
    (held_items, held_parents, held_roots): (&IdMap<u32, Item>, &BTreeMap<u32, u32>, &[u32]),
    roots: &[u32],
    items: &[Item],
    gone: &Ids,
    walk_all: bool,
    #[cfg(test)] work: &crate::apply_work::Counter,
) -> Refused<BTreeMap<u32, u32>> {
    let mut upserts = BTreeMap::new();
    if let Some(i) = items.iter().find(|i| upserts.insert(i.node.node, *i).is_some()) {
        return Err(format!("node {} has two records in one revision", i.node.node));
    }
    let after = |n| upserts.contains_key(&n) || (held_items.contains_key(&n) && !gone.contains(&n));
    let mut listed: BTreeMap<u32, Vec<Option<u32>>> = BTreeMap::new();
    for (&p, i) in &upserts {
        i.children.iter().for_each(|&c| listed.entry(c).or_default().push(Some(p)));
    }
    roots.iter().for_each(|&r| listed.entry(r).or_default().push(None));
    let held = |n: &u32| held_items.get(n).map(|i| i.children.clone()).unwrap_or_default();
    let changed = upserts.keys().chain(gone);
    let touched: Ids = (changed.clone().flat_map(held).chain(changed.copied()))
        .chain(held_roots.iter().chain(listed.keys()).copied())
        .collect();
    let held_parent = |n: &u32| {
        #[cfg(test)]
        work.count(|sample| sample.parent_reads += 1);
        held_parents.get(n)
    };
    let mut parents = BTreeMap::new();
    for &c in &touched {
        let mut by = listed.remove(&c).unwrap_or_default();
        let unchanged = |p: &&u32| !upserts.contains_key(p) && !gone.contains(p);
        let old_parent = held_parent(&c);
        by.extend(old_parent.filter(unchanged).map(|&p| Some(p)));
        let held = held_items.contains_key(&c) && !gone.contains(&c) && !upserts.contains_key(&c);
        let fix = match (after(c), by.as_slice()) {
            (true, [p]) if held && old_parent != p.as_ref() => {
                "moved to another parent without its record; publish every moved node"
            }
            (true, [Some(p)]) => {
                parents.insert(c, *p);
                continue;
            }
            (true, [None]) | (false, []) => continue,
            (true, []) => "has no parent and is not a root; publish every moved node",
            (true, _) => "is listed more than once; publish its old parent and list it once",
            (false, _) => "is listed but has no record; publish it or its parent",
        };
        return Err(format!("node {c} {fix}"));
    }
    let parent = |n| {
        if touched.contains(&n) {
            #[cfg(test)]
            work.count(|sample| sample.parent_reads += 1);
            parents.get(&n)
        } else {
            held_parent(&n)
        }
    };
    // A walk fails only on a cycle, and a cycle passes through a node whose parent changed, so
    // only those are walked unless `walk_all`.
    for &c in touched.iter().filter(|&&c| after(c)) {
        if !walk_all && parents.get(&c).is_none_or(|p| Some(p) == held_parent(&c)) {
            continue;
        }
        let (mut at, mut steps) = (c, 0);
        while let Some(&p) = parent(at) {
            (at, steps) = (p, steps + 1);
            if steps > held_items.len() + upserts.len() {
                return Err(format!("node {c} is its own ancestor; publish one tree"));
            }
        }
    }
    Ok(parents)
}

/// The entry rows whose references or coverage a change alters, as (held, incoming) pairs.
/// Out of line for the same reason as [`tree`].
#[inline(never)]
fn navigation_changes(
    held: &Rows<Entry>,
    incoming: &Rows<Entry>,
    removals: &[Removal],
    removal_mask: u64,
) -> Vec<(Option<Entry>, Option<Entry>)> {
    let mut changes = Vec::new();
    if held.is_empty() && incoming.is_empty() {
        return changes;
    }
    for (&visit, &(new, _)) in incoming {
        #[cfg(test)]
        held.count(|sample| sample.entry_reads += 1);
        let old = held.get(&visit).map(|row| row.0);
        if old.map(entry_shape) != Some(entry_shape(new)) {
            changes.push((old, Some(new)));
        }
    }
    if removal_mask & (1u64 << Table::Entry as u32) != 0 {
        for removal in removals.iter().filter(|r| r.table == Table::Entry as u32) {
            #[cfg(test)]
            held.count(|sample| sample.entry_reads += 1);
            if !incoming.contains_key(&removal.key) {
                if let Some(&(old, _)) = held.get(&removal.key) {
                    changes.push((Some(old), None));
                }
            }
        }
    }
    changes
}

/// Fields that affect entry references or coverage. URL, route and Back guard can change alone.
fn entry_shape(entry: Entry) -> (u32, u32, u32, bool, bool) {
    #[cfg(exact_native)]
    let selected = entry.stack().is_some();
    #[cfg(not(exact_native))]
    let selected = false;
    (
        entry.stack_order(),
        entry.node,
        entry.outlet,
        entry.presentation == Presentation::Sheet as u32,
        selected,
    )
}

#[allow(dead_code, reason = "the image-only crate has no live navigation reader")]
pub(crate) fn coverage_outlet(previous: u32, entry: &Entry) -> u32 {
    if entry.node != 0 || cfg!(exact_native) {
        entry.outlet
    } else {
        previous
    }
}

/// `Snapshot::apply`'s header checks, repeated for the selected product: a shared function
/// changed the code linked into products that present no canvas.
#[cfg(exact_apple_canvas)]
fn check_header(held: &Header, h: &Header) -> Refusal {
    let whole = h.whole != 0;
    if h.schema != SCHEMA {
        return Err(format!("schema {} is not {SCHEMA}; rebuild the host's readers", h.schema));
    }
    if held.revision == 0 && !whole {
        return Err("a change before any whole snapshot; publish whole first".into());
    }
    if held.revision != 0 && (h.session, h.generation) != (held.session, held.generation) {
        return Err("another session or generation's revision; restart this consumer".into());
    }
    if !(whole || h.base == held.revision) || h.revision <= held.revision {
        let (n, b, at) = (h.revision, h.base, held.revision);
        return Err(format!("revision {n} on base {b} does not follow the held {at}; publish against the last acknowledged"));
    }
    Ok(())
}

#[cfg(test)]
#[test]
fn a_retained_modal_seed_disagrees_after_the_sheet_closes() {
    let mut scene = Snapshot::default();
    scene.put_item(Item {
        node: Node { node: 1, flags: flag::AUTHOREDINERT, ..Node::default() },
        children: vec![2],
    });
    scene.put_item(Item { node: Node { node: 2, ..Node::default() }, children: vec![] });
    scene.parents.insert(2, 1);
    scene
        .sides
        .entries
        .insert(1, (Entry::new(1, 2, 1, 0, Presentation::Sheet as u32, 0, 0, 0), String::new()));
    scene.cover();
    assert!(!scene.inert(2), "open modal escapes");
    scene.sides.entries.clear();
    let mut seeded = scene.clone();
    seeded.collect_coverage::<false>(true);
    scene.cover();
    assert!(scene.inert(2), "closed modal inherits");
    assert_ne!(seeded.inert(2), scene.inert(2), "retained modal seed");
}

#[cfg(all(
    test,
    exact_scene_colours,
    not(any(exact_native, exact_typography, exact_scene_images, exact_vectors))
))]
#[path = "apply_bench_tests.rs"]
mod apply_bench;
#[cfg(test)]
#[path = "apply_growth_tests.rs"]
mod apply_growth_tests;
#[cfg(test)]
#[path = "apply_refusal_tests.rs"]
mod apply_refusal_tests;
#[cfg(test)]
#[path = "apply_tests.rs"]
mod apply_tests;
#[cfg(test)]
#[path = "snapshot_reference_tests.rs"]
mod snapshot_reference;

#[cfg(test)]
mod tests {
    use super::*;
    use exact_kernel::{Kernel, NodeType, Offer, Op, PropId};

    #[test]
    fn an_effect_only_apply_copies_no_retained_rows() {
        for rows in [8, 64] {
            let mut kernel = Kernel::with_monospace();
            let children: Vec<_> = (2..=rows + 1).collect();
            let mut ops = vec![Op::CreateView { id: 1, node_type: NodeType::View }];
            for &id in &children {
                ops.extend([
                    Op::CreateView { id, node_type: NodeType::Text },
                    Op::SetProp { id, prop: PropId::Text, value: "Retained".into() },
                ]);
            }
            ops.extend([Op::SetChildren { id: 1, children }, Op::AttachRoot { id: 1 }]);
            kernel.apply(0, 0, &ops).unwrap();
            kernel.compute_layout(1, Offer::definite(300., 500.)).unwrap();
            let mut producer = Producer::new(1, 1).unwrap();
            let initial = producer.publish(&kernel, &Facts::default()).unwrap().unwrap();
            let h = initial.header;
            producer
                .acknowledge(&Acknowledgement::new(h.session, h.revision, h.generation))
                .unwrap();
            let mut consumer = Snapshot::default();
            consumer.apply(&initial).unwrap();
            assert_eq!(consumer.sides.texts.len(), rows as usize);
            let effect = producer.effect_revision().unwrap();
            for seed_clone in [false, true] {
                let mut held = consumer.clone();
                let start = std::time::Instant::now();
                let seed = if seed_clone { ApplySeed::CloneReference } else { ApplySeed::None };
                held.reset_work();
                held.apply_seeded(&effect, seed).unwrap();
                let copied = held.work.finish().side_rows;
                println!(
                    "{rows} retained rows, clone seed {seed_clone}: {copied} copies in {:?}",
                    start.elapsed()
                );
                assert_eq!(copied == 0, !seed_clone);
                assert_eq!(held.header, effect.header);
                assert_eq!(held.sides.texts, consumer.sides.texts);
            }
        }
    }
}
