use super::*;
use properties::AttributeTable;
use shape::{ShapeId, DICTIONARY};
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct IcStats {
    pub monomorphic_hits: u64,
    pub polymorphic_hits: u64,
    pub megamorphic_hits: u64,
    pub misses: u64,
    pub shape_comparisons: u64,
    pub dictionary_lookups: u64,
    pub shape_tree_walks: u64,
    /// Reads answered by the dispatcher's inline path alone; counted in
    /// tests only, since the path is the hottest in the dispatcher.
    #[cfg(test)]
    pub inline_reads: u64,
}
#[derive(Clone, Copy)]
struct Slot {
    shape: ShapeId,
    shape_word: V,
    shapes_generation: u64,
    key: u32,
    offset: usize,
    prototype: Option<(V, V, u64)>,
    fuel: u64,
}
impl Slot {
    const EMPTY: Self = Self {
        shape: DICTIONARY,
        shape_word: V::UNDEFINED,
        shapes_generation: 0,
        key: 0,
        offset: 0,
        prototype: None,
        fuel: 0,
    };
}

struct Site {
    slots: [Slot; 4],
    len: usize,
    mega: bool,
}

impl Default for Site {
    fn default() -> Self {
        Self {
            slots: [Slot::EMPTY; 4],
            len: 0,
            mega: false,
        }
    }
}

impl Site {
    fn entries(&self) -> &[Slot] {
        &self.slots[..self.len]
    }
}

/// Each function's feedback sites, by its site row (its index among the
/// functions that have sites), so the table never holds a row for a
/// function without sites; a function that has recorded none holds an
/// empty list. The dispatcher reads it at every re-entry of its inner loop,
/// so it is indexed rather than searched.
#[derive(Default)]
struct FunctionSites(Vec<Vec<Site>>);
impl FunctionSites {
    fn get(&self, func: &u32) -> Option<&Vec<Site>> {
        self.0.get(*func as usize).filter(|sites| !sites.is_empty())
    }
    fn get_mut(&mut self, func: &u32) -> Option<&mut Vec<Site>> {
        self.0
            .get_mut(*func as usize)
            .filter(|sites| !sites.is_empty())
    }
    fn insert(&mut self, func: u32, sites: Vec<Site>) {
        if self.0.len() <= func as usize {
            self.0.resize_with(func as usize + 1, Vec::new);
        }
        self.0[func as usize] = sites;
    }
    /// The function's sites, made empty the first time it records one.
    fn sites(&mut self, func: u32, count: u32) -> &mut Vec<Site> {
        if self.get(&func).is_none() {
            self.insert(func, (0..count).map(|_| Site::default()).collect());
        }
        &mut self.0[func as usize]
    }
    #[cfg(debug_assertions)]
    fn rows(&self) -> usize {
        self.0.len()
    }
    fn values_mut(&mut self) -> impl Iterator<Item = &mut Vec<Site>> {
        self.0.iter_mut()
    }
    #[cfg(test)]
    fn is_empty(&self) -> bool {
        self.0.iter().all(Vec::is_empty)
    }
}
#[cfg(test)]
impl core::ops::Index<&u32> for FunctionSites {
    type Output = Vec<Site>;
    fn index(&self, func: &u32) -> &Vec<Site> {
        self.get(func).unwrap()
    }
}
#[derive(Default)]
pub(crate) struct Feedback {
    functions: FunctionSites,
    mega: BTreeMap<(ShapeId, u32), Slot>,
    pub stats: IcStats,
    pub epoch: u32,
    shapes_generation: u64,
}
impl Feedback {
    pub(crate) fn for_shapes(shapes_generation: u64) -> Self {
        Self {
            shapes_generation,
            ..Self::default()
        }
    }

    /// Makes every remembered shape stale: a retired shape's identity can
    /// name a new shape.
    pub(super) fn forget_shapes(&mut self, generation: u64) {
        self.shapes_generation = generation;
    }

    pub(super) fn clear_prototype_slots(&mut self) {
        for site in self.functions.values_mut().flatten() {
            let mut keep = 0;
            for i in 0..site.len {
                if site.slots[i].prototype.is_none() {
                    site.slots[keep] = site.slots[i];
                    keep += 1;
                }
            }
            site.len = keep;
        }
        self.mega.retain(|_, slot| slot.prototype.is_none());
    }
}
impl verify::Program {
    pub(crate) fn empty_string_cache(&self) -> Vec<(V, u64)> {
        if self.fuel_version >= 6 {
            vec![(V::UNDEFINED, 0); self.constants.len()]
        } else {
            Vec::new()
        }
    }

    // Reserve both inline storage and eight shared miss-cache entries per site,
    // and from fuel version 6 two words per constant for the string it last
    // made and its generation. The logical charge is independent of warm-up
    // and survives a cold restore.
    pub(crate) fn feedback_charge(&self) -> usize {
        let constants = if self.fuel_version >= 6 {
            self.constants.len().saturating_mul(16)
        } else {
            0
        };
        self.feedback_sites
            .saturating_mul(1024)
            .saturating_add(constants)
    }
}
struct InlineRecord<'a> {
    receiver: V,
    prototype: Option<V>,
    bytes: &'a [u8],
    shape: V,
}

impl<'a> InlineRecord<'a> {
    fn read(heap: &'a Heap, receiver: V) -> Option<Self> {
        let (own, prototype) = if let Some(id) = receiver.handle_id(K::Instance) {
            let bytes = heap.entry_bytes(heap.entry_for(id, K::Instance)?).ok()?;
            (word_at(bytes, 0)?, Some(word_at(bytes, 1)?))
        } else {
            (receiver, None)
        };
        let entry = heap.entry_for(own.handle_id(K::Object)?, K::Object)?;
        let bytes = heap.entry_bytes(entry).ok()?;
        Some(Self {
            receiver,
            prototype,
            bytes,
            shape: word_at(bytes, 0)?,
        })
    }
}

fn word_at(bytes: &[u8], index: usize) -> Option<V> {
    let word = bytes.as_chunks::<8>().0.get(index)?;
    Some(V::word(u64::from_le_bytes(*word)))
}

/// The offset of a site entry that records a property's absence.
pub(crate) const ABSENT: usize = usize::MAX;

pub(super) struct InlineReads<'a> {
    heap: &'a Heap,
    attributes: &'a AttributeTable,
    object_proto: V,
    sites: Option<&'a [Site]>,
    stats: &'a mut IcStats,
    generation: u64,
    epoch: u32,
    record: Option<InlineRecord<'a>>,
    /// The turn's string constants and the generation that made them.
    turn_strings: Option<(&'a [(V, u64)], u64)>,
}

impl<'a> InlineReads<'a> {
    pub(super) fn new(
        heap: &'a Heap,
        attributes: &'a AttributeTable,
        object_proto: V,
        feedback: &'a mut Feedback,
        row: u32,
        turn_strings: Option<(&'a [(V, u64)], u64)>,
    ) -> Self {
        Self {
            heap,
            attributes,
            object_proto,
            sites: feedback.functions.get(&row).map(Vec::as_slice),
            stats: &mut feedback.stats,
            generation: feedback.shapes_generation,
            epoch: feedback.epoch,
            record: None,
            turn_strings,
        }
    }

    /// A string constant this turn already made: its value and the fuel the
    /// general path debits for it, the bytes a new string of it would take.
    #[inline]
    pub(super) fn constant(
        &self,
        word: dispatch::Word,
        constants: &[verify::Literal],
    ) -> Option<(usize, V, u64)> {
        let (dest, index) = word.immediate_operands(exact_js_vm_api::bytecode::Op::LoadConst)?;
        let verify::Literal::String(bytes) = constants.get(index as usize)? else {
            return None;
        };
        let (strings, generation) = self.turn_strings?;
        let &(value, made) = strings.get(index as usize)?;
        (made == generation).then_some((dest as usize, value, bytes.len() as u64))
    }

    pub(super) fn execute(&mut self, word: dispatch::Word, regs: &[V]) -> Option<(usize, V, u64)> {
        use exact_js_vm_api::bytecode::Op;
        if let Some([a, b, key, site]) = word.packed_operands(Op::GetProp) {
            let (value, fuel) = self.property(regs[b as usize], key, site)?;
            return Some((a as usize, value, fuel));
        }
        let [a, b, c, _] = word.packed_operands(Op::GetElem)?;
        let index = Realm::index(regs[c as usize])?;
        let value = self.heap.packed_array_element(regs[b as usize], index)?;
        Some((a as usize, value, 0))
    }

    fn property(&mut self, receiver: V, key: u32, site: u32) -> Option<(V, u64)> {
        let site = self.sites?.get(site as usize)?;
        if site.mega || site.len == 0 {
            return None;
        }
        let heap = self.heap;
        if self
            .record
            .as_ref()
            .is_none_or(|record| record.receiver != receiver)
        {
            self.record = InlineRecord::read(heap, receiver);
        }
        let record = self.record.as_ref()?;
        let matches = |slot: &Slot| slot.key == key && record.shape == slot.shape_word;
        let (position, slot) = match site.entries() {
            [slot] => (0, matches(slot).then_some(slot)?),
            entries => entries.iter().enumerate().find(|(_, slot)| matches(slot))?,
        };
        if slot.shapes_generation != self.generation {
            return None;
        }
        let bytes = if let Some((prototype, owner, epoch)) = slot.prototype {
            if (epoch >> 32) as u32 != self.epoch {
                return None;
            }
            let actual = match record.prototype {
                Some(proto) => proto,
                None => object::proto_for(self.attributes, self.object_proto, receiver),
            };
            if actual != prototype {
                return None;
            }
            if slot.offset == ABSENT {
                self.stats.shape_comparisons += position as u64 + 1;
                if site.len == 1 {
                    self.stats.monomorphic_hits += 1;
                } else {
                    self.stats.polymorphic_hits += 1;
                }
                return Some((V::UNDEFINED, slot.fuel));
            }
            heap.entry_bytes(heap.entry_for(owner.handle_id(K::Object)?, K::Object)?)
                .ok()?
        } else {
            record.bytes
        };
        let index = slot.offset / 2;
        let value = if index <= shape::INLINE {
            word_at(bytes, index)?
        } else {
            let overflow = word_at(bytes, shape::INLINE + 1)?;
            heap.record_word(overflow, K::Slots, index - shape::INLINE - 1)
                .ok()?
        };
        if value == V::UNDEFINED || value.handle_id(K::Getter).is_some() {
            return None;
        }
        self.stats.shape_comparisons += position as u64 + 1;
        #[cfg(test)]
        {
            self.stats.inline_reads += 1;
        }
        if site.len == 1 {
            self.stats.monomorphic_hits += 1;
        } else {
            self.stats.polymorphic_hits += 1;
        }
        Some((value, slot.fuel))
    }
}

impl Realm {
    /// An existing own data field of an ordinary object with default
    /// attributes. A view must first materialize, and a prototype write
    /// must invalidate inherited feedback, so both use the general path.
    pub(super) fn store_cached(
        &mut self,
        obj: V,
        value: V,
        key: u32,
        site: u32,
        row: u32,
    ) -> Run<bool> {
        let Some(id) = obj.handle_id(K::Object) else {
            return Ok(false);
        };
        let Some(cache) = self
            .feedback
            .functions
            .get(&row)
            .and_then(|sites| sites.get(site as usize))
        else {
            return Ok(false);
        };
        if cache.mega || cache.len == 0 {
            return Ok(false);
        }
        let heap = &self.state.heap;
        let record = heap.record_bytes(obj, K::Object)?;
        let shape = word_at(record, 0).ok_or_else(heap::type_error)?;
        let Some(position) = cache
            .entries()
            .iter()
            .position(|slot| slot.key == key && slot.shape_word == shape)
        else {
            return Ok(false);
        };
        let slot = cache.slots[position];
        let index = slot.offset / 2;
        if slot.shapes_generation != self.feedback.shapes_generation
            || slot.prototype.is_some()
            || index > shape::INLINE
            || obj == self.state.object_proto
            || self.state.attributes.contains_key(&id)
            || self.state.views.contains_key(&id)
            || word_at(record, index).is_none_or(|v| v.handle_id(K::Getter).is_some())
        {
            return Ok(false);
        }
        self.feedback.stats.shape_comparisons += position as u64 + 1;
        if cache.len == 1 {
            self.feedback.stats.monomorphic_hits += 1;
        } else {
            self.feedback.stats.polymorphic_hits += 1;
        }
        self.spend(slot.fuel)?;
        self.state.heap.set_word(obj, index, value)?;
        Ok(true)
    }

    pub fn ic_stats(&self) -> IcStats {
        self.feedback.stats
    }
    pub(crate) fn invalidate_prototypes(&mut self) {
        if self.feedback.epoch == u32::MAX {
            self.feedback.clear_prototype_slots();
        }
        self.feedback.epoch = self.feedback.epoch.wrapping_add(1);
    }
    // The immediate prototype distinguishes objects with identical own layouts.
    // The epoch guards every inherited edge, including changes on distant ancestors.
    pub(crate) fn named_slot(
        &mut self,
        obj: V,
        key: u32,
        site: u32,
        inherit: bool,
    ) -> Run<Option<(V, usize)>> {
        let own = self.own_object(obj)?;
        let shape = self.object_shape(own)?;
        let proto = self.proto_of(obj)?;
        let validity = self.prototype_epoch(proto);
        let func = self.frames.last().ok_or_else(heap::type_error)?.func;
        let program = self.program()?;
        let body = &program.functions[func as usize];
        #[cfg(debug_assertions)]
        counts::bump(&self.state.counts.feedback_probes, 1);
        let row = if self.seeded(counts::Seed::FeedbackRows) {
            func
        } else {
            body.site_row
        };
        #[cfg(debug_assertions)]
        if self.feedback.functions.get(&row).is_none() {
            let rows = self.feedback.functions.rows();
            self.feedback.functions.sites(row, body.sites);
            let rows = (self.feedback.functions.rows() - rows) as u64;
            counts::bump(
                &self.state.counts.feedback_entries,
                rows + u64::from(body.sites),
            );
        }
        let slots = self.feedback.functions.sites(row, body.sites);
        let cache = &slots[site as usize];
        let cached = if cache.mega {
            #[cfg(debug_assertions)]
            counts::bump(&self.state.counts.feedback_probes, 1);
            self.feedback.mega.get(&(shape, key))
        } else {
            cache.entries().iter().find(|s| {
                self.feedback.stats.shape_comparisons += 1;
                s.shape == shape && s.key == key
            })
        };
        if let Some(s) = cached.filter(|s| s.shapes_generation == self.feedback.shapes_generation) {
            let owner = match s.prototype {
                None => Some(own),
                Some((p, owner, epoch)) if inherit && proto == p && Some(epoch) == validity => {
                    Some(owner)
                }
                _ => None,
            };
            if let Some(owner) = owner {
                if cache.mega {
                    self.feedback.stats.megamorphic_hits += 1
                } else if cache.len == 1 {
                    self.feedback.stats.monomorphic_hits += 1
                } else {
                    self.feedback.stats.polymorphic_hits += 1
                }
                let (offset, fuel) = (s.offset, s.fuel);
                self.spend(fuel)?;
                return Ok(Some((owner, offset)));
            }
        }
        self.feedback.stats.misses += 1;
        let verify::Literal::String(name) = &program.constants[key as usize] else {
            return Err(heap::type_error());
        };
        let mut current = obj;
        let mut eligible = shape != DICTIONARY;
        let before = self.state.fuel;
        loop {
            let owner = self.own_object(current)?;
            if !self.kind_matches(owner, K::Object) {
                return Ok(None);
            }
            let owner_shape = self.object_shape(owner)?;
            eligible &= owner_shape != DICTIONARY;
            let offset = if owner_shape == DICTIONARY {
                self.property(owner, seam::Key::Name(name))?
                    .map(|(offset, _)| offset)
            } else {
                self.feedback.stats.shape_tree_walks += 1;
                self.shaped_slot(owner_shape, seam::Key::Name(name))?
            };
            let Some(offset) = offset else {
                if !inherit {
                    return Ok(None);
                }
                self.spend(1)?;
                #[cfg(debug_assertions)]
                counts::bump(&self.state.counts.prototype_steps, 1);
                current = self.proto_of(current)?;
                if current == V::NULL {
                    return Ok(None);
                }
                continue;
            };
            if eligible && (owner == own || validity.is_some()) {
                let slot = Slot {
                    shape,
                    shape_word: V::number(f64::from(shape.0)),
                    shapes_generation: self.feedback.shapes_generation,
                    key,
                    offset,
                    prototype: validity
                        .filter(|_| owner != own)
                        .map(|epoch| (proto, owner, epoch)),
                    fuel: self.state.fuel - before,
                };
                self.remember(row, site, slot, program.feedback_sites)?;
            }
            return Ok(Some((owner, offset)));
        }
    }

    /// After a read at `site` found no property `key` on `obj` or its
    /// prototypes, by a lookup that found every object it visited guarded
    /// (`lookup_walk`), the site remembers the absence with the fuel the read
    /// spent; a later hit spends that fuel and answers absent while the
    /// receiver's shape and prototype and the prototype epoch are unchanged.
    pub(crate) fn remember_absent(&mut self, obj: V, key: u32, site: u32, fuel: u64) -> Run<()> {
        if self.seeded(counts::Seed::AbsentWalk) {
            return Ok(());
        }
        let own = self.own_object(obj)?;
        let shape = self.object_shape(own)?;
        let proto = self.proto_of(obj)?;
        let Some(validity) = self.prototype_epoch(proto) else {
            return Ok(());
        };
        #[cfg(debug_assertions)]
        if self.seeded(counts::Seed::AdmissionWalk) {
            let mut current = obj;
            while current != V::NULL {
                counts::bump(&self.state.counts.admission_steps, 1);
                let owner = self.own_object(current)?;
                if !self.kind_matches(owner, K::Object) || self.object_shape(owner)? == DICTIONARY {
                    return Ok(());
                }
                current = self.proto_of(current)?;
            }
        }
        let func = self.frames.last().ok_or_else(heap::type_error)?.func;
        let program = self.program()?;
        let body = &program.functions[func as usize];
        let row = if self.seeded(counts::Seed::FeedbackRows) {
            func
        } else {
            body.site_row
        };
        let slot = Slot {
            shape,
            shape_word: V::number(f64::from(shape.0)),
            shapes_generation: self.feedback.shapes_generation,
            key,
            offset: ABSENT,
            prototype: Some((proto, V::NULL, validity)),
            fuel,
        };
        self.remember(row, site, slot, program.feedback_sites)
    }

    /// Puts `slot` in a site's entries, or the shared table once the site
    /// has seen more than four shapes.
    fn remember(&mut self, row: u32, site: u32, slot: Slot, sites: usize) -> Run<()> {
        let (shape, key) = (slot.shape, slot.key);
        let cache = self
            .feedback
            .functions
            .get_mut(&row)
            .and_then(|v| v.get_mut(site as usize))
            .ok_or_else(heap::type_error)?;
        let limit = sites.saturating_mul(8);
        if !cache.mega {
            if let Some(s) = cache.slots[..cache.len].iter_mut().find(|s| {
                self.feedback.stats.shape_comparisons += 1;
                s.shape == shape && s.key == key
            }) {
                *s = slot
            } else if cache.len < 4 {
                cache.slots[cache.len] = slot;
                cache.len += 1;
            } else {
                cache.mega = true;
                if self.feedback.mega.len().saturating_add(cache.len) > limit {
                    self.feedback.mega.clear();
                }
                for &s in cache.entries() {
                    self.feedback.mega.insert((s.shape, s.key), s);
                }
                cache.len = 0;
            }
        }
        if cache.mega {
            if self.feedback.mega.len() >= limit && !self.feedback.mega.contains_key(&(shape, key))
            {
                self.feedback.mega.pop_first();
            }
            self.feedback.mega.insert((shape, key), slot);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use exact_js_vm_api::bytecode::{BytecodeArtifact, Constant, Function, Op};

    #[test]
    fn fast_inline_reads_use_the_current_shape_and_current_slot_value() {
        let mut read = Function::new("read", 2);
        read.sites = 1;
        read.emit(Op::GetProp, &[1, 0, 0, 0]);
        read.emit(Op::Return, &[1]);
        let mut p = BytecodeArtifact::new(vec![read]);
        p.constants.push(Constant::String(b"x".to_vec()));
        let mut r = Realm::new(Default::default(), Default::default());
        r.load(Realm::verify_bytecode(&p.encode()).unwrap())
            .unwrap();
        let mut host = NoHost;
        let first = r.empty_object().unwrap();
        r.root(first).unwrap();
        r.named(first, b"x", V::int(17)).unwrap();
        r.named(first, b"y", V::int(19)).unwrap();
        assert_eq!(r.run(0, V::UNDEFINED, &[first], &mut host), Ok(V::int(17)));
        r.named(first, b"x", V::int(31)).unwrap();
        for size in [8, 64] {
            let start = std::time::Instant::now();
            let before = r.ic_stats();
            for _ in 0..size {
                assert_eq!(r.run(0, V::UNDEFINED, &[first], &mut host), Ok(V::int(31)));
            }
            let after = r.ic_stats();
            // Collecting before every allocation invalidates the inline path,
            // so only an ordinary realm answers these reads inline.
            #[cfg(debug_assertions)]
            let stressed = r.gc_stress;
            #[cfg(not(debug_assertions))]
            let stressed = false;
            if !stressed {
                assert_eq!(after.inline_reads - before.inline_reads, size);
            }
            assert_eq!(after.monomorphic_hits - before.monomorphic_hits, size);
            assert_eq!(after.shape_comparisons - before.shape_comparisons, size);
            assert_eq!(after.shape_tree_walks, before.shape_tree_walks);
            println!(
                "{size} own reads, {size} shape comparisons, {:?}",
                start.elapsed()
            );
        }
        let second = r.empty_object().unwrap();
        r.root(second).unwrap();
        r.named(second, b"y", V::int(23)).unwrap();
        r.named(second, b"x", V::int(29)).unwrap();
        for _ in 0..2 {
            assert_eq!(r.run(0, V::UNDEFINED, &[second], &mut host), Ok(V::int(29)));
        }
    }

    struct NoHost;
    impl Host for NoHost {
        fn post(&mut self, _: RequestId, _: u32, _: Vec<HostArg>) {
            panic!("unexpected post");
        }

        fn call_sync(&mut self, op: u32, _: Vec<HostArg>) -> Result<HostValue, String> {
            panic!("unexpected synchronous host operation {op}")
        }
    }

    #[test]
    fn seeded_shape_generation_guards_own_slots_after_restore() {
        let mut read = Function::new("read", 2);
        read.sites = 1;
        read.emit(Op::GetProp, &[1, 0, 0, 0]);
        read.emit(Op::Return, &[1]);
        let mut p = BytecodeArtifact::new(vec![read]);
        p.globals = 1;
        p.constants.push(Constant::String(b"x".to_vec()));
        let mut live = Realm::new(Default::default(), Default::default());
        live.load(Realm::verify_bytecode(&p.encode()).unwrap())
            .unwrap();
        let mut other = Realm::fork(&live.snapshot().unwrap()).unwrap();
        let first = live.empty_object().unwrap();
        live.state.globals[0] = first;
        live.named(first, b"y", V::int(17)).unwrap();
        live.named(first, b"x", V::int(19)).unwrap();
        let second = other.empty_object().unwrap();
        other.state.globals[0] = second;
        other.named(second, b"x", V::int(23)).unwrap();
        other.named(second, b"y", V::int(29)).unwrap();
        assert_eq!(
            live.object_shape(first).unwrap(),
            other.object_shape(second).unwrap()
        );
        let image = Realm::encode_snapshot(&other.snapshot().unwrap());

        live.frame(0, V::UNDEFINED, &[first], 0).unwrap();
        assert_eq!(
            live.named_slot(first, 0, 0, true).unwrap(),
            Some((first, 4))
        );
        let stale = live.feedback.functions[&0][0].slots[0];
        assert!(stale.prototype.is_none());
        for mega in [false, true] {
            let mut restored = live
                .restore_in_session(&image, Default::default(), None)
                .unwrap();
            assert!(restored.feedback.functions.is_empty() && restored.feedback.mega.is_empty());
            if mega {
                restored
                    .feedback
                    .mega
                    .insert((stale.shape, stale.key), stale);
            }
            restored.feedback.functions.insert(
                0,
                vec![Site {
                    slots: [stale; 4],
                    len: usize::from(!mega),
                    mega,
                }],
            );
            let obj = restored.state.globals[0];
            restored.frame(0, V::UNDEFINED, &[obj], 0).unwrap();
            assert_eq!(
                restored.named_slot(obj, 0, 0, true).unwrap(),
                Some((obj, 2))
            );
            assert_eq!(restored.ic_stats().misses, 1);
        }
    }
}
