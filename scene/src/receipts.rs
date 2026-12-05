//! A publication covers receipts after the last published stamp. In flight, no stamp
//! advances. Refusal preserves the retained rows and forces a whole revision. Expired
//! history rebuilds the rows; a failed record never advances coverage.
#[cfg(exact_native)]
use crate::dom::SceneInvocation;
use crate::dom::{SceneDom, SceneNode};
use crate::*;
#[cfg(any(exact_native, exact_typography))]
use exact_scene_schema::controls::ControlKind;
use exact_scene_schema::dom::IdMap;
use exact_scene_schema::PropId;
use exact_style_api::css::paint_order as po;
#[cfg(exact_native)]
use exact_style_api::css::RowValue;
#[cfg(exact_native)]
use exact_style_api::{ScrollSnapAlign, ScrollSnapType};
use exact_style_api::{StyleId, WrapFlow};
#[path = "receipts/slots.rs"]
mod slots;
use slots::Slots;

#[cfg(test)]
#[path = "receipts/tests.rs"]
mod tests;

#[derive(Debug)]
pub(crate) struct Receipts {
    pub snapshot: Snapshot,
    pub(crate) stamp: Option<(u64, u64, u64)>,
    pub(crate) session: u64,
    pub(crate) generation: u32,
    pub(crate) sequence: u64,
    pub(crate) acknowledged: u64,
    pub(crate) flight: bool,
    pub(crate) whole: bool,
    pub(crate) slots: Slots,
    #[cfg(test)]
    pub(crate) probe: tests::OrdinalProbe,
    pub(crate) navigation: BTreeMap<u32, (u64, u32, Presentation)>,
    pub(crate) composing: BTreeMap<u32, (u32, u32, String)>,
    pub(crate) sites: bool,
    #[cfg(exact_native)]
    pub(crate) chrome_pushed: BTreeMap<u32, (u64, bool)>,
    #[cfg(exact_native)]
    pub(crate) snap_aligned: BTreeMap<u32, Option<u32>>,
    #[cfg(exact_native)]
    pub(crate) dialog_popovers: bool,
    #[cfg(exact_typography)]
    pub(crate) decorations: BTreeMap<u32, u8>,
    /// Index probes row pairs' publication made; development builds count.
    #[cfg(debug_assertions)]
    pub(crate) pair_probes: std::cell::Cell<usize>,
}
impl Receipts {
    pub fn new(session: u64, generation: u32) -> Self {
        Self {
            snapshot: Snapshot::default(),
            stamp: None,
            session,
            generation,
            sequence: 0,
            acknowledged: 0,
            flight: false,
            whole: true,
            slots: Slots::default(),
            #[cfg(test)]
            probe: tests::OrdinalProbe::default(),
            navigation: BTreeMap::new(),
            composing: BTreeMap::new(),
            sites: false,
            #[cfg(exact_native)]
            chrome_pushed: BTreeMap::new(),
            #[cfg(exact_native)]
            snap_aligned: BTreeMap::new(),
            #[cfg(exact_native)]
            dialog_popovers: false,
            #[cfg(exact_typography)]
            decorations: BTreeMap::new(),
            #[cfg(debug_assertions)]
            pair_probes: Default::default(),
        }
    }
    pub fn acknowledge(&mut self, ack: &Acknowledgement) -> Refusal {
        if (ack.session, ack.generation) != (self.session, self.generation) {
            return Err("an acknowledgement from another session; restart that consumer".into());
        }
        if ack.revision == self.acknowledged && self.acknowledged != 0 {
            return Ok(());
        }
        if !self.flight || ack.revision != self.sequence {
            return Err("revision was not published since the acknowledged one; acknowledge the revision presented".into());
        }
        self.acknowledged = ack.revision;
        self.flight = false;
        Ok(())
    }
    pub fn refused(&mut self) {
        self.flight = false;
        self.whole = true;
        self.acknowledged = 0;
    }
    pub fn publish(
        &mut self,
        kernel: &dyn SceneDom,
        facts: &Facts,
        composing: &BTreeMap<u32, (u32, u32, String)>,
        reader_changed: bool,
    ) -> Refused<Option<Revision>> {
        if self.flight {
            return Ok(None);
        }
        let stamp = (kernel.incarnation(), kernel.epoch(), kernel.publication_serial());
        let fresh = self.stamp.is_none_or(|s| s.0 != stamp.0 || s.1 > stamp.1 || s.2 > stamp.2);
        let (mut dirty, mut gone) = (Ids::new(), Ids::new());
        let mut rebuild = fresh || self.whole;
        let mut invalid = Ids::new();
        #[cfg(exact_native)]
        let mut had_commits = false;
        if let Some(s) = self.stamp.filter(|_| !rebuild) {
            match (kernel.receipts_since(s.1), kernel.layouts_since(s.2)) {
                (Some(commits), Some(layouts)) => {
                    for r in commits {
                        #[cfg(exact_native)]
                        {
                            had_commits = true;
                        }
                        for key in &r.display_changed {
                            if let Some(n) = kernel.node_by_key(*key) {
                                ancestors(kernel, n.id, &mut invalid);
                            }
                        }
                        for key in r.destroyed {
                            if let Some(row) = self.slots.by_key(key) {
                                gone.insert(row.id);
                            }
                        }
                        for key in r.created.into_iter().chain(r.touched) {
                            if let Some(n) = kernel.node_by_key(key) {
                                dirty_commit(kernel, &n, &mut dirty);
                                #[cfg(exact_native)]
                                self.dirty_native_ancestors(kernel, &n, &mut dirty);
                            }
                        }
                    }
                    #[cfg(exact_native)]
                    if !gone.is_empty() && !self.snapshot.sides.dialogs.is_empty() {
                        for &id in &gone {
                            let mut at = self.snapshot.parents.get(&id).copied();
                            while let Some(p) = at {
                                if self.snapshot.sides.dialogs.contains_key(&u64::from(p)) {
                                    dirty.insert(p);
                                }
                                at = self.snapshot.parents.get(&p).copied();
                            }
                        }
                    }
                    for key in layouts {
                        if let Some(n) = kernel.node_by_key(key) {
                            dirty.insert(n.id);
                        }
                    }
                    // A box laid out in a block of its own keeps its frame
                    // while its parent moves; its place from that parent does not.
                    #[cfg(exact_native)]
                    for key in kernel.block_roots() {
                        if let Some(n) = kernel.node_by_key(key) {
                            if n.parent.is_some_and(|p| dirty.contains(&p)) {
                                dirty.insert(n.id);
                            }
                        }
                    }
                }
                _ => rebuild = true,
            }
        }
        #[cfg(exact_native)]
        if !rebuild {
            for (&id, &(key, was_pushed)) in &self.chrome_pushed {
                if crate::walk::native_navigation::route_pushed(key, facts) != was_pushed {
                    dirty.insert(id);
                }
            }
            if facts.dialog_popovers.is_some() != self.dialog_popovers {
                for &id in
                    self.snapshot.sides.dialogs.keys().chain(self.snapshot.sides.invocations.keys())
                {
                    dirty.insert(id as u32);
                }
            }
            if had_commits && !self.snapshot.sides.invocations.is_empty() {
                let mut invokers = Vec::new();
                for (&invoker_key, (old_row, _)) in &self.snapshot.sides.invocations {
                    let id = invoker_key as u32;
                    if dirty.contains(&id) || gone.contains(&id) {
                        continue;
                    }
                    let Some(n) = kernel.node(id) else {
                        continue;
                    };
                    let name = n
                        .props
                        .str(PropId::Commandfor)
                        .or_else(|| n.props.str(PropId::Popovertarget));
                    let target_now = name
                        .and_then(|name| SceneInvocation::element(kernel, name))
                        .and_then(|key| kernel.node_by_key(key))
                        .map(|t| t.id);
                    if target_now != Some(old_row.target)
                        || gone.contains(&old_row.target)
                        || target_now.is_some_and(|t| dirty.contains(&t))
                    {
                        invokers.push(id);
                    }
                }
                for id in invokers {
                    if let Some(n) = kernel.node(id) {
                        dirty_commit(kernel, &n, &mut dirty);
                        self.dirty_native_ancestors(kernel, &n, &mut dirty);
                    }
                }
            }
        }
        if rebuild {
            dirty.extend(kernel.roots());
            gone.extend(self.snapshot.items.keys().copied());
        }
        if reader_changed || facts.site.is_some() || self.sites {
            dirty.extend(self.snapshot.items.keys());
        }
        for (&id, value) in composing.iter().chain(&self.composing) {
            if composing.get(&id) != self.composing.get(&id) || Some(value) != composing.get(&id) {
                dirty.insert(id);
            }
        }
        let roots = kernel.roots();
        let mut todo: Vec<_> = dirty.iter().copied().collect();
        while let Some(id) = todo.pop() {
            let live = kernel.node(id).filter(|_| attached(kernel, id, false));
            match live {
                Some(n) if n.is_inline_run() => {
                    ancestors(kernel, id, &mut invalid);
                    if let Some(p) = n.parent {
                        if dirty.insert(p) {
                            todo.push(p);
                        }
                    }
                    gone.insert(id);
                    dirty.remove(&id);
                }
                Some(n) => {
                    for child in n.children() {
                        if kernel.node(child).is_some_and(|c| c.parent != self.parent(child))
                            && dirty.insert(child)
                        {
                            todo.push(child);
                        }
                    }
                    if rebuild || !self.snapshot.items.contains_key(&id) {
                        for child in n.children() {
                            if dirty.insert(child) {
                                todo.push(child);
                            }
                        }
                    }
                    gone.remove(&id);
                }
                None => {
                    gone.insert(id);
                    dirty.remove(&id);
                }
            }
        }
        // Losing a listing removes a subtree even when its allocations remain alive.
        let mut todo: Vec<_> = gone.iter().copied().collect();
        while let Some(id) = todo.pop() {
            if let Some(item) = self.snapshot.items.get(&id) {
                for &child in &item.children {
                    if !attached(kernel, child, true) && gone.insert(child) {
                        todo.push(child);
                    }
                }
            }
        }
        dirty.retain(|id| !gone.contains(id));
        #[cfg(exact_native)]
        if !rebuild && !dirty.is_empty() && !self.snap_aligned.is_empty() {
            let mut snap_dirty = Vec::new();
            for (&area, &old_owner) in &self.snap_aligned {
                if dirty.contains(&area) || gone.contains(&area) || !attached(kernel, area, true) {
                    continue;
                }
                let new_owner = nearest_snap_owner(kernel, area);
                if new_owner != old_owner || new_owner.is_some_and(|p| dirty.contains(&p)) {
                    snap_dirty.push(area);
                }
            }
            dirty.extend(snap_dirty);
        }
        #[cfg(exact_typography)]
        let mut decoration_updates: Vec<(u32, u8)> = Vec::new();
        #[cfg(exact_typography)]
        if rebuild {
            let mut stack: Vec<(u32, u8)> = roots.iter().map(|&r| (r, 0)).collect();
            while let Some((id, parent_eff)) = stack.pop() {
                if let Some(n) = kernel.node(id) {
                    if n.is_inline_run() {
                        continue;
                    }
                    let eff = parent_eff | n.style.text_decoration_line as u8;
                    if eff != 0 {
                        decoration_updates.push((id, eff));
                    }
                    for child in n.children() {
                        stack.push((child, eff));
                    }
                }
            }
        } else if !dirty.is_empty()
            && (!self.decorations.is_empty()
                || dirty.iter().any(|&id| {
                    kernel.node(id).is_some_and(|n| n.style.text_decoration_line as u8 != 0)
                }))
        {
            let mut dec_stack: Vec<(u32, u8)> = Vec::new();
            for &id in &dirty {
                if let Some(n) = kernel.node(id) {
                    let now = crate::walk::text_decoration(kernel, id) as u8;
                    let old = self.decorations.get(&id).copied().unwrap_or(0);
                    if now != old {
                        decoration_updates.push((id, now));
                        for child in n.children() {
                            if !dirty.contains(&child) {
                                dec_stack.push((child, now));
                            }
                        }
                    }
                }
            }
            while let Some((id, parent_eff)) = dec_stack.pop() {
                if let Some(n) = kernel.node(id) {
                    if n.is_inline_run() {
                        continue;
                    }
                    let now = parent_eff | n.style.text_decoration_line as u8;
                    let old = self.decorations.get(&id).copied().unwrap_or(0);
                    if now != old {
                        decoration_updates.push((id, now));
                        let kind = kind_of(n.node_type, ControlKind::of(n.node_type, &n.props));
                        if matches!(kind, Some(Kind::Text | Kind::Field)) {
                            dirty.insert(id);
                        }
                        for child in n.children() {
                            if !dirty.contains(&child) {
                                dec_stack.push((child, now));
                            }
                        }
                    }
                }
            }
        }
        let mut delta = Tables { roots, ..Tables::default() };
        let mut pack = Pack::<{ !0 }>(Revision::default());
        let authored_inert = !dirty.is_empty() && facts.read_authored_inert(kernel);
        for &id in &dirty {
            let n =
                kernel.node(id).ok_or("a settled node disappeared; publish after the commit")?;
            let item = walk::record_selected(kernel, &n, facts, authored_inert, &mut pack)?;
            pack.item(item)?;
        }
        let (_, items, mut sides) = sides::decode(&pack.0)?;
        delta.items = items;
        let mut lost = Vec::new();
        for i in &delta.items {
            if let Some(old) =
                self.snapshot.items.get(&i.node.node).filter(|o| o.children != i.children)
            {
                let listed: Ids = i.children.iter().copied().collect();
                lost.extend(
                    old.children
                        .iter()
                        .filter(|c| !listed.contains(c) && !attached(kernel, **c, true))
                        .copied(),
                );
            }
        }
        while let Some(id) = lost.pop() {
            if gone.insert(id) {
                if let Some(i) = self.snapshot.items.get(&id) {
                    lost.extend(&i.children);
                }
            }
        }
        for (&id, (g, _, text)) in composing {
            if dirty.contains(&id) && kernel.node(id).is_some_and(|n| n.key.generation == *g) {
                if text.is_empty() {
                    sides.texts.remove(&u64::from(id));
                } else {
                    sides.texts.insert(u64::from(id), (Text::new(id), text.clone()));
                }
            }
        }
        for item in delta.items.iter().filter(|_| !rebuild) {
            let id = item.node.node;
            let n = kernel.node(id).unwrap();
            let signature = paint_signature(kernel, id);
            if self.slots.get(id).and_then(|row| row.paint) != Some(signature)
                || self.snapshot.items.get(&id).is_none_or(|i| {
                    i.children != item.children || i.node.generation != item.node.generation
                })
            {
                ancestors(kernel, id, &mut invalid);
                if let Some(p) = self.parent(id) {
                    ancestors(kernel, p, &mut invalid);
                }
            }
            // A changed parent frame can alter a child's relative origin without an
            // authored write. Layout's updated candidates include those children.
            if n.parent != self.parent(id) {
                if let Some(p) = n.parent {
                    ancestors(kernel, p, &mut invalid);
                }
            }
        }
        for id in &gone {
            if let Some(p) = self.parent(*id) {
                ancestors(kernel, p, &mut invalid);
            }
        }
        let mut paint_updates = Vec::new();
        if rebuild || !invalid.is_empty() {
            #[cfg(test)]
            let mut entered = delta.roots.len();
            paint_updates = kernel.paint_order_reusing(&mut |id| {
                let known = if rebuild || invalid.contains(&id) {
                    None
                } else {
                    kernel.key_of(id).and_then(|key| self.slots.potentials(id, key))
                };
                #[cfg(test)]
                if known.is_none() {
                    entered += 1;
                }
                known
            });
            #[cfg(test)]
            {
                self.probe.paint_entered += entered;
            }
            for &(id, p, _) in &paint_updates {
                let n = kernel.node(id).unwrap();
                if !n.is_root && !n.is_inline_run() && (p.rank != 0 || p.isolated || p.policy) {
                    sides.stacking.insert(
                        u64::from(id),
                        (
                            PaintOrder::new(id, p.rank, p.isolated.into(), p.policy.into()),
                            String::new(),
                        ),
                    );
                }
            }
        }
        let mut candidates = dirty.clone();
        candidates.extend(&gone);
        let paint_ids: Ids =
            paint_updates.iter().map(|p| p.0).chain(gone.iter().copied()).collect();
        let mut positions = BTreeMap::new();
        for item in &delta.items {
            for (at, &id) in item.children.iter().enumerate() {
                positions.insert(id, at);
            }
        }
        for (at, &id) in delta.roots.iter().enumerate() {
            positions.insert(id, at);
        }
        let path = |mut id| {
            let mut out = Vec::new();
            loop {
                out.push(positions.get(&id).copied().unwrap_or_else(|| self.ordinal(id)));
                let Some(p) = kernel.node(id).and_then(|n| n.parent) else { break };
                id = p;
            }
            out.reverse();
            out
        };
        let mut navigation = self.navigation.clone();
        for id in &candidates {
            navigation.remove(id);
        }
        let known: Vec<_> = navigation.keys().copied().collect();
        for id in known {
            navigation.remove(&id);
            if attached(kernel, id, false) {
                if let Some(binding) = navigation_binding(kernel, id)? {
                    navigation.insert(id, binding);
                }
            }
        }
        for &id in &dirty {
            if let Some(binding) = navigation_binding(kernel, id)? {
                navigation.insert(id, binding);
            }
        }
        facts.write_entries(
            |visit| {
                navigation
                    .iter()
                    .filter(|(_, binding)| binding.0 == visit && binding.1 != 0)
                    .min_by_key(|(id, _)| path(**id))
                    .map(|(&id, &(_, outlet, p))| (id, outlet, p))
            },
            |entry, url| {
                sides.entries.insert(entry.visit, (entry, url.to_owned()));
                Ok(())
            },
        )?;
        delta.sides = sides;
        let mut old = Sides::default();
        each_side(&mut Subset {
            held: &self.snapshot.sides,
            into: &mut old,
            ids: &candidates,
            paint: &paint_ids,
        });
        let wiped: Ids = gone
            .iter()
            .copied()
            .chain(delta.items.iter().filter_map(|i| {
                self.snapshot
                    .items
                    .get(&i.node.node)
                    .filter(|o| o.node.generation != i.node.generation)
                    .map(|_| i.node.node)
            }))
            .collect();
        let mut removed: Vec<_> =
            wiped.iter().filter_map(|id| self.snapshot.items.get(id)).collect();
        sort_item_paths(&mut removed, &|node| self.path(node));
        let removals = removed
            .iter()
            .map(|i| Removal { key: i.node.key(), table: Table::Node as u32 })
            .collect();
        let mut diff = sides::Diff {
            old: &old,
            new: &delta.sides,
            wiped: &wiped,
            rows: Sides::default(),
            removals,
        };
        each_side(&mut diff);
        let mut changed: Vec<_> = delta
            .items
            .iter()
            .filter(|i| {
                self.snapshot.items.get(&i.node.node) != Some(i)
                    || self.parent(i.node.node) != kernel.node(i.node.node).and_then(|n| n.parent)
            })
            .collect();
        sort_item_paths(&mut changed, &path);
        let changed_any = !changed.is_empty()
            || diff.rows != Sides::default()
            || !diff.removals.is_empty()
            || self.snapshot.roots != delta.roots;
        let next = if self.whole || changed_any {
            Some(
                self.sequence
                    .checked_add(1)
                    .ok_or("revision sequence exhausted; restart the session")?,
            )
        } else {
            None
        };
        let header = next.map(|revision| Header {
            session: self.session,
            generation: self.generation,
            revision,
            base: self.acknowledged,
            schema: SCHEMA,
            whole: u32::from(self.whole),
            ..Header::default()
        });
        let entry_changes = self.snapshot.navigation_changes(
            &diff.rows.entries,
            &diff.removals,
            1 << Table::Entry as u32,
        );
        // Encoding can refuse before any retained state or cursor changes.
        let revision = match header {
            Some(h) if h.whole != 0 => Some(whole_revision(h, &delta)?),
            Some(h) => Some(encode(h, &delta.roots, &changed, &diff.rows, diff.removals)?),
            None => None,
        };
        // Trusted kernel rows update the producer's snapshot without a second validation or copy.
        for &id in &wiped {
            if let Some(i) = self.snapshot.remove_item(&id) {
                for c in i.children {
                    self.set_parent(c, None);
                }
            }
            self.set_parent(id, None);
            self.navigation.remove(&id);
            self.slots.remove(id);
            #[cfg(test)]
            self.probe.remove(id);
            #[cfg(exact_native)]
            {
                self.chrome_pushed.remove(&id);
                self.snap_aligned.remove(&id);
            }
            #[cfg(exact_typography)]
            self.decorations.remove(&id);
        }
        if rebuild {
            self.slots = Slots::default();
        }
        for item in &delta.items {
            let id = item.node.node;
            let key = kernel.key_of(id).unwrap();
            self.slots.put(id, key).paint = Some(paint_signature(kernel, id));
        }
        for item in delta.items {
            let id = item.node.node;
            #[cfg(exact_native)]
            {
                let n = kernel.node(id).unwrap();
                if delta.sides.chrome.contains_key(&u64::from(id)) {
                    if let Some(key) =
                        n.props.str(PropId::NavigationKey).and_then(|s| s.parse::<u64>().ok())
                    {
                        self.chrome_pushed.insert(
                            id,
                            (key, crate::walk::native_navigation::route_pushed(key, facts)),
                        );
                    } else {
                        self.chrome_pushed.remove(&id);
                    }
                } else {
                    self.chrome_pushed.remove(&id);
                }
                if is_snap_aligned(&n) {
                    self.snap_aligned.insert(id, nearest_snap_owner(kernel, id));
                } else {
                    self.snap_aligned.remove(&id);
                }
            }
            if let Some(previous) = self.snapshot.items.get(&id) {
                for &child in &previous.children {
                    if positions.contains_key(&child) {
                        continue;
                    }
                    if let Some(row) =
                        self.slots.get_mut(child).filter(|row| row.parent == Some(id))
                    {
                        row.parent = None;
                        self.snapshot.parents.remove(&child);
                    }
                }
            }
            for (ordinal, &child) in item.children.iter().enumerate() {
                self.set_parent(child, Some(id));
                self.set_ordinal(child, ordinal);
            }
            self.snapshot.put_item(item);
        }
        for &id in &dirty {
            self.set_parent(id, kernel.node(id).and_then(|n| n.parent));
        }
        each_side(&mut Install {
            held: &mut self.snapshot.sides,
            rows: &delta.sides,
            ids: &candidates,
            paint: &paint_ids,
        });
        for (ordinal, &id) in delta.roots.iter().enumerate() {
            self.set_parent(id, None);
            self.set_ordinal(id, ordinal);
        }
        self.snapshot.roots = delta.roots;
        self.navigation = navigation;
        for id in invalid {
            if let Some(row) = self.slots.get_mut(id) {
                row.potentials = None;
            }
        }
        for (id, _, potentials) in paint_updates {
            #[cfg(test)]
            if self.probe.discard_inline_paint && self.slots.get(id).is_none() {
                continue;
            }
            let row = match self.slots.get_mut(id) {
                Some(row) => row,
                None => self.slots.put(id, kernel.key_of(id).unwrap()),
            };
            row.potentials = Some(potentials);
        }
        if let Some(h) = header {
            self.snapshot.header = h;
            self.sequence = h.revision;
            self.flight = true;
            self.whole = false;
            self.snapshot.update_navigation(entry_changes);
        }
        self.stamp = Some(stamp);
        self.composing.clone_from(composing);
        self.sites = facts.site.is_some();
        #[cfg(exact_native)]
        {
            self.dialog_popovers = facts.dialog_popovers.is_some();
        }
        #[cfg(exact_typography)]
        {
            if rebuild {
                self.decorations.clear();
            }
            for (id, eff) in decoration_updates {
                if eff == 0 {
                    self.decorations.remove(&id);
                } else {
                    self.decorations.insert(id, eff);
                }
            }
            for &id in &gone {
                self.decorations.remove(&id);
            }
        }
        Ok(revision)
    }
    fn parent(&self, id: u32) -> Option<u32> {
        self.slots.get(id)?.parent
    }

    fn ordinal(&self, id: u32) -> usize {
        #[cfg(test)]
        if let Some(ordinal) = self.probe.ordinal(id) {
            return ordinal;
        }
        self.slots.get(id).map_or(0, |row| row.ordinal)
    }

    fn set_parent(&mut self, id: u32, parent: Option<u32>) {
        if let Some(row) = self.slots.get_mut(id) {
            if parent.is_some() && row.parent == parent {
                return;
            }
            row.parent = parent;
        }
        if let Some(parent) = parent {
            self.snapshot.parents.insert(id, parent);
        } else {
            self.snapshot.parents.remove(&id);
        }
    }

    fn set_ordinal(&mut self, id: u32, ordinal: usize) {
        if let Some(row) = self.slots.get_mut(id) {
            row.ordinal = ordinal;
        }
        #[cfg(test)]
        self.probe.put(id, ordinal);
    }

    fn path(&self, mut id: u32) -> Vec<usize> {
        let mut path = Vec::new();
        loop {
            path.push(self.ordinal(id));
            let Some(p) = self.parent(id) else { break };
            id = p;
        }
        path.reverse();
        path
    }
}
fn whole_revision(header: Header, rows: &Tables) -> Refused<Revision> {
    let by_id: IdMap<_, _> = rows.items.iter().map(|item| (item.node.node, item)).collect();
    let mut todo: Vec<_> = rows.roots.iter().rev().copied().collect();
    let mut items = Vec::with_capacity(rows.items.len());
    while let Some(id) = todo.pop() {
        let item =
            by_id.get(&id).ok_or("whole publication has an unlisted node; rebuild the scene")?;
        todo.extend(item.children.iter().rev().copied());
        items.push(*item);
    }
    encode(header, &rows.roots, &items, &rows.sides, vec![])
}

#[inline(never)]
fn sort_item_paths(items: &mut [&Item], path: &dyn Fn(u32) -> Vec<usize>) {
    items.sort_by_cached_key(|item| path(item.node.node));
}

fn attached(k: &dyn SceneDom, mut id: u32, scene: bool) -> bool {
    while let Some(n) = k.node(id) {
        if scene && n.is_inline_run() {
            return false;
        }
        if n.is_root {
            return true;
        }
        let Some(p) = n.parent else { return false };
        id = p;
    }
    false
}
fn ancestors(k: &dyn SceneDom, mut id: u32, ids: &mut Ids) {
    while ids.insert(id) {
        let Some(p) = k.node(id).and_then(|n| n.parent) else { break };
        id = p;
    }
}
fn paint_signature(k: &dyn SceneDom, id: u32) -> (po::Own, bool, bool, usize) {
    let n = k.node(id).unwrap();
    let own = po::own_from(po::Facts {
        style: n.style,
        props: n.props,
        kind: n.node_type,
        root: n.is_root,
        parent_display: n.parent.and_then(|p| k.node(p)).map(|n| n.style.display),
        beside_exclusion: false,
        holds_layout_transition: false,
    });
    // Flow and transition rows can change sibling policy without changing own stacking.
    (
        own,
        n.style.wrap_flow == WrapFlow::Both,
        n.style.mask.has(StyleId::LayoutTransition),
        n.children().len(),
    )
}
pub(crate) fn navigation_binding(
    k: &dyn SceneDom,
    id: u32,
) -> Refused<Option<(u64, u32, Presentation)>> {
    let n = k.node(id).unwrap();
    let Some(visit) = n.props.str(PropId::NavigationKey).and_then(|s| s.parse::<u64>().ok()) else {
        return Ok(None);
    };
    let mut at = n.parent;
    while let Some(p) = at.and_then(|id| k.node(id)) {
        if p.props.contains(PropId::NavigationBack) {
            let spelling = n.props.str(PropId::NavigationPresentation).unwrap_or_default();
            let presentation = Presentation::from_kernel(spelling).ok_or_else(|| format!("presentation {spelling} is not in the scene's table; add it to scene/tables/scene.json"))?;
            return Ok(Some((visit, p.id, presentation)));
        }
        at = p.parent;
    }
    Ok(Some((visit, 0, Presentation::Push)))
}
struct Subset<'a> {
    held: &'a Sides,
    into: &'a mut Sides,
    ids: &'a Ids,
    paint: &'a Ids,
}
impl Visit for Subset<'_> {
    fn side<R: Side>(&mut self) {
        #[cfg(exact_native)]
        if R::TABLE == Table::Covered {
            for header in projected_headers(&self.held.chrome, self.ids) {
                if let Some(row) = self.held.covered.get(&header) {
                    self.into.covered.insert(header, row.clone());
                }
            }
            return;
        } else if R::TABLE == Table::DialogPart {
            for (&node, row) in &self.held.dialogparts {
                if self.ids.contains(&row.0.owner) {
                    self.into.dialogparts.insert(node, row.clone());
                }
            }
            return;
        }
        if R::BY_NODE {
            for id in if R::TABLE == Table::PaintOrder { self.paint } else { self.ids } {
                if let Some(row) = R::of(self.held).get(&u64::from(*id)) {
                    R::of_mut(self.into).insert(u64::from(*id), row.clone());
                }
            }
        } else {
            R::of_mut(self.into).clone_from(R::of(self.held));
        }
    }
}
struct Install<'a> {
    held: &'a mut Sides,
    rows: &'a Sides,
    ids: &'a Ids,
    paint: &'a Ids,
}
impl Visit for Install<'_> {
    fn side<R: Side>(&mut self) {
        #[cfg(exact_native)]
        if R::TABLE == Table::Covered {
            return;
        } else if R::TABLE == Table::DialogPart {
            self.held.dialogparts.retain(|_, (row, _)| !self.ids.contains(&row.owner));
            self.held
                .dialogparts
                .extend(self.rows.dialogparts.iter().map(|(k, v)| (*k, v.clone())));
            return;
        } else if R::TABLE == Table::Chrome {
            for header in projected_headers(&self.held.chrome, self.ids) {
                self.held.covered.remove(&header);
            }
            self.held.covered.extend(self.rows.covered.iter().map(|(k, v)| (*k, v.clone())));
        }
        if R::BY_NODE {
            for id in if R::TABLE == Table::PaintOrder { self.paint } else { self.ids } {
                R::of_mut(self.held).remove(&u64::from(*id));
            }
        } else {
            R::of_mut(self.held).clear();
        }
        R::of_mut(self.held).extend(R::of(self.rows).iter().map(|(k, v)| (*k, v.clone())));
    }
}

// A route writes the Covered row of the header it projects.
#[cfg(exact_native)]
fn projected_headers<'a>(chrome: &'a Rows<Chrome>, ids: &'a Ids) -> impl Iterator<Item = u64> + 'a {
    ids.iter()
        .filter_map(|&id| chrome.get(&u64::from(id)))
        .filter(|(row, _)| row.header != 0 && row.bar != 2)
        .map(|(row, _)| u64::from(row.header))
}

#[inline(always)]
fn dirty_commit(_kernel: &dyn SceneDom, node: &SceneNode<'_>, dirty: &mut Ids) {
    dirty.insert(node.id);
    // Structural receipts name the source and destination parents, including on destroy.
    #[cfg(exact_native)]
    {
        #[cfg(test)]
        let mut visits = 0;
        dirty_scroll_routes::<true>(_kernel, node.parent, dirty, || {
            #[cfg(test)]
            {
                visits += 1;
            }
        });
        #[cfg(test)]
        if std::env::var_os("EXACT_TEST_NAVIGATION_SCROLL").is_some() {
            eprintln!("navigation-scroll-ancestor {visits}");
        }
    }
}

#[cfg(exact_native)]
pub(crate) fn dirty_scroll_routes<const SKIP_ABSENT: bool>(
    kernel: &dyn SceneDom,
    mut at: Option<u32>,
    dirty: &mut Ids,
    mut visit: impl FnMut(),
) {
    if SKIP_ABSENT && !kernel.has_prop(PropId::NavigationScroll) {
        return;
    }
    while let Some(parent) = at.and_then(|id| kernel.node(id)) {
        visit();
        if parent.props.str(PropId::NavigationScroll).is_some() {
            dirty.insert(parent.id);
        }
        at = parent.parent;
    }
}

impl Receipts {
    pub(super) fn effect_revision(&mut self) -> Refused<Revision> {
        if self.flight || self.whole || self.acknowledged != self.sequence {
            return Err("acknowledge the held scene before publishing its effect".into());
        }
        let revision = crate::producer::effect_revision(&self.snapshot, self.sequence)?;
        self.snapshot.header = revision.header;
        self.sequence = revision.header.revision;
        self.flight = true;
        Ok(revision)
    }
}

#[cfg(exact_native)]
impl Receipts {
    pub(super) fn acknowledged_revision(&self) -> u64 {
        self.acknowledged
    }

    fn dirty_native_ancestors(&self, kernel: &dyn SceneDom, node: &SceneNode<'_>, dirty: &mut Ids) {
        let has_dialogs = !self.snapshot.sides.dialogs.is_empty();
        let has_chrome = !self.snapshot.sides.chrome.is_empty();
        if !has_dialogs && !has_chrome {
            return;
        }
        let mut cur = node.id;
        let mut parent = node.parent;
        while let Some(p) = parent {
            if has_dialogs && self.snapshot.sides.dialogs.contains_key(&u64::from(p)) {
                dirty.insert(p);
            }
            if has_chrome {
                if let Some((chrome, _)) = self.snapshot.sides.chrome.get(&u64::from(p)) {
                    let first = kernel.node(p).and_then(|pn| pn.children().into_iter().next());
                    if first == Some(cur)
                        && (cur == node.id
                            || chrome.header == cur
                            || kernel.node(cur).is_some_and(|h| {
                                h.props.str(PropId::SemanticTag) == Some("header")
                            }))
                    {
                        dirty.insert(p);
                    }
                }
            }
            cur = p;
            parent = kernel.node(p).and_then(|pn| pn.parent);
        }
    }
}

#[cfg(exact_native)]
fn is_snap_aligned(n: &SceneNode<'_>) -> bool {
    match n.computed(StyleId::ScrollSnapAlign) {
        RowValue::Enum(s) => {
            ScrollSnapAlign::from_css(s).is_some_and(|a| a != ScrollSnapAlign::None)
        }
        _ => false,
    }
}

#[cfg(exact_native)]
fn nearest_snap_owner(kernel: &dyn SceneDom, id: u32) -> Option<u32> {
    let mut at = kernel.node(id)?.parent;
    while let Some(pid) = at {
        let parent = kernel.node(pid)?;
        let kind = kind_of(parent.node_type, ControlKind::of(parent.node_type, &parent.props));
        if kind.is_some_and(|k| k.flags() & flag::SCROLLS != 0) {
            let axes = match parent.computed(StyleId::ScrollSnapType) {
                RowValue::Enum(s) => ScrollSnapType::from_css(s).is_some_and(|t| {
                    let (x, y) = t.axes();
                    x || y
                }),
                _ => false,
            };
            return axes.then_some(pid);
        }
        at = parent.parent;
    }
    None
}

impl Receipts {
    #[cfg(exact_native)]
    pub(super) fn restart_generation(&mut self, generation: u32) {
        self.generation = generation;
    }
}

#[path = "receipts/pairs.rs"]
mod pairs;
