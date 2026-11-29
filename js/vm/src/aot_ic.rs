//! Inline-cached property, element, and public-field helpers for AOT-compiled Rust.
use super::*;
use aot::{AotElemSlot, AotFieldEntry, AotResult, AotSlot};
#[cfg(debug_assertions)]
use exact_js_builtins_core::Group;
use exact_js_builtins_core::Operation as Builtin;
use heap::{type_error, Payload};
use seam::Key;
use shape::{DICTIONARY, INLINE};

impl Realm {
    // -----------------------------------------------------------------------
    // Inline-cached property access (GetProp / SetProp)
    // -----------------------------------------------------------------------

    /// Non-allocating, non-rooting `GetProp` inline-cache fast path.
    /// Returns `Some((value, extra_fuel))` on hit (caller batches `extra_fuel`).
    #[inline(always)]
    pub fn aot_get_prop_fast(&mut self, receiver: V, global_site: usize) -> Option<(V, u64)> {
        let site = self.aot.sites.get(global_site)?;
        if site.mega || site.len == 0 {
            return None;
        }
        let heap = &self.state.heap;
        let (own, opt_proto) = if let Some(id) = receiver.handle_id(K::Object) {
            (id, None)
        } else if let Some(id) = receiver.handle_id(K::Instance) {
            let ie = heap.entry_for(id, K::Instance)?;
            let ib = heap.entry_bytes(ie).ok()?;
            let own_v = heap::word_at(ib, 0).ok()?;
            let oid = own_v.handle_id(K::Object)?;
            let proto = heap::word_at(ib, 1).ok()?;
            (oid, Some(proto))
        } else {
            return None;
        };
        let oe = heap.entry_for(own, K::Object)?;
        let own_bytes = heap.entry_bytes(oe).ok()?;
        let shape_word = heap::word_at(own_bytes, 0).ok()?;
        let gen = self.feedback.shapes_generation;
        let len = site.len as usize;
        let mut found_idx = None;
        for i in 0..len {
            let s = &site.entries[i];
            if s.shape_word == shape_word && s.shapes_generation == gen {
                found_idx = Some(i);
                break;
            }
        }
        let pos = found_idx?;
        let slot = site.entries[pos];
        if slot.offset == ic::ABSENT {
            let (expected_proto, _, epoch) = slot.prototype?;
            if (epoch >> 32) as u32 != self.feedback.epoch {
                return None;
            }
            let actual_proto = match opt_proto {
                Some(p) => p,
                None if !oe.has_attrs => {
                    if receiver == self.state.object_proto {
                        V::NULL
                    } else {
                        self.state.object_proto
                    }
                }
                None => {
                    object::proto_for(&self.state.attributes, self.state.object_proto, receiver)
                }
            };
            if actual_proto != expected_proto {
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
            return Some((V::UNDEFINED, slot.fuel));
        }
        let bytes = if let Some((expected_proto, owner, epoch)) = slot.prototype {
            if (epoch >> 32) as u32 != self.feedback.epoch {
                return None;
            }
            let actual_proto = match opt_proto {
                Some(p) => p,
                None if !oe.has_attrs => {
                    if receiver == self.state.object_proto {
                        V::NULL
                    } else {
                        self.state.object_proto
                    }
                }
                None => {
                    object::proto_for(&self.state.attributes, self.state.object_proto, receiver)
                }
            };
            if actual_proto != expected_proto {
                return None;
            }
            let oid = owner.handle_id(K::Object)?;
            let e = heap.entry_for(oid, K::Object)?;
            heap.entry_bytes(e).ok()?
        } else {
            own_bytes
        };
        let index = slot.offset / 2;
        let value = if index <= INLINE {
            heap::word_at(bytes, index).ok()?
        } else {
            let overflow = heap::word_at(bytes, INLINE + 1).ok()?;
            let oid = overflow.handle_id(K::Slots)?;
            let se = heap.entry_for(oid, K::Slots)?;
            let sb = heap.entry_bytes(se).ok()?;
            heap::word_at(sb, index - INLINE - 1).ok()?
        };
        if value.handle_id(K::Getter).is_some() {
            return None;
        }
        if value == V::UNDEFINED && !self.state.views.is_empty() {
            let check_id = if let Some((_, owner, _)) = slot.prototype {
                owner.reference().map(|(_, id)| id)
            } else {
                Some(own)
            };
            if check_id.is_some_and(|id| self.state.views.contains_key(&id)) {
                return None;
            }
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
                    if self.string_generation == gen_before {
                        if let Ok(own) = self.own_object(obj) {
                            if let Ok(sh) = self.object_shape(own) {
                                if sh != DICTIONARY {
                                    if let Ok(proto) = self.proto_of(obj) {
                                        if let Some(ep) = self.prototype_epoch(proto) {
                                            self.aot_remember_slot(
                                                global_site,
                                                AotSlot {
                                                    shape_word: V::number(f64::from(sh.0)),
                                                    shapes_generation: self
                                                        .feedback
                                                        .shapes_generation,
                                                    offset: ic::ABSENT,
                                                    prototype: Some((proto, V::NULL, ep)),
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
                    if self.string_generation == gen_before {
                        if let Ok(own) = self.own_object(obj) {
                            if let Ok(sh) = self.object_shape(own) {
                                if sh != DICTIONARY {
                                    let proto_info = if owner == own {
                                        Some(None)
                                    } else if let Ok(proto) = self.proto_of(obj) {
                                        self.prototype_epoch(proto)
                                            .map(|ep| Some((proto, owner, ep)))
                                    } else {
                                        None
                                    };
                                    if let Some(prototype) = proto_info {
                                        let owner_shaped = owner == own
                                            || self
                                                .object_shape(owner)
                                                .is_ok_and(|os| os != DICTIONARY);
                                        if owner_shaped {
                                            self.aot_remember_slot(
                                                global_site,
                                                AotSlot {
                                                    shape_word: V::number(f64::from(sh.0)),
                                                    shapes_generation: self
                                                        .feedback
                                                        .shapes_generation,
                                                    offset,
                                                    prototype,
                                                    fuel: self.state.fuel - before,
                                                },
                                            );
                                        }
                                    }
                                }
                            }
                        }
                    }
                    Lookup::Ordinary(Some(self.slot_value(owner, offset)?))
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
                        if self.string_generation == gen_before {
                            if let Ok(own) = self.own_object(obj) {
                                if let Ok(sh) = self.object_shape(own) {
                                    if sh != DICTIONARY {
                                        if let Ok(proto) = self.proto_of(obj) {
                                            if let Some(ep) = self.prototype_epoch(proto) {
                                                self.aot_remember_slot(
                                                    global_site,
                                                    AotSlot {
                                                        shape_word: V::number(f64::from(sh.0)),
                                                        shapes_generation: self
                                                            .feedback
                                                            .shapes_generation,
                                                        offset: ic::ABSENT,
                                                        prototype: Some((proto, V::NULL, ep)),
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

    /// Non-allocating, non-rooting `SetProp` inline-cache fast path.
    /// Uses `oe.has_attrs` directly (no `BTreeMap` probe, no `attrs_epoch` churn).
    /// Returns `Some(extra_fuel)` on hit.
    #[inline(always)]
    pub fn aot_set_prop_fast(&mut self, obj: V, val: V, global_site: usize) -> Option<u64> {
        let site = self.aot.sites.get(global_site)?;
        if site.mega || site.len == 0 {
            return None;
        }
        let own = if obj.handle_id(K::Object).is_some() {
            obj
        } else if let Some(id) = obj.handle_id(K::Instance) {
            let ie = self.state.heap.entry_for(id, K::Instance)?;
            let ib = self.state.heap.entry_bytes(ie).ok()?;
            let own_v = heap::word_at(ib, 0).ok()?;
            if own_v.handle_id(K::Object).is_none() {
                return None;
            }
            own_v
        } else {
            return None;
        };
        let oid = own.handle_id(K::Object)?;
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
            if s.shape_word == shape_word && s.shapes_generation == gen && s.prototype.is_none() {
                found = Some((i, *s));
                break;
            }
        }
        let (pos, slot) = found?;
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
                                    offset,
                                    prototype: None,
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
            if site.entries[i].shape_word == slot.shape_word {
                site.entries[i] = slot;
                return;
            }
        }
        if len < 4 {
            site.entries[len] = slot;
            site.len += 1;
        } else {
            site.mega = true;
        }
    }

    // -----------------------------------------------------------------------
    // Inline-cached element access (GetElem / SetElem)
    // -----------------------------------------------------------------------

    /// Non-allocating, non-rooting `GetElem` fast path: packed array element OR
    /// 4-entry shaped-object `(shape, key_bits)` cache.
    #[inline(always)]
    pub fn aot_get_elem_fast(&mut self, obj: V, key: V, elem_site: usize) -> Option<(V, u64)> {
        if let Some(i) = Self::index(key) {
            if let Some(v) = self.state.heap.packed_array_element(obj, i) {
                return Some((v, 0));
            }
            return None;
        }
        let site = self.aot.elem_sites.get(elem_site)?;
        let heap = &self.state.heap;
        let own = if let Some(id) = obj.handle_id(K::Object) {
            id
        } else if let Some(id) = obj.handle_id(K::Instance) {
            let ie = heap.entry_for(id, K::Instance)?;
            let ib = heap.entry_bytes(ie).ok()?;
            heap::word_at(ib, 0).ok()?.handle_id(K::Object)?
        } else {
            return None;
        };
        let oe = heap.entry_for(own, K::Object)?;
        let own_bytes = heap.entry_bytes(oe).ok()?;
        let shape_word = heap::word_at(own_bytes, 0).ok()?;
        let key_bits = key.bits();
        let str_gen = self.string_generation;
        let shapes_gen = self.feedback.shapes_generation;
        for s in &site.entries {
            if s.shape_word == shape_word
                && s.key_bits == key_bits
                && s.str_gen == str_gen
                && s.shapes_gen == shapes_gen
            {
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
                    if let Some(val) = value {
                        if is_str_or_sym
                            && is_shaped_recv
                            && self.string_generation == gen_before
                            && val.handle_id(K::Getter).is_none()
                        {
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
                                            if let Some(site) =
                                                self.aot.elem_sites.get_mut(elem_site)
                                            {
                                                let slot = (site.next & 3) as usize;
                                                site.entries[slot] = AotElemSlot {
                                                    shape_word: V::number(f64::from(sh.0)),
                                                    key_bits: raw.bits(),
                                                    str_gen: self.string_generation,
                                                    shapes_gen: self.feedback.shapes_generation,
                                                    offset,
                                                    fuel,
                                                };
                                                site.next = site.next.wrapping_add(1);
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

    /// Non-allocating, non-rooting `SetElem` fast path for in-bounds packed `K::Array`.
    #[inline(always)]
    pub fn aot_set_elem_fast(&mut self, obj: V, key: V, value: V) -> bool {
        let Some(id) = obj.handle_id(K::Array) else {
            return false;
        };
        let Some(index) = Self::index(key) else {
            return false;
        };
        let Some(entry) = self.state.heap.entry_for(id, K::Array) else {
            return false;
        };
        if entry.has_attrs || entry.elements == ElementKind::Dictionary {
            return false;
        }
        let Ok(bytes) = self.state.heap.entry_bytes(entry) else {
            return false;
        };
        let Ok(cur) = heap::word_at(bytes, index) else {
            return false;
        };
        if cur == V::HOLE {
            return false;
        }
        self.state.heap.set_word(obj, index, value).is_ok()
    }

    #[cold]
    pub fn aot_set_elem_slow(
        &mut self,
        obj: V,
        key: V,
        value: V,
        host: &mut dyn Host,
    ) -> AotResult {
        let scratch = self.roots.len();
        let res = (|| -> AotResult {
            let typed = self.kind_matches(obj, K::TypedArray);
            if typed {
                if let Some(index) = self.element_index(key)? {
                    self.typed()?.write(self, obj, index, value, host)?;
                    return Ok(V::UNDEFINED);
                }
            }
            let key = self.to_property_key(key, host)?;
            if typed {
                if let Some(index) = self.element_index(key)? {
                    self.typed()?.write(self, obj, index, value, host)?;
                    return Ok(V::UNDEFINED);
                }
            }
            if let Some(setter) = self.prepare_assignment_aot(obj, key, value, host)? {
                self.aot_call_method(setter, obj, &[value], host)?;
            }
            Ok(V::UNDEFINED)
        })();
        self.roots.truncate(scratch);
        res
    }

    // -----------------------------------------------------------------------
    // Inline-cached `\0publicField(obj, key, val)` (202k calls in J5!)
    // -----------------------------------------------------------------------

    /// Fast inline-cached `\0publicField(obj, key, value)` transition.
    /// Zero `Vec` allocations, zero `BTreeMap` probes, zero shape walks, zero rooting.
    /// Returns `Some(total_fuel)` on hit (including the 3 units of `Call` arg fuel).
    #[inline(always)]
    pub fn aot_public_field_fast(
        &mut self,
        field_site: usize,
        obj: V,
        key: V,
        value: V,
    ) -> Option<u64> {
        #[cfg(debug_assertions)]
        if self.gc_stress {
            return None;
        }
        if self.fuel_version() < 7
            || self.seeded(counts::Seed::FieldDefine)
            || self.seeded(counts::Seed::FieldLookup)
            || self.seeded(counts::Seed::ShapedKeys)
            || self.seeded(counts::Seed::ShapedAddRewrite)
            || self.seeded(counts::Seed::ReserveBeforeFit)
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
            let own_v = heap::word_at(ib, 0).ok()?;
            own_v
        } else {
            return None;
        };
        let oid = own.handle_id(K::Object)?;
        if own == self.state.object_proto {
            return None;
        }
        if !self.state.views.is_empty() && self.state.views.contains_key(&oid) {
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
        let count = entry.field_count as usize;
        if count < INLINE {
            let cur_len = own_bytes.len();
            let cap = self.state.heap.capacity(own).ok()?;
            if cur_len + 8 <= cap {
                self.state.heap.extend_words(own, 0, &[value]).ok()?;
                self.state.heap.set_word(own, 0, entry.next_shape).ok()?;
            } else {
                // Exact GC check matching `bytecode.rs::store_new_property`:
                let ensure_len = cur_len + 16;
                let add = self.state.heap.additional(ensure_len, false, Some(own));
                let wanted = self.charged().saturating_add(add);
                if wanted > self.state.limits.heap_bytes || wanted as u64 > self.state.threshold {
                    return None;
                }
                let mut words = [V::UNDEFINED; 1 + INLINE];
                words[0] = entry.next_shape;
                for i in 1..=count {
                    words[i] = heap::word_at(own_bytes, i).ok()?;
                }
                words[1 + count] = value;
                self.state
                    .heap
                    .put(K::Object, Payload::Words(&words[..2 + count]), Some(own))
                    .ok()?;
            }
        } else if count > INLINE {
            let overflow = heap::word_at(own_bytes, INLINE + 1).ok()?;
            let olen = self.state.heap.bytes(overflow).ok()?.len();
            let ocap = self.state.heap.capacity(overflow).ok()?;
            if olen + 8 <= ocap {
                self.state.heap.extend_words(overflow, 0, &[value]).ok()?;
                self.state.heap.set_word(own, 0, entry.next_shape).ok()?;
            } else {
                return None;
            }
        } else {
            // count == INLINE (5th field): create 1-word K::Slots + 6-word K::Object
            // without any Vec allocation if headroom allows.
            let ensure_len = own_bytes.len() + 16;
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
            words[0] = entry.next_shape;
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
        }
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
        // Snapshot parent shape before transition for cache population.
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
}
