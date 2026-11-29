use super::*;
use core_builtin::arg;
use descriptors::{CONFIGURE, ENUMERATE, WRITE};
use exact_js_builtins_core::Operation as Op;
use heap::type_error;
use seam::Key;

impl Realm {
    pub(super) fn literal_operation(&mut self, op: Op, args: &[V], host: &mut dyn Host) -> Run<V> {
        let x = arg(args, 0);
        let y = arg(args, 1);
        let z = arg(args, 2);
        match op {
            Op::AppendIterable => {
                let iterator = self.iterator_record(y, host)?;
                self.root(iterator)?;
                self.append_iterator(x, iterator, host)?;
                Ok(x)
            }
            Op::IteratorRest => {
                let array = self.record(K::Array, &[], None)?;
                self.root(array)?;
                self.append_iterator(array, x, host)?;
                Ok(array)
            }
            Op::CopyDataProperties => self.copy_data(x, y, &[], host),
            Op::ObjectRest => {
                Self::require_coercible(x)?;
                let target = self.empty_object()?;
                self.root(target)?;
                let mut excluded = self.materialize(y)?;
                for key in &mut excluded {
                    *key = self.to_property_key(*key, host)?;
                }
                self.copy_data(target, x, &excluded, host)
            }
            Op::RequireCoercible => Self::require_coercible(x),
            Op::MemberName => {
                let key = self.to_property_key(y, host)?;
                self.set_member_name(x, key, Self::index(z).ok_or_else(type_error)?, false, host)
            }
            Op::Power => {
                let (x, y) = self.numeric_operands(x, y, host)?;
                if x.handle_id(K::BigInt).is_some() || y.handle_id(K::BigInt).is_some() {
                    return self.bigint_binary(BigIntOp::Power, x, y);
                }
                let base = self.to_number(x, host)?;
                let exponent = self.to_number(y, host)?;
                Ok(V::number(
                    exact_js_builtins_core::math(Op::Pow, &[base, exponent]).unwrap(),
                ))
            }
            Op::TemplateObject => {
                self.kind(x, K::Array)?;
                self.kind(y, K::Array)?;
                self.set_integrity(y, true, true)?;
                let raw = self.text(b"raw")?;
                self.root(raw)?;
                self.define_class_data(x, raw, y, 0, host)?;
                self.set_integrity(x, true, true)
            }
            _ => Err(type_error()),
        }
    }

    fn require_coercible(value: V) -> Run<V> {
        if matches!(value, V::NULL | V::UNDEFINED) {
            Err(type_error())
        } else {
            Ok(value)
        }
    }

    pub(super) fn append_iterator(
        &mut self,
        target: V,
        iterator: V,
        host: &mut dyn Host,
    ) -> Run<()> {
        let scratch = self.roots.len();
        #[cfg(test)]
        {
            self.spread_words[0] += 1;
        }
        let Some(first) = self.iterator_take(iterator, true, host)? else {
            self.roots.truncate(scratch);
            return Ok(());
        };
        self.roots.truncate(scratch);
        self.root(first)?;
        let start = self.roots.len();
        let prefix = self.materialize(target)?;
        #[cfg(test)]
        {
            self.spread_words[1] += prefix.len();
        }
        if !self.array_length_writable(target) || self.writable(target, None).is_err() {
            return self.abort_append(iterator, type_error(), host);
        }
        self.reserve(prefix.len() * 8)?;
        self.roots.extend(prefix);
        let mut value = first;
        loop {
            if self.roots.len() - start == u32::MAX as usize {
                return self.abort_append(iterator, core_builtin::range(), host);
            }
            self.root(value)?;
            let end = self.roots.len();
            #[cfg(test)]
            {
                self.spread_words[0] += 1;
            }
            let next = self.iterator_take(iterator, true, host)?;
            self.roots.truncate(end);
            let Some(next) = next else { break };
            value = next;
        }
        #[cfg(test)]
        {
            self.spread_words[2] += self.roots.len() - start;
        }
        self.spend((self.roots.len() - start) as u64)?;
        self.record_roots(K::Array, start, Some(target))?;
        self.roots.truncate(scratch);
        Ok(())
    }

    fn abort_append(&mut self, iterator: V, error: Failure, host: &mut dyn Host) -> Run<()> {
        if let Err(failure @ (Failure::Limit(_) | Failure::Refused(_))) =
            self.close_iterator_record(iterator, host)
        {
            return Err(failure);
        }
        self.thrown = None;
        Err(error)
    }

    fn copy_data(&mut self, target: V, source: V, excluded: &[V], host: &mut dyn Host) -> Run<V> {
        if matches!(source, V::NULL | V::UNDEFINED) {
            return Ok(target);
        }
        if excluded.is_empty()
            && self.state.views.is_empty()
            && target.handle_id(K::Object).is_some()
            && source.handle_id(K::Object).is_some()
        {
            let target_id = target.reference().unwrap().1;
            let source_id = source.reference().unwrap().1;
            if !self.state.attributes.contains_key(&target_id)
                && !self.state.attributes.contains_key(&source_id)
            {
                let target_shape = self.object_shape(target)?;
                let source_shape = self.object_shape(source)?;
                if target_shape == shape::ShapeId(0)
                    && source_shape != shape::DICTIONARY
                    && source_shape != shape::ShapeId(0)
                {
                    let count = self.state.shapes.count(source_shape).unwrap_or(0);
                    let mut vals = Vec::with_capacity(count);
                    let mut has_getter = false;
                    {
                        let bytes = self.state.heap.record_bytes(source, K::Object)?;
                        let inline_n = count.min(shape::INLINE);
                        for i in 0..inline_n {
                            let v = heap::word_at(bytes, 1 + i)?;
                            if v.handle_id(K::Getter).is_some() {
                                has_getter = true;
                                break;
                            }
                            vals.push(v);
                        }
                        if !has_getter && count > shape::INLINE {
                            let overflow = heap::word_at(bytes, 1 + shape::INLINE)?;
                            let obytes = self.state.heap.record_bytes(overflow, K::Slots)?;
                            for i in 0..(count - shape::INLINE) {
                                let v = heap::word_at(obytes, i)?;
                                if v.handle_id(K::Getter).is_some() {
                                    has_getter = true;
                                    break;
                                }
                                vals.push(v);
                            }
                        }
                    }
                    if !has_getter {
                        self.spend(count as u64)?;
                        let mut buf = [V::UNDEFINED; 2 + shape::INLINE];
                        buf[0] = V::number(source_shape.0 as f64);
                        let inline_n = count.min(shape::INLINE);
                        buf[1..1 + inline_n].copy_from_slice(&vals[..inline_n]);
                        let len = if count > shape::INLINE {
                            let overflow = self.record(K::Slots, &vals[shape::INLINE..], None)?;
                            self.root(overflow)?;
                            buf[1 + shape::INLINE] = overflow;
                            2 + shape::INLINE
                        } else {
                            1 + count
                        };
                        self.record(K::Object, &buf[..len], Some(target))?;
                        return Ok(target);
                    }
                }
            }
        }
        let keys = self.internal_keys(source, true, false, host)?;
        let base = self.roots.len();
        'keys: for key in keys {
            self.spend(1)?;
            self.spend(excluded.len() as u64)?;
            for &excluded in excluded {
                if self.same_value(excluded, key)? {
                    continue 'keys;
                }
            }
            if self
                .internal_descriptor(source, key, host)?
                .is_some_and(|p| p.flags & ENUMERATE != 0)
            {
                let value = self.get_value(source, Key::Word(key), host)?;
                self.root(value)?;
                self.define_class_data(target, key, value, CONFIGURE | ENUMERATE | WRITE, host)?;
                self.roots.truncate(base);
            }
        }
        Ok(target)
    }
}
