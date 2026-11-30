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
pub(crate) struct AddSlot {
    pub(crate) old_shape_word: V,
    pub(crate) new_shape: ShapeId,
    pub(crate) new_shape_word: V,
    pub(crate) proto: V,
    pub(crate) shapes_generation: u64,
    pub(crate) fuel: u64,
    pub(crate) key: u32,
    pub(crate) epoch: u32,
    pub(crate) field_count: u16,
}
impl AddSlot {
    pub(crate) const EMPTY: Self = Self {
        old_shape_word: V::HOLE,
        new_shape: ShapeId(0),
        new_shape_word: V::HOLE,
        proto: V::HOLE,
        shapes_generation: 0,
        fuel: 0,
        key: 0,
        epoch: 0,
        field_count: 0,
    };
}
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum AddOutcome {
    Miss,
    HitInPlace,
    HitAllocated,
}
#[derive(Clone, Copy)]
pub(crate) struct Slot {
    pub(crate) shape: ShapeId,
    pub(crate) shape_word: V,
    pub(crate) shapes_generation: u64,
    pub(crate) key: u32,
    pub(crate) offset: usize,
    pub(crate) prototype: Option<(V, V, u64)>,
    pub(crate) fuel: u64,
}
pub(crate) struct Site {
    pub(crate) entries: Vec<Slot>,
    pub(crate) add: [AddSlot; 2],
    pub(crate) mega: bool,
}
impl Default for Site {
    fn default() -> Self {
        Self {
            entries: Vec::new(),
            add: [AddSlot::EMPTY; 2],
            mega: false,
        }
    }
}
/// Each function's feedback sites, by its site row (its index among the
/// functions that have sites), so the table never holds a row for a
/// function without sites; a function that has recorded none holds an
/// empty list. The dispatcher reads it at every re-entry of its inner loop,
/// so it is indexed rather than searched.
#[derive(Default)]
pub(crate) struct FunctionSites(Vec<Vec<Site>>);
impl FunctionSites {
    pub(crate) fn get(&self, func: &u32) -> Option<&Vec<Site>> {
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
    pub(crate) functions: FunctionSites,
    pub(crate) mega: BTreeMap<(ShapeId, u32), Slot>,
    pub stats: IcStats,
    pub epoch: u32,
    pub(crate) shapes_generation: u64,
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
            site.entries.retain(|slot| slot.prototype.is_none());
            site.add = [AddSlot::EMPTY; 2];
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

pub(crate) fn word_at(bytes: &[u8], index: usize) -> Option<V> {
    let word = bytes.as_chunks::<8>().0.get(index)?;
    Some(V::word(u64::from_le_bytes(*word)))
}

/// The shape word of a dictionary object.
pub(crate) fn dictionary_word() -> V {
    V::number(f64::from(DICTIONARY.0))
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
    /// Development only: the seeded span, answering inline slots alone, or
    /// absences without the epoch.
    #[cfg(debug_assertions)]
    seeds: (bool, bool, bool, bool, bool, bool),
}

impl<'a> InlineReads<'a> {
    pub(super) fn new(
        heap: &'a Heap,
        attributes: &'a AttributeTable,
        object_proto: V,
        feedback: &'a mut Feedback,
        row: u32,
        turn_strings: Option<(&'a [(V, u64)], u64)>,
        #[cfg(debug_assertions)] seeds: (bool, bool, bool, bool, bool, bool),
    ) -> Self {
        Self {
            #[cfg(debug_assertions)]
            seeds,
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
        #[cfg(debug_assertions)]
        if self.seeds.5 {
            return None;
        }
        let site = self.sites?.get(site as usize)?;
        if site.mega || site.entries.is_empty() {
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
        let (position, slot) = match site.entries.as_slice() {
            [slot] => (0, matches(slot).then_some(slot)?),
            entries => entries.iter().enumerate().find(|(_, slot)| matches(slot))?,
        };
        if slot.shapes_generation != self.generation {
            return None;
        }
        #[cfg(debug_assertions)]
        if self.seeds.0 && (slot.offset / 2 > shape::INLINE) {
            return None;
        }
        let bytes = if let Some((prototype, owner, epoch)) = slot.prototype {
            #[cfg(debug_assertions)]
            let unguarded = self.seeds.1 && slot.offset == ABSENT;
            #[cfg(not(debug_assertions))]
            let unguarded = false;
            if (epoch >> 32) as u32 != self.epoch && !unguarded {
                return None;
            }
            let actual = match record.prototype {
                Some(proto) => proto,
                None => object::proto_for_in_heap(
                    self.heap,
                    self.attributes,
                    self.object_proto,
                    receiver,
                ),
            };
            let mut owner = owner;
            if actual != prototype {
                // A prototype of the recorded one's shape and parent answers
                // as it did, from its own slot if the recorded one held it.
                let (storage, recorded) = self.sibling(prototype, actual)?;
                if owner == recorded {
                    owner = storage;
                }
            }
            // A remembered absence: the receiver's shape, its prototype and
            // the epoch every object the walk visited advances are as they
            // were, so the read answers `undefined`, as the general path does.
            if slot.offset == ABSENT {
                self.hit(site, position);
                return Some((V::UNDEFINED, slot.fuel));
            }
            heap.entry_bytes(heap.entry_for(owner.handle_id(K::Object)?, K::Object)?)
                .ok()?
        } else {
            record.bytes
        };
        // A dictionary holder's value word, an inline slot, or one of the
        // overflow record the last inline word names.
        let index = slot.offset / 2;
        #[cfg(debug_assertions)]
        let dictionary = !self.seeds.4 && word_at(bytes, 0)? == dictionary_word();
        #[cfg(not(debug_assertions))]
        let dictionary = word_at(bytes, 0)? == dictionary_word();
        let value = if dictionary {
            word_at(bytes, slot.offset)?
        } else if index <= shape::INLINE {
            word_at(bytes, index)?
        } else {
            let overflow = word_at(bytes, shape::INLINE + 1)?;
            let entry = heap.entry_for(overflow.handle_id(K::Slots)?, K::Slots)?;
            word_at(heap.entry_bytes(entry).ok()?, index - shape::INLINE - 1)?
        };
        if value == V::UNDEFINED || value.handle_id(K::Getter).is_some() {
            return None;
        }
        self.hit(site, position);
        Some((value, slot.fuel))
    }

    /// The own storage of `actual` and of `recorded`, two prototypes, if
    /// `actual` is an ordinary object or instance whose storage has the
    /// shape (not a dictionary's) of the storage of `recorded`, and the same
    /// prototype: a lookup through either finds the same names at the same
    /// slots, and reaches the same objects past them. Development builds
    /// seeded to answer only for the recorded prototype refuse it.
    fn sibling(&self, recorded: V, actual: V) -> Option<(V, V)> {
        #[cfg(debug_assertions)]
        if self.seeds.2 {
            return None;
        }
        let heap = self.heap;
        let parts = |v: V| -> Option<(V, V, V)> {
            let (storage, proto) = if let Some(id) = v.handle_id(K::Instance) {
                let bytes = heap.entry_bytes(heap.entry_for(id, K::Instance)?).ok()?;
                (word_at(bytes, 0)?, word_at(bytes, 1)?)
            } else {
                v.handle_id(K::Object)?;
                (
                    v,
                    object::proto_for_in_heap(self.heap, self.attributes, self.object_proto, v),
                )
            };
            let entry = heap.entry_for(storage.handle_id(K::Object)?, K::Object)?;
            Some((storage, word_at(heap.entry_bytes(entry).ok()?, 0)?, proto))
        };
        let (storage, shape, proto) = parts(actual)?;
        let (recorded, recorded_shape, recorded_proto) = parts(recorded)?;
        #[cfg(debug_assertions)]
        let parent = self.seeds.3 || proto == recorded_proto;
        #[cfg(not(debug_assertions))]
        let parent = proto == recorded_proto;
        (shape == recorded_shape && shape != dictionary_word() && parent)
            .then_some((storage, recorded))
    }

    fn hit(&mut self, site: &Site, position: usize) {
        self.stats.shape_comparisons += position as u64 + 1;
        #[cfg(test)]
        {
            self.stats.inline_reads += 1;
        }
        if site.entries.len() == 1 {
            self.stats.monomorphic_hits += 1;
        } else {
            self.stats.polymorphic_hits += 1;
        }
    }
}

impl Realm {
    pub fn ic_stats(&self) -> IcStats {
        self.feedback.stats
    }
    pub(crate) fn invalidate_prototypes(&mut self) {
        if self.feedback.epoch == u32::MAX {
            self.feedback.clear_prototype_slots();
            self.instance_checks.clear();
            self.keyed.clear();
            self.ctor_cache = [classes::CtorEntry::EMPTY; 8];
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
        let miss = self.seeded(counts::Seed::SiteMiss);
        let slots = self.feedback.functions.sites(row, body.sites);
        let cache = &slots[site as usize];
        let cached = if cache.mega {
            #[cfg(debug_assertions)]
            counts::bump(&self.state.counts.feedback_probes, 1);
            self.feedback.mega.get(&(shape, key))
        } else {
            cache.entries.iter().find(|s| {
                self.feedback.stats.shape_comparisons += 1;
                s.shape == shape && s.key == key
            })
        };
        let hit = cached
            .filter(|s| s.shapes_generation == self.feedback.shapes_generation && !miss)
            .map(|s| (s.prototype, s.offset, s.fuel));
        let (mega, entries) = (cache.mega, cache.entries.len());
        // An own slot needs neither the prototype nor its epoch.
        if let Some((prototype, offset, fuel)) = hit {
            let owner = match prototype {
                None => Some(own),
                Some((p, owner, epoch)) if inherit => {
                    let proto = self.proto_of(obj)?;
                    if proto == p {
                        (Some(epoch) == self.prototype_epoch(proto)).then_some(owner)
                    } else if (epoch >> 32) as u32 == self.feedback.epoch {
                        self.sibling(p, proto)?.map(
                            |(storage, recorded)| if owner == recorded { storage } else { owner },
                        )
                    } else {
                        None
                    }
                }
                _ => None,
            };
            if let Some(owner) = owner {
                if mega {
                    self.feedback.stats.megamorphic_hits += 1
                } else if entries == 1 {
                    self.feedback.stats.monomorphic_hits += 1
                } else {
                    self.feedback.stats.polymorphic_hits += 1
                }
                self.spend(fuel)?;
                return Ok(Some((owner, offset)));
            }
        }
        self.feedback.stats.misses += 1;
        let proto = self.proto_of(obj)?;
        let validity = self.prototype_epoch(proto);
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
            // A dictionary past the receiver is remembered while the epoch
            // holds when it is a prototype the epoch guards: every change to
            // its keys or slots (an addition, a deletion, a conversion, a
            // freeze or a new prototype) advances the epoch.
            eligible &= owner_shape != DICTIONARY
                || (owner != own
                    && !self.seeded(counts::Seed::DictionaryPrototypes)
                    && (owner == self.state.object_proto || self.has_cell(owner)));
            let offset = if owner_shape == DICTIONARY {
                // A record view's field is imported at its first read, which
                // this fuel would include; such a holder is not remembered.
                eligible &= self.state.views.is_empty()
                    || !self.state.views.contains_key(&owner.reference().unwrap().1);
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

    /// The own storage of `actual` and of `recorded`, two prototypes, if
    /// `actual` is an ordinary object or instance whose storage has the
    /// shape (not a dictionary's) of the storage of `recorded`, and the same
    /// prototype (`InlineReads::sibling`). The caller has checked that no
    /// prototype has changed and no collection has run since `recorded`
    /// was remembered, so it is live and as it was.
    fn sibling(&self, recorded: V, actual: V) -> Run<Option<(V, V)>> {
        if self.seeded(counts::Seed::PrototypeIdentity) {
            return Ok(None);
        }
        let parts = |v: V| -> Run<Option<(V, ShapeId, V)>> {
            if !matches!(v.reference(), Some((K::Object | K::Instance, _))) {
                return Ok(None);
            }
            let storage = self.own_object(v)?;
            if !self.kind_matches(storage, K::Object) {
                return Ok(None);
            }
            Ok(Some((
                storage,
                self.object_shape(storage)?,
                self.proto_of(v)?,
            )))
        };
        let (Some((storage, shape, proto)), Some((recorded, recorded_shape, recorded_proto))) =
            (parts(actual)?, parts(recorded)?)
        else {
            return Ok(None);
        };
        let parent = proto == recorded_proto || self.seeded(counts::Seed::SiblingParent);
        Ok((shape == recorded_shape && shape != DICTIONARY && parent)
            .then_some((storage, recorded)))
    }

    /// A store the span left: when the site remembers the receiver's own
    /// data slot for its key, the receiver's storage has no attribute row
    /// (so the slot is writable and the object is not a prototype the epoch
    /// guards), it is not `Object.prototype` and no record view backs it,
    /// and the slot holds no accessor, the store spends the entry's fuel and
    /// writes the slot, as the general path's hit does; otherwise it leaves
    /// the store to the general path.
    pub(crate) fn store_hit(&mut self, word: dispatch::Word, base: usize, row: u32) -> Run<bool> {
        use exact_js_vm_api::bytecode::Op;
        let Some([a, key, c, site]) = word.packed_operands(Op::SetProp) else {
            return Ok(false);
        };
        if self.seeded(counts::Seed::GeneralStores) {
            return Ok(false);
        }
        let (obj, value) = (self.regs[base + a as usize], self.regs[base + c as usize]);
        let heap = &self.state.heap;
        let own = if let Some(id) = obj.handle_id(K::Instance) {
            let Some(entry) = heap.entry_for(id, K::Instance) else {
                return Ok(false);
            };
            match word_at(heap.entry_bytes(entry)?, 0) {
                Some(own) => own,
                None => return Ok(false),
            }
        } else {
            obj
        };
        let Some(id) = own.handle_id(K::Object) else {
            return Ok(false);
        };
        let unchecked = self.seeded(counts::Seed::StoreUnchecked);
        if own == self.state.object_proto
            || (heap.has_side(id, heap::SIDE_ATTR) && !unchecked)
            || heap.has_side(id, heap::SIDE_VIEW)
        {
            return Ok(false);
        }
        let Some(entry) = heap.entry_for(id, K::Object) else {
            return Ok(false);
        };
        let record = heap.entry_bytes(entry)?;
        let Some(shape) = word_at(record, 0) else {
            return Ok(false);
        };
        let Some(site) = self
            .feedback
            .functions
            .get(&row)
            .and_then(|sites| sites.get(site as usize))
        else {
            return Ok(false);
        };
        let matches = |s: &Slot| s.key == key && s.shape_word == shape;
        let (position, slot) = if site.mega {
            let Some(id) = shape.as_number().map(|n| ShapeId(n as u32)) else {
                return Ok(false);
            };
            match self.feedback.mega.get(&(id, key)).filter(|s| matches(s)) {
                Some(slot) => (None, *slot),
                None => return Ok(false),
            }
        } else {
            match site.entries.iter().position(matches) {
                Some(at) => (Some((at, site.entries.len())), site.entries[at]),
                None => return Ok(false),
            }
        };
        if slot.prototype.is_some()
            || slot.offset == ABSENT
            || slot.shapes_generation != self.feedback.shapes_generation
        {
            return Ok(false);
        }
        // The slot inline, or in the overflow record the last inline word names.
        let index = slot.offset / 2;
        let (holder, at, current) = if index <= shape::INLINE {
            (own, index, word_at(record, index))
        } else {
            let Some(overflow) = word_at(record, shape::INLINE + 1) else {
                return Ok(false);
            };
            let Some(entry) = overflow
                .handle_id(K::Slots)
                .and_then(|id| heap.entry_for(id, K::Slots))
            else {
                return Ok(false);
            };
            let at = index - shape::INLINE - 1;
            (overflow, at, word_at(heap.entry_bytes(entry)?, at))
        };
        if current.is_none_or(|v| v.handle_id(K::Getter).is_some()) {
            return Ok(false);
        }
        match position {
            None => self.feedback.stats.megamorphic_hits += 1,
            Some((at, 1)) => {
                self.feedback.stats.shape_comparisons += at as u64 + 1;
                self.feedback.stats.monomorphic_hits += 1
            }
            Some((at, _)) => {
                self.feedback.stats.shape_comparisons += at as u64 + 1;
                self.feedback.stats.polymorphic_hits += 1
            }
        }
        #[cfg(debug_assertions)]
        counts::bump(&self.state.counts.store_hits, 1);
        self.spend(slot.fuel)?;
        self.state.heap.set_word(holder, at, value)?;
        Ok(true)
    }

    /// Fast per-site shape-transition hit for `SetProp` adding a new named
    /// property on a plain `Object` or `Instance` receiver.
    ///
    /// Invalidation invariants:
    /// 1. Prototype chain mutations (`SetProp`, `defineProperty`, `delete`,
    ///    `setPrototypeOf` on any prototype) and GC bump `feedback.epoch`
    ///    (and clear `site.add` on `u32::MAX` wrap).
    /// 2. Receiver prototype changes either alter `K::Instance` word 1
    ///    (`proto != slot.proto`) or attach `SIDE_ATTR` on `K::Object`.
    /// 3. Receiver integrity/descriptor/view changes (`freeze`, `seal`,
    ///    `preventExtensions`, `defineProperty`, view attachment) attach
    ///    `SIDE_ATTR` or `SIDE_VIEW`, which misses immediately.
    /// 4. Shape retirement bumps `feedback.shapes_generation`.
    /// 5. Constant-string invalidation bumps `string_generation` or sets
    ///    `constant_strings_stale`.
    /// 6. Only chains whose prototypes are all `K::Object | K::Instance`
    ///    backed by a prototype cell (never functions or proxies) are cached.
    pub(crate) fn store_add_hit_word(
        &mut self,
        word: dispatch::Word,
        base: usize,
        row: u32,
    ) -> Run<AddOutcome> {
        use exact_js_vm_api::bytecode::Op;
        let Some([a, key, c, site]) = word.packed_operands(Op::SetProp) else {
            return Ok(AddOutcome::Miss);
        };
        let (obj, value) = (self.regs[base + a as usize], self.regs[base + c as usize]);
        self.store_add_hit(obj, value, key, site, row)
    }

    #[inline(never)]
    pub(crate) fn store_add_hit(
        &mut self,
        obj: V,
        value: V,
        key: u32,
        site_idx: u32,
        row: u32,
    ) -> Run<AddOutcome> {
        if self.fuel_version() < 6 || self.constant_strings_stale {
            return Ok(AddOutcome::Miss);
        }
        if !self
            .constant_strings
            .get(key as usize)
            .is_some_and(|&(_, g)| g == self.string_generation)
        {
            return Ok(AddOutcome::Miss);
        }
        #[cfg(debug_assertions)]
        if self.seeded(counts::Seed::GeneralStores)
            || self.seeded(counts::Seed::StoreUnchecked)
            || self.seeded(counts::Seed::ShapedKeys)
            || self.seeded(counts::Seed::ShapedAddRewrite)
            || self.seeded(counts::Seed::ReserveBeforeFit)
            || self.seeded(counts::Seed::FieldBeforeCharge)
            || self.seeded(counts::Seed::ShapeReusedAcrossClasses)
            || self.seeded(counts::Seed::ConstantStrings)
            || self.seeded(counts::Seed::FeedbackRows)
            || self.seeded(counts::Seed::OrdinaryStorage)
            || self.seeded(counts::Seed::InstanceRead)
            || self.seeded(counts::Seed::FieldLookup)
            || self.seeded(counts::Seed::FieldDefine)
        {
            return Ok(AddOutcome::Miss);
        }
        let heap = &self.state.heap;
        let (own, proto) = if let Some(inst_id) = obj.handle_id(K::Instance) {
            if heap.has_side(inst_id, heap::SIDE_ATTR) {
                return Ok(AddOutcome::Miss);
            }
            let Some(entry) = heap.entry_for(inst_id, K::Instance) else {
                return Ok(AddOutcome::Miss);
            };
            let bytes = heap.entry_bytes(entry)?;
            let (Some(own), Some(proto)) = (word_at(bytes, 0), word_at(bytes, 1)) else {
                return Ok(AddOutcome::Miss);
            };
            (own, proto)
        } else if obj.handle_id(K::Object).is_some() {
            if obj == self.state.object_proto {
                return Ok(AddOutcome::Miss);
            }
            (obj, self.state.object_proto)
        } else {
            return Ok(AddOutcome::Miss);
        };
        let Some(own_id) = own.handle_id(K::Object) else {
            return Ok(AddOutcome::Miss);
        };
        if own == self.state.object_proto
            || heap.has_side(own_id, heap::SIDE_ATTR | heap::SIDE_VIEW)
        {
            return Ok(AddOutcome::Miss);
        }
        let Some(entry) = heap.entry_for(own_id, K::Object) else {
            return Ok(AddOutcome::Miss);
        };
        let record = heap.entry_bytes(entry)?;
        let Some(shape_word) = word_at(record, 0) else {
            return Ok(AddOutcome::Miss);
        };
        let Some(site) = self
            .feedback
            .functions
            .get(&row)
            .and_then(|sites| sites.get(site_idx as usize))
        else {
            return Ok(AddOutcome::Miss);
        };
        let epoch = self.feedback.epoch;
        let shapes_gen = self.feedback.shapes_generation;
        let slot = if site.add[0].old_shape_word == shape_word
            && site.add[0].key == key
            && site.add[0].proto == proto
            && site.add[0].epoch == epoch
            && site.add[0].shapes_generation == shapes_gen
        {
            site.add[0]
        } else if site.add[1].old_shape_word == shape_word
            && site.add[1].key == key
            && site.add[1].proto == proto
            && site.add[1].epoch == epoch
            && site.add[1].shapes_generation == shapes_gen
        {
            site.add[1]
        } else {
            return Ok(AddOutcome::Miss);
        };
        let count = slot.field_count as usize;
        let obj_bytes_len = record.len();
        let owner = if count < shape::INLINE {
            Some(own)
        } else if count > shape::INLINE {
            word_at(record, shape::INLINE + 1)
        } else {
            None
        };
        let in_place_owner = match owner {
            Some(owner) => {
                let (cur_len, cap) = self.state.heap.len_and_capacity(owner)?;
                (cur_len + 8 <= cap).then_some(owner)
            }
            None => None,
        };
        self.spend(slot.fuel)?;
        if let Some(owner) = in_place_owner {
            self.state.heap.extend_words(owner, 0, &[value])?;
            self.state.heap.set_word(own, 0, slot.new_shape_word)?;
            return Ok(AddOutcome::HitInPlace);
        }
        let need_len = obj_bytes_len + 16;
        self.ensure_record(&[obj, value], Some(own), need_len)?;
        let scratch = self.roots.len();
        let res = self.pack_object_append(slot.new_shape, own, value);
        self.roots.truncate(scratch);
        res?;
        Ok(AddOutcome::HitAllocated)
    }

    pub(crate) fn remember_add_transition(
        &mut self,
        proto: V,
        old_shape: ShapeId,
        new_shape: ShapeId,
        key: u32,
        site_idx: u32,
        fuel: u64,
    ) -> Run<()> {
        if old_shape == DICTIONARY
            || new_shape == DICTIONARY
            || self.state.shapes.parent(new_shape) != old_shape
        {
            return Ok(());
        }
        let Some(field_count) = self.state.shapes.count(old_shape) else {
            return Ok(());
        };
        if field_count >= 64 {
            return Ok(());
        }
        // Guard the entire prototype chain: every ancestor must be an ordinary
        // Object or Instance backed by a prototype cell (never a function,
        // proxy, or module namespace) so any future mutation on the chain
        // bumps `feedback.epoch` and invalidates this entry.
        let mut current = proto;
        let mut hops = 0usize;
        while current != V::NULL {
            hops += 1;
            if hops > 32 {
                return Ok(());
            }
            if !matches!(current.reference(), Some((K::Object | K::Instance, _))) {
                return Ok(());
            }
            let owner = self.own_object(current)?;
            if owner.handle_id(K::Object).is_none()
                || (owner != self.state.object_proto && !self.has_cell(owner))
            {
                return Ok(());
            }
            current = if current.handle_id(K::Object).is_some() {
                self.proto_of(current)?
            } else {
                self.word(current, K::Instance, 1)?
            };
        }
        let func = self.frames.last().ok_or_else(heap::type_error)?.func;
        let body = &self.program()?.functions[func as usize];
        let row = if self.seeded(counts::Seed::FeedbackRows) {
            func
        } else {
            body.site_row
        };
        let Some(site) = self
            .feedback
            .functions
            .get_mut(&row)
            .and_then(|sites| sites.get_mut(site_idx as usize))
        else {
            return Ok(());
        };
        let entry = AddSlot {
            old_shape_word: V::number(f64::from(old_shape.0)),
            new_shape,
            new_shape_word: V::number(f64::from(new_shape.0)),
            proto,
            shapes_generation: self.feedback.shapes_generation,
            fuel,
            key,
            epoch: self.feedback.epoch,
            field_count: field_count as u16,
        };
        if site.add[0].old_shape_word == V::HOLE
            || (site.add[0].old_shape_word == entry.old_shape_word
                && site.add[0].key == key
                && site.add[0].proto == proto)
            || site.add[0].epoch != entry.epoch
            || site.add[0].shapes_generation != entry.shapes_generation
        {
            site.add[0] = entry;
        } else {
            site.add[1] = entry;
        }
        Ok(())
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
                if !self.kind_matches(owner, K::Object)
                    || (current == obj && self.object_shape(owner)? == DICTIONARY)
                {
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
            if let Some(s) = cache.entries.iter_mut().find(|s| {
                self.feedback.stats.shape_comparisons += 1;
                s.shape == shape && s.key == key
            }) {
                *s = slot
            } else if cache.entries.len() < 4 {
                cache.entries.push(slot)
            } else {
                cache.mega = true;
                if self.feedback.mega.len().saturating_add(cache.entries.len()) > limit {
                    self.feedback.mega.clear();
                }
                for s in cache.entries.drain(..) {
                    self.feedback.mega.insert((s.shape, s.key), s);
                }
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
        let stale = live.feedback.functions[&0][0].entries[0];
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
                    entries: if mega { vec![] } else { vec![stale] },
                    add: [AddSlot::EMPTY; 2],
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

    #[test]
    fn prototype_epoch_wrap_clears_add_transition_cache() {
        let mut r = Realm::new(Default::default(), Default::default());
        r.feedback.functions.insert(
            0,
            vec![Site {
                entries: vec![],
                add: [
                    AddSlot {
                        old_shape_word: V::number(0.0),
                        new_shape: ShapeId(1),
                        new_shape_word: V::number(1.0),
                        proto: V::NULL,
                        shapes_generation: r.feedback.shapes_generation,
                        fuel: 3,
                        key: 0,
                        epoch: u32::MAX,
                        field_count: 0,
                    },
                    AddSlot::EMPTY,
                ],
                mega: false,
            }],
        );
        r.ctor_cache[0].class = V::int(1);
        r.feedback.epoch = u32::MAX;
        r.invalidate_prototypes();
        assert_eq!(r.feedback.epoch, 0);
        assert_eq!(r.feedback.functions[&0][0].add[0].old_shape_word, V::HOLE);
        assert_eq!(r.ctor_cache[0].class, V::HOLE);
    }
}
