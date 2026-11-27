use super::*;
use core_builtin::arg;
use exact_js_builtins_core::Operation as Op;
use heap::type_error;
use seam::Key;
use wire::{require, Checked, Reader, WriteWire};
#[derive(Clone, Default)]
pub(super) struct Attributes {
    frozen: bool,
    sealed_extensions: bool,
    pub(super) prototype: Option<V>,
    pub(super) own: Option<V>,
    // Bit zero is writable, bit one enumerable and bit two configurable.
    flags: BTreeMap<usize, u8>,
    cell: Option<u32>,
    epoch: u32,
}
impl Attributes {
    pub(super) fn encode(&self, w: &mut Vec<u8>) {
        w.push(
            self.frozen as u8
                | (self.cell.is_some() as u8) << 1
                | (self.sealed_extensions as u8) << 2
                | (self.prototype.is_some() as u8) << 3
                | (self.own.is_some() as u8) << 4,
        );
        if let Some(id) = self.cell {
            w.word(id)
        }
        if let Some(p) = self.prototype {
            w.long(p.bits());
        }
        if let Some(obj) = self.own {
            w.long(obj.bits());
        }
        w.word(self.epoch);
        w.word(self.flags.len() as u32);
        for (&slot, &flags) in &self.flags {
            w.word(slot as u32);
            w.push(flags)
        }
    }
    pub(super) fn decode(r: &mut Reader<'_>, size: usize, room: usize) -> Checked<Self> {
        let bits = r.byte()?;
        require(bits < 32, "object flags")?;
        let cell = if bits & 2 != 0 { Some(r.word()?) } else { None };
        let prototype = if bits & 8 != 0 {
            Some(V::word(r.long()?))
        } else {
            None
        };
        let own = if bits & 16 != 0 {
            Some(V::word(r.long()?))
        } else {
            None
        };
        let epoch = r.word()?;
        let n = r.word()? as usize;
        require(n <= room / 24, "descriptor table")?;
        let mut flags = BTreeMap::new();
        for _ in 0..n {
            let slot = r.word()? as usize;
            let f = r.byte()?;
            require(
                slot >= 2
                    && slot % 2 == 0
                    && slot < size
                    && f < 8
                    && flags.insert(slot, f).is_none(),
                "property descriptor",
            )?;
        }
        Ok(Self {
            frozen: bits & 1 != 0,
            sealed_extensions: bits & 4 != 0,
            prototype,
            own,
            cell,
            epoch,
            flags,
        })
    }
    pub(super) fn charge(&self) -> usize {
        48 + 24 * self.flags.len()
    }
}
impl Realm {
    pub(super) fn named_hidden(&mut self, obj: V, key: &[u8], value: V) -> Run<()> {
        self.named_flags(obj, key, value, 5)
    }
    pub(super) fn named_flags(&mut self, obj: V, key: &[u8], value: V, flags: u8) -> Run<()> {
        self.named(obj, key, value)?;
        let own = self.own_object(obj)?;
        let (slot, _) = self.property(own, Key::Name(key))?.ok_or_else(type_error)?;
        self.set_flags(own, slot, flags)
    }
    pub(super) fn set_direct_proto(&mut self, obj: V, proto: V) -> Run<()> {
        self.attrs(obj)?.prototype = Some(proto);
        Ok(())
    }
    pub(super) fn hide_property(&mut self, obj: V, slot: usize) -> Run<()> {
        self.set_flags(obj, slot, 5)
    }
    fn set_flags(&mut self, obj: V, slot: usize, flags: u8) -> Run<()> {
        if !self.attrs(obj)?.flags.contains_key(&slot) {
            self.reserve(24)?;
            self.state.attr_bytes += 24;
        }
        self.attrs(obj)?.flags.insert(slot, flags);
        Ok(())
    }
    pub(super) fn attrs(&mut self, obj: V) -> Run<&mut Attributes> {
        let id = obj.reference().ok_or_else(type_error)?.1;
        if !self.state.attributes.contains_key(&id) {
            self.reserve(48)?;
            self.state.attr_bytes += 48;
        }
        Ok(self.state.attributes.entry(id).or_default())
    }
    pub(super) fn mark_proto(&mut self, obj: V) -> Run<()> {
        if obj != V::NULL {
            let own = self.ensure_own_object(obj)?;
            let id = own.reference().ok_or_else(type_error)?.1;
            let parent = if own != obj {
                self.word(obj, K::Instance, 1)?
            } else {
                V::NULL
            };
            let root = if parent == V::NULL {
                id
            } else {
                let owner = self
                    .own_object(parent)?
                    .reference()
                    .ok_or_else(type_error)?
                    .1;
                self.state
                    .attributes
                    .get(&owner)
                    .and_then(|a| a.cell)
                    .ok_or_else(type_error)?
            };
            self.attrs(own)?.cell = Some(root);
        }
        Ok(())
    }
    pub(super) fn prototype_epoch(&self, proto: V) -> Option<u64> {
        let id = self.own_object(proto).ok()?.reference()?.1;
        let cell = self.state.attributes.get(&id)?.cell?;
        let epoch = self.state.attributes.get(&cell)?.epoch;
        Some((u64::from(self.feedback.epoch) << 32) | u64::from(epoch))
    }
    pub(super) fn changed(&mut self, obj: V) {
        let Ok(own) = self.own_object(obj) else {
            return;
        };
        let cell = own
            .reference()
            .and_then(|(_, id)| self.state.attributes.get(&id)?.cell);
        if own == self.state.object_proto || cell.is_some() {
            self.invalidate_prototypes()
        }
        if let Some(row) = cell.and_then(|id| self.state.attributes.get_mut(&id)) {
            let (epoch, wrapped) = row.epoch.overflowing_add(1);
            row.epoch = epoch;
            if wrapped {
                self.feedback.clear_prototype_slots();
            }
        }
    }
    pub(super) fn writable(&self, obj: V, slot: Option<usize>) -> Run<()> {
        if let Some(row) = obj
            .reference()
            .and_then(|(_, id)| self.state.attributes.get(&id))
        {
            if row.frozen
                || (row.sealed_extensions && slot.is_none())
                || slot.is_some_and(|i| row.flags.get(&i).unwrap_or(&7) & 1 == 0)
            {
                return Err(type_error());
            }
        }
        Ok(())
    }
    pub(super) fn delete_slot(&mut self, obj: V, slot: usize) -> Run<()> {
        let (_, id) = obj.reference().ok_or_else(type_error)?;
        if self
            .state
            .attributes
            .get(&id)
            .is_some_and(|row| row.frozen || row.flags.get(&slot).unwrap_or(&7) & 4 == 0)
        {
            return Err(type_error());
        }
        self.materialize_record(obj)?;
        let mut pairs = self.pairs(obj)?;
        let shape = self.object_shape(obj)?;
        let next = if shape != shape::DICTIONARY && slot == pairs.len() {
            self.state.shapes.parent(shape)
        } else {
            shape::DICTIONARY
        };
        pairs.drain(slot - 2..slot);
        self.pack_object(next, &pairs, Some(obj))?;
        if let Some(row) = self.state.attributes.get_mut(&id) {
            if row.flags.contains_key(&slot) {
                self.state.attr_bytes -= 24;
            }
            row.flags = std::mem::take(&mut row.flags)
                .into_iter()
                .filter(|&(s, _)| s != slot)
                .map(|(s, f)| (if s > slot { s - 2 } else { s }, f))
                .collect()
        }
        self.changed(obj);
        Ok(())
    }
    pub(super) fn own_keys(&mut self, obj: V, include_symbols: bool) -> Run<Vec<V>> {
        let len = match obj.reference().map(|(k, _)| k) {
            Some(K::Array) => Some(self.array_length(obj)?),
            Some(K::String) => Some(self.str_parts(obj)?.1.len as usize),
            Some(K::TypedArray) => self
                .typed()?
                .property(self, obj, b"length")?
                .and_then(Self::index),
            _ => None,
        };
        if let Some(len) = len {
            let mut keys = Vec::new();
            for i in 0..len {
                self.spend(1)?;
                if !self.kind_matches(obj, K::Array) || self.element(obj, i)?.is_some() {
                    let key = self.text(i.to_string().as_bytes())?;
                    self.root(key)?;
                    keys.push(key)
                }
            }
            return Ok(keys);
        }
        if obj == V::UNDEFINED || obj == V::NULL {
            return Err(type_error());
        }
        let obj = self.ensure_own_object(obj)?;
        if !self.kind_matches(obj, K::Object) {
            return Ok(Vec::new());
        }
        let all = self.keys_in_order(obj)?;
        let len = all.len();
        self.spend(len as u64)?;
        let attrs = self
            .state
            .attributes
            .get(&obj.reference().ok_or_else(type_error)?.1);
        let mut symbols = Vec::new();
        let mut numeric = Vec::new();
        let mut keys = Vec::new();
        for (i, key) in all.into_iter().enumerate() {
            if attrs
                .and_then(|a| a.flags.get(&(2 * i + 2)))
                .is_some_and(|f| f & 2 == 0)
            {
                continue;
            }
            if !self.kind_matches(key, K::String) {
                if include_symbols {
                    symbols.push(key);
                }
                continue;
            }
            let bytes = self.state.heap.bytes(key)?;
            if let Some(index) = std::str::from_utf8(bytes)
                .ok()
                .and_then(|s| s.parse::<u32>().ok())
                .filter(|&i| i < u32::MAX && i.to_string().as_bytes() == bytes)
            {
                numeric.push((index, key))
            } else {
                keys.push(key)
            }
        }
        numeric.sort_unstable_by_key(|&(i, _)| i);
        Ok(numeric
            .into_iter()
            .map(|(_, k)| k)
            .chain(keys)
            .chain(symbols)
            .collect())
    }
    fn same_value(&self, x: V, y: V) -> bool {
        match (x.as_number(), y.as_number()) {
            (Some(a), Some(b)) => a.to_bits() == b.to_bits() || a.is_nan() && b.is_nan(),
            _ => self.equal(x, y),
        }
    }
    pub(super) fn object_builtin(
        &mut self,
        name: Op,
        recv: V,
        args: &[V],
        host: &mut dyn Host,
    ) -> Run<V> {
        let x = arg(args, 0);
        let y = arg(args, 1);
        match name {
            Op::Is => Ok(V::bool(self.same_value(x, y))),
            Op::Create => {
                if x != V::NULL {
                    let own = self.own_object(x)?;
                    self.kind(own, K::Object)?
                }
                self.instance(x)
            }
            Op::GetPrototypeOf => {
                if x == V::NULL || x == V::UNDEFINED {
                    return Err(type_error());
                }
                self.resolved_proto(x)
            }
            Op::SetPrototypeOf => {
                if x == V::UNDEFINED || x == V::NULL || (y != V::NULL && !y.is_object()) {
                    return Err(type_error());
                }
                if !x.is_object() {
                    return Ok(x);
                }
                self.standard_prototype()?;
                let own = self.ensure_own_object(x)?;
                self.materialize_record(own)?;
                if self.resolved_proto(x)? == y {
                    return Ok(x);
                }
                if x == self.state.object_proto {
                    return Err(type_error());
                }
                self.writable(own, None)?;
                let mut p = y;
                while p != V::NULL {
                    self.spend(1)?;
                    if p == x {
                        return Err(type_error());
                    }
                    p = self.resolved_proto(p)?;
                }
                self.mark_proto(y)?;
                if self.kind_matches(x, K::Instance) {
                    self.state.heap.set_word(x, 1, y)?
                } else {
                    self.attrs(x)?.prototype = Some(y);
                }
                self.invalidate_prototypes();
                Ok(x)
            }
            Op::PreventExtensions => {
                if x.is_object() {
                    let own = self.own_object(x)?;
                    self.materialize_record(own)?;
                    self.attrs(own)?.sealed_extensions = true;
                }
                Ok(x)
            }
            Op::IsExtensible => Ok(V::bool(
                x.is_object()
                    && !self
                        .own_object(x)?
                        .reference()
                        .and_then(|(_, id)| self.state.attributes.get(&id))
                        .is_some_and(|a| a.frozen || a.sealed_extensions),
            )),
            Op::Freeze => {
                if x.is_object() {
                    let own = self.own_object(x)?;
                    self.materialize_record(own)?;
                    self.attrs(own)?.frozen = true;
                    self.changed(own)
                }
                Ok(x)
            }
            Op::IsFrozen => Ok(V::bool(
                !x.is_object()
                    || self
                        .own_object(x)?
                        .reference()
                        .and_then(|(_, id)| self.state.attributes.get(&id))
                        .is_some_and(|a| a.frozen),
            )),
            Op::HasOwn | Op::HasOwnProperty => {
                let (obj, key) = if name == Op::HasOwn {
                    (x, y)
                } else {
                    (recv, x)
                };
                let Key::Word(k) = self.property_key(Key::Word(key))? else {
                    return Err(type_error());
                };
                let key = Key::Word(k);
                let own = if self.kind_matches(obj, K::Closure) {
                    self.ordinary_function_own(obj)?
                } else {
                    self.own_object(obj)?
                };
                let base = self.primitive_value(obj)?;
                if self.kind_matches(own, K::Object) && self.property(own, key)?.is_some() {
                    return Ok(V::bool(true));
                }
                let name = if self.kind_matches(k, K::String) {
                    self.state.heap.bytes(k)?
                } else {
                    &[]
                };
                let exists = match base.reference().map(|(k, _)| k) {
                    Some(K::Array) => {
                        name == b"length"
                            || self
                                .element_index(k)
                                .map(|i| self.element(base, i))
                                .transpose()?
                                .flatten()
                                .is_some()
                    }
                    Some(K::String) => {
                        name == b"length"
                            || self.element_index(k).is_some_and(|i| {
                                i < self.str_parts(base).map_or(0, |(_, idx)| idx.len as usize)
                            })
                    }
                    Some(K::TypedArray) => self
                        .element_index(k)
                        .map(|i| self.typed()?.read(self, base, i))
                        .transpose()?
                        .flatten()
                        .is_some(),
                    _ if matches!(base, V::UNDEFINED | V::NULL) => return Err(type_error()),
                    _ => false,
                };
                Ok(V::bool(exists))
            }
            Op::Assign => {
                for &src in args.iter().skip(1) {
                    if src == V::NULL || src == V::UNDEFINED {
                        continue;
                    }
                    for key in self.own_keys(src, true)? {
                        let v = self.get_value(src, Key::Word(key), host)?;
                        self.root(v)?;
                        self.assign_property(x, key, v)?
                    }
                }
                Ok(x)
            }
            Op::DefineProperty => {
                let obj = self.ensure_own_object(x)?;
                self.materialize_record(obj)?;
                let desc = arg(args, 2);
                let Key::Word(key) = self.property_key(Key::Word(y))? else {
                    return Err(type_error());
                };
                let existing = self.property(obj, Key::Word(key))?;
                let id = obj.reference().ok_or_else(type_error)?.1;
                let frozen = self.state.attributes.get(&id).is_some_and(|a| a.frozen);
                let old = existing.map_or(0, |(i, _)| {
                    self.state
                        .attributes
                        .get(&id)
                        .and_then(|a| a.flags.get(&i))
                        .copied()
                        .unwrap_or(7)
                });
                let old = if frozen { old & 2 } else { old };
                let mut flags = old;
                for (name, bit) in [
                    (b"writable".as_slice(), 1),
                    (b"enumerable", 2),
                    (b"configurable", 4),
                ] {
                    if let Some(v) = self.lookup(desc, Key::Name(name))? {
                        if self.builtin_truthy(v) {
                            flags |= bit
                        } else {
                            flags &= !bit
                        }
                    }
                }
                let val = self.lookup(desc, Key::Name(b"value"))?;
                if let Some((_, prior)) = existing {
                    if old & 4 == 0
                        && ((flags ^ old) & 6 != 0
                            || old & 1 == 0
                                && (flags & 1 != 0
                                    || val.is_some_and(|v| !self.same_value(v, prior))))
                    {
                        return Err(type_error());
                    }
                }
                if let Some((i, _)) = existing {
                    if let Some(v) = val {
                        self.put_slot(obj, i, v)?
                    }
                } else {
                    self.store_property(obj, key, val.unwrap_or(V::UNDEFINED))?
                }
                let (slot, _) = self.property(obj, Key::Word(key))?.ok_or_else(type_error)?;
                self.set_flags(obj, slot, flags)?;
                self.changed(obj);
                Ok(x)
            }
            Op::Keys | Op::Values | Op::Entries => {
                let keys = self.own_keys(x, false)?;
                let mut out = Vec::new();
                for key in keys {
                    let v = if name == Op::Keys {
                        key
                    } else {
                        let val = self.get_value(x, Key::Word(key), host)?;
                        if name == Op::Entries {
                            self.record(K::Array, &[key, val], None)?
                        } else {
                            val
                        }
                    };
                    self.root(v)?;
                    out.push(v)
                }
                self.record(K::Array, &out, None)
            }
            _ => Err(type_error()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use exact_js_vm_api::bytecode::{BytecodeArtifact, Constant, Function, Op};

    #[test]
    fn seeded_instance_prototype_delete_and_epoch_wrap() {
        let mut r = Realm::new(Default::default(), Default::default());
        let mut read = Function::new("read", 2);
        read.sites = 1;
        read.emit(Op::GetProp, &[1, 0, 0, 0]);
        read.emit(Op::Return, &[1]);
        let mut p = BytecodeArtifact::new(vec![read]);
        p.constants.push(Constant::String(b"x".to_vec()));
        r.load(Realm::verify_bytecode(&p.encode()).unwrap())
            .unwrap();
        let proto = r.instance(V::NULL).unwrap();
        let own = r.own_object(proto).unwrap();
        r.named(proto, b"x", V::int(11)).unwrap();
        let child = r.instance(proto).unwrap();
        let id = own.reference().unwrap().1;
        r.state.attributes.get_mut(&id).unwrap().epoch = u32::MAX - 1;
        r.changed(proto);
        assert_eq!(r.prototype_epoch(proto).unwrap() as u32, u32::MAX);
        r.frame(0, V::UNDEFINED, &[child], 0).unwrap();
        assert_eq!(r.named_slot(child, 0, 0, true).unwrap(), Some((own, 2)));
        assert_eq!(r.named_slot(child, 0, 0, true).unwrap(), Some((own, 2)));
        assert_eq!(r.ic_stats().monomorphic_hits, 1);

        r.delete_slot(own, 2).unwrap();
        assert_eq!(r.object_shape(own).unwrap(), shape::ShapeId(0));
        assert_eq!(r.prototype_epoch(proto).unwrap() as u32, 0);
        assert_eq!(r.named_slot(child, 0, 0, true).unwrap(), None);
        r.named(proto, b"x", V::int(22)).unwrap();
        assert_eq!(r.named_slot(child, 0, 0, true).unwrap(), Some((own, 2)));
        assert_eq!(r.named_slot(child, 0, 0, true).unwrap(), Some((own, 2)));
        assert_eq!(r.ic_stats().monomorphic_hits, 2);
    }
}
