//! A revision built from a delta that creates, removes or moves nodes (LLP 1190 C9.2): the
//! records of the created subtrees, each changed parent with its child list, the rows the
//! delta updates and the navigation entries, against the last projection and without
//! walking it. The projection's items stay in preorder: each changed parent's run of
//! changed children is one splice of the items, and the rows after it move by its length.
use super::*;
#[cfg(exact_core_no_std)]
#[allow(unused_imports)]
use crate::no_std_prelude::*;
use alloc::collections::{BTreeMap, BTreeSet};
use exact_core::scene_delta::PendingChange;
use exact_core::scene_names::{StagedNumbers, StagedOrigins};
use exact_scene::Table;
use exact_scene::{Entry, Removal, Rows, Sides};

/// Where an item of a splice's new run comes from.
enum Part {
    /// Held items, a moved child's whole subtree.
    Held(core::ops::Range<usize>),
    /// The created item at this index.
    Fresh(usize),
}

/// One parent's run of changed children: the held items it replaces and its new parts.
struct Splice {
    at: usize,
    end: usize,
    /// The parent's depth: of two splices at one place, the deeper parent's comes first.
    depth: usize,
    parts: Vec<Part>,
    /// Each held part's range and its offset in the new run, by range.
    held: Vec<(usize, usize, usize)>,
}

/// One changed parent: its place, its new child order, and its run of changed children.
struct Run {
    x: SlotId,
    ix: usize,
    depth: usize,
    ids: Vec<SlotId>,
    /// Its splices: each gap between two children that stay, with its parts.
    splices: Vec<(usize, usize, Vec<Slot>)>,
}

/// A part of a run before its created children are projected.
enum Slot {
    Held(core::ops::Range<usize>),
    Created(SlotId),
    Fresh(core::ops::Range<usize>),
}

/// A created node: its row and published frame, its item and its side rows.
struct Fresh {
    row: TextNode,
    frame: [f32; 4],
    item: Item,
    sides: Sides,
}

/// A structural revision's rows, held beside the last projection until it is published.
pub(crate) struct Built {
    numbers: StagedNumbers,
    origins: StagedOrigins,
    splices: Vec<Splice>,
    fresh: Vec<Fresh>,
    /// Each rebuilt held node: its place, number, record, new child list and side rows.
    rebuilt: Vec<(usize, u32, Node, Option<Vec<u32>>, Sides)>,
    /// Each removed node's place, number and record key.
    removed: Vec<(usize, u32, u64)>,
    entries: Rows<Entry>,
    /// Each node that becomes, stays or stops being a keyed node below an outlet.
    keyed: alloc::collections::BTreeMap<u32, Option<(u64, u32)>>,
    /// Each created or removed node with a back action.
    backs: Vec<(u32, bool)>,
    /// The held records the revision carries, each with its place.
    items: Vec<(usize, Item)>,
    rows: Sides,
    removals: Vec<Removal>,
    /// List row replacement hints `(new_node, old_node)` for host view recycling (`LLP 1250.000` D4).
    pub(crate) replaces: Vec<exact_scene::Replace>,
    /// Every held range a splice's run keeps, by its old place: start, end, the splice
    /// and the range's offset in that splice's run.
    held: Vec<(usize, usize, usize, usize)>,
    #[cfg(exact_native)]
    nav_updates: Vec<(u32, crate::native::NavUpdate)>,
    #[cfg(exact_native)]
    dialog_updates: Vec<(u32, crate::native::DialogEntry)>,
    #[cfg(exact_native)]
    has_dialogs: bool,
    #[cfg(exact_native)]
    links: Option<exact_core_plan::native_tables::NativeTables>,
    #[cfg(test)]
    defects: Defects,
}

use exact_core::scene_delta::TextNode;
use exact_scene::Node;

impl Splice {
    fn new(at: usize, end: usize, depth: usize, parts: Vec<Part>) -> Self {
        let mut held = Vec::new();
        let mut offset = 0;
        for p in &parts {
            match p {
                Part::Held(r) => {
                    held.push((r.start, r.end, offset));
                    offset += r.len();
                }
                Part::Fresh(_) => offset += 1,
            }
        }
        held.sort_unstable();
        Self {
            at,
            end,
            depth,
            parts,
            held,
        }
    }
    /// How many held items the new run keeps.
    fn held(&self) -> usize {
        self.held.iter().map(|(a, b, _)| b - a).sum()
    }
    /// The new run's length.
    fn len(&self) -> usize {
        self.held()
            + self
                .parts
                .iter()
                .filter(|p| matches!(p, Part::Fresh(_)))
                .count()
    }
}

impl Built {
    /// Index every held range by its old place, once the splices are in order.
    fn index_held(&mut self) {
        self.held = (self.splices.iter().enumerate())
            .flat_map(|(j, s)| s.held.iter().map(move |&(a, b, o)| (a, b, j, o)))
            .collect();
        self.held.sort_unstable();
    }
    /// The splice whose run keeps the held item at `i`, and its offset in that run.
    fn holder(&self, i: usize) -> Option<(usize, usize)> {
        let at = self.held.partition_point(|&(start, ..)| start <= i);
        let &(start, end, j, offset) = self.held.get(at.checked_sub(1)?)?;
        (i < end).then_some((j, offset + i - start))
    }
    /// Whether the held item at `i` is replaced and kept by no run.
    fn drops(&self, i: usize) -> bool {
        // Splices do not overlap, and of two at one place the first is empty.
        let at = self.splices.partition_point(|s| s.at <= i);
        let within = at.checked_sub(1).is_some_and(|j| i < self.splices[j].end);
        within && self.holder(i).is_none()
    }
    /// A held item's place in the new preorder: a kept item sits in the run that keeps
    /// it, which sits before the held item at its start, after any splice at the same
    /// place that comes before it; any other keeps its own.
    fn place(&self, i: usize) -> (usize, usize, usize) {
        match self.holder(i) {
            Some((j, offset)) => (2 * self.splices[j].at, j, offset),
            None => (2 * i + 1, 0, 0),
        }
    }
    /// Each created item's place in the new preorder.
    fn fresh_places(&self) -> Vec<((usize, usize, usize), usize)> {
        let mut places = Vec::new();
        for (j, s) in self.splices.iter().enumerate() {
            let mut offset = 0;
            for p in &s.parts {
                match p {
                    Part::Fresh(f) => {
                        places.push(((2 * s.at, j, offset), *f));
                        offset += 1;
                    }
                    Part::Held(r) => offset += r.len(),
                }
            }
        }
        places
    }
    /// The revision's change: the records in the new preorder, the side rows, and the
    /// removals, nodes in held preorder first, then by table and key, as the comparison of
    /// whole projections orders them.
    #[cfg(not(exact_native))]
    pub(crate) fn change(&mut self) -> publisher::Change<'_> {
        let (items, rows, removals, replaces) = self.build_delta_parts();
        publisher::Change {
            items,
            rows,
            removals,
            replaces,
        }
    }

    /// Direct delta parts for `walk_native` when no native chrome/composition overlays apply
    /// (`LLP 1250.003` D1: eliminates double `Tables::clone` and `placed()` full-scene maps).
    #[cfg(exact_native)]
    #[allow(clippy::type_complexity)]
    pub(crate) fn native_change(
        &mut self,
    ) -> (Vec<&Item>, Sides, Vec<Removal>, Vec<exact_scene::Replace>) {
        self.build_delta_parts()
    }

    #[allow(clippy::type_complexity)]
    fn build_delta_parts(
        &mut self,
    ) -> (Vec<&Item>, Sides, Vec<Removal>, Vec<exact_scene::Replace>) {
        let mut keys: Vec<((usize, usize, usize), Option<usize>, usize)> = (self.fresh_places())
            .into_iter()
            .map(|(place, f)| (place, None, f))
            .collect();
        for (j, (i, _)) in self.items.iter().enumerate() {
            keys.push((self.place(*i), Some(j), 0));
        }
        keys.sort_unstable_by_key(|k| k.0);
        let mut rows = core::mem::take(&mut self.rows);
        for f in &self.fresh {
            #[cfg(test)]
            if self.defects.drop_fresh_side {
                continue;
            }
            exact_scene::each_side(&mut Merge(&mut rows, f.sides.clone()));
        }
        let items = (keys.iter())
            .map(|&(_, held, f)| match held {
                Some(j) => &self.items[j].1,
                None => &self.fresh[f].item,
            })
            .collect();

        let mut order = Order(Vec::new());
        exact_scene::each_side(&mut order);
        let rank = |table: u32| order.0.iter().position(|&t| t == table);
        let mut sides = core::mem::take(&mut self.removals);
        sides.sort_by_key(|r| (rank(r.table), r.key));
        let node = Table::Node as u32;
        let held: Vec<Removal> = (self.removed.iter())
            .map(|&(_, _, key)| Removal::new(key, node))
            .collect();
        (
            items,
            rows,
            held.into_iter().chain(sides).collect(),
            core::mem::take(&mut self.replaces),
        )
    }

    /// Install the revision's rows in the last projection once it is published: the host
    /// numbers, the origins, the rebuilt and removed rows, each splice, and the place of
    /// every row a splice moved.
    pub(crate) fn install(
        self,
        core: &exact_core::CoreSession,
        numbers: &mut NodeNumbers,
        last: &mut Projection,
        #[cfg(exact_native)] pushed: &BTreeSet<u64>,
    ) -> Result<(), String> {
        numbers.install(self.numbers).map_err(fault)?;
        last.rows.install(self.origins);
        let tables = &mut last.tables;
        for (i, node, record, children, fresh) in self.rebuilt {
            tables.items[i].node = record;
            if let Some(children) = children {
                tables.items[i].children = children;
            }
            remove_rows(&mut tables.sides, node);
            exact_scene::each_side(&mut Merge(&mut tables.sides, fresh));
        }
        for &(i, node, _) in &self.removed {
            remove_rows(&mut tables.sides, node);
            let id = numbers.id(node).ok_or("a removed number names no node")?;
            debug_assert_eq!(last.rows.index(id), Some(i));
            #[cfg(test)]
            if self.defects.stale_index {
                continue;
            }
            last.rows.remove(id);
        }
        tables.sides.entries = self.entries;
        for (node, keyed) in self.keyed {
            last.keyed.put(node, keyed);
        }
        for (node, back) in self.backs {
            match back {
                true => last.keyed.backs.insert(node),
                false => last.keyed.backs.remove(&node),
            };
        }
        let mut fresh: Vec<Option<Fresh>> = self.fresh.into_iter().map(Some).collect();
        let mut placed = alloc::collections::BTreeMap::new();
        // A child moved within its parent can leave one splice for another: every splice
        // takes its items before any splice moves them.
        let mut taken = Vec::with_capacity(self.splices.len());
        for s in &self.splices {
            let mut run = Vec::with_capacity(s.len());
            for p in &s.parts {
                match p {
                    Part::Held(r) => {
                        run.extend(r.clone().map(|j| core::mem::take(&mut tables.items[j])))
                    }
                    Part::Fresh(f) => {
                        let f = fresh[*f].take().expect("each created item is placed once");
                        #[cfg(test)]
                        let f = match self.defects.drop_fresh_side {
                            true => Fresh {
                                sides: Sides::default(),
                                ..f
                            },
                            false => f,
                        };
                        exact_scene::each_side(&mut Merge(&mut tables.sides, f.sides));
                        placed.insert(f.row.id, (f.row, f.frame));
                        run.push(f.item);
                    }
                }
            }
            taken.push(run);
        }
        // Each splice's held range and the length of its new run, in order. The runs from
        // one that changes the length to the next place where the length is as it was are
        // one region, installed by one splice, so an item moves once however many runs one
        // parent's children split into.
        let mut runs = Vec::with_capacity(self.splices.len());
        let mut regions = Vec::new();
        let (mut region, mut start, mut cursor, mut shift) = (Vec::new(), 0, 0, 0isize);
        for (s, run) in self.splices.iter().zip(taken) {
            runs.push((s.at, s.end, run.len()));
            if shift == 0 {
                (start, cursor) = (s.at, s.at);
            }
            region.extend(tables.items[cursor..s.at].iter_mut().map(core::mem::take));
            shift += run.len() as isize - (s.end - s.at) as isize;
            cursor = s.end;
            region.extend(run);
            if shift == 0 {
                regions.push((start, cursor, core::mem::take(&mut region)));
            }
        }
        if shift != 0 {
            let end = tables.items.len();
            region.extend(tables.items[cursor..].iter_mut().map(core::mem::take));
            regions.push((start, end, region));
        }
        let mut moved = 0;
        for (a, b, region) in regions.into_iter().rev() {
            moved += region.len() as u64;
            tables.items.splice(a..b, region);
        }
        // The places to visit: each run, and the held rows after a run while the runs
        // before them change the length; rows between runs that keep it are not read.
        let mut visits = Vec::with_capacity(2 * runs.len());
        let mut shift = 0isize;
        for (k, &(at, end, len)) in runs.iter().enumerate() {
            let start = at.wrapping_add_signed(shift);
            visits.push(start..start + len);
            shift += len as isize - (end - at) as isize;
            let next = runs
                .get(k + 1)
                .map_or(tables.items.len(), |r| r.0.wrapping_add_signed(shift));
            if shift != 0 {
                visits.push(end.wrapping_add_signed(shift)..next);
            }
        }
        let (mut shifted, mut visited) = (0, 0);
        for i in visits.into_iter().flatten() {
            visited += 1;
            let n = tables.items[i].node.node;
            let id = numbers.id(n).ok_or("a published number names no node")?;
            if let Some((row, frame)) = placed.remove(&id) {
                last.rows.insert(&row, i, frame);
            } else if last.rows.index(id).is_some_and(|at| at != i) {
                #[cfg(test)]
                if self.defects.unshifted {
                    continue;
                }
                last.rows.place(id, i).map_err(fault)?;
                shifted += 1;
            }
        }
        if !placed.is_empty() {
            return Err("a created node was not placed among the items".into());
        }
        core.table_work().count(|c| {
            c.positions_shifted += shifted;
            // The places read, or the items moved where a splice moves more.
            c.positions_visited += visited.max(moved);
        });
        #[cfg(exact_native)]
        {
            if let Some(nav) = &mut last.nav {
                for &(_, node, _) in &self.removed {
                    nav.remove(node);
                }
                for (node, update) in self.nav_updates {
                    nav.apply(node, update);
                }
                nav.publish(&core.reader(), numbers, &mut last.tables.sides, pushed)?;
            }
            if self.has_dialogs {
                for &(_, node, _) in &self.removed {
                    last.dialogs.remove(node);
                }
                for (node, entry) in self.dialog_updates {
                    last.dialogs.apply(node, entry);
                }
                last.dialogs.publish(&mut last.tables, self.links)?;
            }
        }
        Ok(())
    }
}

impl<const SELECT: u32> Sites<SELECT> {
    /// The revision `change` makes against `last`, or `None` for a change only a walk can
    /// publish, which the take then builds from the whole projection and counts: a node
    /// moved to another parent; a changed parent inside another parent's run (moved or
    /// removed with it); two runs that overlap, or at one place unless the first is an
    /// insertion at the end of a deeper parent's children; a created subtree holding a
    /// node the delta did not create; a back action added to or removed from a node that
    /// stays. New host numbers are staged in the order the walk issues them.
    pub(crate) fn structure(
        &self,
        core: &exact_core_plan::paint::Reader<'_>,
        numbers: &NodeNumbers,
        last: &Projection,
        change: PendingChange,
        entries: &Rows<Entry>,
    ) -> Result<Option<Built>, String> {
        let reader = core.reader();
        let held = &last.tables.items;
        let created: BTreeSet<SlotId> = change.created.iter().copied().collect();
        let removed: BTreeSet<SlotId> = change.removed.iter().copied().collect();
        let at = |id: SlotId| {
            last.rows
                .index(id)
                .ok_or("a changed node was never published")
        };
        let id_of = |n: u32| numbers.id(n).ok_or("a published number names no node");
        // The end of a held subtree: one past its last descendant.
        let end = |n: u32| -> Result<usize, String> {
            let mut i = at(id_of(n)?)?;
            while let Some(&c) = held[i].children.last() {
                i = at(id_of(c)?)?;
            }
            Ok(i + 1)
        };
        let depth = |x: SlotId| {
            let mut d = 0;
            let mut up = reader.get(x).and_then(|r| r.layout).and_then(|l| l.parent);
            while let Some(id) = up {
                d += 1;
                up = reader.get(id).and_then(|r| r.layout).and_then(|l| l.parent);
            }
            d
        };
        let mut staged = StagedNumbers::default();
        let mut built = Built {
            numbers: StagedNumbers::default(),
            origins: StagedOrigins::default(),
            splices: Vec::new(),
            fresh: Vec::new(),
            rebuilt: Vec::new(),
            removed: Vec::new(),
            entries: entries.clone(),
            keyed: Default::default(),
            backs: Vec::new(),
            items: Vec::new(),
            rows: Sides::default(),
            removals: Vec::new(),
            replaces: Vec::new(),
            held: Vec::new(),
            #[cfg(exact_native)]
            nav_updates: Vec::new(),
            #[cfg(exact_native)]
            dialog_updates: Vec::new(),
            #[cfg(exact_native)]
            has_dialogs: SELECT & exact_core_plan::PROPERTY_WORDS != 0 && self.dialogs,
            #[cfg(exact_native)]
            links: self.native.copied(),
            #[cfg(test)]
            defects: self.defects,
        };
        // Every node holding a changed parent: its ancestors, by slot, and the parent.
        let mut holds_change = BTreeSet::new();
        for &x in &change.parents {
            let mut up = reader.get(x).and_then(|r| r.layout).and_then(|l| l.parent);
            while let Some(id) = up {
                if !holds_change.insert(id) {
                    break;
                }
                up = reader.get(id).and_then(|r| r.layout).and_then(|l| l.parent);
            }
        }
        holds_change.extend(change.parents.iter().copied());
        // Each changed parent's run, found with provisional numbers: a number staged for a
        // created node never equals a held one, and the held ones are the numbers' values.
        let mut provisional = StagedNumbers::default();
        let mut runs: Vec<Run> = Vec::new();
        for &x in &change.parents {
            let ix = at(x)?;
            let order = reader.child_order(x);
            let ids: Vec<SlotId> = (0..order.len()).filter_map(|i| order.get(i)).collect();
            let new = (ids.iter())
                .map(|&c| numbers.stage(&reader, &mut provisional, c))
                .collect::<Result<Vec<u32>, _>>()
                .map_err(fault)?;
            let old = &held[ix].children;
            let k = old.iter().zip(&new).take_while(|(a, b)| a == b).count();
            let rest = old.len().min(new.len()) - k;
            let m = (old.iter().rev().zip(new.iter().rev()))
                .take(rest)
                .take_while(|(a, b)| a == b)
                .count();
            let (gone, came) = (&old[k..old.len() - m], ids[k..ids.len() - m].to_vec());
            let came_numbers = &new[k..new.len() - m];
            let mut run = Run {
                x,
                ix,
                depth: depth(x),
                ids,
                splices: Vec::new(),
            };
            if gone.is_empty() && came.is_empty() {
                runs.push(run);
                continue;
            }
            // The children on the heaviest increasing run of their old places stay where
            // they are, and each gap between two that stay is one splice, so a child that
            // stays, and what changes inside it, is outside every splice of its parent. A
            // child holding another changed parent outweighs all its siblings, since moving
            // it walks.
            let was: BTreeMap<u32, usize> = gone.iter().enumerate().map(|(i, &g)| (g, i)).collect();
            let places: Vec<Option<usize>> =
                came_numbers.iter().map(|n| was.get(n).copied()).collect();
            let heavy = 1 + came.len() as u64;
            let weight = |i: usize| match holds_change.contains(&came[i]) {
                true => heavy,
                false => 1,
            };
            #[allow(unused_mut)]
            let mut stays = heaviest_increasing(&places, weight, gone.len());
            #[cfg(test)]
            if self.defects.one_splice {
                stays.fill(false);
            }
            let mut cuts: Vec<(usize, usize)> = (places.iter().enumerate())
                .filter(|&(i, _)| stays[i])
                .map(|(i, p)| (i, p.expect("a child that stays was held")))
                .collect();
            cuts.push((came.len(), gone.len()));
            let (mut c0, mut g0) = (0, 0);
            for (c1, g1) in cuts {
                let (gap, segment) = (&gone[g0..g1], c0..c1);
                (c0, g0) = (c1 + 1, g1 + 1);
                if gap.is_empty() && segment.is_empty() {
                    continue;
                }
                let (at_, end_) = match (gap.first(), gap.last()) {
                    (Some(&first), Some(&last_)) => (at(id_of(first)?)?, end(last_)?),
                    _ if segment.start > 0 || k > 0 => {
                        // After the child before the gap, which stays or is unchanged.
                        let before = match segment.start {
                            0 => old[k - 1],
                            s => came_numbers[s - 1],
                        };
                        let e = end(before)?;
                        (e, e)
                    }
                    _ => (ix + 1, ix + 1),
                };
                let mut parts = Vec::new();
                for i in segment {
                    let (c, n) = (came[i], came_numbers[i]);
                    if created.contains(&c) {
                        parts.push(Slot::Created(c));
                    } else if was.contains_key(&n) {
                        parts.push(Slot::Held(at(c)?..end(n)?));
                    } else {
                        return Ok(None);
                    }
                }
                run.splices.push((at_, end_, parts));
            }
            let moved: BTreeSet<u32> = came_numbers.iter().copied().collect();
            for &g in gone {
                if !moved.contains(&g) && !removed.contains(&id_of(g)?) {
                    return Ok(None);
                }
            }
            runs.push(run);
        }
        let mut spans: Vec<(usize, core::cmp::Reverse<usize>, usize)> = (runs.iter())
            .flat_map(|r| (r.splices.iter()).map(|&(a, e, _)| (a, core::cmp::Reverse(r.depth), e)))
            .collect();
        spans.sort_unstable();
        // Of two runs at one place, the first must be an insertion at the end of a deeper
        // parent's children, whose subtree ends where the other run begins; any other pair
        // at one place, or overlapping, only a walk orders.
        let unordered = |w: &[(usize, core::cmp::Reverse<usize>, usize)]| {
            w[0].2 > w[1].0 || (w[0].0 == w[1].0 && (w[0].2 != w[0].0 || w[0].1 >= w[1].1))
        };
        if spans.windows(2).any(unordered) {
            return Ok(None);
        }
        // A changed parent inside another parent's run is moved or removed with it, and its
        // own run's place is in the moved items: only a walk places it.
        for r in &runs {
            let i = spans.partition_point(|&(a, ..)| a <= r.ix);
            if i > 0 && r.ix < spans[i - 1].2 {
                return Ok(None);
            }
        }
        // Stage the numbers as the walk issues them, a node's children when it is visited in
        // the new preorder: no changed parent is in a run, so a parent's place is its held
        // index, and a created child's is its run's, after every held item before the run.
        type Event = ((usize, usize, usize), usize, Option<(usize, usize)>);
        let mut events: Vec<Event> = Vec::new();
        for (r, run) in runs.iter().enumerate() {
            events.push(((2 * run.ix + 1, 0, 0), r, None));
            for (si, (at_, _, parts)) in run.splices.iter().enumerate() {
                for (j, p) in parts.iter().enumerate() {
                    if matches!(p, Slot::Created(_)) {
                        let first = usize::MAX - run.depth;
                        events.push(((2 * at_, first, j + 1), r, Some((si, j))));
                    }
                }
            }
        }
        events.sort_unstable();
        #[cfg(test)]
        if self.defects.misnumbered {
            let reused: Vec<SlotId> = events
                .iter()
                .filter_map(|(_, r, part)| {
                    let (si, j) = (*part)?;
                    match runs[*r].splices[si].2[j] {
                        Slot::Created(c) if c.generation > 0 => Some(c),
                        _ => None,
                    }
                })
                .collect();
            for (&c, &other) in reused.iter().zip(reused.iter().rev()) {
                if c != other {
                    let wrong = reader.number(other).ok_or("missing created number")?;
                    staged.seed_override(c, wrong);
                }
            }
        }
        let mut parents = alloc::collections::BTreeMap::new();
        for (_, r, part) in events {
            let run = &mut runs[r];
            let Some((si, j)) = part else {
                let new = (run.ids.iter())
                    .map(|&c| numbers.stage(&reader, &mut staged, c))
                    .collect::<Result<Vec<u32>, _>>()
                    .map_err(fault)?;
                parents.insert(run.x, new);
                continue;
            };
            let parts = &mut run.splices[si].2;
            let Slot::Created(c) = parts[j] else {
                unreachable!("an event names a created child")
            };
            let n = numbers.stage(&reader, &mut staged, c).map_err(fault)?;
            match self.created(core, numbers, &mut staged, &created, c, n, &mut built)? {
                Some(f) => parts[j] = Slot::Fresh(f),
                None => return Ok(None),
            }
        }
        let mut scroll_pairings: Vec<(Vec<(usize, u32)>, Vec<(usize, u32)>)> = Vec::new();
        for run in runs {
            let is_scroll = matches!(self.site(core, run.x), Some((Kind::Scroll, _)));
            let mut old_rows: Vec<(usize, u32)> = Vec::new();
            let mut new_rows: Vec<(usize, u32)> = Vec::new();
            for (at_, end_, slots) in run.splices {
                let mut parts = Vec::new();
                for slot in slots {
                    match slot {
                        Slot::Held(r) => parts.push(Part::Held(r)),
                        Slot::Fresh(f) => {
                            if is_scroll && !f.is_empty() {
                                let root = &built.fresh[f.start];
                                // Pair only virtualized list row wrappers (non-empty child subtrees, never spacers)
                                // whose subtree contains no stateful/foreign controls (`LLP 1250.000` D4).
                                let eligible = !root.item.children.is_empty()
                                    && built.fresh[f.clone()].iter().all(|fr| {
                                        let k = fr.item.node.kind;
                                        k != Kind::Field as u32
                                            && k != Kind::Canvas as u32
                                            && k != Kind::WebView as u32
                                            && k != Kind::Progress as u32
                                    });
                                if eligible {
                                    new_rows.push((f.len(), root.item.node.node));
                                }
                            }
                            parts.extend(f.map(Part::Fresh));
                        }
                        Slot::Created(_) => unreachable!("each created child is projected"),
                    }
                }
                if is_scroll && at_ < end_ {
                    // Collect retiring direct children of this scroll container in `[at_, end_)`.
                    let mut cursor = at_;
                    while cursor < end_ {
                        let child_node = held[cursor].node.node;
                        let child_end = end(child_node).unwrap_or(cursor + 1).min(end_);
                        let child_id = id_of(child_node).ok();
                        let is_removed = child_id.is_some_and(|cid| removed.contains(&cid));
                        let eligible = is_removed
                            && !held[cursor].children.is_empty()
                            && held[cursor..child_end].iter().all(|it| {
                                let k = it.node.kind;
                                k != Kind::Field as u32
                                    && k != Kind::Canvas as u32
                                    && k != Kind::WebView as u32
                                    && k != Kind::Progress as u32
                            });
                        if eligible {
                            old_rows.push((child_end - cursor, child_node));
                        }
                        cursor = child_end.max(cursor + 1);
                    }
                }
                built.splices.push(Splice::new(at_, end_, run.depth, parts));
            }
            if is_scroll && !old_rows.is_empty() && !new_rows.is_empty() {
                scroll_pairings.push((old_rows, new_rows));
            }
        }
        // Match retiring and entering row wrappers 1-to-1: exact subtree-length matches first,
        // then remaining pairs in deterministic order so homogeneous and heterogeneous lists both recycle.
        for (old_rows, new_rows) in scroll_pairings {
            let mut used_old = vec![false; old_rows.len()];
            let mut used_new = vec![false; new_rows.len()];
            for (ni, &(nlen, nnode)) in new_rows.iter().enumerate() {
                if let Some((oi, &(_, onode))) = old_rows
                    .iter()
                    .enumerate()
                    .find(|(oi, &(olen, _))| !used_old[*oi] && olen == nlen)
                {
                    used_old[oi] = true;
                    used_new[ni] = true;
                    built.replaces.push(exact_scene::Replace::new(nnode, onode));
                }
            }
            let mut old_rem = old_rows
                .iter()
                .enumerate()
                .filter(|(oi, _)| !used_old[*oi])
                .map(|(_, &(_, onode))| onode);
            for (ni, &(_, nnode)) in new_rows.iter().enumerate() {
                if used_new[ni] {
                    continue;
                }
                let Some(onode) = old_rem.next() else { break };
                built.replaces.push(exact_scene::Replace::new(nnode, onode));
            }
        }
        built
            .splices
            .sort_by_key(|s| (s.at, core::cmp::Reverse(s.depth)));
        built.index_held();
        // Every held item a splice drops is a removed node, and every removed node is one.
        let replaced: usize = built.splices.iter().map(|s| s.end - s.at).sum();
        let dropped = replaced - built.splices.iter().map(Splice::held).sum::<usize>();
        for &r in &removed {
            let i = at(r)?;
            if !built.drops(i) {
                return Ok(None);
            }
            let node = held[i].node.node;
            built.removed.push((i, node, held[i].node.key()));
            if last.keyed.nodes.contains_key(&node) {
                built.keyed.insert(node, None);
            }
            if last.keyed.backs.contains(&node) {
                built.backs.push((node, false));
            }
        }
        if dropped != removed.len() {
            return Ok(None);
        }
        built.removed.sort_unstable();
        // The rows the delta updates and the rows whose published frame they move.
        let frame = |row: &TextNode| core.host_frame(row);
        let fresh = |id: SlotId| created.contains(&id);
        let (changes, origins) = (last.rows)
            .staged(&reader, change.updated, frame, fresh)
            .map_err(fault)?;
        built.origins = origins;
        let mut rows: alloc::collections::BTreeMap<SlotId, (usize, TextNode)> = (changes
            .into_iter())
        .map(|(i, row)| (row.id, (i, row)))
        .collect();
        for (&x, _) in &parents {
            if !rows.contains_key(&x) {
                let row = reader.get(x).ok_or("a changed parent is not mounted")?;
                rows.insert(x, (at(x)?, row));
            }
        }
        #[cfg(test)]
        if self.rebuild_siblings {
            for &x in parents.keys() {
                let order = reader.child_order(x);
                for c in (0..order.len()).filter_map(|i| order.get(i)) {
                    if let (false, Some(row), Ok(i)) = (created.contains(&c), reader.get(c), at(c))
                    {
                        rows.entry(c).or_insert((i, row));
                    }
                }
            }
        }
        for (id, (i, row)) in rows {
            let node = numbers.stage(&reader, &mut staged, id).map_err(fault)?;
            // A back action added to or removed from a node that stays moves the outlet of
            // every keyed node below it: only a walk finds them.
            let back = row
                .properties
                .string(StringProperty::NavigationBack)
                .is_some();
            if back != last.keyed.backs.contains(&node) {
                return Ok(None);
            }
            let key = key_of(&row)?;
            if key.is_some() || last.keyed.nodes.contains_key(&node) {
                let outlet = match last.keyed.nodes.get(&node) {
                    Some(&(_, outlet)) => Some(outlet),
                    None => outlet(&reader, numbers, &mut staged, &row)?,
                };
                built.keyed.insert(node, key.zip(outlet));
            }
            let children = parents.remove(&id);
            self.rebuild(core, last, i, node, row, children, &mut built)?;
        }
        for f in 0..built.fresh.len() {
            let (row, node) = (&built.fresh[f].row, built.fresh[f].item.node.node);
            if row
                .properties
                .string(StringProperty::NavigationBack)
                .is_some()
            {
                built.backs.push((node, true));
            }
            if let Some(key) = key_of(row)? {
                let outlet = outlet(&reader, numbers, &mut staged, row)?;
                if let Some(outlet) = outlet {
                    built.keyed.insert(node, Some((key, outlet)));
                }
            }
        }
        built.numbers = staged;
        self.entries(core, last, numbers, &mut built)?;
        Ok(Some(built))
    }

    /// The created subtree under `id`, numbered `n`, in preorder: the indices of its items
    /// in `built.fresh`, or `None` where it holds a node the delta did not create.
    #[allow(clippy::too_many_arguments)]
    fn created(
        &self,
        core: &exact_core_plan::paint::Reader<'_>,
        numbers: &NodeNumbers,
        staged: &mut StagedNumbers,
        created: &BTreeSet<SlotId>,
        id: SlotId,
        n: u32,
        built: &mut Built,
    ) -> Result<Option<core::ops::Range<usize>>, String> {
        let reader = core.reader();
        let start = built.fresh.len();
        let mut pending = vec![(id, n)];
        while let Some((id, node)) = pending.pop() {
            if !created.contains(&id) {
                return Ok(None);
            }
            let row = reader.get(id).ok_or("a created node is not mounted")?;
            let order = reader.child_order(id);
            let ids: Vec<SlotId> = (0..order.len()).filter_map(|i| order.get(i)).collect();
            #[cfg(test)]
            if self.defects.misnumbered {
                let reused: Vec<SlotId> =
                    ids.iter().copied().filter(|c| c.generation > 0).collect();
                for (&c, &other) in reused.iter().zip(reused.iter().rev()) {
                    if c != other {
                        let wrong = reader.number(other).ok_or("missing created number")?;
                        staged.seed_override(c, wrong);
                    }
                }
            }
            let children = (ids.iter())
                .map(|&c| numbers.stage(&reader, staged, c))
                .collect::<Result<Vec<u32>, _>>()
                .map_err(fault)?;
            pending.extend(ids.into_iter().zip(children.iter().copied()).rev());
            let host = HostRow {
                node,
                generation: row.mount_generation,
                children,
                row: row.clone(),
                outlet: None,
                key: None,
            };
            #[cfg(exact_native)]
            if self.navigation {
                let (_, site) = self.site(core, host.row.id).ok_or("missing mounted site")?;
                let update = crate::native::Navigation::extract(
                    &host,
                    site,
                    site.control(&self.plan).unwrap_or("text"),
                    Some(host.children.clone()),
                )?;
                built.nav_updates.push((node, update));
            }
            #[cfg(exact_native)]
            if SELECT & exact_core_plan::PROPERTY_WORDS != 0 && self.dialogs {
                let entry = crate::native::Dialogs::entry(
                    &host,
                    self.pressed(core, &host),
                    self.native.copied(),
                )?;
                built.dialog_updates.push((node, entry));
            }
            let mut sides = Sides::default();
            let item = self.row(core, host, &mut sides)?;
            core.table_work().count(|c| c.sites_projected += 1);
            let frame = core.host_frame(&row);
            built.fresh.push(Fresh {
                row,
                frame,
                item,
                sides,
            });
        }
        Ok(Some(start..built.fresh.len()))
    }

    /// One held node's record rebuilt, with its new child list where its children changed:
    /// published when it differs, with its children, and each side row that differs.
    #[allow(clippy::too_many_arguments)]
    fn rebuild(
        &self,
        core: &exact_core_plan::paint::Reader<'_>,
        last: &Projection,
        i: usize,
        node: u32,
        row: TextNode,
        children: Option<Vec<u32>>,
        built: &mut Built,
    ) -> Result<(), String> {
        let held = &last.tables.items[i];
        // The record reads only whether the node has children.
        let stand_in = || held.children.first().map_or(Vec::new(), |&c| vec![c]);
        let read = children.clone().unwrap_or_else(stand_in);
        let host = HostRow::update(node, row, read).map_err(fault)?;
        #[cfg(exact_native)]
        if self.navigation {
            let (_, site) = self.site(core, host.row.id).ok_or("missing mounted site")?;
            let update = crate::native::Navigation::extract(
                &host,
                site,
                site.control(&self.plan).unwrap_or("text"),
                children.clone(),
            )?;
            built.nav_updates.push((node, update));
        }
        #[cfg(exact_native)]
        if SELECT & exact_core_plan::PROPERTY_WORDS != 0 && self.dialogs {
            let entry = crate::native::Dialogs::entry(
                &host,
                self.pressed(core, &host),
                self.native.copied(),
            )?;
            built.dialog_updates.push((node, entry));
        }
        let mut fresh = Sides::default();
        let record = self.row(core, host, &mut fresh)?.node;
        self.keep_paint_order(node, &last.tables.sides, &mut fresh);
        core.table_work().count(|c| {
            c.sites_projected += 1;
            c.entries_compared += 1;
        });
        let moved = children.as_ref().is_some_and(|c| *c != held.children);
        if record != held.node || moved {
            let listed = children.clone().unwrap_or_else(|| held.children.clone());
            core.table_work()
                .count(|c| c.bytes_copied += 4 * listed.len() as u64);
            built.items.push((
                i,
                Item {
                    node: record,
                    children: listed,
                },
            ));
        }
        let mut diff = Changed {
            key: u64::from(node),
            held: &last.tables.sides,
            now: &fresh,
            rows: &mut built.rows,
            removals: &mut built.removals,
            compared: 0,
        };
        exact_scene::each_side(&mut diff);
        let compared = diff.compared;
        core.table_work().count(|c| c.entries_compared += compared);
        built.rebuilt.push((i, node, record, children, fresh));
        Ok(())
    }

    /// The navigation entries, each visit's naming the first keyed node in the new preorder
    /// whose key is the visit's, against the held ones.
    fn entries(
        &self,
        core: &exact_core_plan::paint::Reader<'_>,
        last: &Projection,
        numbers: &NodeNumbers,
        built: &mut Built,
    ) -> Result<(), String> {
        let fresh: alloc::collections::BTreeMap<u32, (usize, usize, usize)> = (built
            .fresh_places())
        .into_iter()
        .map(|(place, f)| (built.fresh[f].item.node.node, place))
        .collect();
        let place = |node: u32| -> Result<(usize, usize, usize), String> {
            if let Some(&p) = fresh.get(&node) {
                return Ok(p);
            }
            let id = numbers.id(node).ok_or("a keyed number names no node")?;
            let i = last
                .rows
                .index(id)
                .ok_or("a keyed node was never published")?;
            Ok(built.place(i))
        };
        // The changed keyed nodes by key, once: each visit reads only its own.
        let mut changed_by_key = alloc::collections::BTreeMap::<u64, Vec<(u32, u32)>>::new();
        for (&n, k) in &built.keyed {
            if let Some((key, outlet)) = *k {
                changed_by_key.entry(key).or_default().push((n, outlet));
            }
        }
        let mut inspected = 0;
        let mut filled = Vec::new();
        for (&visit, (row, _)) in &built.entries {
            let lookup_key = if visit & exact_route::PLACEHOLDER_VISIT_BIT != 0 {
                exact_route::PLACEHOLDER_VISIT_BIT
            } else {
                visit
            };
            let held = last.keyed.by_key.get(&lookup_key).into_iter().flatten();
            let staying = held.filter(|n| !built.keyed.contains_key(n));
            let changed = changed_by_key
                .get(&lookup_key)
                .into_iter()
                .flatten()
                .copied();
            let mut first: Option<((usize, usize, usize), u32, u32)> = None;
            for (node, outlet) in staying.map(|&n| (n, last.keyed.nodes[&n].1)).chain(changed) {
                inspected += 1;
                let p = place(node)?;
                if first.is_none_or(|(q, ..)| p < q) {
                    first = Some((p, node, outlet));
                }
            }
            let (node, outlet) = first.map_or((0, 0), |(_, n, o)| (n, o));
            if (row.node, row.outlet) != (node, outlet) {
                filled.push((visit, node, outlet));
            }
        }
        for (visit, node, outlet) in filled {
            let row = &mut built.entries.get_mut(&visit).expect("a filled entry").0;
            (row.node, row.outlet) = (node, outlet);
        }
        if self.back_guards && !built.entries.is_empty() {
            let fresh_slots: alloc::collections::BTreeMap<u32, SlotId> = built
                .fresh
                .iter()
                .map(|f| (f.item.node.node, f.row.id))
                .collect();
            let reader = core.reader();
            apply_back_guards(
                &reader,
                |n| fresh_slots.get(&n).copied().or_else(|| numbers.id(n)),
                &mut built.entries,
            );
        }
        let held = &last.tables.sides.entries;
        let mut compared = 0;
        for (key, row) in &built.entries {
            compared += 1;
            if held.get(key) != Some(row) {
                built.rows.entries.insert(*key, row.clone());
            }
        }
        for key in held.keys().filter(|k| !built.entries.contains_key(k)) {
            compared += 1;
            let table = <Entry as exact_scene::Side>::TABLE as u32;
            built.removals.push(Removal::new(*key, table));
        }
        core.table_work().count(|c| {
            c.entries_compared += compared;
            c.keys_compared += inspected;
        });
        Ok(())
    }
}

/// A row's navigation key, as the walk reads it (including `navigationSplit="placeholder"`
/// sentinels per `LLP 1212.003` D1).
fn key_of(row: &TextNode) -> Result<Option<u64>, String> {
    let key = row.properties.owned(StringProperty::NavigationKey);
    if let Some(id) = key.map_err(fault)?.and_then(|s| s.parse().ok()) {
        return Ok(Some(id));
    }
    Ok(super::is_split_placeholder(row).then_some(exact_route::PLACEHOLDER_VISIT_BIT))
}

/// The number of the nearest strict ancestor of `row` with a back action.
fn outlet(
    reader: &exact_core::scene_delta::ReaderProjection,
    numbers: &NodeNumbers,
    staged: &mut StagedNumbers,
    row: &TextNode,
) -> Result<Option<u32>, String> {
    let mut parent = row.layout.and_then(|l| l.parent);
    while let Some(id) = parent {
        let above = reader.get(id).ok_or("an ancestor is not mounted")?;
        if above
            .properties
            .string(StringProperty::NavigationBack)
            .is_some()
        {
            return numbers.stage(reader, staged, id).map(Some).map_err(fault);
        }
        parent = above.layout.and_then(|l| l.parent);
    }
    Ok(None)
}

/// For each entry, whether it lies on the heaviest strictly increasing run of the present
/// values below `n`, by a prefix-maximum tree over the values.
fn heaviest_increasing(
    values: &[Option<usize>],
    weight: impl Fn(usize) -> u64,
    n: usize,
) -> Vec<bool> {
    let mut tree: Vec<(u64, usize)> = vec![(0, usize::MAX); n + 1];
    let mut before = vec![usize::MAX; values.len()];
    let mut best = (0, usize::MAX);
    for (i, v) in values.iter().enumerate() {
        let Some(v) = *v else {
            continue;
        };
        let (mut q, mut j) = ((0, usize::MAX), v);
        while j > 0 {
            if tree[j].0 > q.0 {
                q = tree[j];
            }
            j &= j - 1;
        }
        let w = q.0 + weight(i);
        before[i] = q.1;
        if w > best.0 {
            best = (w, i);
        }
        let mut j = v + 1;
        while j <= n {
            if w > tree[j].0 {
                tree[j] = (w, i);
            }
            j += j & j.wrapping_neg();
        }
    }
    let mut on = vec![false; values.len()];
    let mut i = best.1;
    while i != usize::MAX {
        on[i] = true;
        i = before[i];
    }
    on
}
