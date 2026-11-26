use super::*;
use exact_js_vm_api::bytecode::{Constant, Op};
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
        if self.kind(x, K::String).is_err() {
            x = self.text(self.describe(x).as_bytes())?;
            self.root(x)?
        }
        if self.kind(y, K::String).is_err() {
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
    pub(super) fn assign_property(&mut self, receiver: V, key: V, value: V) -> Run<()> {
        if self.kind(receiver, K::Array).is_ok() {
            if let Some(i) = self.element_index(key) {
                return self.array_set(receiver, i, value);
            }
        }
        let mut current = receiver;
        while current != V::NULL {
            let owner = self.own_object(current)?;
            if let Some((slot, stored)) = self.property(owner, Key::Word(key))? {
                if self.kind(stored, K::Getter).is_ok() {
                    return Err(type_error());
                }
                self.writable(owner, Some(slot))?;
                break;
            }
            current = self.proto_of(current)?;
            if current != V::NULL {
                self.spend(1)?;
            }
        }
        self.store_property(receiver, key, value)
    }
    pub(super) fn store_property(&mut self, obj: V, key: V, value: V) -> Run<()> {
        if self.kind(key, K::Symbol).is_err() {
            self.kind(key, K::String)?;
        }
        let obj = self.own_object(obj)?;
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
        let next = if self.kind(key, K::String).is_ok() {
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
    pub(super) fn delete_slot(&mut self, obj: V, i: usize) -> Run<()> {
        let mut words = self.pairs(obj)?;
        let parent = self.object_shape(obj)?;
        let next = if parent != shape::DICTIONARY && i == words.len() {
            self.state.shapes.parent(parent)
        } else {
            shape::DICTIONARY
        };
        words.drain(i - 2..i);
        self.delete_flags(obj, i)?;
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
        if self.kind(key, K::String).is_err() {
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
    fn typed_set(&mut self, view: V, key: V, value: V) -> Run<()> {
        if let Some(i) = self.element_index(key) {
            self.typed()?.write(self, view, i, value)?;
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
        if self.kind(v, K::Symbol).is_ok() {
            if let Some(registry) = self
                .state
                .globals
                .get(3)
                .copied()
                .filter(|&r| self.kind(r, K::Object).is_ok())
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
            let Constant::String(s) = &program.constants[i as usize] else {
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
                let k = if op == GetProp {
                    Key::Name(key(c))
                } else {
                    Key::Word(reg(c))
                };
                let receiver = if op == GetSuper { reg(d) } else { obj };
                let v = if op == GetProp
                    && matches!(obj.reference(), Some((K::Object | K::Instance, _)))
                {
                    match self.named_slot(obj, c, d, true)? {
                        Some((owner, offset)) => Some(self.slot_value(owner, offset)?),
                        None if self.state.object_proto == V::NULL
                            && self.kind(obj, K::Object).is_ok() =>
                        {
                            self.object_method(k)?
                        }
                        None => None,
                    }
                } else {
                    self.lookup(obj, k)?
                }
                .unwrap_or(V::UNDEFINED);
                if self.kind(v, K::Getter).is_ok() {
                    let getter = self.word(v, K::Getter, 0)?;
                    self.frame(self.function(getter)?, getter, &[receiver], a)?;
                    return Ok(Control::Next);
                }
                v
            }
            SetProp => {
                let (obj, value) = (reg(a), reg(c));
                if self.kind(obj, K::Array).is_ok() && key(b) == b"length" {
                    self.resize_array(
                        obj,
                        Self::index(V::number(self.numeric(value)))
                            .ok_or_else(core_builtin::range)?,
                    )?;
                    return Ok(Control::Next);
                }
                if let Some((own, offset)) = self.named_slot(obj, b, d, false)? {
                    if self.kind(self.slot_value(own, offset)?, K::Getter).is_ok() {
                        return Err(type_error());
                    }
                    self.writable(own, Some(offset))?;
                    self.changed(own);
                    self.put_slot(own, offset, value)?;
                } else {
                    let k = self.text(key(b))?;
                    self.root(k)?;
                    self.assign_property(obj, k, value)?;
                }
                return Ok(Control::Next);
            }
            DeleteProp | DeleteElem => {
                let obj = self.own_object(reg(b))?;
                let k = if op == DeleteProp {
                    Key::Name(key(c))
                } else {
                    Key::Word(reg(c))
                };
                if self.kind(obj, K::Array).is_ok() {
                    if let Key::Word(k) = k {
                        if let Some(i) = self.element_index(k) {
                            if self.element(obj, i)?.is_some() {
                                self.array_set(obj, i, V::HOLE)?
                            }
                        }
                    }
                    self.regs[base + a as usize] = V::bool(true);
                    return Ok(Control::Next);
                }
                let k = self.property_key(k)?;
                if let Some((i, _)) = self.property(obj, k)? {
                    self.delete_slot(obj, i)?;
                }
                V::bool(true)
            }
            SetElem => {
                let obj = reg(a);
                let k = reg(b);
                let v = reg(c);
                if self.kind(obj, K::Array).is_ok() {
                    self.array_set(obj, self.element_index(k).ok_or_else(type_error)?, v)?
                } else if self.kind(obj, K::TypedArray).is_ok() {
                    self.typed_set(obj, k, v)?
                } else {
                    let Key::Word(k) = self.property_key(Key::Word(k))? else {
                        unreachable!()
                    };
                    self.assign_property(obj, k, v)?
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
            StrConcat => self.concat(reg(b), reg(c))?,
            TypedGlobal => V::typed_method(self.typed()?.global(key(b)).ok_or_else(type_error)?),
            ErrorConstructor => V::builtin("errors", key(b)).ok_or_else(type_error)?,
            CoreGlobal => V::builtin("global", key(b)).unwrap_or(V::UNDEFINED),
            NewArrayBuffer => self.typed_constructor(b"ArrayBuffer", &[reg(b)])?,
            NewUint8Array => self.typed_constructor(b"Uint8Array", &[reg(b)])?,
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
                self.typed_set(reg(a), reg(b), reg(c))?;
                return Ok(Control::Next);
            }
            DataViewGetF64 => {
                let (buf, index) = (reg(b), reg(c));
                let args = [index, V::bool(true)];
                let provider = self.typed()?;
                let view = self.typed_constructor(b"DataView", &[buf])?;
                self.root(view)?;
                let method = provider
                    .property(self, view, b"getFloat64")?
                    .and_then(V::typed_id)
                    .ok_or_else(type_error)?;
                provider.call(self, method, view, &args)?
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
            HasProperty => V::bool(self.lookup(reg(c), Key::Word(reg(b)))?.is_some()),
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
                self.record(K::Class, &[ctor, parent, proto], None)?
            }
            NewInstance => {
                let cls = reg(b);
                if cls.native().is_some() || cls.typed_id().is_some() {
                    V::UNDEFINED
                } else if self.kind(cls, K::Closure).is_ok() {
                    self.empty_object()?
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
                let (obj, cls) = (reg(b), reg(c));
                let proto = self.word(cls, K::Class, 2)?;
                let mut current = obj;
                while self.kind(current, K::Instance).is_ok() {
                    self.spend(1)?;
                    current = self.word(current, K::Instance, 1)?;
                    if current == proto {
                        break;
                    }
                }
                V::bool(current == proto && obj != proto)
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
