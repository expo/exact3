use super::*;
#[cfg(exact_core_no_std)]
#[allow(unused_imports)]
use crate::vocab::no_std_prelude::*;

/// The membership as a turn's keys read it, with the count of rows read, which a
/// development build keeps.
struct Standing<'r>(&'r List, &'r SizeIndex, core::cell::Cell<u64>);

impl Standing<'_> {
    fn visit(&self) {
        #[cfg(debug_assertions)]
        self.2.set(self.2.get() + 1);
    }
}

impl exact_core_regions::template::Kept for Standing<'_> {
    /// Reads the row `stands` read at the same index, so it counts no visit.
    fn identity(&self, index: usize, key: &Value) -> Option<String> {
        let row = self.0.get_row(index)?;
        exact_core_eval::equivalent(&row.key, key).then(|| row.identity.clone())
    }
    fn stands(&self, index: usize, item: &Value) -> Option<usize> {
        let row = self.0.get_row(index)?;
        self.visit();
        (row.own && rows::identical(&row.item, item)).then_some(row.bytes)
    }
    fn at(&self, index: usize) -> &str {
        self.visit();
        &self.0.row(index).identity
    }
    fn unique_len(&self) -> Option<usize> {
        (!self.0.duplicates).then_some(self.0.len())
    }
    fn identity_index(&self, id: &str) -> Option<usize> {
        self.1.position(id)
    }
}

impl List {
    pub(super) fn prepare(
        &self,
        site: Option<SoleSite>,
        program: &rows::Program<'_>,
        p: &Plan,
        scope: &mut dyn Scope,
        changed: &BTreeSet<usize>,
        writes: &LocalWrites<Value>,
    ) -> Result<PreparedList, Trap> {
        let mut next = self.clone();
        let enclosing_changed = site
            .as_ref()
            .is_some_and(|site| self.enclosing_changed(site));
        if let Some(site) = site {
            next.site = site;
        }
        let body_changed = enclosing_changed
            || self.body_reads_any(changed)
            || !writes.is_empty() && next.enclosing_reads(self.body_cells(), writes);
        let subject_changed = enclosing_changed
            || !self.subject.is_disjoint(changed)
            || !writes.is_empty() && next.enclosing_reads(self.subject.iter().copied(), writes);
        let index_turn = (subject_changed || body_changed).then(|| IndexTurn::arm(self));
        let work = if subject_changed {
            next.replace(program, p, scope, body_changed)?
        } else {
            if body_changed {
                if enclosing_changed
                    || (!writes.is_empty() && next.enclosing_reads(self.body_cells(), writes))
                {
                    next.invalidate(&mut self.index.borrow_mut())
                        .map_err(corrupt)?;
                } else {
                    next.invalidate_for_changes(self, &mut self.index.borrow_mut(), changed)
                        .map_err(corrupt)?;
                }
            }
            (0, 0)
        };
        Ok(PreparedList {
            next,
            index_turn,
            work,
            enclosing_changed,
        })
    }

    pub(super) fn stage(
        &self,
        site: Option<SoleSite>,
        program: &rows::Program<'_>,
        p: &Plan,
        turn: &mut Turn<'_>,
        parent: SlotId,
        scope: &mut dyn Scope,
        changed: &BTreeSet<usize>,
        previous: &Instances<Value>,
        writes: &LocalWrites<Value>,
    ) -> Result<Patch, rows::Failure> {
        let frames = site.as_ref().unwrap_or(&self.site).frames.clone();
        within(&frames, scope, |scope| {
            let prepared = self.prepare(site, program, p, scope, changed, writes)?;
            let realized = prepared.next.realize(
                self,
                program,
                p,
                scope,
                changed,
                previous,
                writes,
                prepared.enclosing_changed,
                MAX_STRING,
            )?;
            prepared.place(realized, self, program, turn, parent, previous)
        })
    }

    /// Read the subject again and take its rows. Returns the keys the turn compared and the
    /// kept rows it read: while the order stands or only ends are added/removed, work and
    /// allocation stay proportional to the changed rows; a general reorder rebuilds the index.
    pub(super) fn replace(
        &mut self,
        program: &rows::Program<'_>,
        p: &Plan,
        scope: &mut dyn Scope,
        body_changed: bool,
    ) -> Result<(u64, u64), Trap> {
        let earlier = scope.reads().map(core::mem::take);
        let geometry = self.index.clone();
        let (found, mut visits) = {
            let index = geometry.borrow();
            let kept = Standing(self, &index, Default::default());
            let found =
                exact_core_regions::template::window_subject(&self.site.context, scope, |scope| {
                    (program.links.occurrences)(program.program, p, self.site.region, scope, &kept)
                })?;
            (found, kept.2.get())
        };
        if let Some(reads) = scope.reads() {
            self.subject = reads.clone();
            if let Some(earlier) = earlier {
                reads.extend(earlier)
            }
        }
        let mut index = geometry.borrow_mut();
        let anchor = self
            .port
            .map(|(port, ..)| index.capture_anchor(self.offset, port, self.options.follow_end))
            .transpose()
            .map_err(corrupt)?;
        let old_len = self.len();
        // Fast path: pure end append, prepend, or end trim with unique, item-only keys.
        if let Some(runs) = found.runs.as_deref() {
            if let &[(old_start, new_start, count)] = runs {
                // Pure append: `old_start == 0, new_start == 0, count == old_len < found.len`.
                if old_start == 0 && new_start == 0 && count == old_len && found.len > old_len {
                    let ran = found.keyed.len() as u64;
                    for (_, row) in found.keyed {
                        index
                            .push_back(Rc::from(row.identity.as_str()))
                            .map_err(corrupt)?;
                        self.staged_suffix.push(row);
                    }
                    self.edge_armed = true;
                    if body_changed {
                        self.invalidate(&mut index).map_err(corrupt)?;
                    }
                    if let (Some(anchor), Some((port, ..))) = (anchor, self.port) {
                        self.offset = index.restore_anchor(&anchor, port).map_err(corrupt)?;
                    }
                    return Ok((ran, visits));
                }
                // Pure prepend: `old_start == 0, new_start == delta, count == old_len`.
                if old_start == 0
                    && count == old_len
                    && new_start > 0
                    && old_len + new_start == found.len
                {
                    let ran = found.keyed.len() as u64;
                    for (_, row) in found.keyed.into_iter().rev() {
                        index
                            .push_front(Rc::from(row.identity.as_str()))
                            .map_err(corrupt)?;
                        self.staged_prefix.push(row);
                    }
                    self.start_armed = true;
                    // Measured reads are held by index, which a prepend shifts.
                    if body_changed || program.positions || !self.measured_reads.rows.is_empty() {
                        self.invalidate(&mut index).map_err(corrupt)?;
                    }
                    if let (Some(anchor), Some((port, ..))) = (anchor, self.port) {
                        self.offset = index.restore_anchor(&anchor, port).map_err(corrupt)?;
                    }
                    return Ok((ran, visits));
                }
                // Pure pop_back from suffix buffer.
                if old_start == 0
                    && new_start == 0
                    && count == found.len
                    && found.len < old_len
                    && old_len - found.len <= self.suffix.len() - self.staged_pop_back
                {
                    let pop = old_len - found.len;
                    for row in found.len..old_len {
                        index.pop_back().map_err(corrupt)?;
                        self.measured_reads.forget(row);
                    }
                    self.staged_pop_back += pop;
                    if body_changed {
                        self.invalidate(&mut index).map_err(corrupt)?;
                    }
                    if let (Some(anchor), Some((port, ..))) = (anchor, self.port) {
                        self.offset = index.restore_anchor(&anchor, port).map_err(corrupt)?;
                    }
                    return Ok((0, visits));
                }
                // Pure pop_front from prefix buffer.
                if new_start == 0
                    && count == found.len
                    && old_start > 0
                    && found.len + old_start == old_len
                    && old_start <= self.prefix.len() - self.staged_pop_front
                {
                    for _ in 0..old_start {
                        index.pop_front().map_err(corrupt)?;
                    }
                    self.staged_pop_front += old_start;
                    // Measured reads are held by index, which a removal at the front shifts.
                    if body_changed || program.positions || !self.measured_reads.rows.is_empty() {
                        self.invalidate(&mut index).map_err(corrupt)?;
                    }
                    if let (Some(anchor), Some((port, ..))) = (anchor, self.port) {
                        self.offset = index.restore_anchor(&anchor, port).map_err(corrupt)?;
                    }
                    return Ok((0, visits));
                }
            }
        }
        // The keys and their order stand: the index holds them already, and only a row
        // whose key ran can hold another item.
        let stands = found.len == old_len
            && found.runs.is_none()
            && (found.keyed.iter()).all(|(i, row)| row.identity == self.row(*i).identity);
        if stands {
            if found.len == 0 {
                self.start_armed = true;
                self.edge_armed = true;
            }
            if body_changed {
                self.invalidate(&mut index).map_err(corrupt)?;
            } else {
                for (i, row) in &found.keyed {
                    if !exact_core_eval::equivalent(&self.row(*i).item, &row.item) {
                        if self.zeroes.borrow().contains(&row.identity) {
                            self.zeroes.borrow_mut().remove(&row.identity);
                            self.revive(&mut index, &row.identity).map_err(corrupt)?;
                        }
                        self.measured_reads.forget(*i);
                        index.invalidate_row(&row.identity).map_err(corrupt)?;
                    }
                }
            }
            if let (Some(anchor), Some((port, ..))) = (anchor, self.port) {
                self.offset = index.restore_anchor(&anchor, port).map_err(corrupt)?;
            }
            let ran = found.keyed.len() as u64;
            self.fresh = found.keyed;
            return Ok((ran, visits));
        }
        let mut items = Vec::with_capacity(found.len);
        if let Some(runs) = found.runs {
            let mut keyed = found.keyed.into_iter().peekable();
            let mut run_iter = runs.into_iter().peekable();
            while items.len() < found.len {
                let at = items.len();
                if keyed.peek().is_some_and(|(i, _)| *i == at) {
                    items.push(keyed.next().unwrap().1);
                } else if let Some(&(old_s, new_s, len)) = run_iter.peek() {
                    if new_s == at {
                        for k in 0..len {
                            items.push(self.row(old_s + k).clone());
                        }
                        visits += len as u64;
                        run_iter.next();
                    } else {
                        unreachable!("unmatched index in runs");
                    }
                } else {
                    unreachable!("unmatched tail in runs");
                }
            }
        } else {
            let mut copied_count = 0u64;
            for (at, row) in found.keyed {
                if items.len() < at {
                    for i in items.len()..at {
                        items.push(self.row(i).clone());
                        copied_count += 1;
                    }
                }
                items.push(row);
            }
            if items.len() < found.len {
                for i in items.len()..found.len {
                    items.push(self.row(i).clone());
                    copied_count += 1;
                }
            }
            visits += copied_count;
        }
        let keys = items.iter().map(|r| Rc::from(r.identity.as_str()));
        index.replace_keys(keys.collect()).map_err(corrupt)?;
        let old_first = (old_len > 0).then(|| self.row(0).identity.as_str());
        let old_second = (old_len > 1).then(|| self.row(1).identity.as_str());
        let start_paged = old_first
            .and_then(|first| index.position(first))
            .is_some_and(|first_at| {
                let new_between = |range: core::ops::Range<usize>| {
                    let keys: BTreeSet<&str> =
                        range.map(|at| items[at].identity.as_str()).collect();
                    !(0..old_len).any(|j| keys.contains(self.row(j).identity.as_str()))
                };
                match (first_at, old_second) {
                    (0, None) => items.len() > 1,
                    (0, Some(second)) => index
                        .position(second)
                        .is_some_and(|q| q > 1 && new_between(1..q)),
                    (p, _) => new_between(0..p),
                }
            });
        if items.is_empty() || start_paged {
            self.start_armed = true;
        }
        let old_last = (old_len > 0)
            .then(|| self.row(old_len - 1))
            .and_then(|row| index.position(&row.identity));
        if items.is_empty()
            || old_last.is_some_and(|i| i + 1 < items.len() || items.len() > old_len)
        {
            self.edge_armed = true;
        }
        if body_changed {
            self.invalidate(&mut index).map_err(corrupt)?;
        } else {
            let prefix_same = items.len() >= self.items.len()
                && self
                    .items
                    .iter()
                    .zip(items.iter())
                    .all(|(a, b)| a.identity == b.identity);
            if prefix_same {
                for (old_row, new_row) in self.items.iter().zip(items.iter()) {
                    if !exact_core_eval::equivalent(&old_row.item, &new_row.item) {
                        if self.zeroes.borrow().contains(&new_row.identity) {
                            self.zeroes.borrow_mut().remove(&new_row.identity);
                            self.revive(&mut index, &new_row.identity)
                                .map_err(corrupt)?;
                        }
                        index.invalidate_row(&new_row.identity).map_err(corrupt)?;
                    }
                }
            } else {
                let prev: alloc::collections::BTreeMap<&str, &Value> = self
                    .items
                    .iter()
                    .map(|r| (r.identity.as_str(), &r.item))
                    .collect();
                for new_row in &items {
                    if let Some(old_item) = prev.get(new_row.identity.as_str()) {
                        if !exact_core_eval::equivalent(old_item, &new_row.item) {
                            if self.zeroes.borrow().contains(&new_row.identity) {
                                self.zeroes.borrow_mut().remove(&new_row.identity);
                                self.revive(&mut index, &new_row.identity)
                                    .map_err(corrupt)?;
                            }
                            index.invalidate_row(&new_row.identity).map_err(corrupt)?;
                        }
                    }
                }
            }
        }
        if let (Some(anchor), Some((port, ..))) = (anchor, self.port) {
            if let Some((source, _)) = self.pending_reorder_drop.take() {
                let moved = self.items.iter().position(|r| r.identity == source)
                    != items.iter().position(|r| r.identity == source);
                if moved {
                    let max_off = (index.total_height() - port).max(0.0);
                    self.offset = self.offset.clamp(0.0, max_off);
                } else {
                    self.offset = index.restore_anchor(&anchor, port).map_err(corrupt)?;
                }
            } else {
                self.offset = index.restore_anchor(&anchor, port).map_err(corrupt)?;
            }
        }
        let keys = items.len() as u64;
        self.duplicates = items.iter().any(|r| r.identity.starts_with('d'));
        self.items = Rc::new(items);
        self.prefix = Default::default();
        self.suffix = Default::default();
        self.staged_prefix.clear();
        self.staged_suffix.clear();
        self.staged_pop_front = 0;
        self.staged_pop_back = 0;
        Ok((keys, visits))
    }

    pub(super) fn realize(
        &self,
        old: &List,
        program: &rows::Program<'_>,
        p: &Plan,
        scope: &mut dyn Scope,
        changed: &BTreeSet<usize>,
        previous: &Instances<Value>,
        writes: &LocalWrites<Value>,
        enclosing_changed: bool,
        limit: usize,
    ) -> Result<Realized, Trap> {
        let kept: BTreeMap<_, _> = old.mounted.iter().map(|m| (old.key(m.child), m)).collect();
        let mut live = Instances::default();
        let mut bytes = 0;
        let replaced_order = !Rc::ptr_eq(&self.items, &old.items);
        #[cfg(debug_assertions)]
        let mut item_comparisons = 0;
        let mut children = Vec::new();
        for child in self.children()? {
            let key = self.key(child);
            let held = kept.get(&key).copied();
            let update = match (held.map(|m| m.child), child) {
                (Some(Child::Row(a)), Child::Row(b)) => {
                    let incoming = if replaced_order {
                        Some(self.row(b))
                    } else {
                        self.fresh
                            .binary_search_by_key(&b, |(i, _)| *i)
                            .ok()
                            .map(|at| &self.fresh[at].1)
                    };
                    #[cfg(all(test, debug_assertions))]
                    let incoming = incoming.or_else(|| {
                        (self.compare_unchanged && !self.fresh.is_empty()).then(|| self.row(b))
                    });
                    a != b && program.positions
                        || incoming.is_some_and(|row| {
                            #[cfg(debug_assertions)]
                            {
                                item_comparisons += 1;
                            }
                            !exact_core_eval::equivalent(&row.item, &old.row(a).item)
                        })
                        || held.is_some_and(|m| !m.reads.is_disjoint(changed))
                        || enclosing_changed
                        || self.row_written(b, writes)
                }
                (a, b) => a != Some(b),
            };
            let rendered = if update {
                let left = limit.saturating_sub(bytes);
                Some(self.render(child, program, p, scope, previous, writes, &mut live, left)?)
            } else {
                None
            };
            let row = rendered
                .as_ref()
                .map_or_else(|| held.unwrap().bytes, |r| r.bytes);
            bytes = self.charge_row(bytes, row, limit)?;
            children.push((child, key, rendered));
        }
        Ok(Realized {
            children,
            bytes,
            live,
            #[cfg(debug_assertions)]
            item_comparisons,
        })
    }

    pub(super) fn place(
        mut self,
        old: &List,
        program: &rows::Program<'_>,
        turn: &mut Turn<'_>,
        parent: SlotId,
        previous: &Instances<Value>,
        realized: Realized,
    ) -> Result<Patch, rows::Failure> {
        #[cfg(test)]
        let mut rendered = 0;
        let Realized {
            children,
            bytes,
            mut live,
            #[cfg(debug_assertions)]
            item_comparisons,
        } = realized;
        #[cfg(debug_assertions)]
        turn.table_work()
            .count(|count| count.window_item_comparisons += item_comparisons);
        self.bytes = bytes;
        let mut order = old
            .mounted
            .iter()
            .map(|m| old.key(m.child))
            .collect::<Vec<_>>();
        let mut kept = order
            .iter()
            .cloned()
            .zip(&old.mounted)
            .collect::<BTreeMap<_, _>>();
        let desired: BTreeSet<_> = children.iter().map(|(_, key, _)| key.as_str()).collect();
        let mut removed = vec![];
        let mut dropped = vec![];
        let mut edits = vec![];
        let mut retired = Vec::new();
        let mut updated = Vec::new();
        order.retain(|key| {
            if desired.contains(key.as_str()) {
                return true;
            }
            let m = kept.remove(key).unwrap();
            let id = m.slot.unwrap();
            edits.push(Placed::Delete(id));
            let nodes = generations::subtree(turn, id);
            dropped.extend_from_slice(&nodes);
            retired.push(nodes);
            if let Child::Row(i) = m.child {
                let key = &old.row(i).identity;
                removed.push(address(&self.site.path, key));
            }
            false
        });
        self.mounted.clear();
        self.body_reads.clear();
        for (i, (child, key, fresh)) in children.into_iter().enumerate() {
            let held = kept.get(&key).copied();
            let slot = held.and_then(|m| m.slot);
            if let Some(id) = slot {
                if order.get(i) != Some(&key) {
                    let from = order.iter().position(|v| v == &key).unwrap();
                    order.remove(from);
                    order.insert(i, key.clone());
                    edits.push(Placed::Move { id, to: i as u32 });
                }
            } else {
                order.insert(i, key);
            }
            let (reads, bytes, panels) = if let Some(RenderedChild {
                node,
                reads,
                bytes,
                panels,
            }) = fresh
            {
                if let (Some(id), Child::Row(i)) = (slot, child) {
                    removed.push(address(&self.site.path, &self.row(i).identity));
                    updated.push((id, generations::subtree(turn, id)));
                    self.remeasure = true;
                }
                #[cfg(test)]
                {
                    rendered += rows::subtree_size(core::slice::from_ref(&node));
                }
                edits.push(match slot {
                    Some(id) => Placed::Update { id, node },
                    None => Placed::Insert { at: i as u32, node },
                });
                turn.table_work()
                    .count(|c| c.rows_rendered += u64::from(matches!(child, Child::Row(_))));
                (reads, bytes, panels)
            } else {
                if let (Some(Child::Row(a)), Child::Row(b)) = (held.map(|m| m.child), child) {
                    if a != b || self.len() != old.len() {
                        tree::publish_fields(
                            turn,
                            slot.unwrap(),
                            nodes::view(&self, child, Vec::new()).fields,
                            previous,
                            &mut live,
                            crate::held,
                            program.publish,
                        )?;
                    }
                }
                let held = held.unwrap();
                (held.reads.clone(), held.bytes, held.panels.clone())
            };
            self.body_reads.extend(&reads);
            self.mounted.push(Mounted {
                child,
                slot,
                reads,
                bytes,
                panels,
            });
        }
        tree::place(
            turn,
            parent,
            edits,
            previous,
            &mut live,
            Value::text,
            crate::held,
            program.publish,
        )?;
        self.placed(turn, parent);
        for (root, before) in updated {
            let in_order = generations::subtree(turn, root);
            let after: BTreeSet<_> = in_order.iter().copied().collect();
            let gone: Vec<_> = before
                .into_iter()
                .filter(|id| !after.contains(id))
                .collect();
            dropped.extend_from_slice(&gone);
            retired.push(gone);
            for id in in_order {
                self.mounts.keep_or_take(id);
            }
        }
        self.mounts.exchange(&self.mounted, retired, turn);
        Ok(Patch {
            index_turn: None,
            #[cfg(test)]
            rendered,
            list: self,
            live: previous.staged(&removed, &dropped, live),
        })
    }

    fn row_written(&self, index: usize, writes: &LocalWrites<Value>) -> bool {
        if writes.is_empty() {
            return false;
        }
        let path = address(&self.site.path, &self.row(index).identity);
        writes
            .range::<str, _>((Bound::Included(path.as_str()), Bound::Unbounded))
            .next()
            .is_some_and(|(key, _)| key == &path || below(&path, key))
    }
}
