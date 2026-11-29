//! Inline-cached property, element, and public-field helpers for AOT-compiled Rust.
use super::*;
use aot::{AotElemSlot, AotFieldEntry, AotResult, AotSetElemSlot, AotSlot};
#[cfg(debug_assertions)]
use exact_js_builtins_core::Group;
use exact_js_builtins_core::Operation as Builtin;
use heap::{type_error, Payload};
use seam::Key;
use shape::{DICTIONARY, INLINE};

impl Realm {
    /// Shared shape-transition add helper for `\0publicField`, `SetProp`, and `SetElem`.
    /// Requires caller to have verified `!gc_stress`, `fuel_version >= 7`, no seeds,
    /// `!oe.has_attrs`, `own != object_proto`, `views` absent, and prototype guard.
    #[inline(always)]
    fn aot_apply_shape_add(&mut self, own: V, next_shape: V, count: usize, value: V) -> Option<()> {
        let oid = own.handle_id(K::Object)?;
        let oe = self.state.heap.entry_for(oid, K::Object)?;
        let own_bytes = self.state.heap.entry_bytes(oe).ok()?;
        let cur_len = own_bytes.len();
        if count < INLINE {
            let cap = self.state.heap.capacity(own).ok()?;
            if cur_len + 8 <= cap {
                self.state.heap.extend_words(own, 0, &[value]).ok()?;
                self.state.heap.set_word(own, 0, next_shape).ok()?;
                return Some(());
            }
            let ensure_len = cur_len + 16;
            let add = self.state.heap.additional(ensure_len, false, Some(own));
            let wanted = self.charged().saturating_add(add);
            if wanted > self.state.limits.heap_bytes || wanted as u64 > self.state.threshold {
                return None;
            }
            let mut words = [V::UNDEFINED; 1 + INLINE];
            words[0] = next_shape;
            for i in 1..=count {
                words[i] = heap::word_at(own_bytes, i).ok()?;
            }
            words[1 + count] = value;
            self.state
                .heap
                .put(K::Object, Payload::Words(&words[..2 + count]), Some(own))
                .ok()?;
            Some(())
        } else if count > INLINE {
            let overflow = heap::word_at(own_bytes, INLINE + 1).ok()?;
            let olen = self.state.heap.bytes(overflow).ok()?.len();
            let ocap = self.state.heap.capacity(overflow).ok()?;
            if olen + 8 <= ocap {
                self.state.heap.extend_words(overflow, 0, &[value]).ok()?;
                self.state.heap.set_word(own, 0, next_shape).ok()?;
                Some(())
            } else {
                None
            }
        } else {
            let ensure_len = cur_len + 16;
            let add_obj = self.state.heap.additional(ensure_len, false, Some(own));
            let add_slots = self.state.heap.additional(8, false, None);
            let wanted = self
                .charged()
                .saturating_add(add_obj)
                .saturating_add(add_slots);
            if wanted > self.state.limits.heap_bytes || wanted as u64 > self.state.threshold {
                return None;
            }
            let mut words = [V::UNDEFINED; 2 + INLINE];
            words[0] = next_shape;
            for i in 1..=INLINE {
                words[i] = heap::word_at(own_bytes, i).ok()?;
            }
            let slots = self
                .state
                .heap
                .put(K::Slots, Payload::Words(&[value]), None)
                .ok()?;
            words[1 + INLINE] = slots;
            self.state
                .heap
                .put(K::Object, Payload::Words(&words), Some(own))
                .ok()?;
            Some(())
        }
    }

    #[inline(always)]
    fn aot_shape_add_eligible(&self) -> bool {
        #[cfg(debug_assertions)]
        if self.gc_stress {
            return false;
        }
        self.fuel_version() >= 7
            && !self.seeded(counts::Seed::ShapedKeys)
            && !self.seeded(counts::Seed::ShapedAddRewrite)
            && !self.seeded(counts::Seed::ReserveBeforeFit)
    }

    /// Resolves `(own_id, opt_proto)` for `K::Object` or `K::Instance`.
    #[inline(always)]
    pub(super) fn aot_own_and_proto(&self, receiver: V) -> Option<(u32, Option<V>)> {
        if let Some(id) = receiver.handle_id(K::Object) {
            Some((id, None))
        } else if let Some(id) = receiver.handle_id(K::Instance) {
            let ie = self.state.heap.entry_for(id, K::Instance)?;
            let ib = self.state.heap.entry_bytes(ie).ok()?;
            let own_v = heap::word_at(ib, 0).ok()?;
            let oid = own_v.handle_id(K::Object)?;
            let proto = heap::word_at(ib, 1).ok()?;
            Some((oid, Some(proto)))
        } else {
            None
        }
    }

    #[inline(always)]
    pub(super) fn aot_actual_proto(
        &self,
        receiver: V,
        opt_proto: Option<V>,
        oe_has_attrs: bool,
    ) -> V {
        match opt_proto {
            Some(p) => p,
            None if !oe_has_attrs => {
                if receiver == self.state.object_proto {
                    V::NULL
                } else {
                    self.state.object_proto
                }
            }
            None => object::proto_for(&self.state.attributes, self.state.object_proto, receiver),
        }
    }

    /// Sentinel `(shape_word, proto_tag)` for built-in receiver kinds with no
    /// own attributes (`K::Array`, `K::Map`, `K::Generator`, `K::Iterator`).
    #[inline(always)]
    fn aot_builtin_proto_tag(&self, receiver: V) -> Option<(V, V)> {
        if let Some(id) = receiver.handle_id(K::Array) {
            let e = self.state.heap.entry_for(id, K::Array)?;
            if !e.has_attrs {
                return Some((V::int(-1), V::int(-1)));
            }
        } else if let Some(id) = receiver.handle_id(K::Map) {
            let e = self.state.heap.entry_for(id, K::Map)?;
            if !e.has_attrs {
                return Some((V::int(-2), V::int(-2)));
            }
        } else if let Some(id) = receiver.handle_id(K::Generator) {
            let e = self.state.heap.entry_for(id, K::Generator)?;
            if !e.has_attrs {
                let b = self.state.heap.entry_bytes(e).ok()?;
                return Some((V::int(-3), heap::word_at(b, 2).ok()?));
            }
        } else if let Some(id) = receiver.handle_id(K::Iterator) {
            let e = self.state.heap.entry_for(id, K::Iterator)?;
            if !e.has_attrs {
                let b = self.state.heap.entry_bytes(e).ok()?;
                return Some((V::int(-4), heap::word_at(b, 1).ok()?));
            }
        }
        None
    }

    fn aot_watch_proto(&mut self, proto: V) {
        if let Ok(own) = self.own_object(proto) {
            if !self.aot.watched_protos.contains(&own) {
                self.aot.watched_protos.push(own);
            }
        }
    }

    /// Walks an ordinary prototype chain from `cur` to `V::NULL`, ensuring
    /// every object on the chain will bump `self.feedback.epoch` on mutation.
    fn aot_watch_proto_chain(&mut self, mut cur: V) -> bool {
        let mut steps = 0usize;
        while cur != V::NULL {
            if steps >= 16 {
                return false;
            }
            steps += 1;
            let Some((kind, _)) = cur.reference() else {
                return false;
            };
            if !matches!(kind, K::Object | K::Instance) {
                return false;
            }
            let Ok(own) = self.own_object(cur) else {
                return false;
            };
            if own != self.state.object_proto && !self.has_cell(own) {
                self.aot_watch_proto(own);
            }
            let Ok(next) = self.resolved_proto(cur) else {
                return false;
            };
            if self.proto_of(cur).ok() != Some(next) {
                return false;
            }
            cur = next;
        }
        true
    }

    // -----------------------------------------------------------------------
    // Inline-cached property reads (GetProp, including .length & DICTIONARY protos)
    // -----------------------------------------------------------------------

    /// Fast path for `GetProp` when the static property name is `"length"`:
    /// handles `K::Array` and `K::String` directly before falling through to shaped IC.
    #[inline(always)]
    pub fn aot_get_prop_len_fast(&mut self, receiver: V, global_site: usize) -> Option<(V, u64)> {
        if let Some(id) = receiver.handle_id(K::Array) {
            let e = self.state.heap.entry_for(id, K::Array)?;
            if !e.has_attrs && e.elements != ElementKind::Dictionary {
                let bytes = self.state.heap.entry_bytes(e).ok()?;
                return Some((V::number((bytes.len() / 8) as f64), 0));
            }
            return None;
        }
        if receiver.handle_id(K::String).is_some() {
            if let Ok((_, idx)) = self.str_parts(receiver) {
                return Some((V::number(idx.len as f64), 0));
            }
            return None;
        }
        self.aot_get_prop_fast(receiver, global_site)
    }

    /// Non-allocating, non-rooting `GetProp` inline-cache fast path.
    /// Caches inherited values directly (including from `DICTIONARY` prototypes!).
    #[inline(always)]
    pub fn aot_get_prop_fast(&mut self, receiver: V, global_site: usize) -> Option<(V, u64)> {
        let site = self.aot.sites.get(global_site)?;
        if site.mega || site.len == 0 {
            return None;
        }
        let Some((own, opt_proto)) = self.aot_own_and_proto(receiver) else {
            let (sentinel_shape, proto_tag) = self.aot_builtin_proto_tag(receiver)?;
            let gen = self.feedback.shapes_generation;
            let str_gen = self.string_generation;
            let epoch = self.feedback.epoch;
            let len = site.len as usize;
            for i in 0..len {
                let s = &site.entries[i];
                if s.shape_word == sentinel_shape
                    && s.shapes_generation == gen
                    && s.str_gen == str_gen
                    && s.prototype == Some((proto_tag, epoch))
                {
                    self.feedback.stats.shape_comparisons += i as u64 + 1;
                    if len == 1 {
                        self.feedback.stats.monomorphic_hits += 1;
                    } else {
                        self.feedback.stats.polymorphic_hits += 1;
                    }
                    #[cfg(debug_assertions)]
                    counts::bump(&self.state.counts.inline_reads, 1);
                    return Some((s.cached_val, s.fuel));
                }
            }
            return None;
        };
        let heap = &self.state.heap;
        let oe = heap.entry_for(own, K::Object)?;
        let own_bytes = heap.entry_bytes(oe).ok()?;
        let shape_word = heap::word_at(own_bytes, 0).ok()?;
        let gen = self.feedback.shapes_generation;
        let len = site.len as usize;
        let mut found_idx = None;
        let mut cached_proto: Option<V> = None;
        for i in 0..len {
            let s = &site.entries[i];
            if s.shape_word == shape_word && s.shapes_generation == gen {
                if let Some((expected_proto, expected_epoch)) = s.prototype {
                    if expected_epoch != self.feedback.epoch
                        || s.str_gen != self.string_generation
                        || !self.state.views.is_empty()
                    {
                        continue;
                    }
                    let actual_proto = *cached_proto.get_or_insert_with(|| {
                        self.aot_actual_proto(receiver, opt_proto, oe.has_attrs)
                    });
                    if actual_proto != expected_proto {
                        continue;
                    }
                }
                found_idx = Some(i);
                break;
            }
        }
        let pos = found_idx?;
        let slot = site.entries[pos];
        if slot.prototype.is_some() {
            self.feedback.stats.shape_comparisons += pos as u64 + 1;
            if len == 1 {
                self.feedback.stats.monomorphic_hits += 1;
            } else {
                self.feedback.stats.polymorphic_hits += 1;
            }
            #[cfg(debug_assertions)]
            counts::bump(&self.state.counts.inline_reads, 1);
            return Some((slot.cached_val, slot.fuel));
        }
        let index = slot.offset / 2;
        let value = if index <= INLINE {
            heap::word_at(own_bytes, index).ok()?
        } else {
            let overflow = heap::word_at(own_bytes, INLINE + 1).ok()?;
            let oid = overflow.handle_id(K::Slots)?;
            let se = heap.entry_for(oid, K::Slots)?;
            let sb = heap.entry_bytes(se).ok()?;
            heap::word_at(sb, index - INLINE - 1).ok()?
        };
        if value.handle_id(K::Getter).is_some() {
            return None;
        }
        if value == V::UNDEFINED
            && !self.state.views.is_empty()
            && self.state.views.contains_key(&own)
        {
            return None;
        }
        self.feedback.stats.shape_comparisons += pos as u64 + 1;
        if len == 1 {
            self.feedback.stats.monomorphic_hits += 1;
        } else {
            self.feedback.stats.polymorphic_hits += 1;
        }
        #[cfg(debug_assertions)]
        counts::bump(&self.state.counts.inline_reads, 1);
        Some((value, slot.fuel))
    }

    #[cold]
    pub fn aot_get_prop_slow(
        &mut self,
        obj: V,
        key: u32,
        local_site: u32,
        global_site: usize,
        host: &mut dyn Host,
    ) -> AotResult {
        use internal_methods::Lookup;
        let scratch = self.roots.len();
        let program = self.program()?;
        let verify::Literal::String(name) = &program.constants[key as usize] else {
            return Err(type_error().into());
        };
        let named = matches!(obj.reference(), Some((K::Object | K::Instance, _)));
        let gen_before = self.string_generation;
        let before = self.state.fuel;
        let slot = if named {
            self.named_slot(obj, key, local_site, true)?
        } else {
            None
        };
        let res = (|| -> AotResult {
            let found = match slot {
                Some((_, ic::ABSENT)) => {
                    if self.string_generation == gen_before && self.state.views.is_empty() {
                        if let Ok(own) = self.own_object(obj) {
                            if let Ok(sh) = self.object_shape(own) {
                                if sh != DICTIONARY {
                                    if let Ok(proto) = self.proto_of(obj) {
                                        if self.resolved_proto(obj).ok() == Some(proto)
                                            && self.aot_watch_proto_chain(proto)
                                        {
                                            self.aot_remember_slot(
                                                global_site,
                                                AotSlot {
                                                    shape_word: V::number(f64::from(sh.0)),
                                                    shapes_generation: self
                                                        .feedback
                                                        .shapes_generation,
                                                    str_gen: self.string_generation,
                                                    offset: ic::ABSENT,
                                                    prototype: Some((proto, self.feedback.epoch)),
                                                    cached_val: V::UNDEFINED,
                                                    next_shape: V::UNDEFINED,
                                                    field_count: 0,
                                                    fuel: self.state.fuel - before,
                                                },
                                            );
                                        }
                                    }
                                }
                            }
                        }
                    }
                    Lookup::Ordinary(None)
                }
                Some((owner, offset)) => {
                    let fuel = self.state.fuel - before;
                    let val = self.slot_value(owner, offset)?;
                    if self.string_generation == gen_before && val.handle_id(K::Getter).is_none() {
                        if let Ok(own) = self.own_object(obj) {
                            if let Ok(sh) = self.object_shape(own) {
                                if sh != DICTIONARY {
                                    if owner == own {
                                        self.aot_remember_slot(
                                            global_site,
                                            AotSlot {
                                                shape_word: V::number(f64::from(sh.0)),
                                                shapes_generation: self.feedback.shapes_generation,
                                                str_gen: self.string_generation,
                                                offset,
                                                prototype: None,
                                                cached_val: V::UNDEFINED,
                                                next_shape: V::UNDEFINED,
                                                field_count: 0,
                                                fuel,
                                            },
                                        );
                                    } else if let Ok(proto) = self.proto_of(obj) {
                                        // Caches BOTH shaped and DICTIONARY prototype values directly!
                                        if self.state.views.is_empty()
                                            && self.resolved_proto(obj).ok() == Some(proto)
                                            && self.aot_watch_proto_chain(proto)
                                        {
                                            self.aot_remember_slot(
                                                global_site,
                                                AotSlot {
                                                    shape_word: V::number(f64::from(sh.0)),
                                                    shapes_generation: self
                                                        .feedback
                                                        .shapes_generation,
                                                    str_gen: self.string_generation,
                                                    offset,
                                                    prototype: Some((proto, self.feedback.epoch)),
                                                    cached_val: val,
                                                    next_shape: V::UNDEFINED,
                                                    field_count: 0,
                                                    fuel,
                                                },
                                            );
                                        }
                                    }
                                }
                            }
                        }
                    }
                    Lookup::Ordinary(Some(val))
                }
                None => {
                    let (found, guarded) = if named {
                        self.lookup_walk::<true>(obj, Key::Name(name))?
                    } else {
                        self.lookup_walk::<false>(obj, Key::Name(name))?
                    };
                    if guarded && matches!(found, Lookup::Ordinary(None)) {
                        let fuel = self.state.fuel - before;
                        self.remember_absent(obj, key, local_site, fuel)?;
                    }
                    if named
                        && self.string_generation == gen_before
                        && self.state.views.is_empty()
                        && self.aot.sites.get(global_site).is_some_and(|s| !s.mega)
                    {
                        if let Lookup::Ordinary(opt_val) = found {
                            if opt_val.is_none_or(|v| v.handle_id(K::Getter).is_none()) {
                                let fuel = self.state.fuel - before;
                                if let Ok(own) = self.own_object(obj) {
                                    if let Ok(sh) = self.object_shape(own) {
                                        let not_own = opt_val.is_none()
                                            || self
                                                .property(own, Key::Name(name))
                                                .ok()
                                                .flatten()
                                                .is_none();
                                        if sh != DICTIONARY && not_own {
                                            if let Ok(proto) = self.proto_of(obj) {
                                                if self.resolved_proto(obj).ok() == Some(proto)
                                                    && self.aot_watch_proto_chain(proto)
                                                {
                                                    self.aot_remember_slot(
                                                        global_site,
                                                        AotSlot {
                                                            shape_word: V::number(f64::from(sh.0)),
                                                            shapes_generation: self
                                                                .feedback
                                                                .shapes_generation,
                                                            str_gen: self.string_generation,
                                                            offset: ic::ABSENT,
                                                            prototype: Some((
                                                                proto,
                                                                self.feedback.epoch,
                                                            )),
                                                            cached_val: opt_val
                                                                .unwrap_or(V::UNDEFINED),
                                                            next_shape: V::UNDEFINED,
                                                            field_count: 0,
                                                            fuel,
                                                        },
                                                    );
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    } else if !named
                        && self.string_generation == gen_before
                        && self.state.views.is_empty()
                    {
                        if let Lookup::Ordinary(Some(val)) = found {
                            let not_special = name != b"length"
                                && name != b"size"
                                && !name.first().is_some_and(u8::is_ascii_digit);
                            if not_special && val.handle_id(K::Getter).is_none() {
                                if let Some((sentinel_shape, proto_tag)) =
                                    self.aot_builtin_proto_tag(obj)
                                {
                                    if let Ok(proto) = self.resolved_proto(obj) {
                                        if proto != V::NULL {
                                            let fuel = self.state.fuel - before;
                                            // Watch every prototype in the chain for mutation.
                                            let mut cur = proto;
                                            let mut ok = true;
                                            for _ in 0..8 {
                                                if cur == V::NULL {
                                                    break;
                                                }
                                                if cur.handle_id(K::Proxy).is_some() {
                                                    ok = false;
                                                    break;
                                                }
                                                self.aot_watch_proto(cur);
                                                cur = self.resolved_proto(cur).unwrap_or(V::NULL);
                                            }
                                            if ok && cur == V::NULL {
                                                self.aot_remember_slot(
                                                    global_site,
                                                    AotSlot {
                                                        shape_word: sentinel_shape,
                                                        shapes_generation: self
                                                            .feedback
                                                            .shapes_generation,
                                                        str_gen: self.string_generation,
                                                        offset: 0,
                                                        prototype: Some((
                                                            proto_tag,
                                                            self.feedback.epoch,
                                                        )),
                                                        cached_val: val,
                                                        next_shape: V::UNDEFINED,
                                                        field_count: 0,
                                                        fuel,
                                                    },
                                                );
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                    found
                }
            };
            let v = match found {
                Lookup::Ordinary(value) => value.unwrap_or(V::UNDEFINED),
                Lookup::Namespace(namespace) => self
                    .namespace_get(namespace, Key::Name(name))?
                    .unwrap_or(V::UNDEFINED),
                Lookup::Exotic(proxy) => {
                    let kv = self.key_value(Key::Name(name))?;
                    return Ok(self.proxy_get(proxy, kv, obj, host)?);
                }
            };
            if self.kind_matches(v, K::Getter) {
                let (getter, _) = self.accessors(v)?;
                if getter == V::UNDEFINED {
                    Ok(V::UNDEFINED)
                } else {
                    self.aot_call_method(getter, obj, &[], host)
                }
            } else {
                Ok(v)
            }
        })();
        self.roots.truncate(scratch);
        res
    }

    // -----------------------------------------------------------------------
    // Inline-cached property writes (SetProp: overwrite + shape-transition add!)
    // -----------------------------------------------------------------------

    #[inline(always)]
    pub fn aot_set_prop_fast(&mut self, obj: V, val: V, global_site: usize) -> Option<u64> {
        let site = self.aot.sites.get(global_site)?;
        if site.mega || site.len == 0 {
            return None;
        }
        let (oid, opt_proto) = self.aot_own_and_proto(obj)?;
        let own = V::handle(K::Object, oid);
        if !self.state.views.is_empty() && self.state.views.contains_key(&oid) {
            return None;
        }
        let oe = self.state.heap.entry_for(oid, K::Object)?;
        if oe.has_attrs || own == self.state.object_proto {
            return None;
        }
        let own_bytes = self.state.heap.entry_bytes(oe).ok()?;
        let shape_word = heap::word_at(own_bytes, 0).ok()?;
        let gen = self.feedback.shapes_generation;
        let len = site.len as usize;
        let mut found = None;
        for i in 0..len {
            let s = &site.entries[i];
            if s.shape_word == shape_word && s.shapes_generation == gen {
                found = Some((i, *s));
                break;
            }
        }
        let (pos, slot) = found?;
        if slot.next_shape != V::UNDEFINED {
            if !self.aot_shape_add_eligible() {
                return None;
            }
            let (expected_proto, expected_epoch) = slot.prototype?;
            if expected_epoch != self.feedback.epoch || slot.str_gen != self.string_generation {
                return None;
            }
            let actual_proto = self.aot_actual_proto(obj, opt_proto, false);
            if actual_proto != expected_proto {
                return None;
            }
            self.aot_apply_shape_add(own, slot.next_shape, slot.field_count as usize, val)?;
            self.feedback.stats.shape_comparisons += pos as u64 + 1;
            if len == 1 {
                self.feedback.stats.monomorphic_hits += 1;
            } else {
                self.feedback.stats.polymorphic_hits += 1;
            }
            return Some(slot.fuel);
        }
        if slot.prototype.is_some() {
            return None;
        }
        let index = slot.offset / 2;
        if index <= INLINE {
            let cur = heap::word_at(own_bytes, index).ok()?;
            if cur.handle_id(K::Getter).is_some() {
                return None;
            }
            self.feedback.stats.shape_comparisons += pos as u64 + 1;
            if len == 1 {
                self.feedback.stats.monomorphic_hits += 1;
            } else {
                self.feedback.stats.polymorphic_hits += 1;
            }
            self.state.heap.set_word(own, index, val).ok()?;
            return Some(slot.fuel);
        }
        let overflow = heap::word_at(own_bytes, INLINE + 1).ok()?;
        let sid = overflow.handle_id(K::Slots)?;
        let se = self.state.heap.entry_for(sid, K::Slots)?;
        let sb = self.state.heap.entry_bytes(se).ok()?;
        let cur = heap::word_at(sb, index - INLINE - 1).ok()?;
        if cur.handle_id(K::Getter).is_some() {
            return None;
        }
        self.feedback.stats.shape_comparisons += pos as u64 + 1;
        if len == 1 {
            self.feedback.stats.monomorphic_hits += 1;
        } else {
            self.feedback.stats.polymorphic_hits += 1;
        }
        self.state
            .heap
            .set_word(overflow, index - INLINE - 1, val)
            .ok()?;
        Some(slot.fuel)
    }

    #[cold]
    pub fn aot_set_prop_slow(
        &mut self,
        obj: V,
        key: u32,
        value: V,
        local_site: u32,
        global_site: usize,
        host: &mut dyn Host,
    ) -> AotResult {
        let scratch = self.roots.len();
        let program = self.program()?;
        let verify::Literal::String(name) = &program.constants[key as usize] else {
            return Err(type_error().into());
        };
        let res = (|| -> AotResult {
            if self.kind_matches(obj, K::Array) && name == b"length" {
                let len = self.to_number(value, host)?;
                self.resize_array(
                    obj,
                    Self::index(V::number(len)).ok_or_else(core_builtin::range)?,
                )?;
                return Ok(V::UNDEFINED);
            }
            let gen_before = self.string_generation;
            let before = self.state.fuel;
            let pre_add = if matches!(obj.reference(), Some((K::Object | K::Instance, _))) {
                self.own_object(obj).ok().and_then(|o| {
                    let oid = o.handle_id(K::Object)?;
                    if o == self.state.object_proto
                        || self.state.heap.entry_has_attrs(oid)
                        || (!self.state.views.is_empty() && self.state.views.contains_key(&oid))
                    {
                        return None;
                    }
                    let sh = self.object_shape(o).ok()?;
                    if sh == DICTIONARY {
                        return None;
                    }
                    let count = self.state.shapes.count(sh)?;
                    let proto = self.proto_of(obj).ok()?;
                    Some((o, sh, count, proto))
                })
            } else {
                None
            };
            let slot = if matches!(obj.reference(), Some((K::Object | K::Instance, _))) {
                self.named_slot(obj, key, local_site, false)?
            } else {
                None
            };
            if let Some((own, offset)) = slot {
                let current = self.slot_value(own, offset)?;
                if self.kind_matches(current, K::Getter) {
                    let setter = self.setter(current)?;
                    self.aot_call_method(setter, obj, &[value], host)?;
                    return Ok(V::UNDEFINED);
                }
                let fuel = self.state.fuel - before;
                self.writable(own, Some(offset))?;
                self.changed(own);
                self.put_slot(own, offset, value)?;
                if self.string_generation == gen_before {
                    if let Ok(sh) = self.object_shape(own) {
                        if sh != DICTIONARY
                            && own != self.state.object_proto
                            && own
                                .handle_id(K::Object)
                                .is_some_and(|id| !self.state.heap.entry_has_attrs(id))
                        {
                            self.aot_remember_slot(
                                global_site,
                                AotSlot {
                                    shape_word: V::number(f64::from(sh.0)),
                                    shapes_generation: self.feedback.shapes_generation,
                                    str_gen: self.string_generation,
                                    offset,
                                    prototype: None,
                                    cached_val: V::UNDEFINED,
                                    next_shape: V::UNDEFINED,
                                    field_count: 0,
                                    fuel,
                                },
                            );
                        }
                    }
                }
            } else {
                let k = self.constant_string(key as usize, name)?;
                self.root(k)?;
                if let Some(setter) = self.prepare_assignment_aot(obj, k, value, host)? {
                    self.aot_call_method(setter, obj, &[value], host)?;
                } else if let Some((own, parent_sh, count, proto)) = pre_add {
                    if self.string_generation == gen_before {
                        if let Ok(next_sh) = self.object_shape(own) {
                            if next_sh != DICTIONARY
                                && next_sh != parent_sh
                                && self.prototype_epoch(proto).is_some()
                            {
                                let fuel = self.state.fuel - before;
                                self.aot_remember_slot(
                                    global_site,
                                    AotSlot {
                                        shape_word: V::number(f64::from(parent_sh.0)),
                                        shapes_generation: self.feedback.shapes_generation,
                                        str_gen: self.string_generation,
                                        offset: 0,
                                        prototype: Some((proto, self.feedback.epoch)),
                                        cached_val: V::UNDEFINED,
                                        next_shape: V::number(f64::from(next_sh.0)),
                                        field_count: count as u16,
                                        fuel,
                                    },
                                );
                            }
                        }
                    }
                }
            }
            Ok(V::UNDEFINED)
        })();
        self.roots.truncate(scratch);
        res
    }

    fn aot_remember_slot(&mut self, global_site: usize, slot: AotSlot) {
        let Some(site) = self.aot.sites.get_mut(global_site) else {
            return;
        };
        if site.mega {
            return;
        }
        let len = site.len as usize;
        for i in 0..len {
            if site.entries[i].shape_word == slot.shape_word
                && site.entries[i].prototype.map(|p| p.0) == slot.prototype.map(|p| p.0)
            {
                site.entries[i] = slot;
                return;
            }
        }
        if len < site.entries.len() {
            site.entries[len] = slot;
            site.len += 1;
        } else {
            site.mega = true;
        }
    }

    // -----------------------------------------------------------------------
    // Inline-cached element access (GetElem: packed array, own, inherited/DICT)
    // -----------------------------------------------------------------------

    #[inline(always)]
    pub fn aot_get_elem_fast(&mut self, obj: V, key: V, elem_site: usize) -> Option<(V, u64)> {
        if let Some(i) = Self::index(key) {
            if let Some(v) = self.state.heap.packed_array_element(obj, i) {
                return Some((v, 0));
            }
            return None;
        }
        let site = self.aot.elem_sites.get(elem_site)?;
        let (own, opt_proto) = self.aot_own_and_proto(obj)?;
        let heap = &self.state.heap;
        let oe = heap.entry_for(own, K::Object)?;
        let own_bytes = heap.entry_bytes(oe).ok()?;
        let shape_word = heap::word_at(own_bytes, 0).ok()?;
        let key_bits = key.bits();
        let str_gen = self.string_generation;
        let shapes_gen = self.feedback.shapes_generation;
        let len = site.len as usize;
        for s in &site.entries[..len] {
            if s.shape_word == shape_word
                && s.key_bits == key_bits
                && s.str_gen == str_gen
                && s.shapes_gen == shapes_gen
            {
                if let Some((expected_proto, expected_epoch, cached_val)) = s.inherited {
                    if expected_epoch != self.feedback.epoch {
                        return None;
                    }
                    let actual_proto = self.aot_actual_proto(obj, opt_proto, oe.has_attrs);
                    if actual_proto != expected_proto {
                        return None;
                    }
                    #[cfg(debug_assertions)]
                    counts::bump(&self.state.counts.inline_reads, 1);
                    return Some((cached_val, s.fuel));
                }
                let index = s.offset / 2;
                let value = if index <= INLINE {
                    heap::word_at(own_bytes, index).ok()?
                } else {
                    let overflow = heap::word_at(own_bytes, INLINE + 1).ok()?;
                    let sid = overflow.handle_id(K::Slots)?;
                    let se = heap.entry_for(sid, K::Slots)?;
                    let sb = heap.entry_bytes(se).ok()?;
                    heap::word_at(sb, index - INLINE - 1).ok()?
                };
                if value.handle_id(K::Getter).is_some() {
                    return None;
                }
                if value == V::UNDEFINED
                    && !self.state.views.is_empty()
                    && self.state.views.contains_key(&own)
                {
                    return None;
                }
                #[cfg(debug_assertions)]
                counts::bump(&self.state.counts.inline_reads, 1);
                return Some((value, s.fuel));
            }
        }
        None
    }

    #[cold]
    pub fn aot_get_elem_slow(
        &mut self,
        obj: V,
        raw: V,
        elem_site: usize,
        host: &mut dyn Host,
    ) -> AotResult {
        use internal_methods::Lookup;
        let scratch = self.roots.len();
        let res = (|| -> AotResult {
            let is_str_or_sym = matches!(raw.reference(), Some((K::String | K::Symbol, _)));
            let is_shaped_recv = matches!(obj.reference(), Some((K::Object | K::Instance, _)));
            let gen_before = self.string_generation;
            let before = self.state.fuel;
            let k = if raw.as_number().is_some()
                && matches!(obj.reference(), Some((K::Array | K::TypedArray, _)))
            {
                Key::Word(raw)
            } else {
                Key::Word(self.to_property_key(raw, host)?)
            };
            let (found, _) = self.lookup_walk::<false>(obj, k)?;
            let fuel = self.state.fuel - before;
            let v = match found {
                Lookup::Ordinary(value) => {
                    if is_str_or_sym && is_shaped_recv && self.string_generation == gen_before {
                        let non_getter = value.is_none_or(|v| v.handle_id(K::Getter).is_none());
                        if non_getter {
                            if let Ok(own) = self.own_object(obj) {
                                if let Ok(sh) = self.object_shape(own) {
                                    if sh != DICTIONARY {
                                        let off = if raw.handle_id(K::String).is_some() {
                                            self.state
                                                .heap
                                                .record_bytes(raw, K::String)
                                                .ok()
                                                .and_then(|b| self.state.shapes.slot(sh, b))
                                        } else {
                                            self.state
                                                .shapes
                                                .find_slot(sh, |cand| {
                                                    Ok(*cand == shape::ShapeKey::Symbol(raw.bits()))
                                                })
                                                .ok()
                                                .flatten()
                                        };
                                        if let Some(offset) = off {
                                            self.aot_remember_elem(
                                                elem_site,
                                                AotElemSlot {
                                                    shape_word: V::number(f64::from(sh.0)),
                                                    key_bits: raw.bits(),
                                                    str_gen: self.string_generation,
                                                    shapes_gen: self.feedback.shapes_generation,
                                                    offset,
                                                    inherited: None,
                                                    fuel,
                                                },
                                            );
                                        } else if let Ok(proto) = self.proto_of(obj) {
                                            if self.state.views.is_empty()
                                                && self.resolved_proto(obj).ok() == Some(proto)
                                                && self.aot_watch_proto_chain(proto)
                                            {
                                                self.aot_remember_elem(
                                                    elem_site,
                                                    AotElemSlot {
                                                        shape_word: V::number(f64::from(sh.0)),
                                                        key_bits: raw.bits(),
                                                        str_gen: self.string_generation,
                                                        shapes_gen: self.feedback.shapes_generation,
                                                        offset: 0,
                                                        inherited: Some((
                                                            proto,
                                                            self.feedback.epoch,
                                                            value.unwrap_or(V::UNDEFINED),
                                                        )),
                                                        fuel,
                                                    },
                                                );
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                    value.unwrap_or(V::UNDEFINED)
                }
                Lookup::Namespace(ns) => self.namespace_get(ns, k)?.unwrap_or(V::UNDEFINED),
                Lookup::Exotic(proxy) => {
                    let kv = self.key_value(k)?;
                    return Ok(self.proxy_get(proxy, kv, obj, host)?);
                }
            };
            if self.kind_matches(v, K::Getter) {
                let (getter, _) = self.accessors(v)?;
                if getter == V::UNDEFINED {
                    Ok(V::UNDEFINED)
                } else {
                    self.aot_call_method(getter, obj, &[], host)
                }
            } else {
                Ok(v)
            }
        })();
        self.roots.truncate(scratch);
        res
    }

    // -----------------------------------------------------------------------
    // Inline-cached element writes (SetElem: array + shaped overwrite + add!)
    // -----------------------------------------------------------------------

    #[inline(always)]
    pub fn aot_set_elem_fast(
        &mut self,
        set_elem_site: usize,
        obj: V,
        key: V,
        value: V,
    ) -> Option<u64> {
        if let Some(id) = obj.handle_id(K::Array) {
            let index = Self::index(key)?;
            let entry = self.state.heap.entry_for(id, K::Array)?;
            if entry.has_attrs || entry.elements == ElementKind::Dictionary {
                return None;
            }
            let bytes = self.state.heap.entry_bytes(entry).ok()?;
            let cur = heap::word_at(bytes, index).ok()?;
            if cur == V::HOLE {
                return None;
            }
            self.state.heap.set_word(obj, index, value).ok()?;
            return Some(0);
        }
        let site = self.aot.set_elem_sites.get(set_elem_site)?;
        let (oid, opt_proto) = self.aot_own_and_proto(obj)?;
        let own = V::handle(K::Object, oid);
        if own == self.state.object_proto
            || (!self.state.views.is_empty() && self.state.views.contains_key(&oid))
        {
            return None;
        }
        let oe = self.state.heap.entry_for(oid, K::Object)?;
        if oe.has_attrs {
            return None;
        }
        let own_bytes = self.state.heap.entry_bytes(oe).ok()?;
        let shape_word = heap::word_at(own_bytes, 0).ok()?;
        let key_bits = key.bits();
        let str_gen = self.string_generation;
        let shapes_gen = self.feedback.shapes_generation;
        let len = site.len as usize;
        let mut hit = None;
        for s in &site.entries[..len] {
            if s.shape_word == shape_word
                && s.key_bits == key_bits
                && s.str_gen == str_gen
                && s.shapes_gen == shapes_gen
            {
                hit = Some(*s);
                break;
            }
        }
        let slot = hit?;
        if slot.next_shape != V::UNDEFINED {
            if !self.aot_shape_add_eligible() || slot.proto_epoch != self.feedback.epoch {
                return None;
            }
            let actual_proto = self.aot_actual_proto(obj, opt_proto, false);
            if actual_proto != slot.expected_proto {
                return None;
            }
            self.aot_apply_shape_add(own, slot.next_shape, slot.field_count as usize, value)?;
            return Some(slot.fuel);
        }
        let index = slot.offset / 2;
        if index <= INLINE {
            let cur = heap::word_at(own_bytes, index).ok()?;
            if cur.handle_id(K::Getter).is_some() {
                return None;
            }
            self.state.heap.set_word(own, index, value).ok()?;
            return Some(slot.fuel);
        }
        let overflow = heap::word_at(own_bytes, INLINE + 1).ok()?;
        let sid = overflow.handle_id(K::Slots)?;
        let se = self.state.heap.entry_for(sid, K::Slots)?;
        let sb = self.state.heap.entry_bytes(se).ok()?;
        let cur = heap::word_at(sb, index - INLINE - 1).ok()?;
        if cur.handle_id(K::Getter).is_some() {
            return None;
        }
        self.state
            .heap
            .set_word(overflow, index - INLINE - 1, value)
            .ok()?;
        Some(slot.fuel)
    }

    #[cold]
    pub fn aot_set_elem_slow(
        &mut self,
        set_elem_site: usize,
        obj: V,
        raw_key: V,
        value: V,
        host: &mut dyn Host,
    ) -> AotResult {
        let scratch = self.roots.len();
        let res = (|| -> AotResult {
            let typed = self.kind_matches(obj, K::TypedArray);
            if typed {
                if let Some(index) = self.element_index(raw_key)? {
                    self.typed()?.write(self, obj, index, value, host)?;
                    return Ok(V::UNDEFINED);
                }
            }
            let is_str_or_sym = matches!(raw_key.reference(), Some((K::String | K::Symbol, _)));
            let gen_before = self.string_generation;
            let before = self.state.fuel;
            let pre =
                if is_str_or_sym && matches!(obj.reference(), Some((K::Object | K::Instance, _))) {
                    self.own_object(obj).ok().and_then(|o| {
                        let oid = o.handle_id(K::Object)?;
                        if o == self.state.object_proto
                            || self.state.heap.entry_has_attrs(oid)
                            || (!self.state.views.is_empty() && self.state.views.contains_key(&oid))
                        {
                            return None;
                        }
                        let sh = self.object_shape(o).ok()?;
                        if sh == DICTIONARY {
                            return None;
                        }
                        let count = self.state.shapes.count(sh)?;
                        let proto = self.proto_of(obj).ok()?;
                        Some((o, sh, count, proto))
                    })
                } else {
                    None
                };
            let key = self.to_property_key(raw_key, host)?;
            if typed {
                if let Some(index) = self.element_index(key)? {
                    self.typed()?.write(self, obj, index, value, host)?;
                    return Ok(V::UNDEFINED);
                }
            }
            if let Some(setter) = self.prepare_assignment_aot(obj, key, value, host)? {
                self.aot_call_method(setter, obj, &[value], host)?;
            } else if let Some((own, parent_sh, count, proto)) = pre {
                if self.string_generation == gen_before {
                    if let Ok(next_sh) = self.object_shape(own) {
                        if next_sh != DICTIONARY {
                            let fuel = self.state.fuel - before;
                            if next_sh != parent_sh && self.prototype_epoch(proto).is_some() {
                                self.aot_remember_set_elem(
                                    set_elem_site,
                                    AotSetElemSlot {
                                        shape_word: V::number(f64::from(parent_sh.0)),
                                        key_bits: raw_key.bits(),
                                        str_gen: self.string_generation,
                                        shapes_gen: self.feedback.shapes_generation,
                                        next_shape: V::number(f64::from(next_sh.0)),
                                        expected_proto: proto,
                                        proto_epoch: self.feedback.epoch,
                                        offset: 0,
                                        field_count: count as u16,
                                        fuel,
                                    },
                                );
                            } else if next_sh == parent_sh {
                                let off = if raw_key.handle_id(K::String).is_some() {
                                    self.state
                                        .heap
                                        .record_bytes(raw_key, K::String)
                                        .ok()
                                        .and_then(|b| self.state.shapes.slot(parent_sh, b))
                                } else {
                                    self.state
                                        .shapes
                                        .find_slot(parent_sh, |cand| {
                                            Ok(*cand == shape::ShapeKey::Symbol(raw_key.bits()))
                                        })
                                        .ok()
                                        .flatten()
                                };
                                if let Some(offset) = off {
                                    self.aot_remember_set_elem(
                                        set_elem_site,
                                        AotSetElemSlot {
                                            shape_word: V::number(f64::from(parent_sh.0)),
                                            key_bits: raw_key.bits(),
                                            str_gen: self.string_generation,
                                            shapes_gen: self.feedback.shapes_generation,
                                            next_shape: V::UNDEFINED,
                                            expected_proto: V::UNDEFINED,
                                            proto_epoch: 0,
                                            offset,
                                            field_count: 0,
                                            fuel,
                                        },
                                    );
                                }
                            }
                        }
                    }
                }
            }
            Ok(V::UNDEFINED)
        })();
        self.roots.truncate(scratch);
        res
    }

    // -----------------------------------------------------------------------
    // Inline-cached `\0publicField(obj, key, val)`
    // -----------------------------------------------------------------------

    #[inline(always)]
    pub fn aot_public_field_fast(
        &mut self,
        field_site: usize,
        obj: V,
        key: V,
        value: V,
    ) -> Option<u64> {
        if !self.aot_shape_add_eligible()
            || self.seeded(counts::Seed::FieldDefine)
            || self.seeded(counts::Seed::FieldLookup)
        {
            return None;
        }
        let site = self.aot.field_sites.get(field_site)?;
        let own = if obj.handle_id(K::Object).is_some() {
            obj
        } else if let Some(id) = obj.handle_id(K::Instance) {
            let ie = self.state.heap.entry_for(id, K::Instance)?;
            if ie.has_attrs {
                return None;
            }
            let ib = self.state.heap.entry_bytes(ie).ok()?;
            heap::word_at(ib, 0).ok()?
        } else {
            return None;
        };
        let oid = own.handle_id(K::Object)?;
        if own == self.state.object_proto
            || (!self.state.views.is_empty() && self.state.views.contains_key(&oid))
        {
            return None;
        }
        let oe = self.state.heap.entry_for(oid, K::Object)?;
        if oe.has_attrs {
            return None;
        }
        let own_bytes = self.state.heap.entry_bytes(oe).ok()?;
        let shape_word = heap::word_at(own_bytes, 0).ok()?;
        let key_bits = key.bits();
        let str_gen = self.string_generation;
        let shapes_gen = self.feedback.shapes_generation;
        let mut hit = None;
        for e in &site.entries {
            if e.parent_shape == shape_word
                && e.key_bits == key_bits
                && e.str_gen == str_gen
                && e.shapes_gen == shapes_gen
            {
                hit = Some(*e);
                break;
            }
        }
        let entry = hit?;
        self.aot_apply_shape_add(own, entry.next_shape, entry.field_count as usize, value)?;
        #[cfg(debug_assertions)]
        {
            if let Some(cid) = V::builtin("global", b"\0publicField").and_then(V::core_id) {
                *self
                    .state
                    .counts
                    .builtin_calls
                    .borrow_mut()
                    .entry(cid)
                    .or_default() += 1;
            }
            self.executed
                .insert(((Group::Global as u32) << 16) | Builtin::PublicField as u32);
            counts::bump(&self.state.counts.ordinary_fields, 1);
        }
        Some(entry.fuel)
    }

    #[cold]
    pub fn aot_public_field_slow(
        &mut self,
        field_site: usize,
        obj: V,
        key: V,
        value: V,
        host: &mut dyn Host,
    ) -> AotResult {
        #[cfg(debug_assertions)]
        {
            if let Some(cid) = V::builtin("global", b"\0publicField").and_then(V::core_id) {
                *self
                    .state
                    .counts
                    .builtin_calls
                    .borrow_mut()
                    .entry(cid)
                    .or_default() += 1;
            }
            self.executed
                .insert(((Group::Global as u32) << 16) | Builtin::PublicField as u32);
        }
        let gen_before = self.string_generation;
        let before = self.state.fuel;
        let pre = if matches!(key.reference(), Some((K::String | K::Symbol, _))) {
            let own = match obj.reference() {
                Some((K::Object, id)) if !self.state.heap.entry_has_attrs(id) => Some(obj),
                Some((K::Instance, id)) if !self.state.heap.entry_has_attrs(id) => {
                    self.word(obj, K::Instance, 0).ok()
                }
                _ => None,
            };
            own.and_then(|o| {
                let id = o.handle_id(K::Object)?;
                if o == self.state.object_proto
                    || self.state.heap.entry_has_attrs(id)
                    || (!self.state.views.is_empty() && self.state.views.contains_key(&id))
                {
                    return None;
                }
                let sh = self.object_shape(o).ok()?;
                if sh == DICTIONARY {
                    return None;
                }
                let count = self.state.shapes.count(sh)?;
                Some((o, sh, count))
            })
        } else {
            None
        };
        self.spend(3)?;
        let scratch = self.roots.len();
        let res = self.class_operation(Builtin::PublicField, &[obj, key, value], host);
        self.roots.truncate(scratch);
        let out = res?;
        if let Some((own, parent_sh, count)) = pre {
            if self.string_generation == gen_before {
                if let Ok(next_sh) = self.object_shape(own) {
                    if next_sh != DICTIONARY && next_sh != parent_sh {
                        let fuel = self.state.fuel - before;
                        if let Some(site) = self.aot.field_sites.get_mut(field_site) {
                            let slot = (site.next & 1) as usize;
                            site.entries[slot] = AotFieldEntry {
                                parent_shape: V::number(f64::from(parent_sh.0)),
                                key_bits: key.bits(),
                                str_gen: self.string_generation,
                                shapes_gen: self.feedback.shapes_generation,
                                next_shape: V::number(f64::from(next_sh.0)),
                                field_count: count as u16,
                                fuel,
                            };
                            site.next = site.next.wrapping_add(1);
                        }
                    }
                }
            }
        }
        Ok(out)
    }

    fn aot_remember_elem(&mut self, elem_site: usize, entry: AotElemSlot) {
        let Some(site) = self.aot.elem_sites.get_mut(elem_site) else {
            return;
        };
        let len = site.len as usize;
        for s in &mut site.entries[..len] {
            if s.shape_word == entry.shape_word && s.key_bits == entry.key_bits {
                *s = entry;
                return;
            }
        }
        if len < site.entries.len() {
            site.entries[len] = entry;
            site.len += 1;
        } else {
            let slot = (site.next & 15) as usize;
            site.entries[slot] = entry;
            site.next = site.next.wrapping_add(1);
        }
    }

    fn aot_remember_set_elem(&mut self, set_elem_site: usize, entry: AotSetElemSlot) {
        let Some(site) = self.aot.set_elem_sites.get_mut(set_elem_site) else {
            return;
        };
        let len = site.len as usize;
        for s in &mut site.entries[..len] {
            if s.shape_word == entry.shape_word && s.key_bits == entry.key_bits {
                *s = entry;
                return;
            }
        }
        if len < site.entries.len() {
            site.entries[len] = entry;
            site.len += 1;
        } else {
            let slot = (site.next & 15) as usize;
            site.entries[slot] = entry;
            site.next = site.next.wrapping_add(1);
        }
    }
}
