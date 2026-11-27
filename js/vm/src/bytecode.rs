use super::*;
use exact_js_vm_api::bytecode::Op;
use heap::type_error;
use seam::Key;
use vm::Control;

impl Realm {
    pub(crate) fn str_parts(&self, v: V) -> Run<(&[u8], &string::Index)> {
        self.kind(v, K::String)?;
        Ok((
            self.state.heap.bytes(v)?,
            &self.state.strings[&v.reference().unwrap().1],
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
        let array = self.kind_matches(receiver, K::Array);
        if array && self.kind_matches(key, K::String) && self.state.heap.bytes(key)? == b"length" {
            let len = Self::index(V::number(self.to_number(value, host)?))
                .ok_or_else(core_builtin::range)?;
            return self.resize_array(receiver, len);
        }
        let index = if array { self.element_index(key) } else { None };
        if let Some(i) = index {
            if self.element(receiver, i)?.is_some() {
                return self.array_set(receiver, i, value);
            }
        }
        let mut current = receiver;
        while current != V::NULL {
            let owner = self.ensure_own_object(current)?;
            if self.kind_matches(owner, K::Object) {
                if let Some((slot, stored)) = self.property(owner, Key::Word(key))? {
                    if self.kind_matches(stored, K::Getter) {
                        return self.write_accessor(stored, receiver, value, host);
                    }
                    self.writable(owner, Some(slot))?;
                    if current == receiver {
                        self.changed(owner);
                        return self.put_slot(owner, slot, value);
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
            return self.array_set(receiver, i, value);
        }
        self.store_property(receiver, key, value)
    }
    pub(super) fn store_property(&mut self, obj: V, key: V, value: V) -> Run<()> {
        if !self.kind_matches(key, K::Symbol) {
            self.kind(key, K::String)?;
        }
        let obj = self.ensure_own_object(obj)?;
        self.kind(obj, K::Object)?;
        self.materialize_record(obj)?;
        let existing = self.property(obj, Key::Word(key))?;
        if let Some((i, _)) = existing {
            self.writable(obj, Some(i))?;
            self.changed(obj);
            return self.put_slot(obj, i, value);
        }
        let len = self.state.heap.bytes(obj)?.len() + if existing.is_none() { 16 } else { 0 };
        self.spend((len / 8) as u64)?;
        self.ensure(|r| r.state.heap.additional(len, false, Some(obj)))?;
        let parent = self.object_shape(obj)?;
        self.writable(obj, None)?;
        let next = if self.kind_matches(key, K::String) {
            self.transition(parent, &self.state.heap.bytes(key)?.to_vec())?
        } else {
            shape::DICTIONARY
        };
        let mut words = self.pairs(obj)?;
        words.extend([key, value]);
        self.changed(obj);
        self.pack_object(next, &words, Some(obj))?;
        Ok(())
    }
    pub(super) fn index(v: V) -> Option<usize> {
        let n = v.as_number()?;
        (n >= 0. && n <= u32::MAX as f64 && n.fract() == 0.).then_some(n as usize)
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
    pub(super) fn element_index(&self, key: V) -> Option<usize> {
        if let Some(i) = Self::index(key) {
            return Some(i);
        }
        if !self.kind_matches(key, K::String) {
            return None;
        }
        let bytes = self.state.heap.bytes(key).ok()?;
        if bytes.len() > 1 && bytes.first() == Some(&b'0')
            || bytes.is_empty()
            || !bytes.iter().all(u8::is_ascii_digit)
        {
            return None;
        }
        std::str::from_utf8(bytes)
            .ok()?
            .parse::<u32>()
            .ok()
            .map(|n| n as usize)
    }
    fn typed_set(&mut self, view: V, key: V, value: V, host: &mut dyn Host) -> Run<()> {
        if let Some(i) = self.element_index(key) {
            self.typed()?.write(self, view, i, value, host)?;
        }
        Ok(())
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
        let [a, b, c, d, _] = inst.args;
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
            GetProp | GetElem | GetSuper => {
                let obj = reg(b);
                let receiver = if op == GetSuper { reg(d) } else { obj };
                let k = if op == GetProp {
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
                let v = if op == GetProp
                    && matches!(obj.reference(), Some((K::Object | K::Instance, _)))
                {
                    match self.named_slot(obj, c, d, true)? {
                        Some((owner, offset)) => Some(self.slot_value(owner, offset)?),
                        None => self.lookup(obj, k)?,
                    }
                } else {
                    self.lookup(obj, k)?
                }
                .unwrap_or(V::UNDEFINED);
                if self.kind_matches(v, K::Getter) {
                    let (getter, _) = self.accessors(v)?;
                    if self.kind_matches(getter, K::Closure) {
                        self.frame(self.function(getter)?, getter, &[receiver], a)?;
                        return Ok(Control::Next);
                    }
                    self.read_accessor(v, receiver, host)?
                } else {
                    v
                }
            }
            SetProp => {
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
                        self.write_accessor(current, obj, value, host)?;
                        return Ok(Control::Next);
                    }
                    self.writable(own, Some(offset))?;
                    self.changed(own);
                    self.put_slot(own, offset, value)?;
                } else {
                    let k = self.text(key(b))?;
                    self.root(k)?;
                    self.assign_property(obj, k, value, host)?;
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
                let obj = self.ensure_own_object(receiver)?;
                self.materialize_record(obj)?;
                if self.kind_matches(receiver, K::Array) {
                    if let Key::Word(k) = k {
                        if let Some(i) = self.element_index(k) {
                            if self.element(receiver, i)?.is_some() {
                                if self.flags(receiver, None, 7) & descriptors::CONFIGURE == 0 {
                                    return Err(type_error());
                                }
                                self.array_set(receiver, i, V::HOLE)?;
                                self.regs[base + a as usize] = V::bool(true);
                                return Ok(Control::Next);
                            }
                        }
                    }
                }
                if self.kind_matches(receiver, K::Array) {
                    let is_length = match k {
                        Key::Name(name) => name == b"length",
                        Key::Word(key) => {
                            self.kind_matches(key, K::String)
                                && self.state.heap.bytes(key)? == b"length"
                        }
                    };
                    if is_length {
                        return Err(type_error());
                    }
                }
                if self.kind_matches(obj, K::Object) {
                    if let Some((i, _)) = self.property(obj, k)? {
                        self.delete_slot(obj, i)?;
                    }
                }
                V::bool(true)
            }
            SetElem => {
                let (obj, key, value) = (reg(a), reg(b), reg(c));
                if self.kind_matches(obj, K::TypedArray) && self.element_index(key).is_some() {
                    self.typed_set(obj, key, value, host)?;
                } else if self.kind_matches(obj, K::Array)
                    && Self::index(key).is_some()
                    && self.element(obj, Self::index(key).unwrap())?.is_some()
                {
                    self.array_set(obj, Self::index(key).unwrap(), value)?;
                } else {
                    let key = self.to_property_key(key, host)?;
                    if self.kind_matches(obj, K::TypedArray) && self.element_index(key).is_some() {
                        self.typed_set(obj, key, value, host)?;
                    } else {
                        self.assign_property(obj, key, value, host)?;
                    }
                }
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
            CoreGlobal => self.core_global(key(b))?,
            NewArrayBuffer => self.typed_constructor(b"ArrayBuffer", &[reg(b)], host)?,
            NewUint8Array => self.typed_constructor(b"Uint8Array", &[reg(b)], host)?,
            BufferByteLen => {
                let buf = reg(b);
                self.kind(buf, K::ArrayBuffer)?;
                V::number(self.state.heap.bytes(buf)?.len() as f64)
            }
            TypedArrayGet => {
                if let Some(i) = Self::index(reg(c)) {
                    self.typed()?.read(self, reg(b), i)?.unwrap_or(V::UNDEFINED)
                } else {
                    V::UNDEFINED
                }
            }
            TypedArraySet => {
                self.typed_set(reg(a), reg(b), reg(c), host)?;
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
                V::bool(self.lookup(object, Key::Word(key))?.is_some())
            }
            Getter => {
                let cb = reg(b);
                self.kind(cb, K::Closure)?;
                self.record(K::Getter, &[cb], None)?
            }
            NewClass => {
                let (ctor, parent) = (reg(b), reg(c));
                if ctor != V::UNDEFINED && !matches!(ctor.native(), Some(("errors", _))) {
                    self.kind(ctor, K::Closure)?;
                }
                let proto = if parent == V::NULL {
                    self.standard_prototype()?
                } else {
                    self.word(parent, K::Class, 2)?
                };
                let proto = self.instance(proto)?;
                self.root(proto)?;
                let cls = self.record(K::Class, &[ctor, parent, proto], None)?;
                self.root(cls)?;
                self.named_flags(cls, b"prototype", proto, 0)?;
                self.named_hidden(proto, b"constructor", cls)?;
                let error = ctor.native().filter(|(group, _)| *group == "errors");
                let (name, length) = if let Some((_, name)) = error {
                    (
                        self.text(name.as_bytes())?,
                        if name == "AggregateError" { 2 } else { 1 },
                    )
                } else {
                    let length = if ctor == V::UNDEFINED {
                        0
                    } else {
                        self.function_fields(ctor)?
                            .and_then(|f| Self::index(f[2]))
                            .unwrap_or(0) as i32
                    };
                    (self.text(b"")?, length)
                };
                self.named_flags(cls, b"name", name, 4)?;
                self.named_flags(cls, b"length", V::int(length), 4)?;
                cls
            }
            NewInstance => {
                let cls = self.unbind_constructor(reg(b))?;
                if self.builtin_identity(cls)?.is_some() {
                    V::UNDEFINED
                } else if self.kind_matches(cls, K::Closure) {
                    if self
                        .function_fields(cls)?
                        .is_some_and(|f| f[4] != V::bool(true))
                    {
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
            InstanceOf => {
                let obj = reg(b);
                let cls = self.unbind_constructor(reg(c))?;
                if !self.is_callable(cls) {
                    return Err(type_error());
                }
                if !obj.is_object() {
                    self.regs[base + a as usize] = V::bool(false);
                    return Ok(Control::Next);
                }
                let proto = self
                    .lookup(cls, Key::Name(b"prototype"))?
                    .filter(|v| v.is_object())
                    .ok_or_else(type_error)?;
                let mut current = self.resolved_proto(obj)?;
                while current != V::NULL && current != proto {
                    self.spend(1)?;
                    current = self.resolved_proto(current)?;
                }
                V::bool(current == proto)
            }
            IteratorStep => {
                let src = reg(b);
                let i = Self::index(reg(c)).ok_or_else(type_error)?;
                let (v, next) = self.iterator_step(src, i)?;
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
