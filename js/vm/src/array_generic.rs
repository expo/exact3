//! The Array.prototype methods that a dense array runs on its storage, for
//! every other receiver: an array-like object, a proxy, or an array with holes
//! or accessor elements. Each follows its ECMA-262 §23.1.3 algorithm through
//! Get, Set, HasProperty and DeletePropertyOrThrow.
use super::*;
use core_builtin::arg;
use descriptors::{CONFIGURE, ENUMERATE, WRITE};
use exact_js_builtins_core::Operation as Op;
use heap::type_error;
use seam::Key;

impl Realm {
    /// A plain array whose every index below its length holds a data value,
    /// so its storage answers what Get would.
    pub(super) fn dense_array(&mut self, a: V) -> Run<bool> {
        if !self.kind_matches(a, K::Array)
            || self.state.heap.get(a)?.elements == ElementKind::Dictionary
        {
            return Ok(false);
        }
        let len = self.array_length(a)?;
        self.pay_work(len)?;
        Ok(self.state.heap.words(a)?.take(len).all(|v| v != V::HOLE))
    }

    fn index_key(&mut self, i: usize, host: &mut dyn Host) -> Run<V> {
        self.to_property_key(V::number(i as f64), host)
    }

    fn get_index(&mut self, o: V, i: usize, host: &mut dyn Host) -> Run<V> {
        self.get_value(o, Key::Word(V::number(i as f64)), host)
    }

    fn has_index(&mut self, o: V, i: usize, host: &mut dyn Host) -> Run<bool> {
        self.has_property(o, Key::Word(V::number(i as f64)), host)
    }

    fn set_index(&mut self, o: V, i: usize, value: V, host: &mut dyn Host) -> Run<()> {
        let key = self.index_key(i, host)?;
        if self.internal_set(o, key, value, o, host)? {
            Ok(())
        } else {
            Err(type_error())
        }
    }

    fn delete_index(&mut self, o: V, i: usize, host: &mut dyn Host) -> Run<()> {
        let key = self.index_key(i, host)?;
        if self.internal_delete(o, key, host)? {
            Ok(())
        } else {
            Err(type_error())
        }
    }

    fn set_length(&mut self, o: V, len: usize, host: &mut dyn Host) -> Run<()> {
        let key = self.text(b"length")?;
        self.root(key)?;
        if self.internal_set(o, key, V::number(len as f64), o, host)? {
            Ok(())
        } else {
            Err(type_error())
        }
    }

    pub(super) fn array_of(&mut self, ctor: V, args: &[V], host: &mut dyn Host) -> Run<V> {
        match self.require_constructor(ctor) {
            Err(Failure::Thrown(_)) => {
                self.pay_work(args.len())?;
                self.record(K::Array, args, None)
            }
            Err(error) => Err(error),
            Ok(()) => {
                let array = self.construct(ctor, ctor, &[V::number(args.len() as f64)], host)?;
                self.root(array)?;
                for (index, &value) in args.iter().enumerate() {
                    self.create_array_element(array, index, value, host)?;
                }
                self.set_length(array, args.len(), host)?;
                Ok(array)
            }
        }
    }

    fn create_array_element(
        &mut self,
        array: V,
        index: usize,
        value: V,
        host: &mut dyn Host,
    ) -> Run<()> {
        if index >= MAX_SAFE {
            return Err(type_error());
        }
        let start = self.roots.len();
        self.root(value)?;
        self.spend(1)?;
        let key = self.index_key(index, host)?;
        self.root(key)?;
        let result = self.define_class_data(array, key, value, WRITE | ENUMERATE | CONFIGURE, host);
        self.roots.truncate(start);
        result
    }

    pub(super) fn array_flat_map(
        &mut self,
        receiver: V,
        args: &[V],
        host: &mut dyn Host,
    ) -> Run<V> {
        let source = self.to_object(receiver)?;
        self.root(source)?;
        let len = self.array_like_length(source, host)?;
        let mapper = arg(args, 0);
        if !self.is_callable(mapper) {
            return Err(type_error());
        }
        let target = match self.array_species(source, 0, host)? {
            Some(target) => target,
            None => self.record(K::Array, &[], None)?,
        };
        self.root(target)?;
        let mut written = 0;
        let scope = self.roots.len();
        for index in 0..len {
            self.spend(1)?;
            if self.has_index(source, index, host)? {
                let element = self.get_index(source, index, host)?;
                self.root(element)?;
                let values = [element, V::number(index as f64), source];
                let mapped = self.callback(mapper, arg(args, 1), &values, host)?;
                self.root(mapped)?;
                if self.proxy_is_array(mapped)? {
                    let len = self.array_like_length(mapped, host)?;
                    let inner = self.roots.len();
                    for index in 0..len {
                        self.spend(1)?;
                        if self.has_index(mapped, index, host)? {
                            let item = self.get_index(mapped, index, host)?;
                            self.create_array_element(target, written, item, host)?;
                            written += 1;
                        }
                        self.roots.truncate(inner);
                    }
                } else {
                    self.create_array_element(target, written, mapped, host)?;
                    written += 1;
                }
            }
            self.roots.truncate(scope);
        }
        Ok(target)
    }

    /// Moves the element at `from` to `to`, or deletes `to` when `from` is absent.
    fn move_generic_index(&mut self, o: V, from: usize, to: usize, host: &mut dyn Host) -> Run<()> {
        self.spend(1)?;
        if self.has_index(o, from, host)? {
            let value = self.get_index(o, from, host)?;
            self.root(value)?;
            self.set_index(o, to, value, host)
        } else {
            self.delete_index(o, to, host)
        }
    }

    pub(super) fn generic_array_method(
        &mut self,
        name: Op,
        receiver: V,
        args: &[V],
        host: &mut dyn Host,
    ) -> Run<V> {
        let o = self.to_object(receiver)?;
        self.root(o)?;
        if name == Op::Concat {
            return self.generic_concat(o, args, host);
        }
        if name == Op::Sort {
            let compare = arg(args, 0);
            if compare != V::UNDEFINED && !self.is_callable(compare) {
                return Err(type_error());
            }
        }
        let len = self.array_like_length(o, host)?;
        let scope = self.roots.len();
        let answer = match name {
            Op::Push => {
                if len + args.len() > MAX_SAFE {
                    return Err(type_error());
                }
                for (k, &item) in args.iter().enumerate() {
                    self.spend(1)?;
                    self.set_index(o, len + k, item, host)?;
                }
                self.set_length(o, len + args.len(), host)?;
                V::number((len + args.len()) as f64)
            }
            Op::Pop if len == 0 => {
                self.set_length(o, 0, host)?;
                V::UNDEFINED
            }
            Op::Pop => {
                let element = self.get_index(o, len - 1, host)?;
                self.root(element)?;
                self.delete_index(o, len - 1, host)?;
                self.set_length(o, len - 1, host)?;
                element
            }
            Op::Shift if len == 0 => {
                self.set_length(o, 0, host)?;
                V::UNDEFINED
            }
            Op::Shift => {
                let first = self.get_index(o, 0, host)?;
                self.root(first)?;
                for k in 1..len {
                    let mark = self.roots.len();
                    self.move_generic_index(o, k, k - 1, host)?;
                    self.roots.truncate(mark);
                }
                self.delete_index(o, len - 1, host)?;
                self.set_length(o, len - 1, host)?;
                first
            }
            Op::Unshift => {
                let count = args.len();
                if count > 0 {
                    if len + count > MAX_SAFE {
                        return Err(type_error());
                    }
                    for k in (0..len).rev() {
                        let mark = self.roots.len();
                        self.move_generic_index(o, k, k + count, host)?;
                        self.roots.truncate(mark);
                    }
                    for (j, &item) in args.iter().enumerate() {
                        self.set_index(o, j, item, host)?;
                    }
                }
                self.set_length(o, len + count, host)?;
                V::number((len + count) as f64)
            }
            Op::Reverse => {
                for lower in 0..len / 2 {
                    self.spend(1)?;
                    let mark = self.roots.len();
                    let upper = len - lower - 1;
                    let lower_value = if self.has_index(o, lower, host)? {
                        Some(self.get_index(o, lower, host)?)
                    } else {
                        None
                    };
                    if let Some(v) = lower_value {
                        self.root(v)?;
                    }
                    let upper_value = if self.has_index(o, upper, host)? {
                        Some(self.get_index(o, upper, host)?)
                    } else {
                        None
                    };
                    if let Some(v) = upper_value {
                        self.root(v)?;
                    }
                    match upper_value {
                        Some(v) => self.set_index(o, lower, v, host)?,
                        None if lower_value.is_some() => self.delete_index(o, lower, host)?,
                        None => {}
                    }
                    match lower_value {
                        Some(v) => self.set_index(o, upper, v, host)?,
                        None if upper_value.is_some() => self.delete_index(o, upper, host)?,
                        None => {}
                    }
                    self.roots.truncate(mark);
                }
                o
            }
            Op::Sort => {
                let mut items = Vec::new();
                for k in 0..len {
                    self.spend(1)?;
                    if self.has_index(o, k, host)? {
                        let value = self.get_index(o, k, host)?;
                        self.root(value)?;
                        items.push(value);
                    }
                }
                self.sorted(&mut items, arg(args, 0), host)?;
                for (j, &item) in items.iter().enumerate() {
                    self.spend(1)?;
                    self.set_index(o, j, item, host)?;
                }
                for j in items.len()..len {
                    self.spend(1)?;
                    self.delete_index(o, j, host)?;
                }
                o
            }
            Op::Flat => {
                let depth = match arg(args, 0) {
                    V::UNDEFINED => 1,
                    x => self.to_integer_or_infinity(x, host)?.max(0.) as usize,
                };
                let mut out = Vec::new();
                self.flatten_into(&mut out, o, len, depth, host)?;
                self.record(K::Array, &out, None)?
            }
            _ => return Err(type_error()),
        };
        self.roots.truncate(scope);
        Ok(answer)
    }

    /// FlattenIntoArray (ECMA-262 §23.1.3.13.1); every value pushed stays rooted.
    fn flatten_into(
        &mut self,
        out: &mut Vec<V>,
        source: V,
        len: usize,
        depth: usize,
        host: &mut dyn Host,
    ) -> Run<()> {
        let mut stack = vec![(source, 0usize, len, depth)];
        while let Some((object, k, len, depth)) = stack.pop() {
            if k >= len {
                continue;
            }
            self.spend(1)?;
            stack.push((object, k + 1, len, depth));
            if !self.has_index(object, k, host)? {
                continue;
            }
            let element = self.get_index(object, k, host)?;
            self.root(element)?;
            if depth > 0 && self.proxy_is_array(element)? {
                let inner = self.array_like_length(element, host)?;
                self.reserve(stack.len().checked_mul(32).ok_or_else(oom)?)?;
                stack.push((element, 0, inner, depth - 1));
            } else {
                self.reserve(out.len().checked_mul(8).ok_or_else(oom)?.saturating_add(8))?;
                out.push(element);
            }
        }
        Ok(())
    }

    /// Array.prototype.concat (ECMA-262 §23.1.3.2); holes of spread arrays stay holes.
    fn generic_concat(&mut self, o: V, args: &[V], host: &mut dyn Host) -> Run<V> {
        let mut out = Vec::new();
        for &item in std::iter::once(&o).chain(args) {
            if self.concat_spreadable(item, host)? {
                let len = self.array_like_length(item, host)?;
                if out.len().saturating_add(len) > MAX_SAFE {
                    return Err(type_error());
                }
                for k in 0..len {
                    self.spend(1)?;
                    let value = if self.has_index(item, k, host)? {
                        let value = self.get_index(item, k, host)?;
                        self.root(value)?;
                        value
                    } else {
                        V::HOLE
                    };
                    self.reserve(out.len().checked_mul(8).ok_or_else(oom)?.saturating_add(8))?;
                    out.push(value);
                }
            } else {
                out.push(item);
            }
        }
        self.record(K::Array, &out, None)
    }

    /// IsConcatSpreadable (ECMA-262 §23.1.3.2.1).
    fn concat_spreadable(&mut self, value: V, host: &mut dyn Host) -> Run<bool> {
        if !value.is_object() {
            return Ok(false);
        }
        if self
            .state
            .globals
            .get(4)
            .is_some_and(|&r| self.kind_matches(r, K::Object))
        {
            let symbol = self.well_known_symbol(b"isConcatSpreadable")?;
            let spreadable = self.get_value(value, Key::Word(symbol), host)?;
            if spreadable != V::UNDEFINED {
                return Ok(self.builtin_truthy(spreadable));
            }
        }
        self.proxy_is_array(value)
    }
}

pub(super) const MAX_SAFE: usize = 9_007_199_254_740_991;
