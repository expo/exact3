//! Inline-cached property and element helpers for AOT-compiled Rust.
use super::*;
use aot::{AotResult, AotSlot};
use heap::type_error;
use seam::Key;
use shape::{DICTIONARY, INLINE};

impl Realm {
    // -----------------------------------------------------------------------
    // Inline-cached property access (GetProp / SetProp / GetElem / SetElem)
    // -----------------------------------------------------------------------

    #[inline]
    pub fn aot_get_prop(
        &mut self,
        obj: V,
        key: u32,
        local_site: u32,
        global_site: usize,
        host: &mut dyn Host,
    ) -> AotResult {
        if let Some(val) = self.aot_get_prop_fast(obj, global_site)? {
            return Ok(val);
        }
        self.aot_get_prop_slow(obj, key, local_site, global_site, host)
    }

    #[inline(always)]
    fn aot_get_prop_fast(&mut self, receiver: V, global_site: usize) -> Run<Option<V>> {
        let Some(site) = self.aot.sites.get(global_site) else {
            return Ok(None);
        };
        if site.mega || site.len == 0 {
            return Ok(None);
        }
        let heap = &self.state.heap;
        let (own, opt_proto) = if let Some(id) = receiver.handle_id(K::Object) {
            (id, None)
        } else if let Some(id) = receiver.handle_id(K::Instance) {
            let Some(ie) = heap.entry_for(id, K::Instance) else {
                return Ok(None);
            };
            let Ok(ib) = heap.entry_bytes(ie) else {
                return Ok(None);
            };
            let Ok(own_v) = heap::word_at(ib, 0) else {
                return Ok(None);
            };
            let Some(oid) = own_v.handle_id(K::Object) else {
                return Ok(None);
            };
            let Ok(proto) = heap::word_at(ib, 1) else {
                return Ok(None);
            };
            (oid, Some(proto))
        } else {
            return Ok(None);
        };
        let Some(oe) = heap.entry_for(own, K::Object) else {
            return Ok(None);
        };
        let Ok(own_bytes) = heap.entry_bytes(oe) else {
            return Ok(None);
        };
        let Ok(shape_word) = heap::word_at(own_bytes, 0) else {
            return Ok(None);
        };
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
        let Some(pos) = found_idx else {
            return Ok(None);
        };
        let slot = site.entries[pos];
        if slot.offset == ic::ABSENT {
            let Some((expected_proto, _, epoch)) = slot.prototype else {
                return Ok(None);
            };
            if (epoch >> 32) as u32 != self.feedback.epoch {
                return Ok(None);
            }
            let actual_proto = match opt_proto {
                Some(p) => p,
                None => {
                    object::proto_for(&self.state.attributes, self.state.object_proto, receiver)
                }
            };
            if actual_proto != expected_proto {
                return Ok(None);
            }
            self.feedback.stats.shape_comparisons += pos as u64 + 1;
            if len == 1 {
                self.feedback.stats.monomorphic_hits += 1;
            } else {
                self.feedback.stats.polymorphic_hits += 1;
            }
            #[cfg(debug_assertions)]
            counts::bump(&self.state.counts.inline_reads, 1);
            if slot.fuel > 0 {
                self.spend(slot.fuel)?;
            }
            return Ok(Some(V::UNDEFINED));
        }
        let bytes = if let Some((expected_proto, owner, epoch)) = slot.prototype {
            if (epoch >> 32) as u32 != self.feedback.epoch {
                return Ok(None);
            }
            let actual_proto = match opt_proto {
                Some(p) => p,
                None => {
                    object::proto_for(&self.state.attributes, self.state.object_proto, receiver)
                }
            };
            if actual_proto != expected_proto {
                return Ok(None);
            }
            let Some(oid) = owner.handle_id(K::Object) else {
                return Ok(None);
            };
            let Some(e) = heap.entry_for(oid, K::Object) else {
                return Ok(None);
            };
            let Ok(b) = heap.entry_bytes(e) else {
                return Ok(None);
            };
            b
        } else {
            own_bytes
        };
        let index = slot.offset / 2;
        let value = if index <= INLINE {
            let Ok(v) = heap::word_at(bytes, index) else {
                return Ok(None);
            };
            v
        } else {
            let Ok(overflow) = heap::word_at(bytes, INLINE + 1) else {
                return Ok(None);
            };
            let Some(oid) = overflow.handle_id(K::Slots) else {
                return Ok(None);
            };
            let Some(oe) = heap.entry_for(oid, K::Slots) else {
                return Ok(None);
            };
            let Ok(ob) = heap.entry_bytes(oe) else {
                return Ok(None);
            };
            let Ok(v) = heap::word_at(ob, index - INLINE - 1) else {
                return Ok(None);
            };
            v
        };
        if value.handle_id(K::Getter).is_some() {
            return Ok(None);
        }
        if value == V::UNDEFINED && !self.state.views.is_empty() {
            let check_id = if let Some((_, owner, _)) = slot.prototype {
                owner.reference().map(|(_, id)| id)
            } else {
                Some(own)
            };
            if check_id.is_some_and(|id| self.state.views.contains_key(&id)) {
                return Ok(None);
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
        if slot.fuel > 0 {
            self.spend(slot.fuel)?;
        }
        Ok(Some(value))
    }

    #[cold]
    fn aot_get_prop_slow(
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
        let before = self.state.fuel;
        let slot = if named {
            self.named_slot(obj, key, local_site, true)?
        } else {
            None
        };
        let res = (|| -> AotResult {
            let found = match slot {
                Some((_, ic::ABSENT)) => {
                    if let Ok(own) = self.own_object(obj) {
                        if let Ok(sh) = self.object_shape(own) {
                            if sh != DICTIONARY {
                                if let Ok(proto) = self.proto_of(obj) {
                                    if let Some(ep) = self.prototype_epoch(proto) {
                                        self.aot_remember_slot(
                                            global_site,
                                            AotSlot {
                                                shape_word: V::number(f64::from(sh.0)),
                                                shapes_generation: self.feedback.shapes_generation,
                                                attrs_epoch: self.attrs_epoch,
                                                offset: ic::ABSENT,
                                                prototype: Some((proto, V::NULL, ep)),
                                                fuel: self.state.fuel - before,
                                                next_shape: 0,
                                            },
                                        );
                                    }
                                }
                            }
                        }
                    }
                    Lookup::Ordinary(None)
                }
                Some((owner, offset)) => {
                    // Populate AOT inline cache for shaped own or guarded inherited reads.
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
                                                shapes_generation: self.feedback.shapes_generation,
                                                attrs_epoch: self.attrs_epoch,
                                                offset,
                                                prototype,
                                                fuel: self.state.fuel - before,
                                                next_shape: 0,
                                            },
                                        );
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
                                                    attrs_epoch: self.attrs_epoch,
                                                    offset: ic::ABSENT,
                                                    prototype: Some((proto, V::NULL, ep)),
                                                    fuel,
                                                    next_shape: 0,
                                                },
                                            );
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

    #[inline]
    pub fn aot_set_prop(
        &mut self,
        obj: V,
        key: u32,
        val: V,
        local_site: u32,
        global_site: usize,
        host: &mut dyn Host,
    ) -> AotResult {
        if self.aot_set_prop_fast(obj, val, global_site)? {
            return Ok(V::UNDEFINED);
        }
        self.aot_set_prop_slow(obj, key, val, local_site, global_site, host)
    }

    #[inline(always)]
    fn aot_set_prop_fast(&mut self, obj: V, val: V, global_site: usize) -> Run<bool> {
        let Some(site) = self.aot.sites.get(global_site) else {
            return Ok(false);
        };
        if site.mega || site.len == 0 {
            return Ok(false);
        }
        let own = if obj.handle_id(K::Object).is_some() {
            obj
        } else if let Some(id) = obj.handle_id(K::Instance) {
            let Some(ie) = self.state.heap.entry_for(id, K::Instance) else {
                return Ok(false);
            };
            let Ok(ib) = self.state.heap.entry_bytes(ie) else {
                return Ok(false);
            };
            let Ok(own_v) = heap::word_at(ib, 0) else {
                return Ok(false);
            };
            if own_v.handle_id(K::Object).is_none() {
                return Ok(false);
            }
            own_v
        } else {
            return Ok(false);
        };
        let Some(oid) = own.handle_id(K::Object) else {
            return Ok(false);
        };
        if !self.state.views.is_empty() && self.state.views.contains_key(&oid) {
            return Ok(false);
        }
        let Some(oe) = self.state.heap.entry_for(oid, K::Object) else {
            return Ok(false);
        };
        let Ok(own_bytes) = self.state.heap.entry_bytes(oe) else {
            return Ok(false);
        };
        let Ok(shape_word) = heap::word_at(own_bytes, 0) else {
            return Ok(false);
        };
        let gen = self.feedback.shapes_generation;
        let attrs_ep = self.attrs_epoch;
        let len = site.len as usize;
        let mut found = None;
        for i in 0..len {
            let s = &site.entries[i];
            if s.shape_word == shape_word
                && s.shapes_generation == gen
                && s.attrs_epoch == attrs_ep
                && s.prototype.is_none()
            {
                found = Some((i, *s));
                break;
            }
        }
        let Some((pos, slot)) = found else {
            return Ok(false);
        };
        // Check that `own` has no attributes (frozen/sealed/readonly/prototype-cell).
        if self.state.attributes.get(&oid).is_some() {
            return Ok(false);
        }
        if slot.next_shape != 0 {
            return Ok(false);
        }
        let index = slot.offset / 2;
        if index <= INLINE {
            let Ok(cur) = heap::word_at(own_bytes, index) else {
                return Ok(false);
            };
            if cur.handle_id(K::Getter).is_some() {
                return Ok(false);
            }
            self.feedback.stats.shape_comparisons += pos as u64 + 1;
            if len == 1 {
                self.feedback.stats.monomorphic_hits += 1;
            } else {
                self.feedback.stats.polymorphic_hits += 1;
            }
            if slot.fuel > 0 {
                self.spend(slot.fuel)?;
            }
            self.state.heap.set_word(own, index, val)?;
            return Ok(true);
        }
        let Ok(overflow) = heap::word_at(own_bytes, INLINE + 1) else {
            return Ok(false);
        };
        let Some(sid) = overflow.handle_id(K::Slots) else {
            return Ok(false);
        };
        let Some(se) = self.state.heap.entry_for(sid, K::Slots) else {
            return Ok(false);
        };
        let Ok(sb) = self.state.heap.entry_bytes(se) else {
            return Ok(false);
        };
        let Ok(cur) = heap::word_at(sb, index - INLINE - 1) else {
            return Ok(false);
        };
        if cur.handle_id(K::Getter).is_some() {
            return Ok(false);
        }
        self.feedback.stats.shape_comparisons += pos as u64 + 1;
        if len == 1 {
            self.feedback.stats.monomorphic_hits += 1;
        } else {
            self.feedback.stats.polymorphic_hits += 1;
        }
        if slot.fuel > 0 {
            self.spend(slot.fuel)?;
        }
        self.state
            .heap
            .set_word(overflow, index - INLINE - 1, val)?;
        Ok(true)
    }

    #[cold]
    fn aot_set_prop_slow(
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
                if let Ok(sh) = self.object_shape(own) {
                    if sh != DICTIONARY
                        && own
                            .handle_id(K::Object)
                            .is_some_and(|id| self.state.attributes.get(&id).is_none())
                    {
                        self.aot_remember_slot(
                            global_site,
                            AotSlot {
                                shape_word: V::number(f64::from(sh.0)),
                                shapes_generation: self.feedback.shapes_generation,
                                attrs_epoch: self.attrs_epoch,
                                offset,
                                prototype: None,
                                fuel,
                                next_shape: 0,
                            },
                        );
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

    #[inline]
    pub fn aot_get_elem(&mut self, obj: V, idx: V, host: &mut dyn Host) -> AotResult {
        if let Some(i) = Self::index(idx) {
            if let Some(v) = self.state.heap.packed_array_element(obj, i) {
                return Ok(v);
            }
        }
        self.aot_get_elem_slow(obj, idx, host)
    }

    #[cold]
    fn aot_get_elem_slow(&mut self, obj: V, raw: V, host: &mut dyn Host) -> AotResult {
        use internal_methods::Lookup;
        let scratch = self.roots.len();
        let res = (|| -> AotResult {
            let k = if raw.as_number().is_some()
                && matches!(obj.reference(), Some((K::Array | K::TypedArray, _)))
            {
                Key::Word(raw)
            } else {
                Key::Word(self.to_property_key(raw, host)?)
            };
            let (found, _) = self.lookup_walk::<false>(obj, k)?;
            let v = match found {
                Lookup::Ordinary(value) => value.unwrap_or(V::UNDEFINED),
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

    #[inline]
    pub fn aot_set_elem(&mut self, obj: V, key: V, value: V, host: &mut dyn Host) -> AotResult {
        if self.kind_matches(obj, K::Array) {
            if let Some(index) = Self::index(key) {
                if self.element(obj, index)?.is_some() {
                    self.array_set(obj, index, value)?;
                    return Ok(V::UNDEFINED);
                }
            }
        }
        self.aot_set_elem_slow(obj, key, value, host)
    }

    #[cold]
    fn aot_set_elem_slow(&mut self, obj: V, key: V, value: V, host: &mut dyn Host) -> AotResult {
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
}
