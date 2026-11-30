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
            Op::CopyDataProperties => self.copy_data(x, y, &[], false, host),
            Op::ObjectRest => {
                Self::require_coercible(x)?;
                let target = self.empty_object()?;
                self.root(target)?;
                let mut excluded = self.materialize(y)?;
                for key in &mut excluded {
                    *key = self.to_property_key(*key, host)?;
                }
                self.copy_data(target, x, &excluded, false, host)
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

    /// Copies onto `target` the own enumerable properties of `source`, as
    /// the `\0copyDataProperties` helper does (LLP 1189 §12.5). Where
    /// `target` has no property and `source` is plain shaped storage none of
    /// whose slots holds an accessor, every property of `source` is an
    /// enumerable data property the helper would read without running any
    /// code and define as new: `target` takes the shape and the values in
    /// one record. Any other pair runs the helper's code.
    pub(super) fn spread_object(&mut self, target: V, source: V, host: &mut dyn Host) -> Run<()> {
        let storage = if self.seeded(counts::Seed::SpreadAttributeRows) {
            self.own_object(source)
                .ok()
                .filter(|own| self.kind_matches(*own, K::Object))
        } else {
            self.plain_storage(source)?
        };
        if let (Some(empty), Some(own)) = (self.empty_plain(target)?, storage) {
            let shape = self.object_shape(own)?;
            if shape != shape::DICTIONARY && !self.seeded(counts::Seed::SpreadHelper) {
                let fields = self.field_count(own)?;
                self.pay_sized(fields)?;
                self.doing(fields);
                let pairs = self.shaped_pairs(own)?;
                let accessor = |value: &V| value.handle_id(K::Getter).is_some();
                if pairs.is_empty() {
                    return Ok(());
                }
                if !pairs.iter().any(accessor) || self.seeded(counts::Seed::SpreadAccessors) {
                    self.pack_object(shape, &pairs, Some(empty))?;
                    return Ok(());
                }
            }
        }
        self.copy_data(target, source, &[], true, host).map(drop)
    }

    /// Creates an object literal from a leading spread followed by a run of
    /// distinct named data properties (`{ ...source, k1: v1, ... }`). When
    /// `source` is plain shaped storage with no accessors and the combined
    /// property count fits a shape, transitions and allocates once without
    /// rewriting an empty target.
    ///
    /// It pays what the instructions it replaces pay, in their order, and
    /// never more: whether the source and the names suit it is decided
    /// before any debit; it then pays for the source's fields as the spread
    /// does before reading them, and for the names as the definitions do.
    /// A source with no field leaves the definitions an empty object, which
    /// takes the layout's shape for the count of its names and no work on
    /// their bytes: so does this. Where it declines, the spread and the
    /// definitions run from the point reached, each paying only what it
    /// has not.
    pub(super) fn object_from_spread(
        &mut self,
        source: V,
        layout: usize,
        first: usize,
        host: &mut dyn Host,
    ) -> Run<V> {
        let program = self.program()?;
        let keys = &program.shapes[layout];
        let k = keys.len();
        let name = |id: u32| match &program.constants[id as usize] {
            verify::Literal::String(bytes) => bytes.as_slice(),
            verify::Literal::Word(_) => unreachable!("a shape names string constants"),
        };
        let suited = keys.iter().all(|&id| name(id).len() <= atoms::LONGEST)
            && !self.state.shapes.full()
            && !self.seeded(counts::Seed::SpreadHelper)
            && !self.seeded(counts::Seed::FieldDefine)
            && !self.seeded(counts::Seed::SpreadAccessors)
            && !self.seeded(counts::Seed::SpreadAttributeRows);
        let storage = if suited {
            self.plain_storage(source)?
        } else {
            None
        };
        // The layout's shape, where the source has no field and its names
        // have one: what the definitions give an empty object.
        let mut whole = None;
        let fields = match storage {
            Some(own) => match (self.object_shape(own)?, self.state.layouts[layout]) {
                (shape::DICTIONARY, _) | (shape::ShapeId(0), shape::DICTIONARY) => None,
                (shape, named) => {
                    let seeded = self.seeded(counts::Seed::SpreadNameBytes);
                    whole = (shape == shape::ShapeId(0) && !seeded).then_some(named);
                    Some((own, self.field_count(own)?))
                }
            },
            None => None,
        };
        let Some((own, src_fields)) = fields.filter(|(_, fields)| fields + k <= 64) else {
            let object = self.empty_object()?;
            self.root(object)?;
            self.spread_object(object, source, host)?;
            self.define_fields(object, layout, first, false, host)?;
            return Ok(object);
        };
        let src_shape = self.object_shape(own)?;
        if let Some(shape) = whole {
            self.pay_sized(k)?;
            self.doing(k);
            let mut pairs = [V::UNDEFINED; 128];
            for (pair, value) in pairs.chunks_exact_mut(2).zip(&self.regs[first..first + k]) {
                pair[1] = *value;
            }
            #[cfg(debug_assertions)]
            counts::bump(&self.state.counts.ordinary_fields, k as u64);
            return self.pack_object(shape, &pairs[..2 * k], None);
        }
        self.pay_sized(src_fields)?;
        self.doing(src_fields);
        let mut pairs = self.shaped_pairs(own)?;
        if pairs
            .chunks_exact(2)
            .any(|p| p[1].handle_id(K::Getter).is_some())
        {
            // The spread has paid as much when it finds an accessor, and
            // goes on as its helper does.
            let object = self.empty_object()?;
            self.root(object)?;
            self.copy_data(object, source, &[], true, host)?;
            self.define_fields(object, layout, first, false, host)?;
            return Ok(object);
        }
        // The names, to the debit one count of fields and names would make.
        let units = |n: usize| n.div_ceil(work::WORK_PER_FUEL as usize);
        let rest = units(src_fields + k) - units(src_fields);
        self.pay_sized(rest * work::WORK_PER_FUEL as usize)?;
        self.doing(k);
        let mut final_shape = src_shape;
        for (i, &id) in keys.iter().enumerate() {
            let bytes = name(id);
            self.pay_work(bytes.len())?;
            let val = self.regs[first + i];
            if let Some(slot) = self.shaped_slot(final_shape, Key::Name(bytes))? {
                pairs[slot - 1] = if self.seeded(counts::Seed::SpreadValueDropped) {
                    V::UNDEFINED
                } else {
                    val
                };
            } else {
                final_shape = self.transition(final_shape, bytes)?;
                if final_shape == shape::DICTIONARY {
                    // The shape table has no room for a name: the object is
                    // the spread's, and the definitions, paid for, define
                    // every name on it.
                    let pairs = self.shaped_pairs(own)?;
                    let object = self.pack_object(src_shape, &pairs, None)?;
                    self.root(object)?;
                    self.define_fields(object, layout, first, true, host)?;
                    return Ok(object);
                }
                pairs.extend([V::UNDEFINED, val]);
            }
        }
        #[cfg(debug_assertions)]
        counts::bump(&self.state.counts.ordinary_fields, k as u64);
        self.pack_object(final_shape, &pairs, None)
    }

    /// With `paid`, a sparse source's keys are paid for before they are
    /// read (`key_slots`).
    fn copy_data(
        &mut self,
        target: V,
        source: V,
        excluded: &[V],
        paid: bool,
        host: &mut dyn Host,
    ) -> Run<V> {
        if matches!(source, V::NULL | V::UNDEFINED) {
            return Ok(target);
        }
        let keys = if paid && source.handle_id(K::Proxy).is_none() {
            let slots = self.key_slots(source, true, false, true)?;
            slots.into_iter().map(|(key, _)| key).collect()
        } else {
            self.internal_keys(source, true, false, host)?
        };
        let base = self.roots.len();
        'keys: for key in keys {
            self.spend(1)?;
            self.doing(1);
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

#[cfg(all(test, debug_assertions))]
mod tests {
    use super::*;

    struct NoHost;
    impl Host for NoHost {
        fn call_sync(&mut self, _: u32, _: Vec<HostArg>) -> Result<HostValue, String> {
            panic!("unexpected host call")
        }

        fn post(&mut self, _: RequestId, _: u32, _: Vec<HostArg>) {
            panic!("unexpected host request")
        }
    }

    /// A slot that holds an accessor is read, never copied, though its
    /// object has no attribute row, as only hand-assembled code leaves one:
    /// the copy holds the value the accessor gave. The seed that copies
    /// slots as they stand leaves the accessor in the copy.
    #[test]
    fn seeded_a_spread_reads_an_accessor_slot() {
        for seeded in [false, true] {
            let mut r = Realm::new(Limits::default(), SessionInputs::default());
            if seeded {
                r.seed(counts::Seed::SpreadAccessors);
            }
            r.remaining = 1_000_000;
            let accessor = r
                .record(K::Getter, &[V::UNDEFINED, V::UNDEFINED], None)
                .unwrap();
            r.root(accessor).unwrap();
            let source = r.empty_object().unwrap();
            r.root(source).unwrap();
            r.named(source, b"a", accessor).unwrap();
            r.named(source, b"b", V::int(2)).unwrap();
            let target = r.empty_object().unwrap();
            r.root(target).unwrap();
            r.spread_object(target, source, &mut NoHost).unwrap();
            let read =
                |r: &mut Realm, key: &[u8]| r.property(target, Key::Name(key)).unwrap().unwrap().1;
            assert_eq!(read(&mut r, b"b"), V::int(2));
            assert_eq!(read(&mut r, b"a") == V::UNDEFINED, !seeded);
        }
    }
}
