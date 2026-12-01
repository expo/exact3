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
#[derive(Default)]
struct Site {
    entries: Vec<Slot>,
    mega: bool,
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
            site.entries.retain(|slot| slot.prototype.is_none());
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
    /// The receiver's own storage: itself, or an instance's.
    storage: V,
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
            storage: own,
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

/// The shape word of a dictionary object.
fn dictionary_word() -> V {
    V::number(f64::from(DICTIONARY.0))
}

/// The value at slot `offset` of a holder's record `bytes`: a dictionary's
/// value word, an inline slot, or one of the overflow record the last
/// inline word names. Development builds seeded to read a dictionary as
/// shaped (`shaped`) do.
#[inline(always)]
fn slot_word(heap: &Heap, bytes: &[u8], offset: usize, shaped: bool) -> Option<V> {
    let index = offset / 2;
    if !shaped && word_at(bytes, 0)? == dictionary_word() {
        word_at(bytes, offset)
    } else if index <= shape::INLINE {
        word_at(bytes, index)
    } else {
        let overflow = word_at(bytes, shape::INLINE + 1)?;
        let entry = heap.entry_for(overflow.handle_id(K::Slots)?, K::Slots)?;
        word_at(heap.entry_bytes(entry).ok()?, index - shape::INLINE - 1)
    }
}

/// The offset of a site entry that records a property's absence.
pub(crate) const ABSENT: usize = usize::MAX;
/// The offset of a site entry that answers an array's length.
pub(crate) const LENGTH: usize = usize::MAX - 1;
/// A site entry's shape for a receiver that is no ordinary object: an
/// array, map or set with no attribute row, by its kind (it has no own
/// named property, and the prototype a read reaches is the kind's, fixed
/// once made), and a built-in function by its own storage's shape. No
/// shape's identity reaches either range, since the table holds at most
/// 16,384 shapes.
pub(crate) const KIND_SHAPE: u32 = 0x00F0_0000;
const BUILTIN_SHAPE: u32 = 0x00E0_0000;

pub(super) struct InlineReads<'a> {
    heap: &'a Heap,
    attributes: &'a AttributeTable,
    views: &'a BTreeMap<u32, views::View>,
    object_proto: V,
    sites: Option<&'a [Site]>,
    /// The realm's computed reads by key word, and the string generation
    /// they must have been made in; `None` in a seeded realm.
    keyed: Option<(&'a keyed::Keyed, u64)>,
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
    #[allow(clippy::too_many_arguments)]
    pub(super) fn new(
        heap: &'a Heap,
        attributes: &'a AttributeTable,
        views: &'a BTreeMap<u32, views::View>,
        object_proto: V,
        feedback: &'a mut Feedback,
        row: u32,
        turn_strings: Option<(&'a [(V, u64)], u64)>,
        keyed: Option<(&'a keyed::Keyed, u64)>,
        #[cfg(debug_assertions)] seeds: (bool, bool, bool, bool, bool, bool),
    ) -> Self {
        Self {
            #[cfg(debug_assertions)]
            seeds,
            heap,
            attributes,
            views,
            keyed,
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

    /// A read the loop completes: a named read from its site's entry, an
    /// array element, or, with `room` (the general path's root for the
    /// converted key could not collect), a computed read or `in` from the
    /// realm's remembered walk.
    pub(super) fn execute(
        &mut self,
        word: dispatch::Word,
        regs: &[V],
        room: bool,
    ) -> Option<(usize, V, u64)> {
        use exact_js_vm_api::bytecode::Op;
        if let Some([a, b, key, site]) = word.packed_operands(Op::GetProp) {
            let (value, fuel) = self.property(regs[b as usize], key, site)?;
            return Some((a as usize, value, fuel));
        }
        if let Some([a, b, c, _]) = word.packed_operands(Op::GetElem) {
            let (receiver, key) = (regs[b as usize], regs[c as usize]);
            if let Some(index) = Realm::index(key) {
                let value = self.heap.packed_array_element(receiver, index)?;
                return Some((a as usize, value, 0));
            }
            let (value, fuel) = self.keyed(room, receiver, key, false)?;
            return Some((a as usize, value, fuel));
        }
        let [a, b, c, _] = word.packed_operands(Op::HasProperty)?;
        let (value, fuel) = self.keyed(room, regs[c as usize], regs[b as usize], true)?;
        Some((a as usize, value, fuel))
    }

    /// A computed read (`has` false: the value) or `in` (`has` true: whether
    /// the key is found) of a string or symbol `key` on an ordinary object
    /// or instance, from the entry the general path's walk left by the
    /// receiver storage's shape and the key's value word, with the fuel that
    /// walk spent. It checks what `Realm::keyed_slot` checks: the shape, and
    /// for an inherited slot or an absence the prototype and the epoch. It
    /// answers neither a getter nor a record view's field.
    #[inline(never)]
    fn keyed(&mut self, room: bool, receiver: V, key: V, has: bool) -> Option<(V, u64)> {
        let (keyed, generation) = self.keyed?;
        if !room || !matches!(key.reference(), Some((K::String | K::Symbol, _))) {
            return None;
        }
        let heap = self.heap;
        if let Some(id) = receiver.handle_id(K::Array) {
            // A symbol key on an array with no attribute row, by the array
            // kind (`Realm::remember_array_keyed`).
            key.handle_id(K::Symbol)?;
            if self.attributes.contains_key(&id) {
                return None;
            }
            let entry = keyed.word(KIND_SHAPE | K::Array as u32, key.bits(), generation)?;
            if entry.proto == V::UNDEFINED || entry.epoch != self.epoch {
                return None;
            }
            if entry.owner == V::NULL {
                return Some((if has { V::bool(false) } else { V::UNDEFINED }, entry.fuel));
            }
            let bytes = heap
                .entry_bytes(heap.entry_for(entry.owner.handle_id(K::Object)?, K::Object)?)
                .ok()?;
            return self.holder_answer(entry, entry.owner, bytes, has);
        }
        if !matches!(receiver.reference(), Some((K::Object | K::Instance, _))) {
            return None;
        }
        if self
            .record
            .as_ref()
            .is_none_or(|record| record.receiver != receiver)
        {
            self.record = InlineRecord::read(heap, receiver);
        }
        let record = self.record.as_ref()?;
        if record.shape == dictionary_word() {
            return None;
        }
        let shape = record.shape.as_number()? as u32;
        let entry = keyed.word(shape, key.bits(), generation)?;
        let (holder, bytes) = if entry.proto == V::UNDEFINED {
            (record.storage, record.bytes)
        } else {
            if entry.epoch != self.epoch {
                return None;
            }
            let actual = match record.prototype {
                Some(proto) => proto,
                None => object::proto_for(self.attributes, self.object_proto, receiver),
            };
            if actual != entry.proto {
                return None;
            }
            if entry.owner == V::NULL {
                return Some((if has { V::bool(false) } else { V::UNDEFINED }, entry.fuel));
            }
            let id = entry.owner.handle_id(K::Object)?;
            (
                entry.owner,
                heap.entry_bytes(heap.entry_for(id, K::Object)?).ok()?,
            )
        };
        self.holder_answer(entry, holder, bytes, has)
    }

    /// The answer of a computed read or `in` from the holder an entry names,
    /// whose record is `bytes`: none for a record view, a getter or an
    /// unset field.
    #[inline(always)]
    fn holder_answer(
        &self,
        entry: keyed::Entry,
        holder: V,
        bytes: &[u8],
        has: bool,
    ) -> Option<(V, u64)> {
        if !self.views.is_empty() && self.views.contains_key(&holder.reference()?.1) {
            return None;
        }
        if has {
            return Some((V::bool(true), entry.fuel));
        }
        let value = slot_word(self.heap, bytes, entry.offset, false)?;
        if value == V::UNDEFINED || value.handle_id(K::Getter).is_some() {
            return None;
        }
        Some((value, entry.fuel))
    }

    pub(super) fn property(&mut self, receiver: V, key: u32, site: u32) -> Option<(V, u64)> {
        #[cfg(debug_assertions)]
        if self.seeds.5 {
            return None;
        }
        let site = self.sites?.get(site as usize)?;
        if site.mega || site.entries.is_empty() {
            return None;
        }
        if !matches!(receiver.reference(), Some((K::Object | K::Instance, _))) {
            return self.kind_property(receiver, key, site);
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
                None => object::proto_for(self.attributes, self.object_proto, receiver),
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
        #[cfg(debug_assertions)]
        let value = slot_word(heap, bytes, slot.offset, self.seeds.4)?;
        #[cfg(not(debug_assertions))]
        let value = slot_word(heap, bytes, slot.offset, false)?;
        if value == V::UNDEFINED || value.handle_id(K::Getter).is_some() {
            return None;
        }
        self.hit(site, position);
        Some((value, slot.fuel))
    }

    /// A read of a receiver that is no ordinary object, from an entry the
    /// general path's walk left (`Realm::remember_kind_read`): an array's
    /// length; a built-in function's own slot, by its storage's shape; or,
    /// on an array, map or set with no attribute row, what its kind's
    /// prototype chain holds while the epoch does.
    #[inline(never)]
    fn kind_property(&mut self, receiver: V, key: u32, site: &Site) -> Option<(V, u64)> {
        let (kind, id) = receiver.reference()?;
        let heap = self.heap;
        let (shape, storage) = match kind {
            K::Array | K::Map | K::Set if !self.attributes.contains_key(&id) => {
                (KIND_SHAPE | kind as u32, None)
            }
            K::BuiltinFn => {
                let storage = word_at(heap.entry_bytes(heap.entry_for(id, kind)?).ok()?, 1)?;
                let entry = heap.entry_for(storage.handle_id(K::Object)?, K::Object)?;
                let bytes = heap.entry_bytes(entry).ok()?;
                let shape = word_at(bytes, 0)?;
                if shape == dictionary_word() {
                    return None;
                }
                (
                    BUILTIN_SHAPE | shape.as_number()? as u32,
                    Some((storage, bytes)),
                )
            }
            _ => return None,
        };
        let shape_word = V::number(f64::from(shape));
        let (position, slot) = site
            .entries
            .iter()
            .enumerate()
            .find(|(_, slot)| slot.key == key && slot.shape_word == shape_word)?;
        if slot.shapes_generation != self.generation {
            return None;
        }
        let (holder, bytes) = match (storage, slot.prototype) {
            (Some(own), None) if slot.offset != ABSENT && slot.offset != LENGTH => own,
            (None, None) if slot.offset == LENGTH => {
                let entry = heap.entry_for(id, K::Array)?;
                if entry.elements == ElementKind::Dictionary {
                    return None;
                }
                let length = heap.entry_bytes(entry).ok()?.len() / 8;
                self.hit(site, position);
                return Some((V::number(length as f64), slot.fuel));
            }
            (None, Some((_, owner, epoch))) => {
                if (epoch >> 32) as u32 != self.epoch {
                    return None;
                }
                if slot.offset == ABSENT {
                    self.hit(site, position);
                    return Some((V::UNDEFINED, slot.fuel));
                }
                let entry = heap.entry_for(owner.handle_id(K::Object)?, K::Object)?;
                (owner, heap.entry_bytes(entry).ok()?)
            }
            _ => return None,
        };
        if !self.views.is_empty() && self.views.contains_key(&holder.reference()?.1) {
            return None;
        }
        let value = slot_word(heap, bytes, slot.offset, false)?;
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
                (v, object::proto_for(self.attributes, self.object_proto, v))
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
            self.prototype_reads.clear();
            self.keyed.clear();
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
        let before = self.remaining;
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
                    fuel: before - self.remaining,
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
        let Some((holder, at, value, fuel)) = self.store_site(word, base, row)? else {
            return Ok(false);
        };
        self.spend(fuel)?;
        self.state.heap.set_word(holder, at, value)?;
        Ok(true)
    }

    /// The slot `store_hit` writes, having counted the hit: the record that
    /// holds it, its index there, the value and the entry's fuel; or none
    /// for a store left to the general path.
    pub(crate) fn store_site(
        &mut self,
        word: dispatch::Word,
        base: usize,
        row: u32,
    ) -> Run<Option<(V, usize, V, u64)>> {
        use exact_js_vm_api::bytecode::Op;
        let Some([a, key, c, site]) = word.packed_operands(Op::SetProp) else {
            return Ok(None);
        };
        if self.seeded(counts::Seed::GeneralStores) {
            return Ok(None);
        }
        let (obj, value) = (self.regs[base + a as usize], self.regs[base + c as usize]);
        let heap = &self.state.heap;
        let own = if let Some(id) = obj.handle_id(K::Instance) {
            let Some(entry) = heap.entry_for(id, K::Instance) else {
                return Ok(None);
            };
            match word_at(heap.entry_bytes(entry)?, 0) {
                Some(own) => own,
                None => return Ok(None),
            }
        } else {
            obj
        };
        let Some(id) = own.handle_id(K::Object) else {
            return Ok(None);
        };
        let unchecked = self.seeded(counts::Seed::StoreUnchecked);
        if own == self.state.object_proto
            || (self.state.attributes.contains_key(&id) && !unchecked)
            || (!self.state.views.is_empty() && self.state.views.contains_key(&id))
        {
            return Ok(None);
        }
        let Some(entry) = heap.entry_for(id, K::Object) else {
            return Ok(None);
        };
        let record = heap.entry_bytes(entry)?;
        let Some(shape) = word_at(record, 0) else {
            return Ok(None);
        };
        let Some(site) = self
            .feedback
            .functions
            .get(&row)
            .and_then(|sites| sites.get(site as usize))
        else {
            return Ok(None);
        };
        let matches = |s: &Slot| s.key == key && s.shape_word == shape;
        let (position, slot) = if site.mega {
            let Some(id) = shape.as_number().map(|n| ShapeId(n as u32)) else {
                return Ok(None);
            };
            match self.feedback.mega.get(&(id, key)).filter(|s| matches(s)) {
                Some(slot) => (None, *slot),
                None => return Ok(None),
            }
        } else {
            match site.entries.iter().position(matches) {
                Some(at) => (Some((at, site.entries.len())), site.entries[at]),
                None => return Ok(None),
            }
        };
        if slot.prototype.is_some()
            || slot.offset == ABSENT
            || slot.shapes_generation != self.feedback.shapes_generation
        {
            return Ok(None);
        }
        // The slot inline, or in the overflow record the last inline word names.
        let index = slot.offset / 2;
        let (holder, at, current) = if index <= shape::INLINE {
            (own, index, word_at(record, index))
        } else {
            let Some(overflow) = word_at(record, shape::INLINE + 1) else {
                return Ok(None);
            };
            let Some(entry) = overflow
                .handle_id(K::Slots)
                .and_then(|id| heap.entry_for(id, K::Slots))
            else {
                return Ok(None);
            };
            let at = index - shape::INLINE - 1;
            (overflow, at, word_at(heap.entry_bytes(entry)?, at))
        };
        if current.is_none_or(|v| v.handle_id(K::Getter).is_some()) {
            return Ok(None);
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
        Ok(Some((holder, at, value, slot.fuel)))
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

    /// After the general path's walk read the constant name `key` at
    /// `site` of a receiver that is no ordinary object, spending `fuel` and
    /// making no reservation if `reservations` is unchanged, remembers it
    /// for the run loop (`InlineReads::kind_property`): an array's length;
    /// a built-in function's own slot, by its storage's shape; or, for an
    /// array, map or set with no attribute row, where the walk found the
    /// name past it (or that it found it nowhere), when every object past
    /// the receiver up to there is a prototype the epoch guards. A name the
    /// receiver's kind answers itself (an index, `length`, `size`) is not
    /// remembered past it.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn remember_kind_read(
        &mut self,
        program: &verify::Program,
        obj: V,
        key: u32,
        site: u32,
        found: bool,
        place: Option<(V, usize)>,
        fuel: u64,
        reservations: u64,
    ) -> Run<()> {
        if reservations != self.reservations || self.seeded(counts::Seed::KindReads) {
            return Ok(());
        }
        let Some((kind, id)) = obj.reference() else {
            return Ok(());
        };
        let verify::Literal::String(name) = &program.constants[key as usize] else {
            return Ok(());
        };
        let (shape, prototype, offset) = match kind {
            K::BuiltinFn => {
                let Some((holder, offset)) = place else {
                    return Ok(());
                };
                let storage = self.own_object(obj)?;
                if holder != storage || !self.kind_matches(storage, K::Object) {
                    return Ok(());
                }
                let shape = self.object_shape(storage)?;
                if shape == DICTIONARY || self.is_view_storage(storage) {
                    return Ok(());
                }
                (ShapeId(BUILTIN_SHAPE | shape.0), None, offset)
            }
            K::Array | K::Map | K::Set if !self.state.attributes.contains_key(&id) => {
                let shape = ShapeId(KIND_SHAPE | kind as u32);
                if kind == K::Array && &name[..] == b"length" {
                    if fuel != 0 || !found {
                        return Ok(());
                    }
                    (shape, None, LENGTH)
                } else {
                    let special = matches!(&name[..], b"length" | b"size")
                        || name.first().is_some_and(u8::is_ascii_digit);
                    if special {
                        return Ok(());
                    }
                    let Some(holder) = self.kind_holder(obj, found, place, reservations)? else {
                        return Ok(());
                    };
                    (
                        shape,
                        Some(holder),
                        place.map_or(ABSENT, |(_, offset)| offset),
                    )
                }
            }
            _ => return Ok(()),
        };
        let func = self.frames.last().ok_or_else(heap::type_error)?.func;
        let body = &program.functions[func as usize];
        let row = if self.seeded(counts::Seed::FeedbackRows) {
            func
        } else {
            body.site_row
        };
        let body_sites = body.sites;
        #[cfg(debug_assertions)]
        if self.feedback.functions.get(&row).is_none() {
            let rows = self.feedback.functions.rows();
            self.feedback.functions.sites(row, body_sites);
            let rows = (self.feedback.functions.rows() - rows) as u64;
            counts::bump(
                &self.state.counts.feedback_entries,
                rows + u64::from(body_sites),
            );
        }
        self.feedback.functions.sites(row, body_sites);
        let slot = Slot {
            shape,
            shape_word: V::number(f64::from(shape.0)),
            shapes_generation: self.feedback.shapes_generation,
            key,
            offset,
            prototype,
            fuel,
        };
        self.remember(row, site, slot, program.feedback_sites)
    }

    /// For a receiver with no attribute row, whose walk found a key at
    /// `place` (or found it nowhere), the receiver's prototype, the holder's
    /// storage (`NULL` for an absence) and the epoch, when every object
    /// past the receiver up to the holder is a prototype the epoch guards
    /// and no reservation was made. The first, the kind's own prototype,
    /// carries no cell: when its storage has an attribute row, so that
    /// every change to it reaches `Realm::changed`, the realm's guard list
    /// makes such a change advance the epoch.
    pub(crate) fn kind_holder(
        &mut self,
        obj: V,
        found: bool,
        place: Option<(V, usize)>,
        reservations: u64,
    ) -> Run<Option<(V, V, u64)>> {
        let proto = self.resolved_proto(obj)?;
        if reservations != self.reservations {
            return Ok(None);
        }
        let validity = u64::from(self.feedback.epoch) << 32;
        let mut current = proto;
        for step in 0..8 {
            if current == V::NULL {
                return Ok((!found).then_some((proto, V::NULL, validity)));
            }
            // The array prototype is an array; its named properties are its
            // storage's.
            if !matches!(
                current.reference(),
                Some((K::Object | K::Instance | K::Array, _))
            ) {
                return Ok(None);
            }
            let storage = self.own_object(current)?;
            let Some(id) = storage.handle_id(K::Object) else {
                return Ok(None);
            };
            let guarded = storage == self.state.object_proto
                || self.has_cell(storage)
                || (step == 0
                    && self.state.attributes.contains_key(&id)
                    && self.keyed.guard(storage));
            if !guarded {
                return Ok(None);
            }
            if place.is_some_and(|(holder, _)| holder == storage) {
                return Ok((!self.is_view_storage(storage)).then_some((proto, storage, validity)));
            }
            current = self.resolved_proto(current)?;
            if reservations != self.reservations {
                return Ok(None);
            }
        }
        Ok(None)
    }

    /// Whether a record view backs `storage`.
    fn is_view_storage(&self, storage: V) -> bool {
        !self.state.views.is_empty()
            && storage
                .reference()
                .is_some_and(|(_, id)| self.state.views.contains_key(&id))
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
            let stressed = r.gc_stress;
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
