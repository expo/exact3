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
    fn store_property(&mut self, obj: V, key: V, value: V) -> Run<()> {
        self.kind(key, K::String)?;
        let existing = self.property(obj, Key::Word(key))?;
        let len = self.state.heap.bytes(obj)?.len() + if existing.is_none() { 16 } else { 0 };
        self.spend((len / 8) as u64)?;
        self.ensure(|r| r.state.heap.additional(len, false, Some(obj)))?;
        let mut words = self.state.heap.words(obj)?.collect::<Vec<_>>();
        if let Some((idx, _)) = existing {
            words[idx + 1] = value
        } else {
            words.extend([key, value])
        }
        self.record(K::Object, &words, Some(obj))?;
        Ok(())
    }
    fn index(v: V) -> Option<usize> {
        let n = v.as_number()?;
        (n >= 0. && n <= u32::MAX as f64 && n.fract() == 0.).then_some(n as usize)
    }
    fn array_set(&mut self, array: V, idx: usize, value: V) -> Run<()> {
        self.kind(array, K::Array)?;
        let n = (idx
            .checked_add(1)
            .and_then(|n| n.checked_mul(8))
            .ok_or_else(heap::oom)?)
        .max(self.state.heap.bytes(array)?.len());
        self.ensure(|r| r.state.heap.additional(n, false, Some(array)))?;
        self.spend((n / 8) as u64)?;
        let mut words = self.state.heap.words(array)?.collect::<Vec<_>>();
        words.resize(n / 8, V::UNDEFINED);
        words[idx] = value;
        self.record(K::Array, &words, Some(array))?;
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
    fn weak_key(&self, v: V) -> Run<()> {
        let e = self.state.heap.get(v)?;
        if e.kind == K::String {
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
            NewObject => {
                let start = self.roots.len();
                for &id in &program.shapes[b as usize] {
                    let k = self.text(key(id))?;
                    self.root(k)?;
                    self.root(V::UNDEFINED)?
                }
                self.record_roots(K::Object, start)?
            }
            GetProp => self
                .property(reg(b), Key::Name(key(c)))?
                .map_or(V::UNDEFINED, |p| p.1),
            SetProp => {
                let obj = reg(a);
                let value = reg(c);
                let k = self.text(key(b))?;
                self.root(k)?;
                self.store_property(obj, k, value)?;
                return Ok(Control::Next);
            }
            DeleteProp => {
                let obj = reg(b);
                if let Some((i, _)) = self.property(obj, Key::Name(key(c)))? {
                    let mut words = self.state.heap.words(obj)?.collect::<Vec<_>>();
                    words.drain(i..i + 2);
                    self.record(K::Object, &words, Some(obj))?;
                }
                V::bool(true)
            }
            GetElem => {
                let obj = reg(b);
                let k = reg(c);
                if self.kind(obj, K::Array).is_ok() {
                    Self::index(k)
                        .and_then(|i| self.state.heap.words(obj).ok()?.nth(i))
                        .unwrap_or(V::UNDEFINED)
                } else {
                    self.kind(k, K::String)?;
                    self.property(obj, Key::Word(k))?
                        .map_or(V::UNDEFINED, |p| p.1)
                }
            }
            SetElem => {
                let obj = reg(a);
                let k = reg(b);
                let v = reg(c);
                if self.kind(obj, K::Array).is_ok() {
                    self.array_set(obj, Self::index(k).ok_or_else(type_error)?, v)?
                } else {
                    self.store_property(obj, k, v)?
                }
                return Ok(Control::Next);
            }
            NewArray => self.record(K::Array, &[], None)?,
            ArrayPush => {
                let arr = reg(a);
                let v = reg(b);
                self.array_set(arr, self.state.heap.bytes(arr)?.len() / 8, v)?;
                return Ok(Control::Next);
            }
            ArrayLen => {
                let arr = reg(b);
                self.kind(arr, K::Array)?;
                V::number((self.state.heap.bytes(arr)?.len() / 8) as f64)
            }
            StrLen => V::number(self.str_parts(reg(b))?.1.len as f64),
            StrCharCodeAt => {
                let (bytes, idx) = self.str_parts(reg(b))?;
                Self::index(reg(c))
                    .and_then(|i| idx.units(bytes, i as u32).next())
                    .map_or(V::number(f64::NAN), |v| V::int(v as i32))
            }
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
            NewArrayBuffer => {
                let n = Self::index(reg(b)).ok_or_else(|| Failure::Thrown("RangeError".into()))?;
                self.ensure(|r| r.state.heap.additional(n, true, None))?;
                self.spend(n as u64)?;
                self.buffer(std::iter::repeat_n(0, n).collect(), false)?
            }
            NewUint8Array => {
                let buf = reg(b);
                self.kind(buf, K::ArrayBuffer)?;
                if self.state.heap.get(buf)?.detached {
                    return Err(type_error());
                }
                self.record(K::TypedArray, &[buf], None)?
            }
            BufferByteLen => {
                let buf = reg(b);
                self.kind(buf, K::ArrayBuffer)?;
                V::number(self.state.heap.bytes(buf)?.len() as f64)
            }
            TypedArrayGet => {
                let buf = self.word(reg(b), K::TypedArray, 0)?;
                Self::index(reg(c))
                    .and_then(|i| self.state.heap.bytes(buf).ok()?.get(i))
                    .map_or(V::UNDEFINED, |&n| V::int(n as i32))
            }
            TypedArraySet => {
                let buf = self.word(reg(a), K::TypedArray, 0)?;
                let i = Self::index(reg(b));
                let n = reg(c).as_number().unwrap_or(0.);
                if let Some(i) = i.filter(|&i| i < self.state.heap.bytes(buf).unwrap().len()) {
                    self.spend(self.state.heap.copy_cost(buf)?)?;
                    self.state.heap.buffer_mut(buf)?[i] = (n.trunc() % 256.) as i32 as u8;
                }
                return Ok(Control::Next);
            }
            DataViewGetF64 => {
                let buf = reg(b);
                self.kind(buf, K::ArrayBuffer)?;
                if self.state.heap.get(buf)?.detached {
                    return Err(type_error());
                }
                let bytes = Self::index(reg(c))
                    .and_then(|i| self.state.heap.bytes(buf).ok()?.get(i..)?.get(..8))
                    .ok_or_else(|| Failure::Thrown("RangeError".into()))?;
                V::number(f64::from_le_bytes(bytes.try_into().unwrap()))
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
                    self.reserve(32)?;
                    self.state.weak.push(WeakRow {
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
                self.reserve(32)?;
                self.state.weak.push(WeakRow {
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
                self.reserve(32)?;
                self.state.weak.push(WeakRow {
                    kind: WeakKind::Registration,
                    owner,
                    key,
                    value,
                });
                return Ok(Control::Next);
            }
            _ => unreachable!("control or arithmetic opcode in data dispatch"),
        };
        self.regs[base + a as usize] = value;
        Ok(Control::Next)
    }
}
