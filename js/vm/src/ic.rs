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
    is_dict: bool,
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
    mega: fast_map::FastMap<(u32, u32), Slot>,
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
#[derive(Clone, Copy)]
struct InlineRecord {
    receiver: V,
    own: V,
    prototype: Option<V>,
    shape: V,
    shape_id: u32,
}

impl InlineRecord {
    #[inline(always)]
    fn read<'a>(heap: &'a Heap, receiver: V) -> Option<(Self, &'a [u8])> {
        let (own, prototype) = if let Some(id) = receiver.handle_id(K::Instance) {
            let bytes = heap.record_bytes_by_id(id, K::Instance).ok()?;
            (word_at(bytes, 0)?, Some(word_at(bytes, 1)?))
        } else {
            (receiver, None)
        };
        let bytes = heap.record_bytes(own, K::Object).ok()?;
        let shape = word_at(bytes, 0)?;
        let shape_id = shape.as_number()? as u32;
        Some((
            Self {
                receiver,
                own,
                prototype,
                shape,
                shape_id,
            },
            bytes,
        ))
    }
}

#[inline(always)]
fn word_at(bytes: &[u8], index: usize) -> Option<V> {
    #[cfg(feature = "unsafe-fast")]
    {
        let at = index.wrapping_mul(8);
        if at + 8 <= bytes.len() {
            // SAFETY: `at + 8 <= bytes.len()`, unaligned u64 read is always valid for byte slices.
            return Some(V::word(unsafe {
                std::ptr::read_unaligned(bytes.as_ptr().add(at) as *const u64)
            }));
        }
        return None;
    }
    #[cfg(not(feature = "unsafe-fast"))]
    {
        let word = bytes.as_chunks::<8>().0.get(index)?;
        Some(V::word(u64::from_le_bytes(*word)))
    }
}

#[inline(always)]
fn read_shaped_word(heap: &Heap, bytes: &[u8], offset: usize) -> Option<V> {
    let idx = offset / 2;
    if idx <= shape::INLINE {
        word_at(bytes, idx)
    } else {
        let overflow = word_at(bytes, 1 + shape::INLINE)?;
        let obytes = heap.record_bytes(overflow, K::Slots).ok()?;
        word_at(obytes, idx - shape::INLINE - 1)
    }
}

/// The offset of a site entry that records a property's absence.
pub(crate) const ABSENT: usize = usize::MAX;

#[cfg_attr(feature = "no-fuel", allow(dead_code))]
pub(super) enum SetPropOutcome {
    Hit(u64),
    OutOfFuel,
    Miss,
}

pub(super) struct InlineReads<'a> {
    attributes: &'a AttributeTable,
    object_proto: V,
    sites: Option<&'a [Site]>,
    mega: &'a fast_map::FastMap<(u32, u32), Slot>,
    stats: &'a mut IcStats,
    generation: u64,
    epoch: u32,
    has_views: bool,
    allow_dyn: bool,
    allow_write: bool,
    callback_depth: u32,
    record: Option<InlineRecord>,
    /// The turn's string constants and the generation that made them.
    turn_strings: Option<(&'a [(V, u64)], u64)>,
    /// The turn's `typeof` strings and the generation that made them.
    turn_typeof: Option<(&'a [(V, u64); 8], u64)>,
}

impl<'a> InlineReads<'a> {
    #[allow(clippy::too_many_arguments)]
    pub(super) fn new(
        attributes: &'a AttributeTable,
        object_proto: V,
        feedback: &'a mut Feedback,
        row: u32,
        turn_strings: Option<(&'a [(V, u64)], u64)>,
        turn_typeof: Option<(&'a [(V, u64); 8], u64)>,
        has_views: bool,
        allow_dyn: bool,
        allow_write: bool,
        callback_depth: u32,
    ) -> Self {
        Self {
            attributes,
            object_proto,
            sites: feedback.functions.get(&row).map(Vec::as_slice),
            mega: &feedback.mega,
            stats: &mut feedback.stats,
            generation: feedback.shapes_generation,
            epoch: feedback.epoch,
            has_views,
            allow_dyn,
            allow_write,
            callback_depth,
            record: None,
            turn_strings,
            turn_typeof,
        }
    }

    /// A string constant this turn already made: its value and the fuel the
    /// general path debits for it, the bytes a new string of it would take.
    #[inline(always)]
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

    #[inline(always)]
    pub(super) fn execute(
        &mut self,
        heap: &Heap,
        caches: &fast_map::PropertyCaches,
        word: dispatch::Word,
        regs: &[V],
    ) -> Option<(usize, V, u64)> {
        use exact_js_vm_api::bytecode::Op;
        const GET_PROP: u8 = Op::GetProp as u8;
        const GET_ELEM: u8 = Op::GetElem as u8;
        const HAS_PROPERTY: u8 = Op::HasProperty as u8;
        const INSTANCE_OF: u8 = Op::InstanceOf as u8;
        const STRICT_EQ: u8 = Op::StrictEq as u8;
        const TYPE_OF: u8 = Op::TypeOf as u8;
        match word.opcode_raw() {
            GET_PROP => {
                let [a, b, key, site] = word.packed_operands(Op::GetProp)?;
                let (value, fuel) = self.property(heap, caches, regs[b as usize], key, site)?;
                Some((a as usize, value, fuel))
            }
            GET_ELEM => {
                let [a, b, c, _] = word.packed_operands(Op::GetElem)?;
                let obj = regs[b as usize];
                let key = regs[c as usize];
                if let Some(index) = Realm::index(key) {
                    let value = heap.packed_array_element(obj, index)?;
                    return Some((a as usize, value, 0));
                }
                if self.allow_dyn {
                    let (value, fuel) = self.dynamic_get(heap, caches, obj, key)?;
                    return Some((a as usize, value, fuel));
                }
                None
            }
            STRICT_EQ => {
                if !self.allow_dyn {
                    return None;
                }
                let [a, b, c, _] = word.packed_operands(Op::StrictEq)?;
                let (x, y) = (regs[b as usize], regs[c as usize]);
                let (id_x, id_y) = (x.handle_id(K::String)?, y.handle_id(K::String)?);
                let bx = heap.record_bytes_by_id(id_x, K::String).ok()?;
                let by = heap.record_bytes_by_id(id_y, K::String).ok()?;
                if bx.len() != by.len() {
                    return Some((a as usize, V::bool(false), 0));
                }
                if bx.len() > 4096 {
                    return None;
                }
                let fuel = (bx.len() as u64).div_ceil(4);
                Some((a as usize, V::bool(bx == by), fuel))
            }
            HAS_PROPERTY => {
                if !self.allow_dyn {
                    return None;
                }
                let [a, b, c, _] = word.packed_operands(Op::HasProperty)?;
                let (present, fuel) =
                    self.dynamic_has(heap, caches, regs[c as usize], regs[b as usize])?;
                Some((a as usize, V::bool(present), fuel))
            }
            INSTANCE_OF => {
                if !self.allow_dyn || self.callback_depth >= call::NATIVE_LIMIT {
                    return None;
                }
                let [a, b, c, _] = word.packed_operands(Op::InstanceOf)?;
                let (answer, fuel) =
                    self.inline_instance_of(caches, regs[b as usize], regs[c as usize])?;
                Some((a as usize, V::bool(answer), fuel))
            }
            TYPE_OF => {
                let (strings, generation) = self.turn_typeof?;
                let [a, b, _, _] = word.packed_operands(Op::TypeOf)?;
                let v = regs[b as usize];
                let (idx, len): (usize, u64) = if v.native().is_some() || v.typed_id().is_some() {
                    (5, 8)
                } else if v.as_bool().is_some() {
                    (1, 7)
                } else if v.as_number().is_some() {
                    (2, 6)
                } else if v == V::UNDEFINED {
                    (0, 9)
                } else {
                    match v.reference() {
                        Some((K::String, _)) => (3, 6),
                        Some((K::BigInt, _)) => (7, 6),
                        Some((K::Proxy, _)) => return None,
                        Some((
                            K::Closure | K::Class | K::NativeFn | K::BuiltinFn | K::BoundFn,
                            _,
                        )) => (5, 8),
                        Some((K::Symbol, _)) => (6, 6),
                        _ => (4, 6),
                    }
                };
                let (cached, made) = strings[idx];
                (made == generation).then_some((a as usize, cached, len))
            }
            _ => None,
        }
    }

    #[inline(always)]
    pub(super) fn set_prop(
        &mut self,
        heap: &mut Heap,
        caches: &mut fast_map::PropertyCaches,
        word: dispatch::Word,
        regs: &[V],
        budget: u64,
    ) -> SetPropOutcome {
        if !self.allow_write || self.has_views {
            return SetPropOutcome::Miss;
        }
        let Some([a, key, c, site_idx]) =
            word.packed_operands(exact_js_vm_api::bytecode::Op::SetProp)
        else {
            return SetPropOutcome::Miss;
        };
        let Some(site) = self.sites.and_then(|s| s.get(site_idx as usize)) else {
            return SetPropOutcome::Miss;
        };
        if !site.mega && site.entries.is_empty() {
            return SetPropOutcome::Miss;
        }
        let obj = regs[a as usize];
        let Some((record, bytes)) = self.read_record(heap, obj) else {
            return SetPropOutcome::Miss;
        };
        let Some(own_id) = record.own.handle_id(K::Object) else {
            return SetPropOutcome::Miss;
        };
        if self.attributes.contains_key(&own_id) {
            return SetPropOutcome::Miss;
        }
        let (position, slot, is_mega) = if site.mega {
            let Some(slot) = self.mega.get(&(record.shape_id, key)) else {
                return SetPropOutcome::Miss;
            };
            (0usize, *slot, true)
        } else {
            let matches = |slot: &Slot| slot.key == key && record.shape == slot.shape_word;
            let found = match site.entries.as_slice() {
                [slot] => matches(slot).then_some((0usize, *slot)),
                entries => entries
                    .iter()
                    .enumerate()
                    .find(|(_, slot)| matches(slot))
                    .map(|(p, s)| (p, *s)),
            };
            let Some((pos, slot)) = found else {
                return SetPropOutcome::Miss;
            };
            (pos, slot, false)
        };
        if slot.shapes_generation != self.generation
            || slot.prototype.is_some()
            || slot.is_dict
            || slot.offset == ABSENT
        {
            return SetPropOutcome::Miss;
        }
        let idx = slot.offset / 2;
        let (slot_owner, slot_idx, current) = if idx <= shape::INLINE {
            let Some(cur) = word_at(bytes, idx) else {
                return SetPropOutcome::Miss;
            };
            (record.own, idx, cur)
        } else {
            let Some(overflow) = word_at(bytes, 1 + shape::INLINE) else {
                return SetPropOutcome::Miss;
            };
            let Ok(obytes) = heap.record_bytes(overflow, K::Slots) else {
                return SetPropOutcome::Miss;
            };
            let oidx = idx - shape::INLINE - 1;
            let Some(cur) = word_at(obytes, oidx) else {
                return SetPropOutcome::Miss;
            };
            (overflow, oidx, cur)
        };
        if current.handle_id(K::Getter).is_some() {
            return SetPropOutcome::Miss;
        }
        if slot.fuel > budget {
            return SetPropOutcome::OutOfFuel;
        }
        if is_mega {
            self.stats.megamorphic_hits += 1;
        } else {
            self.stats.shape_comparisons += position as u64 + 1;
            if site.entries.len() == 1 {
                self.stats.monomorphic_hits += 1;
            } else {
                self.stats.polymorphic_hits += 1;
            }
        }
        caches.note_object_write(own_id);
        let _ = heap.set_word(slot_owner, slot_idx, regs[c as usize]);
        SetPropOutcome::Hit(slot.fuel)
    }

    #[inline(always)]
    fn read_record<'h>(&mut self, heap: &'h Heap, receiver: V) -> Option<(InlineRecord, &'h [u8])> {
        if let Some(rec) = self.record {
            if rec.receiver == receiver {
                let bytes = heap.record_bytes(rec.own, K::Object).ok()?;
                return Some((rec, bytes));
            }
        }
        let (rec, bytes) = InlineRecord::read(heap, receiver)?;
        self.record = Some(rec);
        Some((rec, bytes))
    }

    #[inline(always)]
    fn cached_key_atom(caches: &fast_map::PropertyCaches, key: V) -> Option<u32> {
        if let Some(atom) = fast_map::PropertyCaches::symbol_atom(key) {
            return Some(atom);
        }
        let id = key.handle_id(K::String)?;
        caches.cached_string_atom(id)
    }

    fn dynamic_get(
        &mut self,
        heap: &Heap,
        caches: &fast_map::PropertyCaches,
        receiver: V,
        key: V,
    ) -> Option<(V, u64)> {
        let atom = Self::cached_key_atom(caches, key)?;
        let (record, own_bytes) = self.read_record(heap, receiver)?;
        if record.shape_id == DICTIONARY.0 {
            return None;
        }
        let proto = match record.prototype {
            Some(proto) => proto,
            None => object::proto_for(self.attributes, self.object_proto, receiver),
        };
        let entry = *caches.dyn_get.get(&(record.shape_id, proto.bits(), atom))?;
        if entry.owner == V::UNDEFINED {
            return Some((V::UNDEFINED, entry.fuel));
        }
        let bytes = if entry.owner == V::NULL {
            own_bytes
        } else {
            heap.record_bytes(entry.owner, K::Object).ok()?
        };
        let value = if entry.is_dict {
            word_at(bytes, entry.offset)?
        } else {
            read_shaped_word(heap, bytes, entry.offset)?
        };
        if (self.has_views && value == V::UNDEFINED) || value.handle_id(K::Getter).is_some() {
            return None;
        }
        Some((value, entry.fuel))
    }

    fn dynamic_has(
        &mut self,
        heap: &Heap,
        caches: &fast_map::PropertyCaches,
        receiver: V,
        key: V,
    ) -> Option<(bool, u64)> {
        let atom = Self::cached_key_atom(caches, key)?;
        let (record, _) = self.read_record(heap, receiver)?;
        if record.shape_id == DICTIONARY.0 {
            return None;
        }
        let proto = match record.prototype {
            Some(proto) => proto,
            None => object::proto_for(self.attributes, self.object_proto, receiver),
        };
        let entry = *caches.dyn_get.get(&(record.shape_id, proto.bits(), atom))?;
        Some((entry.owner != V::UNDEFINED, entry.fuel))
    }

    fn inline_instance_of(
        &self,
        caches: &fast_map::PropertyCaches,
        value: V,
        target: V,
    ) -> Option<(bool, u64)> {
        let &(cached_proto, fuel) = caches.instanceof_cache.get(&target.bits())?;
        if !value.is_object() {
            return Some((false, fuel));
        }
        if let Some(id) = value.handle_id(K::Object) {
            if !self.attributes.contains_key(&id) {
                if self.object_proto == cached_proto {
                    return Some((true, fuel));
                }
                let op_proto_is_null =
                    self.object_proto.handle_id(K::Object).is_some_and(|op_id| {
                        self.attributes
                            .get(&op_id)
                            .is_none_or(|row| row.prototype.is_none())
                    });
                if op_proto_is_null {
                    return Some((false, fuel + 1));
                }
            }
        }
        None
    }

    #[inline(always)]
    fn property(
        &mut self,
        heap: &Heap,
        caches: &fast_map::PropertyCaches,
        receiver: V,
        key: u32,
        site: u32,
    ) -> Option<(V, u64)> {
        if let Some(arr_id) = receiver.handle_id(K::Array) {
            if self.allow_dyn
                && caches.constant_atoms.get(key as usize).copied() == Some(caches.length_atom)
                && !self.attributes.contains_key(&arr_id)
            {
                let bytes = heap.record_bytes_by_id(arr_id, K::Array).ok()?;
                return Some((V::number((bytes.len() / 8) as f64), 0));
            }
            return None;
        }
        let site = self.sites?.get(site as usize)?;
        if !site.mega && site.entries.is_empty() {
            return None;
        }
        let (record, own_bytes) = self.read_record(heap, receiver)?;
        let (position, slot, is_mega) = if site.mega {
            let slot = self.mega.get(&(record.shape_id, key))?;
            (0usize, slot, true)
        } else {
            let matches = |slot: &Slot| slot.key == key && record.shape == slot.shape_word;
            let (pos, slot) = match site.entries.as_slice() {
                [slot] => (0, matches(slot).then_some(slot)?),
                entries => entries.iter().enumerate().find(|(_, slot)| matches(slot))?,
            };
            (pos, slot, false)
        };
        if slot.shapes_generation != self.generation {
            return None;
        }
        if slot.offset == ABSENT {
            let (prototype, _, epoch) = slot.prototype?;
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
            if is_mega {
                self.stats.megamorphic_hits += 1;
            } else {
                self.stats.shape_comparisons += position as u64 + 1;
                if site.entries.len() == 1 {
                    self.stats.monomorphic_hits += 1;
                } else {
                    self.stats.polymorphic_hits += 1;
                }
            }
            #[cfg(test)]
            {
                self.stats.inline_reads += 1;
            }
            return Some((V::UNDEFINED, slot.fuel));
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
            heap.record_bytes(owner, K::Object).ok()?
        } else {
            own_bytes
        };
        let value = if slot.is_dict {
            word_at(bytes, slot.offset)?
        } else {
            read_shaped_word(heap, bytes, slot.offset)?
        };
        if (self.has_views && value == V::UNDEFINED) || value.handle_id(K::Getter).is_some() {
            return None;
        }
        if is_mega {
            self.stats.megamorphic_hits += 1;
        } else {
            self.stats.shape_comparisons += position as u64 + 1;
            if site.entries.len() == 1 {
                self.stats.monomorphic_hits += 1;
            } else {
                self.stats.polymorphic_hits += 1;
            }
        }
        #[cfg(test)]
        {
            self.stats.inline_reads += 1;
        }
        Some((value, slot.fuel))
    }
}

impl Realm {
    pub fn ic_stats(&self) -> IcStats {
        self.feedback.stats
    }
    pub(crate) fn invalidate_prototypes(&mut self) {
        if self.feedback.epoch == u32::MAX {
            self.feedback.clear_prototype_slots();
        }
        self.feedback.epoch = self.feedback.epoch.wrapping_add(1);
        self.caches.clear_proto_caches();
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
        let (proto, validity) = if inherit {
            let proto = self.proto_of(obj)?;
            let validity = self.prototype_epoch(proto);
            (proto, validity)
        } else {
            (V::NULL, None)
        };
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
            self.feedback.mega.get(&(shape.0, key))
        } else {
            cache.entries.iter().find(|s| {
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
                } else if cache.entries.len() == 1 {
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
        let eligible = shape != DICTIONARY;
        let before = self.state.fuel;
        loop {
            let owner = self.own_object(current)?;
            if !self.kind_matches(owner, K::Object) {
                return Ok(None);
            }
            let owner_shape = self.object_shape(owner)?;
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
                    is_dict: owner_shape == DICTIONARY,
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
            is_dict: false,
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
                    self.feedback.mega.insert((s.shape.0, s.key), s);
                }
            }
        }
        if cache.mega {
            if self.feedback.mega.len() >= limit
                && !self.feedback.mega.contains_key(&(shape.0, key))
            {
                if let Some(&first) = self.feedback.mega.keys().next() {
                    self.feedback.mega.remove(&first);
                }
            }
            self.feedback.mega.insert((shape.0, key), slot);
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
                    .insert((stale.shape.0, stale.key), stale);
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
