use super::*;
use core_builtin::arg;
use heap::type_error;
use seam::Key;
use wire::{require, Checked, Reader, WriteWire};
#[derive(Clone, Default)]
pub(super) struct Attributes {
    frozen: bool,
    // Bit zero is writable, bit one enumerable and bit two configurable.
    flags: BTreeMap<usize, u8>,
    cell: Option<u32>,
    epoch: u32,
}
impl Attributes {
    pub(super) fn encode(&self, w: &mut Vec<u8>) {
        w.push(self.frozen as u8 | (self.cell.is_some() as u8) << 1);
        if let Some(id) = self.cell {
            w.word(id)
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
        require(bits < 4, "object flags")?;
        let cell = if bits & 2 != 0 { Some(r.word()?) } else { None };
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
        self.named(obj, key, value)?;
        let own = self.own_object(obj)?;
        let (slot, _) = self.property(own, Key::Name(key))?.ok_or_else(type_error)?;
        self.hide_property(own, slot)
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
    fn attrs(&mut self, obj: V) -> Run<&mut Attributes> {
        let id = obj.reference().ok_or_else(type_error)?.1;
        if !self.state.attributes.contains_key(&id) {
            self.reserve(48)?;
            self.state.attr_bytes += 48;
        }
        Ok(self.state.attributes.entry(id).or_default())
    }
    pub(super) fn mark_proto(&mut self, obj: V) -> Run<()> {
        if obj != V::NULL {
            let own = self.own_object(obj)?;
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
        (epoch < u32::MAX).then_some((u64::from(self.feedback.epoch) << 32) | u64::from(epoch))
    }
    pub(super) fn changed(&mut self, obj: V) {
        if obj == self.state.object_proto {
            self.invalidate_prototypes()
        }
        if let Some(cell) = obj
            .reference()
            .and_then(|(_, id)| self.state.attributes.get(&id)?.cell)
        {
            if let Some(row) = self.state.attributes.get_mut(&cell) {
                row.epoch = row.epoch.saturating_add(1)
            }
        }
    }
    pub(super) fn writable(&self, obj: V, slot: Option<usize>) -> Run<()> {
        if let Some(row) = obj
            .reference()
            .and_then(|(_, id)| self.state.attributes.get(&id))
        {
            if row.frozen || slot.is_some_and(|i| row.flags.get(&i).unwrap_or(&7) & 1 == 0) {
                return Err(type_error());
            }
        }
        Ok(())
    }
    pub(super) fn delete_flags(&mut self, obj: V, slot: usize) -> Run<()> {
        if let Some(row) = obj
            .reference()
            .and_then(|(_, id)| self.state.attributes.get_mut(&id))
        {
            if row.frozen || row.flags.get(&slot).unwrap_or(&7) & 4 == 0 {
                return Err(type_error());
            }
            if row.flags.contains_key(&slot) {
                self.state.attr_bytes -= 24;
            }
            row.flags = std::mem::take(&mut row.flags)
                .into_iter()
                .filter(|&(s, _)| s != slot)
                .map(|(s, f)| (if s > slot { s - 2 } else { s }, f))
                .collect()
        }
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
                if self.kind(obj, K::Array).is_err() || self.element(obj, i)?.is_some() {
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
        let obj = self.own_object(obj)?;
        if self.kind(obj, K::Object).is_err() {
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
            if self.kind(key, K::String).is_err() {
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
        name: &str,
        recv: V,
        args: &[V],
        host: &mut dyn Host,
    ) -> Run<V> {
        let x = arg(args, 0);
        let y = arg(args, 1);
        match name {
            "is" => Ok(V::bool(self.same_value(x, y))),
            "create" => {
                if x != V::NULL {
                    let own = self.own_object(x)?;
                    self.kind(own, K::Object)?
                }
                self.instance(x)
            }
            "getPrototypeOf" => {
                if x == V::NULL || x == V::UNDEFINED {
                    return Err(type_error());
                }
                self.standard_prototype()?;
                self.proto_of(x)
            }
            "freeze" => {
                if x.is_object() {
                    let own = self.own_object(x)?;
                    self.attrs(own)?.frozen = true;
                    self.changed(own)
                }
                Ok(x)
            }
            "isFrozen" => Ok(V::bool(
                !x.is_object()
                    || self
                        .own_object(x)?
                        .reference()
                        .and_then(|(_, id)| self.state.attributes.get(&id))
                        .is_some_and(|a| a.frozen),
            )),
            "hasOwn" | "hasOwnProperty" => {
                let (obj, key) = if name == "hasOwn" { (x, y) } else { (recv, x) };
                let Key::Word(k) = self.property_key(Key::Word(key))? else {
                    return Err(type_error());
                };
                let key = Key::Word(k);
                let own = self.own_object(obj)?;
                let exists = if self.kind(own, K::Object).is_ok() {
                    self.property(own, key)?.is_some()
                } else {
                    let name = if self.kind(k, K::String).is_ok() {
                        self.state.heap.bytes(k)?
                    } else {
                        &[]
                    };
                    match own.reference().map(|(k, _)| k) {
                        Some(K::Array) => {
                            name == b"length"
                                || self
                                    .element_index(k)
                                    .map(|i| self.element(own, i))
                                    .transpose()?
                                    .flatten()
                                    .is_some()
                        }
                        Some(K::String) => {
                            name == b"length"
                                || self.element_index(k).is_some_and(|i| {
                                    i < self.str_parts(own).map_or(0, |(_, idx)| idx.len as usize)
                                })
                        }
                        Some(K::TypedArray) => self
                            .element_index(k)
                            .map(|i| self.typed()?.read(self, own, i))
                            .transpose()?
                            .flatten()
                            .is_some(),
                        Some(K::Class) => name == b"prototype",
                        _ if own == V::UNDEFINED || own == V::NULL => return Err(type_error()),
                        _ => own.native().is_some() && self.lookup(own, key)?.is_some(),
                    }
                };
                Ok(V::bool(exists))
            }
            "assign" => {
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
            "defineProperty" => {
                let obj = self.own_object(x)?;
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
            "keys" | "values" | "entries" => {
                let keys = self.own_keys(x, false)?;
                let mut out = Vec::new();
                for key in keys {
                    let v = if name == "keys" {
                        key
                    } else {
                        let val = self.get_value(x, Key::Word(key), host)?;
                        if name == "entries" {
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
