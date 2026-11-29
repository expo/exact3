//! Value, cell, allocation, operator, and fallback helpers for AOT-compiled Rust.
use super::*;
use crate::vm::Control;
use aot::{AotFail, AotHasSlot, AotInstanceOfSlot, AotRegSymSlot, AotResult, MAX_NATIVE_DEPTH};
use exact_js_vm_api::bytecode::Op;
use heap::{type_error, Payload};
use seam::Key;
use shape::{DICTIONARY, INLINE};

const TYPEOF_NAMES: [&[u8]; 8] = [
    b"undefined",
    b"boolean",
    b"number",
    b"string",
    b"bigint",
    b"symbol",
    b"function",
    b"object",
];

impl Realm {
    // -----------------------------------------------------------------------
    // Fuel, instruction counting, rooting, globals, constants, upvalues
    // -----------------------------------------------------------------------

    #[inline(always)]
    pub fn aot_spend(&mut self, amount: u64) -> AotResult {
        #[cfg(debug_assertions)]
        counts::bump(&self.state.counts.fuel_checks, 1);
        #[cfg(test)]
        let amount = amount * self.debit_scale;
        if self.remaining >= amount {
            self.remaining -= amount;
            self.state.fuel = self.state.fuel.saturating_add(amount);
            Ok(V::UNDEFINED)
        } else {
            debit(&mut self.remaining, &mut self.state.fuel, amount)?;
            Ok(V::UNDEFINED)
        }
    }

    #[inline(always)]
    pub fn aot_count_ops(&self, _n: u64) {
        #[cfg(debug_assertions)]
        counts::bump(&self.state.counts.aot_instructions, _n);
    }

    #[inline(always)]
    pub fn aot_roots_len(&self) -> usize {
        self.aot_roots.len()
    }

    #[inline(always)]
    pub fn aot_roots_push(&mut self, vals: &[V]) {
        self.aot_roots.extend_from_slice(vals);
    }

    #[inline(always)]
    pub fn aot_roots_truncate(&mut self, len: usize) {
        self.aot_roots.truncate(len);
    }

    #[inline(always)]
    pub fn aot_set_pc(&mut self, pc: u32) {
        if let Some(f) = self.frames.last_mut() {
            f.pc = pc;
        }
    }

    #[inline(always)]
    pub fn aot_can_recurse(&self) -> bool {
        self.aot.native_depth < MAX_NATIVE_DEPTH
    }

    #[inline(always)]
    pub fn aot_is_closure_func(&self, v: V, expected_func: u32) -> bool {
        if !self.aot.is_bound(expected_func) {
            return false;
        }
        let Some(id) = v.handle_id(K::Closure) else {
            return false;
        };
        let Some(entry) = self.state.heap.entry_for(id, K::Closure) else {
            return false;
        };
        let Ok(bytes) = self.state.heap.entry_bytes(entry) else {
            return false;
        };
        let Ok(w0) = heap::word_at(bytes, 0) else {
            return false;
        };
        w0 == V::int(expected_func as i32)
            || w0.as_number().is_some_and(|n| n as u32 == expected_func)
    }

    #[inline(always)]
    pub fn aot_load_global(&self, idx: usize) -> V {
        self.state.globals[idx]
    }

    #[inline(always)]
    pub fn aot_store_global(&mut self, idx: u32, val: V, func: u32) -> AotResult {
        if (2..=4).contains(&idx) {
            self.publish_reserved(idx, val, func)?;
        } else {
            self.state.globals[idx as usize] = val;
        }
        Ok(V::UNDEFINED)
    }

    /// Non-allocating, non-rooting constant string lookup (caller batches `len` fuel).
    #[inline(always)]
    pub fn aot_const_string_fast(&self, idx: usize) -> Option<V> {
        if self.fuel_version() >= 6
            && !self.seeded(counts::Seed::ConstantStrings)
            && !self.constant_strings_stale
        {
            if let Some(&(v, made)) = self.constant_strings.get(idx) {
                if made == self.string_generation {
                    return Some(v);
                }
            }
        }
        None
    }

    #[cold]
    pub fn aot_const_string_slow(&mut self, idx: usize) -> AotResult {
        let p = self.program()?;
        let verify::Literal::String(bytes) = &p.constants[idx] else {
            return Err(type_error().into());
        };
        Ok(self.constant_string(idx, bytes)?)
    }

    #[inline(always)]
    pub fn aot_load_upvalue(&self, closure: V, idx: usize) -> AotResult {
        Ok(self.word(closure, K::Closure, 1 + idx)?)
    }

    #[inline(always)]
    pub fn aot_load_upvalue_fast(&self, closure: V, idx: usize) -> Option<V> {
        self.word(closure, K::Closure, 1 + idx).ok()
    }

    #[cold]
    pub fn aot_check_binding_throw(&mut self, err_global: usize) -> AotResult {
        let cls = self.state.globals[err_global];
        let proto = self.word(cls, K::Class, 2)?;
        let error = self.instance(proto)?;
        Err(AotFail::Throw(error))
    }

    // -----------------------------------------------------------------------
    // Fast non-rooting allocation & cell helpers (GC triggers hit slow path)
    // -----------------------------------------------------------------------

    #[inline(always)]
    pub(super) fn aot_record_fast(&mut self, kind: K, words: &[V]) -> Option<V> {
        #[cfg(debug_assertions)]
        if self.gc_stress {
            return None;
        }
        let bytes = words.len() * 8;
        if bytes > 4096 {
            return None;
        }
        let add = self.state.heap.additional(bytes, false, None);
        let wanted = self.charged().saturating_add(add);
        if wanted > self.state.limits.heap_bytes || wanted as u64 > self.state.threshold {
            return None;
        }
        self.state.heap.put(kind, Payload::Words(words), None).ok()
    }

    #[inline(always)]
    pub fn aot_load_cell_fast(&self, cell: V) -> Option<V> {
        self.word(cell, K::Cell, 0).ok()
    }

    #[inline(always)]
    pub fn aot_load_cell(&self, cell: V) -> AotResult {
        Ok(self.word(cell, K::Cell, 0)?)
    }

    #[inline(always)]
    pub fn aot_store_cell_fast(&mut self, cell: V, val: V) -> bool {
        if self.fuel_version() >= 6
            && !self.seeded(counts::Seed::CellRewrite)
            && cell.handle_id(K::Cell).is_some()
        {
            self.state.heap.set_word(cell, 0, val).is_ok()
        } else {
            false
        }
    }

    #[cold]
    pub fn aot_store_cell(&mut self, cell: V, val: V) -> AotResult {
        self.kind(cell, K::Cell)?;
        if self.fuel_version() >= 6 && !self.seeded(counts::Seed::CellRewrite) {
            self.state.heap.set_word(cell, 0, val)?;
        } else {
            self.record(K::Cell, &[val], Some(cell))?;
        }
        Ok(V::UNDEFINED)
    }

    #[inline(always)]
    pub fn aot_new_cell_fast(&mut self, val: V) -> Option<V> {
        self.aot_record_fast(K::Cell, &[val])
    }

    #[cold]
    pub fn aot_new_cell(&mut self, val: V) -> AotResult {
        Ok(self.record(K::Cell, &[val], None)?)
    }

    #[inline(always)]
    pub fn aot_new_object_fast(&mut self, shape_idx: usize) -> Option<V> {
        if !self.state.shapes.full() && self.state.layouts[shape_idx] != DICTIONARY {
            let shape = self.state.layouts[shape_idx];
            let n = self.state.program.as_ref()?.0.shapes[shape_idx].len();
            if n <= INLINE {
                let mut words = [V::UNDEFINED; 1 + INLINE];
                words[0] = V::number(shape.0 as f64);
                return self.aot_record_fast(K::Object, &words[..1 + n]);
            }
        }
        None
    }

    #[cold]
    pub fn aot_new_object(&mut self, shape_idx: usize) -> AotResult {
        if !self.state.shapes.full() && self.state.layouts[shape_idx] != DICTIONARY {
            let shape = self.state.layouts[shape_idx];
            let n = self.state.program.as_ref().unwrap().0.shapes[shape_idx].len();
            if n <= INLINE {
                let mut words = [V::UNDEFINED; 1 + INLINE];
                words[0] = V::number(shape.0 as f64);
                return Ok(self.record(K::Object, &words[..1 + n], None)?);
            }
            let extra_n = n - INLINE;
            let overflow = if extra_n <= 16 {
                let extra = [V::UNDEFINED; 16];
                self.record(K::Slots, &extra[..extra_n], None)?
            } else {
                let extra = vec![V::UNDEFINED; extra_n];
                self.record(K::Slots, &extra, None)?
            };
            let scratch = self.roots.len();
            self.root(overflow)?;
            let words = [
                V::number(shape.0 as f64),
                V::UNDEFINED,
                V::UNDEFINED,
                V::UNDEFINED,
                V::UNDEFINED,
                overflow,
            ];
            let obj = self.record(K::Object, &words, None);
            self.roots.truncate(scratch);
            return Ok(obj?);
        }
        self.aot_new_object_dict(shape_idx)
    }

    #[cold]
    fn aot_new_object_dict(&mut self, shape_idx: usize) -> AotResult {
        let program = self.program()?;
        let start = self.roots.len();
        for &id in &program.shapes[shape_idx] {
            let verify::Literal::String(s) = &program.constants[id as usize] else {
                unreachable!()
            };
            let k = self.text(s)?;
            self.root(k)?;
            self.root(V::UNDEFINED)?;
        }
        let obj = self.object_from_fields(start)?;
        self.roots.truncate(start);
        Ok(obj)
    }

    #[inline(always)]
    pub fn aot_new_array_fast(&mut self) -> Option<V> {
        self.aot_record_fast(K::Array, &[])
    }

    #[cold]
    pub fn aot_new_array(&mut self) -> AotResult {
        Ok(self.record(K::Array, &[], None)?)
    }

    #[inline(always)]
    pub fn aot_array_push(&mut self, arr: V, val: V) -> AotResult {
        self.push(arr, val)?;
        Ok(V::UNDEFINED)
    }

    #[inline(always)]
    pub fn aot_array_hole(&mut self, arr: V) -> AotResult {
        self.push(arr, V::HOLE)?;
        Ok(V::UNDEFINED)
    }

    #[inline(always)]
    pub fn aot_array_len(&self, arr: V) -> AotResult {
        self.kind(arr, K::Array)?;
        Ok(V::number(self.array_length(arr)? as f64))
    }

    #[inline(always)]
    pub fn aot_new_closure_fast(&mut self, func_id: u32, upvals: &[V]) -> Option<V> {
        if upvals.len() <= 15 {
            let mut words = [V::UNDEFINED; 16];
            words[0] = V::int(func_id as i32);
            words[1..1 + upvals.len()].copy_from_slice(upvals);
            return self.aot_record_fast(K::Closure, &words[..1 + upvals.len()]);
        }
        None
    }

    #[cold]
    pub fn aot_new_closure(&mut self, func_id: u32, upvals: &[V]) -> AotResult {
        if upvals.len() <= 15 {
            let mut words = [V::UNDEFINED; 16];
            words[0] = V::int(func_id as i32);
            words[1..1 + upvals.len()].copy_from_slice(upvals);
            Ok(self.record(K::Closure, &words[..1 + upvals.len()], None)?)
        } else {
            let mut words = Vec::with_capacity(1 + upvals.len());
            words.push(V::int(func_id as i32));
            words.extend_from_slice(upvals);
            Ok(self.record(K::Closure, &words, None)?)
        }
    }

    // -----------------------------------------------------------------------
    // Operators, comparisons, type checks, strings, misc opcodes
    // -----------------------------------------------------------------------

    #[inline(always)]
    pub fn aot_strict_eq_fast(&self, x: V, y: V) -> Option<(V, u64)> {
        if let (Some(a), Some(b)) = (x.as_number(), y.as_number()) {
            return Some((V::bool(a == b), 0));
        }
        if x == y {
            return Some((V::bool(true), 0));
        }
        match (x.reference(), y.reference()) {
            (Some((K::String, _)), Some((K::String, _))) => {
                let a = self.state.heap.record_bytes(x, K::String).ok()?;
                let b = self.state.heap.record_bytes(y, K::String).ok()?;
                if a.len() != b.len() {
                    return Some((V::bool(false), 0));
                }
                if a.len() <= 4096 {
                    return Some((V::bool(a == b), (a.len() as u64).div_ceil(4)));
                }
                None
            }
            (Some((K::BigInt, _)), Some((K::BigInt, _))) => None,
            _ => Some((V::bool(false), 0)),
        }
    }

    #[inline(always)]
    pub fn aot_strict_eq(&mut self, x: V, y: V) -> AotResult {
        Ok(V::bool(self.equal(x, y)?))
    }

    #[inline(always)]
    pub fn aot_eq_fast(x: V, y: V) -> Option<V> {
        if let (Some(a), Some(b)) = (x.as_number(), y.as_number()) {
            return Some(V::bool(a == b));
        }
        if x == y {
            return Some(V::bool(true));
        }
        let nullish = |v| matches!(v, V::NULL | V::UNDEFINED);
        if nullish(x) || nullish(y) {
            return Some(V::bool(nullish(x) && nullish(y)));
        }
        None
    }

    #[cold]
    pub fn aot_eq(&mut self, x: V, y: V, host: &mut dyn Host) -> AotResult {
        Ok(V::bool(self.abstract_equal(x, y, host)?))
    }

    #[inline(always)]
    pub fn aot_truthy(&self, v: V) -> bool {
        if let Some(b) = v.as_bool() {
            return b;
        }
        if let Some(n) = v.as_number() {
            return n != 0. && !n.is_nan();
        }
        if matches!(v.reference(), Some((K::String | K::BigInt, _))) {
            return self.builtin_truthy(v);
        }
        v != V::NULL && v != V::UNDEFINED
    }

    #[cold]
    pub fn aot_add(&mut self, x: V, y: V, host: &mut dyn Host) -> AotResult {
        Ok(self.add_values(x, y, host)?)
    }

    #[cold]
    pub fn aot_num_bin(&mut self, op: Op, x: V, y: V, host: &mut dyn Host) -> AotResult {
        Ok(self.numeric_binary(op, x, y, host)?)
    }

    #[inline(always)]
    pub fn aot_bit_bin_fast(&self, op: Op, x: V, y: V) -> Option<V> {
        if self.fuel_version() >= 7 {
            if let (Some(a), Some(b)) = (x.as_number(), y.as_number()) {
                return Some(dispatch::bitwise(op as u8, a, b));
            }
        }
        None
    }

    #[cold]
    pub fn aot_bit_bin(&mut self, op: Op, x: V, y: V, host: &mut dyn Host) -> AotResult {
        Ok(self.numeric_binary(op, x, y, host)?)
    }

    #[cold]
    pub fn aot_cmp(&mut self, op: Op, x: V, y: V, host: &mut dyn Host) -> AotResult {
        Ok(self.compare_values(op, x, y, host)?)
    }

    #[cold]
    pub fn aot_to_number(&mut self, v: V, host: &mut dyn Host) -> AotResult {
        Ok(V::number(self.to_number(v, host)?))
    }

    #[cold]
    pub fn aot_to_numeric(&mut self, v: V, host: &mut dyn Host) -> AotResult {
        Ok(self.numeric_update(Op::ToNumeric, v, V::UNDEFINED, host)?)
    }

    #[cold]
    pub fn aot_inc(&mut self, x: V, y: V, host: &mut dyn Host) -> AotResult {
        Ok(self.numeric_update(Op::Increment, x, y, host)?)
    }

    #[cold]
    pub fn aot_dec(&mut self, x: V, y: V, host: &mut dyn Host) -> AotResult {
        Ok(self.numeric_update(Op::Decrement, x, y, host)?)
    }

    #[cold]
    pub fn aot_neg(&mut self, v: V, host: &mut dyn Host) -> AotResult {
        let val = self.to_primitive(v, conversions::Hint::Number, host)?;
        if val.handle_id(K::BigInt).is_some() {
            Ok(self.bigint_negate(val)?)
        } else {
            Ok(V::number(-self.to_number(val, host)?))
        }
    }

    #[inline]
    pub fn aot_bit_not(&mut self, v: V, host: &mut dyn Host) -> AotResult {
        Ok(self.numeric_update(Op::BitNot, v, V::UNDEFINED, host)?)
    }

    #[inline(always)]
    fn typeof_tag(v: V) -> Option<usize> {
        if v.native().is_some() || v.typed_id().is_some() {
            Some(6) // "function"
        } else if v.as_bool().is_some() {
            Some(1) // "boolean"
        } else if v.as_number().is_some() {
            Some(2) // "number"
        } else if v == V::UNDEFINED {
            Some(0) // "undefined"
        } else {
            match v.reference() {
                Some((K::String, _)) => Some(3),
                Some((K::BigInt, _)) => Some(4),
                Some((K::Symbol, _)) => Some(5),
                Some((K::Proxy, _)) => None,
                Some((K::Closure | K::Class | K::NativeFn | K::BuiltinFn | K::BoundFn, _)) => {
                    Some(6)
                }
                _ => Some(7), // "object"
            }
        }
    }

    /// Non-allocating, non-rooting `typeof` fast path (cached per string generation).
    #[inline(always)]
    pub fn aot_typeof_fast(&self, v: V) -> Option<(V, u64)> {
        if self.fuel_version() >= 6
            && !self.seeded(counts::Seed::EngineNames)
            && !self.constant_strings_stale
            && self.aot.typeof_gen == self.string_generation
        {
            let tag = Self::typeof_tag(v)?;
            let cached = self.aot.typeof_strings[tag];
            if cached != V::UNDEFINED {
                return Some((cached, TYPEOF_NAMES[tag].len() as u64));
            }
        }
        None
    }

    #[cold]
    pub fn aot_typeof(&mut self, v: V) -> AotResult {
        let tag = match Self::typeof_tag(v) {
            Some(t) => t,
            None => {
                if self.proxy_flags(v) & 1 != 0 {
                    6
                } else {
                    7
                }
            }
        };
        let bytes = TYPEOF_NAMES[tag];
        let s = self.name_string(bytes)?;
        if self.fuel_version() >= 6 && !self.seeded(counts::Seed::EngineNames) {
            if self.aot.typeof_gen != self.string_generation {
                self.aot.typeof_strings = [V::UNDEFINED; 8];
                self.aot.typeof_gen = self.string_generation;
            }
            self.aot.typeof_strings[tag] = s;
        }
        Ok(s)
    }

    #[inline(always)]
    pub fn aot_has_property_fast(&self, has_site: usize, key: V, object: V) -> Option<(V, u64)> {
        let site = self.aot.has_sites.get(has_site)?;
        let (own, opt_proto) = self.aot_own_and_proto(object)?;
        let oe = self.state.heap.entry_for(own, K::Object)?;
        let own_bytes = self.state.heap.entry_bytes(oe).ok()?;
        let shape_word = heap::word_at(own_bytes, 0).ok()?;
        let key_bits = key.bits();
        let str_gen = self.string_generation;
        let shapes_gen = self.feedback.shapes_generation;
        let proto_epoch = self.feedback.epoch;
        let actual_proto = self.aot_actual_proto(object, opt_proto, oe.has_attrs);
        let len = site.len as usize;
        for s in &site.entries[..len] {
            if s.shape_word == shape_word
                && s.key_bits == key_bits
                && s.str_gen == str_gen
                && s.shapes_gen == shapes_gen
                && s.proto_epoch == proto_epoch
                && s.expected_proto == actual_proto
            {
                return Some((V::bool(s.found), s.fuel));
            }
        }
        None
    }

    #[cold]
    pub fn aot_has_property_slow(
        &mut self,
        has_site: usize,
        key: V,
        object: V,
        host: &mut dyn Host,
    ) -> AotResult {
        if !object.is_object() {
            return Err(type_error().into());
        }
        let is_str_or_sym = matches!(key.reference(), Some((K::String | K::Symbol, _)));
        let gen_before = self.string_generation;
        let before = self.state.fuel;
        let k = self.to_property_key(key, host)?;
        let found = self.has_property(object, Key::Word(k), host)?;
        let fuel = self.state.fuel - before;
        if is_str_or_sym
            && self.string_generation == gen_before
            && matches!(object.reference(), Some((K::Object | K::Instance, _)))
        {
            if let Ok(own) = self.own_object(object) {
                if let Ok(sh) = self.object_shape(own) {
                    if sh != DICTIONARY {
                        if let Ok(proto) = self.proto_of(object) {
                            if self.prototype_epoch(proto).is_some() {
                                let entry = AotHasSlot {
                                    shape_word: V::number(f64::from(sh.0)),
                                    key_bits: key.bits(),
                                    str_gen: self.string_generation,
                                    shapes_gen: self.feedback.shapes_generation,
                                    expected_proto: proto,
                                    proto_epoch: self.feedback.epoch,
                                    found,
                                    fuel,
                                };
                                if let Some(site) = self.aot.has_sites.get_mut(has_site) {
                                    let len = site.len as usize;
                                    let mut replaced = false;
                                    for s in &mut site.entries[..len] {
                                        if s.shape_word == entry.shape_word
                                            && s.key_bits == entry.key_bits
                                        {
                                            *s = entry;
                                            replaced = true;
                                            break;
                                        }
                                    }
                                    if !replaced {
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
                            }
                        }
                    }
                }
            }
        }
        Ok(V::bool(found))
    }

    #[inline(always)]
    fn aot_instanceof_lhs_proto(&self, lhs: V) -> Option<V> {
        if !lhs.is_object() {
            return Some(V::HOLE);
        }
        if let Some(id) = lhs.handle_id(K::Object) {
            let oe = self.state.heap.entry_for(id, K::Object)?;
            if !oe.has_attrs {
                return Some(if lhs == self.state.object_proto {
                    V::NULL
                } else {
                    self.state.object_proto
                });
            }
            return None;
        }
        if let Some(id) = lhs.handle_id(K::Instance) {
            let ie = self.state.heap.entry_for(id, K::Instance)?;
            let ib = self.state.heap.entry_bytes(ie).ok()?;
            return heap::word_at(ib, 1).ok();
        }
        None
    }

    #[inline(always)]
    fn aot_instanceof_rhs_shape(&self, rhs: V) -> Option<V> {
        if let Some(id) = rhs.handle_id(K::BuiltinFn) {
            let be = self.state.heap.entry_for(id, K::BuiltinFn)?;
            let bb = self.state.heap.entry_bytes(be).ok()?;
            let own = heap::word_at(bb, 1).ok()?;
            let oid = own.handle_id(K::Object)?;
            let oe = self.state.heap.entry_for(oid, K::Object)?;
            let ob = self.state.heap.entry_bytes(oe).ok()?;
            return heap::word_at(ob, 0).ok();
        }
        if let Some(id) = rhs.handle_id(K::Class) {
            let ce = self.state.heap.entry_for(id, K::Class)?;
            if ce.has_attrs {
                let own = self.state.attributes.get(&id)?.own?;
                let oid = own.handle_id(K::Object)?;
                let oe = self.state.heap.entry_for(oid, K::Object)?;
                let ob = self.state.heap.entry_bytes(oe).ok()?;
                return heap::word_at(ob, 0).ok();
            }
            return Some(V::int(0));
        }
        None
    }

    #[inline(always)]
    pub fn aot_instance_of_fast(&self, io_site: usize, lhs: V, rhs: V) -> Option<(V, u64)> {
        if self.fuel_version() < 7
            || self.seeded(counts::Seed::InstanceOfCall)
            || self.callback_depth >= call::NATIVE_LIMIT
        {
            return None;
        }
        let site = self.aot.instanceof_sites.get(io_site)?;
        let lhs_proto = self.aot_instanceof_lhs_proto(lhs)?;
        let rhs_shape = self.aot_instanceof_rhs_shape(rhs)?;
        let rhs_bits = rhs.bits();
        let str_gen = self.string_generation;
        let shapes_gen = self.feedback.shapes_generation;
        let proto_epoch = self.feedback.epoch;
        for s in &site.entries {
            if s.lhs_proto == lhs_proto
                && s.rhs_bits == rhs_bits
                && s.rhs_shape == rhs_shape
                && s.str_gen == str_gen
                && s.shapes_gen == shapes_gen
                && s.proto_epoch == proto_epoch
            {
                return Some((V::bool(s.result), s.fuel));
            }
        }
        None
    }

    #[cold]
    pub fn aot_instance_of_slow(
        &mut self,
        io_site: usize,
        lhs: V,
        rhs: V,
        host: &mut dyn Host,
    ) -> AotResult {
        let gen_before = self.string_generation;
        let before = self.state.fuel;
        let result = self.instance_of(lhs, rhs, host)?;
        let fuel = self.state.fuel - before;
        if self.fuel_version() >= 7
            && !self.seeded(counts::Seed::InstanceOfCall)
            && self.string_generation == gen_before
        {
            let ordinary_handler = (|| -> Option<bool> {
                let registry = self.state.globals.get(4).copied()?;
                let rsh = self.object_shape(registry).ok()?;
                let sym = if rsh == DICTIONARY {
                    let bytes = self.state.heap.record_bytes(registry, K::Object).ok()?;
                    let nwords = bytes.len() / 8;
                    let mut found = None;
                    let mut i = 1;
                    while i + 1 < nwords {
                        let k = heap::word_at(bytes, i).ok()?;
                        if self.state.heap.record_bytes(k, K::String).ok()
                            == Some(b"hasInstance".as_slice())
                        {
                            found = heap::word_at(bytes, i + 1).ok();
                            break;
                        }
                        i += 2;
                    }
                    found
                } else {
                    self.state
                        .shapes
                        .slot(rsh, b"hasInstance")
                        .and_then(|off| self.slot_value(registry, off).ok())
                };
                let Some(sym) = sym else {
                    return Some(true);
                };
                let own = self.own_object(rhs).ok()?;
                let sh = self.object_shape(own).ok()?;
                if sh == DICTIONARY {
                    return Some(false);
                }
                let has_own = self
                    .state
                    .shapes
                    .find_slot(sh, |k| Ok(*k == shape::ShapeKey::Symbol(sym.bits())))
                    .ok()
                    .flatten()
                    .is_some();
                if has_own {
                    return Some(false);
                }
                let proto = self.proto_of(rhs).ok()?;
                if proto != self.state.function_proto {
                    return Some(false);
                }
                let fp_own = self.own_object(proto).ok()?;
                let fp_sh = self.object_shape(fp_own).ok()?;
                if fp_sh == DICTIONARY {
                    return Some(false);
                }
                let off = self
                    .state
                    .shapes
                    .find_slot(fp_sh, |k| Ok(*k == shape::ShapeKey::Symbol(sym.bits())))
                    .ok()
                    .flatten()?;
                let h = self.slot_value(fp_own, off).ok()?;
                let ordinary = V::builtin("function-keyed", b"[Symbol.hasInstance]")?;
                Some(
                    h.handle_id(K::BuiltinFn).is_some()
                        && self.word(h, K::BuiltinFn, 0).ok() == Some(ordinary),
                )
            })()
            .unwrap_or(false);
            if ordinary_handler {
                if let (Some(lhs_proto), Some(rhs_shape)) = (
                    self.aot_instanceof_lhs_proto(lhs),
                    self.aot_instanceof_rhs_shape(rhs),
                ) {
                    if let Some(site) = self.aot.instanceof_sites.get_mut(io_site) {
                        let slot = (site.next & 1) as usize;
                        site.entries[slot] = AotInstanceOfSlot {
                            lhs_proto,
                            rhs_bits: rhs.bits(),
                            rhs_shape,
                            str_gen: self.string_generation,
                            shapes_gen: self.feedback.shapes_generation,
                            proto_epoch: self.feedback.epoch,
                            result,
                            fuel,
                        };
                        site.next = site.next.wrapping_add(1);
                    }
                }
            }
        }
        Ok(V::bool(result))
    }

    #[inline]
    pub fn aot_core_global(&mut self, key_idx: usize) -> AotResult {
        if !self.seeded(counts::Seed::HelperSearch) {
            if let Some(helper) = self.state.program.as_ref().unwrap().0.helpers[key_idx] {
                return Ok(helper);
            }
        }
        let p = self.program()?;
        let verify::Literal::String(name) = &p.constants[key_idx] else {
            return Err(type_error().into());
        };
        Ok(self.core_global(name)?)
    }

    #[inline]
    pub fn aot_error_ctor(&self, key_idx: usize) -> AotResult {
        let verify::Literal::String(name) =
            &self.state.program.as_ref().unwrap().0.constants[key_idx]
        else {
            return Err(type_error().into());
        };
        Ok(V::builtin("errors", name).ok_or_else(type_error)?)
    }

    #[inline(always)]
    pub fn aot_registry_symbol_fast(
        &self,
        rs_site: usize,
        registry: V,
        name: V,
    ) -> Option<(V, u64)> {
        let site = self.aot.regsym_sites.get(rs_site)?;
        let rid = registry.handle_id(K::Object)?;
        let re = self.state.heap.entry_for(rid, K::Object)?;
        let reg_len = self.state.heap.entry_bytes(re).ok()?.len();
        let rbits = registry.bits();
        let nbits = name.bits();
        let str_gen = self.string_generation;
        for s in &site.entries {
            if s.registry_bits == rbits
                && s.name_bits == nbits
                && s.str_gen == str_gen
                && s.reg_len == reg_len
            {
                return Some((s.symbol, s.fuel));
            }
        }
        None
    }

    #[cold]
    pub fn aot_registry_symbol_slow(&mut self, rs_site: usize, registry: V, name: V) -> AotResult {
        self.kind(name, K::String)?;
        let gen_before = self.string_generation;
        let before = self.state.fuel;
        if let Some((_, v)) = self.property(registry, Key::Word(name))? {
            let fuel = self.state.fuel - before;
            if self.string_generation == gen_before {
                if let Ok(bytes) = self.state.heap.record_bytes(registry, K::Object) {
                    let reg_len = bytes.len();
                    if let Some(site) = self.aot.regsym_sites.get_mut(rs_site) {
                        let slot = (site.next & 1) as usize;
                        site.entries[slot] = AotRegSymSlot {
                            registry_bits: registry.bits(),
                            name_bits: name.bits(),
                            str_gen: self.string_generation,
                            reg_len,
                            symbol: v,
                            fuel,
                        };
                        site.next = site.next.wrapping_add(1);
                    }
                }
            }
            Ok(v)
        } else {
            let scratch = self.roots.len();
            let symbol = self.record(K::Symbol, &[name], None)?;
            self.root(symbol)?;
            let r = self.store_property(registry, name, symbol);
            self.roots.truncate(scratch);
            r?;
            Ok(symbol)
        }
    }

    #[inline]
    pub fn aot_rest_args(&mut self, args: &[V], start_idx: usize) -> AotResult {
        let start = start_idx.min(args.len());
        let slice = &args[start..];
        self.spend(slice.len() as u64)?;
        self.reserve(slice.len() * 8)?;
        Ok(self.record(K::Array, slice, None)?)
    }

    #[inline]
    pub fn aot_call_export(&mut self, target: V, args: &[V], host: &mut dyn Host) -> AotResult {
        self.reserve((args.len() + 1) * 8)?;
        self.aot_call_method(target, V::UNDEFINED, args, host)
    }

    #[inline]
    pub fn aot_str_concat(&mut self, left: V, right: V, host: &mut dyn Host) -> AotResult {
        let scratch = self.roots.len();
        let res = (|| -> Run<V> {
            let left = self.to_string(left, host)?;
            self.root(left)?;
            let right = self.to_string(right, host)?;
            self.root(right)?;
            self.concat(left, right)
        })();
        self.roots.truncate(scratch);
        Ok(res?)
    }

    #[inline]
    pub fn aot_str_len(&self, v: V) -> AotResult {
        Ok(V::number(self.str_parts(v)?.1.len as f64))
    }

    #[inline]
    pub fn aot_str_char_code_at(&self, v: V, idx: V) -> AotResult {
        Ok(self.char_code_at(v, idx)?)
    }

    #[inline]
    pub fn aot_str_slice(&mut self, v: V, x: V, y: V) -> AotResult {
        let len = self.str_parts(v)?.1.len as i64;
        let offset = |val: V| {
            let i = val.as_number().unwrap_or(0.) as i64;
            if i < 0 {
                (len + i).max(0)
            } else {
                i.min(len)
            }
        };
        let start = offset(x);
        let end = if y == V::UNDEFINED { len } else { offset(y) };
        let n = (end - start).max(0) as usize;
        self.spend(n as u64)?;
        let (bytes, idx) = self.str_parts(v)?;
        let out = string::encode(idx.units(bytes, start as u32).take(n));
        Ok(self.text(&out)?)
    }

    #[inline]
    pub fn aot_delete_prop(
        &mut self,
        receiver: V,
        key_idx: usize,
        host: &mut dyn Host,
    ) -> AotResult {
        let p = self.program()?;
        let verify::Literal::String(name) = &p.constants[key_idx] else {
            return Err(type_error().into());
        };
        let key = self.key_value(Key::Name(name))?;
        if !self.internal_delete(receiver, key, host)? {
            return Err(type_error().into());
        }
        Ok(V::bool(true))
    }

    #[inline]
    pub fn aot_delete_elem(&mut self, receiver: V, key: V, host: &mut dyn Host) -> AotResult {
        let key = self.to_property_key(key, host)?;
        if !self.internal_delete(receiver, key, host)? {
            return Err(type_error().into());
        }
        Ok(V::bool(true))
    }

    #[inline]
    pub fn aot_get_super(
        &mut self,
        base_obj: V,
        key: V,
        receiver: V,
        host: &mut dyn Host,
    ) -> AotResult {
        use internal_methods::Lookup;
        let k = Key::Word(self.to_property_key(key, host)?);
        let (found, _) = self.lookup_walk::<false>(base_obj, k)?;
        let v = match found {
            Lookup::Ordinary(value) => value.unwrap_or(V::UNDEFINED),
            Lookup::Namespace(ns) => self.namespace_get(ns, k)?.unwrap_or(V::UNDEFINED),
            Lookup::Exotic(proxy) => {
                let kv = self.key_value(k)?;
                return Ok(self.proxy_get(proxy, kv, receiver, host)?);
            }
        };
        if self.kind_matches(v, K::Getter) {
            let (getter, _) = self.accessors(v)?;
            if getter == V::UNDEFINED {
                Ok(V::UNDEFINED)
            } else {
                self.aot_call_method(getter, receiver, &[], host)
            }
        } else {
            Ok(v)
        }
    }

    #[inline]
    pub fn aot_iterator_step(
        &mut self,
        src: V,
        idx: V,
        host: &mut dyn Host,
    ) -> Result<(V, V, V), AotFail> {
        let i = Self::index(idx).ok_or_else(type_error)?;
        let (v, next) = self.iterator_step(src, i, host)?;
        Ok((
            v.unwrap_or(V::UNDEFINED),
            V::number(next as f64),
            V::bool(v.is_none()),
        ))
    }

    #[inline]
    pub fn aot_new_class(&mut self, ctor: V, parent: V) -> AotResult {
        if matches!(ctor.native(), Some(("errors", _))) {
            Ok(self.error_class(ctor)?)
        } else {
            let length = if ctor == V::UNDEFINED {
                0
            } else {
                self.kind(ctor, K::Closure)?;
                self.function_fields(ctor)?
                    .and_then(|f| Self::index(f[2]))
                    .unwrap_or(0) as i32
            };
            Ok(self.new_class(ctor, parent, b"", length)?)
        }
    }

    #[inline]
    pub fn aot_new_instance(&mut self, cls: V) -> AotResult {
        let cls = self.unbind_constructor(cls)?;
        if self.builtin_identity(cls)?.is_some() {
            Ok(V::UNDEFINED)
        } else if self.kind_matches(cls, K::Closure) {
            if self
                .function_fields(cls)?
                .is_some_and(|f| f[4] != V::bool(true))
            {
                return Err(type_error().into());
            }
            let own = self.ordinary_function_own(cls)?;
            let prototype = self
                .property(own, Key::Name(b"prototype"))?
                .map(|(_, v)| v)
                .filter(|p| p.is_object());
            let prototype = match prototype {
                Some(v) => v,
                None => self.standard_prototype()?,
            };
            Ok(self.instance(prototype)?)
        } else {
            let proto = self.word(cls, K::Class, 2)?;
            Ok(self.instance(proto)?)
        }
    }

    #[inline]
    pub fn aot_constructor(&mut self, cls: V) -> AotResult {
        Ok(self.constructor(cls)?)
    }

    #[inline]
    pub fn aot_getter(&mut self, cb: V) -> AotResult {
        self.kind(cb, K::Closure)?;
        Ok(self.record(K::Getter, &[cb], None)?)
    }

    #[inline]
    pub fn aot_regexp_global(&mut self) -> AotResult {
        Ok(self.regexp_global()?.0)
    }

    #[inline]
    pub fn aot_regexp_literal(&mut self, pat_idx: usize, flags_idx: usize) -> AotResult {
        let p = self.program()?;
        let (verify::Literal::String(pat), verify::Literal::String(flags)) =
            (&p.constants[pat_idx], &p.constants[flags_idx])
        else {
            return Err(type_error().into());
        };
        Ok(self.regexp_literal(pat, flags)?)
    }

    #[inline]
    pub fn aot_typed_global(&mut self, key_idx: usize) -> AotResult {
        let p = self.program()?;
        let verify::Literal::String(name) = &p.constants[key_idx] else {
            return Err(type_error().into());
        };
        let id = self.typed()?.global(name).ok_or_else(type_error)?;
        Ok(self.typed_global(id)?.0)
    }

    #[inline]
    pub fn aot_bigint_literal(&mut self, key_idx: usize) -> AotResult {
        let p = self.program()?;
        let verify::Literal::String(text) = &p.constants[key_idx] else {
            return Err(type_error().into());
        };
        Ok(self.bigint_literal(text)?)
    }

    /// General fallback for rare opcodes.
    #[cold]
    pub fn aot_fallback_op(
        &mut self,
        op: Op,
        args: [u32; 5],
        in_vals: &[V],
        host: &mut dyn Host,
    ) -> AotResult {
        let base = self.regs.len();
        self.regs.extend_from_slice(in_vals);
        let saved_base = self.frames.last().map(|f| f.base);
        if let Some(f) = self.frames.last_mut() {
            f.base = base;
        }
        let scratch = self.roots.len();
        let step = self.execute(verify::Instruction { op, args }, host);
        self.roots.truncate(scratch);
        let out = self
            .regs
            .get(base + args[0] as usize)
            .copied()
            .unwrap_or(V::UNDEFINED);
        self.regs.truncate(base);
        if let (Some(f), Some(old)) = (self.frames.last_mut(), saved_base) {
            f.base = old;
        }
        match step {
            Ok(Control::Next) => Ok(out),
            Ok(Control::Return(v)) => Ok(v),
            Ok(Control::Throw(v)) => Err(AotFail::Throw(v)),
            Err(f) => Err(AotFail::Failure(f)),
        }
    }
}
