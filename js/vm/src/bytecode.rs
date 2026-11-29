use super::*;
use exact_js_vm_api::bytecode::Op;
use heap::type_error;
use seam::Key;
use vm::Control;

impl Realm {
    pub(crate) fn str_parts(&self, v: V) -> Run<(&[u8], &string::Index)> {
        self.kind(v, K::String)?;
        #[cfg(debug_assertions)]
        counts::bump(&self.state.counts.string_probes, 1);
        Ok((
            self.state.heap.bytes(v)?,
            v.reference()
                .and_then(|(_, id)| self.state.strings.get(&id))
                .ok_or_else(heap::type_error)?,
        ))
    }
    pub(crate) fn concat(&mut self, mut x: V, mut y: V) -> Run<V> {
        if !self.kind_matches(x, K::String) {
            x = self.text(self.describe(x).as_bytes())?;
            self.root(x)?
        }
        if !self.kind_matches(y, K::String) {
            y = self.text(self.describe(y).as_bytes())?;
            self.root(y)?
        }
        let len = self
            .state
            .heap
            .bytes(x)?
            .len()
            .checked_add(self.state.heap.bytes(y)?.len())
            .ok_or_else(heap::oom)?;
        self.spend(len as u64)?;
        self.ensure(|r| r.state.heap.additional(len.saturating_sub(2), false, None))?;
        let (a, ai) = self.str_parts(x)?;
        let (b, bi) = self.str_parts(y)?;
        self.text(&string::encode(ai.units(a, 0).chain(bi.units(b, 0))))
    }
    pub(super) fn assign_property(
        &mut self,
        receiver: V,
        key: V,
        value: V,
        host: &mut dyn Host,
    ) -> Run<()> {
        if let Some(setter) = self.prepare_assignment(receiver, key, value, host)? {
            self.callback(setter, receiver, &[value], host)?;
        }
        Ok(())
    }

    fn prepare_assignment(
        &mut self,
        receiver: V,
        key: V,
        value: V,
        host: &mut dyn Host,
    ) -> Run<Option<V>> {
        // The own properties a String object or a collection synthesizes (a
        // string's indices and length, the size accessor on Map.prototype and
        // Set.prototype) have no setter: strict assignment throws.
        if self.kind_matches(receiver, K::PrimitiveBox)
            || self.kind_matches(receiver, K::Map)
            || self.kind_matches(receiver, K::Set)
        {
            let size = self.kind_matches(key, K::String)
                && self.state.heap.bytes(key)? == b"size"
                && !self.kind_matches(receiver, K::PrimitiveBox);
            match self.own_descriptor(receiver, key)? {
                Some(p)
                    if p.flags & descriptors::WRITE == 0
                        && !self.kind_matches(p.value, K::Getter) =>
                {
                    return Err(type_error());
                }
                None if size => return Err(type_error()),
                _ => {}
            }
        }
        let array = self.kind_matches(receiver, K::Array);
        if array && self.kind_matches(key, K::String) && self.state.heap.bytes(key)? == b"length" {
            let len = Self::index(V::number(self.to_number(value, host)?))
                .ok_or_else(core_builtin::range)?;
            return self.resize_array(receiver, len).map(|()| None);
        }
        let index = if array {
            self.element_index(key)?
        } else {
            None
        };
        if let Some(i) = index {
            if self.element(receiver, i)?.is_some() {
                return self.array_set(receiver, i, value).map(|()| None);
            }
        }
        let mut current = receiver;
        while current != V::NULL {
            if current.handle_id(K::ModuleNamespace).is_some() {
                return Err(type_error());
            }
            if current.handle_id(K::Proxy).is_some() {
                return if self.proxy_set(current, key, value, receiver, host)? {
                    Ok(None)
                } else {
                    Err(type_error())
                };
            }
            let owner = self.ensure_own_object(current)?;
            if self.kind_matches(owner, K::Object) {
                if let Some((slot, stored)) = self.property(owner, Key::Word(key))? {
                    if self.kind_matches(stored, K::Getter) {
                        return self.setter(stored).map(Some);
                    }
                    self.writable(owner, Some(slot))?;
                    if current == receiver {
                        self.changed(owner);
                        return self.put_slot(owner, slot, value).map(|()| None);
                    }
                    break;
                }
            }
            current = if self.kind_matches(current, K::Object) {
                self.proto_of(current)?
            } else {
                self.resolved_proto(current)?
            };
            if current != V::NULL {
                self.spend(1)?;
            }
        }
        if let Some(i) = index {
            return self.array_set(receiver, i, value).map(|()| None);
        }
        self.store_property(receiver, key, value).map(|()| None)
    }
    fn dispatch_assignment(
        &mut self,
        receiver: V,
        key: V,
        value: V,
        host: &mut dyn Host,
    ) -> Run<()> {
        if let Some(setter) = self.prepare_assignment(receiver, key, value, host)? {
            self.dispatch_call(setter, receiver, vec![value], false, call::DISCARD, host)?;
        }
        Ok(())
    }
    pub(super) fn store_property(&mut self, obj: V, key: V, value: V) -> Run<()> {
        self.store(obj, key, value, false)
    }
    /// Adds `key`, which the caller has just found absent from `obj`'s own
    /// properties, without looking for it again.
    pub(super) fn store_new_property(&mut self, obj: V, key: V, value: V) -> Run<()> {
        self.store(obj, key, value, true)
    }
    fn store(&mut self, obj: V, key: V, value: V, absent: bool) -> Run<()> {
        if !self.kind_matches(key, K::Symbol) {
            self.kind(key, K::String)?;
        }
        let obj = self.ensure_own_object(obj)?;
        self.kind(obj, K::Object)?;
        self.materialize_record(obj)?;
        let existing = if absent {
            None
        } else {
            self.property(obj, Key::Word(key))?
        };
        if let Some((i, _)) = existing {
            self.writable(obj, Some(i))?;
            if value.handle_id(K::Getter).is_some() {
                self.feedback.bump_layout();
            }
            self.changed(obj);
            return self.put_slot(obj, i, value);
        }
        self.feedback.bump_layout();
        let parent = self.object_shape(obj)?;
        if parent == shape::DICTIONARY && self.fuel_version() >= 4 {
            self.writable(obj, None)?;
            self.append_words(obj, 0, &[key, value])?;
            self.changed(obj);
            return Ok(());
        }
        let len = self.state.heap.bytes(obj)?.len() + 16;
        self.spend((len / 8) as u64)?;
        // From fuel schedule 6 a field that fits its record's slot is added
        // before any larger record is reserved, so near the limit it needs
        // no page it would not use; earlier schedules reserve first.
        let fit_first = self.fuel_version() >= 6 && !self.seeded(counts::Seed::ReserveBeforeFit);
        if !fit_first {
            self.ensure(|r| r.state.heap.additional(len, false, Some(obj)))?;
        }
        self.writable(obj, None)?;
        // From fuel schedule 7 a symbol key enters a shape transition as a
        // string key does; earlier schedules make the object a dictionary.
        let next = if self.kind_matches(key, K::String) {
            self.transition(parent, &self.state.heap.bytes(key)?.to_vec())?
        } else if self.fuel_version() >= 7
            && !self.seeded(counts::Seed::SymbolDictionary)
            && self
                .state
                .shapes
                .count(parent)
                .is_some_and(|n| n < shape::SYMBOL_FIELDS)
        {
            self.transition_key(parent, shape::ShapeKey::Symbol(key.bits()))?
        } else {
            shape::DICTIONARY
        };
        #[cfg(debug_assertions)]
        if next == shape::DICTIONARY {
            counts::bump(&self.state.counts.dictionary_transitions, 1);
        }
        // A shaped record stores values only, so from fuel version 6 its
        // keys are not made as strings to be dropped again, and a value that
        // fits its record's slot is written in place.
        let shaped = next != shape::DICTIONARY && !self.seeded(counts::Seed::ShapedKeys);
        let in_place =
            shaped && self.fuel_version() >= 6 && !self.seeded(counts::Seed::ShapedAddRewrite);
        if in_place && self.add_in_place(obj, next, value)? {
            return Ok(());
        }
        if fit_first {
            self.ensure(|r| r.state.heap.additional(len, false, Some(obj)))?;
        }
        let mut words = if shaped && self.fuel_version() >= 6 {
            self.shaped_pairs(obj)?
        } else {
            self.pairs(obj)?
        };
        words.extend([key, value]);
        self.changed(obj);
        self.pack_object(next, &words, Some(obj))?;
        Ok(())
    }
    /// Adds `value` as a shaped object's next field without moving it: the
    /// shape word changes and the value is appended to the inline words or
    /// the overflow record, when that record's slot has room for it.
    fn add_in_place(&mut self, obj: V, next: shape::ShapeId, value: V) -> Run<bool> {
        let count = self.field_count(obj)?;
        let owner = match count.cmp(&shape::INLINE) {
            std::cmp::Ordering::Less => obj,
            std::cmp::Ordering::Equal => return Ok(false),
            std::cmp::Ordering::Greater => self.word(obj, K::Object, shape::INLINE + 1)?,
        };
        let heap = &self.state.heap;
        if heap.bytes(owner)?.len() + 8 > heap.capacity(owner)? {
            return Ok(false);
        }
        self.changed(obj);
        let heap = &mut self.state.heap;
        heap.extend_words(owner, 0, &[value])?;
        heap.set_word(obj, 0, V::number(next.0 as f64))?;
        Ok(true)
    }
    pub(super) fn index(v: V) -> Option<usize> {
        let n = v.as_number()?;
        let index = n as u32;
        (n == f64::from(index)).then_some(index as usize)
    }
    pub(super) fn push(&mut self, arr: V, v: V) -> Run<()> {
        self.array_set(arr, self.array_length(arr)?, v)
    }
    pub(super) fn char_code_at(&self, v: V, index: V) -> Run<V> {
        let (bytes, idx) = self.str_parts(v)?;
        Ok(Self::index(index)
            .and_then(|i| idx.units(bytes, i as u32).next())
            .map_or(V::number(f64::NAN), |v| V::int(v as i32)))
    }
    pub(super) fn element_index(&mut self, key: V) -> Run<Option<usize>> {
        if let Some(index) = Self::index(key) {
            return Ok(Some(index));
        }
        if !self.kind_matches(key, K::String) {
            return Ok(None);
        }
        let bytes = self.state.heap.bytes(key)?;
        if bytes.len() > 10
            || !bytes.first().is_some_and(u8::is_ascii_digit)
            || bytes.len() > 1 && bytes[0] == b'0'
        {
            return Ok(None);
        }
        meter!(self).pay(bytes.len())?;
        let mut index = 0u64;
        for &byte in bytes {
            if !byte.is_ascii_digit() {
                return Ok(None);
            }
            index = index * 10 + u64::from(byte - b'0');
        }
        Ok(u32::try_from(index).ok().map(|index| index as usize))
    }

    fn keep(&mut self, v: V) -> Run<()> {
        if v != V::UNDEFINED {
            self.root(v)?;
            self.reserve(8)?;
            self.kept.push(v)
        }
        Ok(())
    }
    pub(super) fn weak_key(&mut self, v: V) -> Run<()> {
        if self.kind_matches(v, K::Symbol) {
            if let Some(registry) = self
                .state
                .globals
                .get(3)
                .copied()
                .filter(|&r| self.kind_matches(r, K::Object))
            {
                let key = self.word(v, K::Symbol, 0)?;
                if self
                    .property(registry, Key::Word(key))?
                    .is_some_and(|(_, registered)| registered == v)
                {
                    return Err(type_error());
                }
            }
            return Ok(());
        }
        if !v.is_object() {
            Err(type_error())
        } else {
            Ok(())
        }
    }
    pub(crate) fn data_instruction(
        &mut self,
        inst: verify::Instruction,
        base: usize,
        host: &mut dyn Host,
    ) -> Run<Control> {
        use Op::*;
        let [a, b, c, d, e] = inst.args;
        let op = inst.op;
        if matches!(op, WeakMapSet | WeakSetAdd | WeakMapGet | WeakRefDeref) {
            self.spend(self.state.weak.len() as u64)?;
        }
        let reg = |i: u32| self.regs[base + i as usize];
        let program = self.program()?;
        let key = |i: u32| {
            let verify::Literal::String(s) = &program.constants[i as usize] else {
                unreachable!()
            };
            s
        };
        let value = match op {
            NewObject
                if !self.state.shapes.full()
                    && self.state.layouts[b as usize] != shape::DICTIONARY =>
            {
                let shape = self.state.layouts[b as usize];
                let n = program.shapes[b as usize].len();
                self.pack_object(shape, &vec![V::UNDEFINED; n * 2], None)?
            }
            NewObject => {
                let start = self.roots.len();
                for &id in &program.shapes[b as usize] {
                    let k = self.text(key(id))?;
                    self.root(k)?;
                    self.root(V::UNDEFINED)?
                }
                self.object_from_fields(start)?
            }
            NewObjectInit => {
                let shape = self.state.layouts[b as usize];
                let count = d as usize;
                let from = base + c as usize;
                let mut stack = [V::UNDEFINED; 16];
                let mut heap_vals = Vec::new();
                let vals: &[V] = if count <= stack.len() {
                    stack[..count].copy_from_slice(&self.regs[from..from + count]);
                    &stack[..count]
                } else {
                    heap_vals.extend_from_slice(&self.regs[from..from + count]);
                    &heap_vals
                };
                if !self.state.shapes.full() && shape != shape::DICTIONARY {
                    self.pack_values(shape, vals)?
                } else {
                    let start = self.roots.len();
                    for (&id, &v) in program.shapes[b as usize].iter().zip(vals.iter()) {
                        let k = self.text(key(id))?;
                        self.root(k)?;
                        self.root(v)?;
                    }
                    self.object_from_fields(start)?
                }
            }
            NewClassInst => {
                let cls = reg(b);
                self.kind(cls, K::Class)?;
                let proto = self.word(cls, K::Class, 2)?;
                if proto.is_object() {
                    self.root(proto)?;
                }
                self.mark_proto(proto)?;
                let shape = self.state.layouts[c as usize];
                let count = e as usize;
                let from = base + d as usize;
                let mut stack = [V::UNDEFINED; 16];
                let mut heap_vals = Vec::new();
                let vals: &[V] = if count <= stack.len() {
                    stack[..count].copy_from_slice(&self.regs[from..from + count]);
                    &stack[..count]
                } else {
                    heap_vals.extend_from_slice(&self.regs[from..from + count]);
                    &heap_vals
                };
                let own = if !self.state.shapes.full() && shape != shape::DICTIONARY {
                    self.pack_values(shape, vals)?
                } else {
                    let start = self.roots.len();
                    for (&id, &v) in program.shapes[c as usize].iter().zip(vals.iter()) {
                        let k = self.text(key(id))?;
                        self.root(k)?;
                        self.root(v)?;
                    }
                    self.object_from_fields(start)?
                };
                self.root(own)?;
                self.record(K::Instance, &[own, proto], None)?
            }
            NewClassInstSym => {
                let cls = reg(b);
                self.kind(cls, K::Class)?;
                let proto = self.word(cls, K::Class, 2)?;
                if proto.is_object() {
                    self.root(proto)?;
                }
                self.mark_proto(proto)?;
                let from = base + d as usize;
                let sym_key = self.regs[from];
                let sym_val = self.regs[from + 1];
                let n = (e as usize) - 2;
                let base_shape = self.state.layouts[c as usize];
                let mut sym_shape = shape::DICTIONARY;
                if self.kind_matches(sym_key, K::Symbol)
                    && base_shape != shape::DICTIONARY
                    && !self.state.shapes.full()
                    && n < shape::SYMBOL_FIELDS
                {
                    let cache_key = (base_shape.0, sym_key.bits());
                    if let Some(&cached) = self.class_sym_shapes.get(&cache_key) {
                        sym_shape = cached;
                    } else {
                        let next = self
                            .transition_key(base_shape, shape::ShapeKey::Symbol(sym_key.bits()))?;
                        if next != shape::DICTIONARY {
                            self.class_sym_shapes.insert(cache_key, next);
                        }
                        sym_shape = next;
                    }
                }
                let own = if sym_shape != shape::DICTIONARY {
                    let total = n + 1;
                    let mut stack = [V::UNDEFINED; 17];
                    let mut heap_vals = Vec::new();
                    let vals: &[V] = if total <= stack.len() {
                        stack[..n].copy_from_slice(&self.regs[from + 2..from + 2 + n]);
                        stack[n] = sym_val;
                        &stack[..total]
                    } else {
                        heap_vals.extend_from_slice(&self.regs[from + 2..from + 2 + n]);
                        heap_vals.push(sym_val);
                        &heap_vals
                    };
                    self.pack_values(sym_shape, vals)?
                } else {
                    let mut stack = [V::UNDEFINED; 16];
                    let mut heap_vals = Vec::new();
                    let vals: &[V] = if n <= stack.len() {
                        stack[..n].copy_from_slice(&self.regs[from + 2..from + 2 + n]);
                        &stack[..n]
                    } else {
                        heap_vals.extend_from_slice(&self.regs[from + 2..from + 2 + n]);
                        &heap_vals
                    };
                    let own = if !self.state.shapes.full() && base_shape != shape::DICTIONARY {
                        self.pack_values(base_shape, vals)?
                    } else {
                        let start = self.roots.len();
                        for (&id, &v) in program.shapes[c as usize].iter().zip(vals.iter()) {
                            let k = self.text(key(id))?;
                            self.root(k)?;
                            self.root(v)?;
                        }
                        self.object_from_fields(start)?
                    };
                    self.root(own)?;
                    let pkey = self.to_property_key(sym_key, host)?;
                    self.store_property(own, pkey, sym_val)?;
                    own
                };
                self.root(own)?;
                self.record(K::Instance, &[own, proto], None)?
            }
            GetProp | GetSlot | GetElem | GetSuper => {
                let obj = reg(b);
                let receiver = if op == GetSuper { reg(d) } else { obj };
                let is_named_op = matches!(op, GetProp | GetSlot);
                let k = if is_named_op {
                    Key::Name(key(c))
                } else {
                    let raw = reg(c);
                    if op == GetElem
                        && raw.as_number().is_some()
                        && matches!(obj.reference(), Some((K::Array | K::TypedArray, _)))
                    {
                        Key::Word(raw)
                    } else {
                        Key::Word(self.to_property_key(raw, host)?)
                    }
                };
                use internal_methods::Lookup;
                let named =
                    is_named_op && matches!(obj.reference(), Some((K::Object | K::Instance, _)));
                let before = self.state.fuel;
                let slot = if named {
                    self.named_slot(obj, c, d, true)?
                } else {
                    None
                };
                let found = match slot {
                    Some((_, ic::ABSENT)) => Lookup::Ordinary(None),
                    Some((owner, offset)) => {
                        Lookup::Ordinary(Some(self.slot_value(owner, offset)?))
                    }
                    None => {
                        let (found, guarded) = if named {
                            self.lookup_walk::<true>(obj, k)?
                        } else {
                            self.lookup_walk::<false>(obj, k)?
                        };
                        let guarded =
                            guarded || (named && self.seeded(counts::Seed::AdmissionWalk));
                        if guarded && matches!(found, Lookup::Ordinary(None)) {
                            self.remember_absent(obj, c, d, self.state.fuel - before)?;
                        }
                        found
                    }
                };
                let v = match found {
                    Lookup::Ordinary(value) => value.unwrap_or(V::UNDEFINED),
                    Lookup::Namespace(namespace) => {
                        self.namespace_get(namespace, k)?.unwrap_or(V::UNDEFINED)
                    }
                    Lookup::Exotic(proxy) => {
                        let key = self.key_value(k)?;
                        self.regs[base + a as usize] =
                            self.proxy_get(proxy, key, receiver, host)?;
                        return Ok(Control::Next);
                    }
                };
                if self.kind_matches(v, K::Getter) {
                    let (getter, _) = self.accessors(v)?;
                    if getter == V::UNDEFINED {
                        V::UNDEFINED
                    } else {
                        let outcome =
                            self.dispatch_call(getter, receiver, vec![], false, a, host)?;
                        return self.store_call(a, outcome);
                    }
                } else {
                    v
                }
            }
            SetProp | SetSlot => {
                let (obj, value) = (reg(a), reg(c));
                if self.kind_matches(obj, K::Array) && key(b) == b"length" {
                    let len = self.to_number(value, host)?;
                    self.resize_array(
                        obj,
                        Self::index(V::number(len)).ok_or_else(core_builtin::range)?,
                    )?;
                    return Ok(Control::Next);
                }
                let slot = if matches!(obj.reference(), Some((K::Object | K::Instance, _))) {
                    self.named_slot(obj, b, d, false)?
                } else {
                    None
                };
                if let Some((own, offset)) = slot {
                    let current = self.slot_value(own, offset)?;
                    if self.kind_matches(current, K::Getter) {
                        let setter = self.setter(current)?;
                        self.dispatch_call(setter, obj, vec![value], false, call::DISCARD, host)?;
                        return Ok(Control::Next);
                    }
                    self.writable(own, Some(offset))?;
                    if value.handle_id(K::Getter).is_some() {
                        self.feedback.bump_layout();
                    }
                    self.changed(own);
                    self.put_slot(own, offset, value)?;
                } else {
                    let k = self.constant_string(b as usize, key(b))?;
                    self.root(k)?;
                    self.dispatch_assignment(obj, k, value, host)?;
                }
                return Ok(Control::Next);
            }
            DeleteProp | DeleteElem => {
                let receiver = reg(b);
                let k = if op == DeleteProp {
                    Key::Name(key(c))
                } else {
                    Key::Word(self.to_property_key(reg(c), host)?)
                };
                let key = self.key_value(k)?;
                if !self.internal_delete(receiver, key, host)? {
                    return Err(type_error());
                }
                self.feedback.bump_layout();
                V::bool(true)
            }
            SetElem => {
                let (obj, key, value) = (reg(a), reg(b), reg(c));
                let typed = self.kind_matches(obj, K::TypedArray);
                if typed {
                    if let Some(index) = self.element_index(key)? {
                        self.typed()?.write(self, obj, index, value, host)?;
                        return Ok(Control::Next);
                    }
                } else if self.kind_matches(obj, K::Array) {
                    if let Some(index) = Self::index(key) {
                        if self.element(obj, index)?.is_some() {
                            self.array_set(obj, index, value)?;
                            return Ok(Control::Next);
                        }
                    }
                }
                let key = self.to_property_key(key, host)?;
                if typed {
                    if let Some(index) = self.element_index(key)? {
                        self.typed()?.write(self, obj, index, value, host)?;
                        return Ok(Control::Next);
                    }
                }
                self.dispatch_assignment(obj, key, value, host)?;
                return Ok(Control::Next);
            }
            NewArray => self.record(K::Array, &[], None)?,
            ArrayHole => {
                let arr = reg(a);
                self.push(arr, V::HOLE)?;
                return Ok(Control::Next);
            }
            ArrayPush => {
                let arr = reg(a);
                let v = reg(b);
                self.push(arr, v)?;
                return Ok(Control::Next);
            }
            ArrayLen => {
                let arr = reg(b);
                self.kind(arr, K::Array)?;
                V::number(self.array_length(arr)? as f64)
            }
            StrLen => V::number(self.str_parts(reg(b))?.1.len as f64),
            StrCharCodeAt => self.char_code_at(reg(b), reg(c))?,
            StrSlice => {
                let v = reg(b);
                let (x, y) = (reg(c), reg(d));
                let len = self.str_parts(v)?.1.len as i64;
                let offset = |v: V| {
                    let i = v.as_number().unwrap_or(0.) as i64;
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
                self.text(&out)?
            }
            StrConcat => {
                let (left, right) = (reg(b), reg(c));
                let left = self.to_string(left, host)?;
                self.root(left)?;
                let right = self.to_string(right, host)?;
                self.root(right)?;
                self.concat(left, right)?
            }
            TypedGlobal => {
                let id = self.typed()?.global(key(b)).ok_or_else(type_error)?;
                self.typed_global(id)?.0
            }
            ErrorConstructor => V::builtin("errors", key(b)).ok_or_else(type_error)?,
            CoreGlobal => match program.helpers[b as usize] {
                Some(helper) if !self.seeded(counts::Seed::HelperSearch) => helper,
                _ => self.core_global(key(b))?,
            },
            RegExpGlobal => self.regexp_global()?.0,
            RegExpLiteral => self.regexp_literal(key(b), key(c))?,
            ToNumeric | Increment | Decrement | BitNot => {
                self.numeric_update(op, reg(b), reg(c), host)?
            }
            BigIntLiteral => self.bigint_literal(key(b))?,
            NewModuleNamespace => self.make_module_namespace(base + b as usize, c as usize)?,
            CheckImportOptions => {
                self.check_import_options(reg(a), host)?;
                return Ok(Control::Next);
            }
            NewArrayBuffer => self.typed_constructor(b"ArrayBuffer", &[reg(b)], host)?,
            NewUint8Array => self.typed_constructor(b"Uint8Array", &[reg(b)], host)?,
            BufferByteLen => {
                let buf = reg(b);
                self.kind(buf, K::ArrayBuffer)?;
                V::number(self.state.heap.bytes(buf)?.len() as f64)
            }
            TypedArrayGet => {
                if let Some(i) = Self::index(reg(c)) {
                    self.typed()?
                        .read_value(self, reg(b), i)?
                        .unwrap_or(V::UNDEFINED)
                } else {
                    V::UNDEFINED
                }
            }
            TypedArraySet => {
                let (array, key, value) = (reg(a), reg(b), reg(c));
                if let Some(index) = self.element_index(key)? {
                    self.typed()?.write(self, array, index, value, host)?;
                }
                return Ok(Control::Next);
            }
            DataViewGetF64 => {
                let (buf, index) = (reg(b), reg(c));
                let provider = self.typed()?;
                let view = self.typed_constructor(b"DataView", &[buf], host)?;
                self.root(view)?;
                provider.get_f64(self, view, index, host)?
            }
            NewPromise => self.promise()?,
            ResolvePromise | RejectPromise => {
                let p = reg(a);
                let v = reg(b);
                self.settle(p, v, op == RejectPromise)?;
                return Ok(Control::Next);
            }
            PromiseThen => {
                let p = reg(b);
                let cb = reg(c);
                self.kind(cb, K::Closure)?;
                let child = self.promise()?;
                self.root(child)?;
                self.react(p, cb, child)?;
                child
            }
            QueueMicrotask => {
                let cb = reg(a);
                self.kind(cb, K::Closure)?;
                self.reserve(32)?;
                self.jobs.push_back(Job {
                    callback: cb,
                    arg: V::UNDEFINED,
                    target: V::UNDEFINED,
                    reject: false,
                });
                return Ok(Control::Next);
            }
            NewWeakMap | NewWeakSet => self.record(
                if op == NewWeakMap {
                    K::WeakMap
                } else {
                    K::WeakSet
                },
                &[],
                None,
            )?,
            WeakMapSet | WeakSetAdd => {
                let owner = reg(a);
                let key = reg(b);
                let (kind, value) = if op == WeakMapSet {
                    self.kind(owner, K::WeakMap)?;
                    (WeakKind::Map, reg(c))
                } else {
                    self.kind(owner, K::WeakSet)?;
                    (WeakKind::Set, V::UNDEFINED)
                };
                self.weak_key(key)?;
                if let Some(row) = self
                    .state
                    .weak
                    .iter_mut()
                    .find(|r| r.owner == owner && r.key == key)
                {
                    row.value = value
                } else {
                    self.reserve(40)?;
                    self.state.weak.push(WeakRow {
                        batch: 0,
                        kind,
                        owner,
                        key,
                        value,
                    })
                }
                return Ok(Control::Next);
            }
            WeakMapGet => {
                let owner = reg(b);
                self.kind(owner, K::WeakMap)?;
                self.state
                    .weak
                    .iter()
                    .find(|r| r.owner == owner && r.key == reg(c))
                    .map_or(V::UNDEFINED, |r| r.value)
            }
            NewWeakRef => {
                let key = reg(b);
                self.weak_key(key)?;
                let owner = self.record(K::WeakRef, &[], None)?;
                self.root(owner)?;
                self.keep(key)?;
                self.reserve(40)?;
                self.state.weak.push(WeakRow {
                    batch: 0,
                    kind: WeakKind::Ref,
                    owner,
                    key,
                    value: V::UNDEFINED,
                });
                owner
            }
            WeakRefDeref => {
                let owner = reg(b);
                self.kind(owner, K::WeakRef)?;
                let val = self
                    .state
                    .weak
                    .iter()
                    .find(|r| r.owner == owner)
                    .map_or(V::UNDEFINED, |r| r.key);
                self.keep(val)?;
                val
            }
            NewFinalizationRegistry => {
                let cb = reg(b);
                self.kind(cb, K::Closure)?;
                self.record(K::FinalizationRegistry, &[cb], None)?
            }
            FinalizationRegister => {
                let owner = reg(a);
                let key = reg(b);
                let value = reg(c);
                self.kind(owner, K::FinalizationRegistry)?;
                self.weak_key(key)?;
                if key == value {
                    return Err(type_error());
                }
                self.reserve(40)?;
                self.state.weak.push(WeakRow {
                    batch: 0,
                    kind: WeakKind::Registration,
                    owner,
                    key,
                    value,
                });
                return Ok(Control::Next);
            }
            CheckBinding => {
                if reg(a) == self.state.globals[b as usize] {
                    let cls = self.state.globals[c as usize];
                    let proto = self.word(cls, K::Class, 2)?;
                    let error = self.instance(proto)?;
                    return Ok(Control::Throw(error));
                }
                return Ok(Control::Next);
            }
            HasProperty => {
                let (key, object) = (reg(b), reg(c));
                if !object.is_object() {
                    return Err(type_error());
                }
                let key = self.to_property_key(key, host)?;
                V::bool(self.has_property(object, Key::Word(key), host)?)
            }
            Getter => {
                let cb = reg(b);
                self.kind(cb, K::Closure)?;
                self.record(K::Getter, &[cb], None)?
            }
            NewClass => {
                let (ctor, parent) = (reg(b), reg(c));
                if matches!(ctor.native(), Some(("errors", _))) {
                    self.error_class(ctor)?
                } else {
                    let length = if ctor == V::UNDEFINED {
                        0
                    } else {
                        self.kind(ctor, K::Closure)?;
                        Self::index(self.function_declared_length(ctor)?).unwrap_or(0) as i32
                    };
                    self.new_class(ctor, parent, b"", length)?
                }
            }
            NewInstance => {
                let cls = self.unbind_constructor(reg(b))?;
                if self.builtin_identity(cls)?.is_some() {
                    V::UNDEFINED
                } else if self.kind_matches(cls, K::Closure) {
                    if !self.function_is_constructable(cls)? {
                        return Err(type_error());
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
                    self.instance(prototype)?
                } else {
                    let proto = self.word(cls, K::Class, 2)?;
                    self.instance(proto)?
                }
            }
            Constructor => self.constructor(reg(b))?,
            IsObject => V::bool(reg(b).is_object()),
            ConstructorResult => {
                let val = reg(b);
                if val.is_object() {
                    val
                } else {
                    reg(c)
                }
            }
            InstanceOf => V::bool(self.instance_of(reg(b), reg(c), host)?),
            IteratorStep => {
                let src = reg(b);
                let i = Self::index(reg(c)).ok_or_else(type_error)?;
                let (v, next) = self.iterator_step(src, i, host)?;
                self.regs[base + c as usize] = V::number(next as f64);
                self.regs[base + d as usize] = V::bool(v.is_none());
                v.unwrap_or(V::UNDEFINED)
            }
            RegistrySymbol => {
                let (registry, name) = (reg(b), reg(c));
                self.kind(name, K::String)?;
                if let Some((_, v)) = self.property(registry, Key::Word(name))? {
                    v
                } else {
                    let symbol = self.record(K::Symbol, &[name], None)?;
                    self.root(symbol)?;
                    self.store_property(registry, name, symbol)?;
                    symbol
                }
            }
            _ => unreachable!("control or arithmetic opcode in data dispatch"),
        };
        self.regs[base + a as usize] = value;
        Ok(Control::Next)
    }
}
