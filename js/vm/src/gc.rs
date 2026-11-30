use super::*;
use heap::Location;
pub(super) fn mark_reserve(heap_bytes: usize) -> usize {
    (heap_bytes / 64 / 4).min(16_384)
}

struct Marker<'a> {
    heap: &'a mut Heap,
    shapes: &'a shape::Shapes,
    /// The shape nodes this collection has visited for their symbols, one
    /// bit each; empty while no shape names a symbol.
    seen: Vec<u64>,
    shape_nodes: u64,
    attributes: &'a BTreeMap<u32, properties::Attributes>,
    private: &'a BTreeMap<u32, V>,
    stack: &'a mut Vec<u32>,
    limit: usize,
    overflow: bool,
    visits: u64,
    remaining: &'a mut u64,
    spent: &'a mut u64,
}
impl Marker<'_> {
    fn visit(&mut self) -> Run<()> {
        if self.visits.is_multiple_of(64) {
            debit(self.remaining, self.spent, 1)?
        }
        self.visits += 1;
        Ok(())
    }
    fn mark(&mut self, v: V) -> bool {
        let Some((kind, id)) = v.reference() else {
            return false;
        };
        let Some(entry) = self
            .heap
            .entries
            .get_mut(id as usize)
            .and_then(Option::as_mut)
            .filter(|e| e.kind == kind)
        else {
            return false;
        };
        if entry.marked {
            return false;
        }
        entry.marked = true;
        if let Location::Small { page, slot, .. } = entry.loc {
            self.heap.pages[page as usize].as_mut().unwrap().marked[slot as usize / 64] |=
                1 << (slot % 64)
        }
        if self.stack.len() < self.limit {
            self.stack.push(id)
        } else {
            self.overflow = true
        }
        true
    }
    fn alive(&self, v: V) -> bool {
        v.reference().is_none_or(|(kind, id)| {
            self.heap
                .entries
                .get(id as usize)
                .and_then(Option::as_ref)
                .is_some_and(|e| e.kind == kind && e.marked)
        })
    }
    fn scan(&mut self, id: u32) -> Run<()> {
        let e = self.heap.entries[id as usize].as_mut().unwrap();
        if e.scanned {
            return Ok(());
        }
        e.scanned = true;
        let kind = e.kind;
        let side = e.side_tables;
        if side & heap::SIDE_ATTR != 0 {
            if let Some(attr) = self.attributes.get(&id) {
                if let Some(proto) = attr.prototype {
                    self.mark(proto);
                }
                if let Some(own) = attr.own {
                    self.mark(own);
                }
            }
        }
        if side & heap::SIDE_PRIVATE != 0 {
            if let Some(&bag) = self.private.get(&id) {
                self.mark(bag);
            }
        }
        self.visit()?;
        if matches!(kind, K::ArrayBuffer | K::String | K::BigInt) {
            return Ok(());
        }
        let entry = self.heap.entries[id as usize].as_ref().unwrap();
        let count = self.heap.entry_bytes(entry)?.len() / 8;
        for i in (0..count).step_by(64) {
            if i != 0 && i % 4096 == 0 {
                self.visit()?;
            }
            let mut batch = [V::UNDEFINED; 64];
            let len = (count - i).min(batch.len());
            {
                let entry = self.heap.entries[id as usize].as_ref().unwrap();
                let bytes = self.heap.entry_bytes(entry)?;
                let slice = &bytes[i * 8..(i + len) * 8];
                for (out, chunk) in batch[..len].iter_mut().zip(slice.chunks_exact(8)) {
                    *out = V::word(u64::from_le_bytes(chunk.try_into().unwrap()));
                }
            }
            // An ordinary object's first word is its shape.
            if i == 0 && kind == K::Object && !self.seen.is_empty() {
                if let Some(shape) = batch[0].as_number() {
                    self.mark_shape_symbols(shape::ShapeId(shape as u32))?;
                }
            }
            for &child in &batch[..len] {
                self.mark(child);
            }
        }
        Ok(())
    }
    /// Marks the symbols an object's shape names, visiting each node below
    /// its nearest symbol-free ancestor once a collection.
    fn mark_shape_symbols(&mut self, mut id: shape::ShapeId) -> Run<()> {
        while let Some((symbol, parent)) = self.shapes.symbol_step(id) {
            let (word, bit) = (id.0 as usize / 64, 1 << (id.0 % 64));
            if self.seen.get(word).is_none_or(|w| w & bit != 0) {
                break;
            }
            self.seen[word] |= bit;
            self.shape_nodes += 1;
            self.visit()?;
            if let Some(symbol) = symbol {
                self.mark(symbol);
            }
            id = parent;
        }
        Ok(())
    }
    fn drain(&mut self) -> Run<()> {
        loop {
            while let Some(id) = self.stack.pop() {
                self.scan(id)?
            }
            if !self.overflow {
                break;
            }
            self.overflow = false;
            for id in 0..self.heap.entries.len() {
                self.visit()?;
                if self.heap.entries[id]
                    .as_ref()
                    .is_some_and(|e| e.marked && !e.scanned)
                {
                    self.scan(id as u32)?
                }
            }
        }
        Ok(())
    }
}
impl Realm {
    #[cfg(test)]
    pub(crate) fn collect(&mut self) -> Run<()> {
        self.collect_roots(&[], None)
    }
    #[cfg(debug_assertions)]
    pub(super) fn stress_collect(&mut self, extra: &[V], old: Option<V>) -> Run<()> {
        let remaining = std::mem::replace(&mut self.remaining, u64::MAX);
        let (fuel, threshold) = (self.state.fuel, self.state.threshold);
        let result = self.collect_roots(extra, old);
        self.remaining = remaining;
        self.state.fuel = fuel;
        self.state.threshold = threshold;
        result
    }

    pub(crate) fn collect_roots(&mut self, extra: &[V], old: Option<V>) -> Run<()> {
        self.collect_with_reserve(extra, old, mark_reserve(self.state.limits.heap_bytes))
    }

    pub(super) fn collect_with_reserve(
        &mut self,
        extra: &[V],
        old: Option<V>,
        limit: usize,
    ) -> Run<()> {
        #[cfg(debug_assertions)]
        let spent = self.state.fuel;
        let result = self.collect_counted(extra, old, limit);
        #[cfg(debug_assertions)]
        counts::bump(
            &self.state.counts.collector_fuel,
            self.state.fuel.saturating_sub(spent),
        );
        result
    }

    fn collect_counted(&mut self, extra: &[V], old: Option<V>, limit: usize) -> Run<()> {
        #[cfg(debug_assertions)]
        {
            self.note_peak();
            counts::bump(&self.state.counts.collections, 1);
            if self.left > 0 && self.charged() > 4 * self.left + (256 << 10) {
                counts::bump(&self.state.counts.collections_over_bound, 1);
            }
        }
        // From fuel schedule 6 the mark reset and the sweep each visit every
        // retained handle slot, and the reset every page row: a unit per 64
        // visited, debited before either begins.
        if self.state.heap.releases_slots && !self.seeded(counts::Seed::CollectorRange) {
            let heap = &self.state.heap;
            let visits = 2 * heap.entries.len() as u64 + heap.pages.len() as u64;
            debit(
                &mut self.remaining,
                &mut self.state.fuel,
                visits.div_ceil(64),
            )?;
        }
        self.invalidate_prototypes();
        self.next_string_generation();
        self.names = Default::default();
        for entry in &mut self.state.heap.entries {
            #[cfg(debug_assertions)]
            counts::bump(&self.state.counts.collector_slots, 1);
            if let Some(e) = entry {
                e.marked = false;
                e.scanned = false;
            }
        }
        for page in &mut self.state.heap.pages {
            #[cfg(debug_assertions)]
            counts::bump(&self.state.counts.collector_slots, 1);
            if let Some(p) = page {
                p.marked.fill(0);
            }
        }
        // Only a schedule that writes symbol transitions visits shapes.
        let scan_all = self.seeded(counts::Seed::ShapeTableScan);
        #[cfg(debug_assertions)]
        let skip_reg = if self.seeded(counts::Seed::UnscannedRegisterRoot) {
            self.frames.last().and_then(|f| {
                let base = f.base();
                (base..self.regs.len()).find(|&i| {
                    let v = self.regs[i];
                    matches!(v.reference(), Some((K::Object | K::Instance, _)))
                        && v != self.state.object_proto
                        && !self.state.globals.contains(&v)
                })
            })
        } else {
            None
        };
        #[cfg(not(debug_assertions))]
        let skip_reg: Option<usize> = None;
        let seen = if self.state.shapes.symbols().next().is_some() && !scan_all {
            vec![0; self.state.shapes.len() / 64 + 1]
        } else {
            Vec::new()
        };
        let mut m = Marker {
            heap: &mut self.state.heap,
            shapes: &self.state.shapes,
            seen,
            shape_nodes: 0,
            attributes: &self.state.attributes,
            private: &self.state.private,
            stack: &mut self.mark_stack,
            limit,
            overflow: false,
            visits: 0,
            remaining: &mut self.remaining,
            spent: &mut self.state.fuel,
        };
        m.mark(self.state.object_proto);
        m.mark(self.state.function_proto);
        m.mark(self.state.function_ctor);
        for &v in extra {
            m.mark(v);
        }
        if let Some(v) = old {
            m.mark(v);
        }
        if let Some(v) = self.thrown {
            m.mark(v);
        }
        for (idx, &v) in self.regs.iter().enumerate() {
            if skip_reg != Some(idx) {
                m.mark(v);
            }
        }
        for &v in self
            .roots
            .iter()
            .chain(&self.kept)
            .chain(&self.state.globals)
            .chain(&self.state.shared)
            .chain(self.state.intrinsics.values())
            .chain(self.state.pending.values())
        {
            m.mark(v);
        }
        if scan_all {
            m.shape_nodes += m.shapes.len() as u64;
            for v in m.shapes.symbols() {
                m.mark(v);
            }
        }
        // The host can retain any number of handles, to one value or to a
        // primitive, so each retained handle is a paid visit.
        for (_, value) in self.thrown_values.values() {
            m.visit()?;
            m.mark(*value);
        }
        for f in &self.frames {
            m.mark(f.closure);
        }
        for construction in &self.constructors {
            m.mark(construction.target);
            m.mark(construction.receiver);
        }
        for (_, delivery) in &self.deliveries {
            for value in delivery.roots() {
                m.mark(value);
            }
        }
        for fields in &self.derived_fields {
            m.mark(fields.classes);
        }
        if let Some((frame, _)) = self.pause {
            m.mark(frame);
        }
        for (v, _) in self.state.calls.values() {
            m.mark(*v);
        }
        for j in &self.jobs {
            for v in [j.callback, j.arg, j.target] {
                m.mark(v);
            }
        }
        for row in &self.state.weak {
            if row.kind == WeakKind::Cleanup {
                m.mark(row.owner);
                m.mark(row.value);
            }
        }
        loop {
            m.drain()?;
            let mut changed = false;
            for row in &self.state.weak {
                m.visit()?;
                if m.alive(row.owner)
                    && (row.kind == WeakKind::Registration
                        || row.kind == WeakKind::Map && m.alive(row.key))
                {
                    changed |= m.mark(row.value)
                }
            }
            if !changed {
                break;
            }
        }
        let batch = self
            .state
            .weak
            .iter()
            .filter(|r| r.kind == WeakKind::Cleanup)
            .map(|r| r.batch)
            .max()
            .unwrap_or(0)
            .checked_add(1)
            .ok_or_else(oom)?;
        self.state.weak.retain_mut(|row| {
            if !m.alive(row.owner) {
                return false;
            }
            if row.kind == WeakKind::Registration && !m.alive(row.key) {
                row.kind = WeakKind::Cleanup;
                let Some(callback) = m
                    .heap
                    .words(row.owner)
                    .ok()
                    .and_then(|mut words| words.next())
                else {
                    return false;
                };
                row.owner = callback;
                row.batch = batch;
                row.key = V::UNDEFINED;
            }
            m.alive(row.key)
        });
        // A symbol node whose symbol no live object or root kept is retired
        // with every shape below it before the symbol's handle can be reused.
        let mut dead = Vec::new();
        if !m.seen.is_empty() {
            for (id, symbol) in m.shapes.symbol_nodes() {
                m.shape_nodes += 1;
                m.visit()?;
                if !m.alive(symbol) {
                    dead.push(id);
                }
            }
        }
        #[cfg(debug_assertions)]
        counts::bump(&self.state.counts.shape_nodes, m.shape_nodes);
        if !dead.is_empty() {
            let retired = self.state.shapes.retire(&dead) as u64;
            #[cfg(debug_assertions)]
            counts::bump(&self.state.counts.shape_nodes, retired);
            debit(
                &mut self.remaining,
                &mut self.state.fuel,
                retired.div_ceil(64),
            )?;
            let generation = self.generations.get().saturating_add(1);
            self.generations.set(generation);
            self.feedback.forget_shapes(generation);
            self.walks.clear();
            self.keyed.clear();
        }

        let mut retained = 0;
        let mut freed_classes: u16 = 0;
        for id in 0..self.state.heap.entries.len() {
            #[cfg(debug_assertions)]
            counts::bump(&self.state.counts.collector_slots, 1);
            let Some(e) = self.state.heap.entries[id].as_ref() else {
                continue;
            };
            if !e.marked {
                let kind = e.kind;
                let side = e.side_tables;
                let id32 = id as u32;
                if side & heap::SIDE_VIEW != 0 {
                    if let Some(v) = self.state.views.remove(&id32) {
                        self.state.view_bytes -= v.charge;
                    }
                }
                if kind == K::String {
                    if let Some(idx) = self.state.strings.remove(&id32) {
                        self.state.index_bytes -= 64 + 4 * idx.offsets.len()
                    }
                }
                if side & heap::SIDE_ATTR != 0 {
                    if let Some(row) = self.state.attributes.sweep(&id32) {
                        self.state.attr_bytes -= row.charge()
                    }
                }
                if side & heap::SIDE_PRIVATE != 0 && self.state.private.remove(&id32).is_some() {
                    self.state.attr_bytes -= 24;
                }
                if let Some(c) = self.state.heap.remove(id32)? {
                    freed_classes |= 1 << c;
                }
            } else {
                retained = id + 1;
            }
        }
        let heap = &mut self.state.heap;
        if freed_classes != 0 {
            for (c, list) in heap.free.iter_mut().enumerate() {
                if freed_classes & (1 << c) != 0 {
                    list.retain(|&(id, _)| heap.pages[id as usize].is_some());
                }
            }
        }
        heap.release_vacant(retained);
        #[cfg(debug_assertions)]
        {
            self.surviving = self.surviving.max(self.charged());
            self.left = self.charged();
        }
        let t = self.state.threshold;
        // From fuel schedule 6 the next collection comes when the charge
        // reaches twice what survived this one, counting retained vacant
        // handle slots once; earlier schedules double or halve the
        // threshold, so it follows the limit a run reaches.
        self.state.threshold =
            if self.state.heap.releases_slots && !self.seeded(counts::Seed::Threshold) {
                (self.charged() as u64)
                    .saturating_mul(2)
                    .saturating_sub(self.state.heap.vacant_charge() as u64)
                    .max(256 << 10)
                    .checked_next_power_of_two()
                    .unwrap_or(1 << 63)
            } else if (self.charged() as u64) < t / 4 {
                (t / 2).max(256 << 10)
            } else {
                t.saturating_mul(2).min(1 << 63)
            };
        Ok(())
    }
}

#[cfg(all(test, debug_assertions))]
mod tests {
    use super::*;

    struct Local;
    impl Host for Local {
        fn call_sync(&mut self, _: u32, _: Vec<HostArg>) -> Result<HostValue, String> {
            panic!("unexpected synchronous call")
        }

        fn post(&mut self, _: RequestId, _: u32, _: Vec<HostArg>) {
            panic!("unexpected host request")
        }
    }

    fn stress_realm() -> Realm {
        let mut realm = Realm::new(Limits::default(), SessionInputs::default());
        realm.gc_stress = true;
        realm
    }

    #[test]
    fn resolving_a_native_temporary_preserves_the_value() {
        let mut realm = stress_realm();
        let value = realm.empty_object().unwrap();
        let promise = realm.resolved(value, false, &mut Local).unwrap();
        assert_eq!(realm.status(promise).unwrap(), (1, value));
        assert!(realm.kind_matches(value, K::Object));
    }

    #[test]
    fn seeded_dictionary_key_snapshot_survives_a_removed_property() {
        fn snapshot(keep: bool) -> Run<Vec<u8>> {
            let mut realm = stress_realm();
            let key = realm.text(b"retained").unwrap();
            let dict = realm.record(
                K::Object,
                &[V::number(f64::from(u32::MAX)), key, V::int(4)],
                None,
            )?;
            realm.root(dict)?;
            let scratch = realm.roots.len();
            let keys = realm.internal_keys(dict, false, true, &mut Local)?;
            if !keep {
                realm.roots.truncate(scratch);
            }
            realm.delete_slot(dict, 2)?;
            realm.record(K::Cell, &[V::int(1)], None)?;
            realm.state.heap.bytes(keys[0]).map(<[u8]>::to_vec)
        }
        assert_eq!(snapshot(true), Ok(b"retained".to_vec()));
        assert_eq!(snapshot(false), Err(heap::type_error()));
    }

    #[test]
    fn seeded_missing_root_fails_at_the_next_allocation() {
        fn survives(rooted: bool) -> Run<V> {
            let mut realm = stress_realm();
            let retained = realm.record(K::Cell, &[V::int(17)], None)?;
            if rooted {
                realm.root(retained)?;
            }
            realm.text(b"force collection")?;
            realm.word(retained, K::Cell, 0)
        }
        assert_eq!(survives(true), Ok(V::int(17)));
        assert_eq!(survives(false), Err(heap::type_error()));
    }
}
