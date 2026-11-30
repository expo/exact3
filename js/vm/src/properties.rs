use super::*;
use core_builtin::arg;
use descriptors::{CONFIGURE, ENUMERATE, WRITE};
use exact_js_builtins_core::Operation as Op;
use heap::type_error;
use seam::Key;
use wire::{require, Checked, Reader, WriteWire};
/// Every object's attribute row, by handle id. Each keyed lookup a program's
/// execution makes goes through this table, which counts it in development
/// builds; the collector's sweep, counted by its collections, does not.
#[derive(Clone, Default)]
pub(super) struct AttributeTable {
    rows: BTreeMap<u32, Attributes>,
    // Membership follows insertion and removal, including restoration.
    admitted: Vec<u64>,
    #[cfg(debug_assertions)]
    pub(super) probes: Cell<u64>,
}
impl AttributeTable {
    fn has_row(&self, id: u32) -> bool {
        self.admitted
            .get((id / 64) as usize)
            .is_some_and(|word| word & (1 << (id % 64)) != 0)
    }
    fn admit(&mut self, id: u32) {
        let word = (id / 64) as usize;
        if self.admitted.len() <= word {
            self.admitted.resize(word + 1, 0);
        }
        self.admitted[word] |= 1 << (id % 64);
    }
    fn probe(&self) {
        #[cfg(debug_assertions)]
        self.probes.set(self.probes.get() + 1);
    }
    pub(super) fn get(&self, id: &u32) -> Option<&Attributes> {
        self.probe();
        if !self.has_row(*id) {
            return None;
        }
        self.rows.get(id)
    }
    pub(super) fn get_mut(&mut self, id: &u32) -> Option<&mut Attributes> {
        self.probe();
        self.rows.get_mut(id)
    }
    pub(super) fn contains_key(&self, id: &u32) -> bool {
        self.probe();
        self.has_row(*id)
    }
    pub(super) fn row_or_default(&mut self, id: u32) -> &mut Attributes {
        self.probe();
        self.admit(id);
        self.rows.entry(id).or_default()
    }
    pub(super) fn insert(&mut self, id: u32, row: Attributes) -> Option<Attributes> {
        self.probe();
        self.admit(id);
        self.rows.insert(id, row)
    }
    pub(super) fn sweep(&mut self, id: &u32) -> Option<Attributes> {
        let row = self.rows.remove(id)?;
        self.admitted[(*id / 64) as usize] &= !(1 << (*id % 64));
        Some(row)
    }
}
#[cfg(test)]
#[test]
fn descriptor_filter_agrees_with_rows_after_insertion_and_removal() {
    let mut table = AttributeTable::default();
    for id in [0, 63, 64, 127, 128, 4097] {
        table.row_or_default(id);
    }
    table.sweep(&64);
    table.insert(71, Attributes::default());
    for id in 0..=4098 {
        let present = table.rows.contains_key(&id);
        assert_eq!(table.contains_key(&id), present);
        assert_eq!(table.get(&id).is_some(), present);
    }
}

impl core::ops::Deref for AttributeTable {
    type Target = BTreeMap<u32, Attributes>;
    fn deref(&self) -> &Self::Target {
        &self.rows
    }
}
#[derive(Clone, Default)]
pub(super) struct Attributes {
    frozen: bool,
    sealed_extensions: bool,
    sealed: bool,
    pub(super) length_read_only: bool,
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
                | (self.own.is_some() as u8) << 4
                | (self.sealed as u8) << 5
                | (self.length_read_only as u8) << 6,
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
        require(bits < 128, "object flags")?;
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
            sealed: bits & 32 != 0,
            length_read_only: bits & 64 != 0,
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
    pub(super) fn set_flags(&mut self, obj: V, slot: usize, flags: u8) -> Run<()> {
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
        Ok(self.state.attributes.row_or_default(id))
    }
    pub(super) fn mark_proto(&mut self, obj: V) -> Run<()> {
        if obj != V::NULL && obj.handle_id(K::Proxy).is_none() {
            let own = self.ensure_own_object(obj)?;
            let id = own.reference().ok_or_else(type_error)?.1;
            let parent = if self.kind_matches(obj, K::Instance) {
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
                    .unwrap_or(id)
            };
            self.attrs(own)?.cell = Some(root);
        }
        Ok(())
    }
    /// Whether an object's own storage carries a prototype cell.
    pub(super) fn has_cell(&self, own: V) -> bool {
        own.reference()
            .and_then(|(_, id)| self.state.attributes.get(&id))
            .is_some_and(|row| row.cell.is_some())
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
    pub(super) fn flags(&self, object: V, slot: Option<usize>, default: u8) -> u8 {
        let Some(row) = object
            .reference()
            .and_then(|(_, id)| self.state.attributes.get(&id))
        else {
            return default;
        };
        let mut flags = slot
            .and_then(|i| row.flags.get(&i))
            .copied()
            .unwrap_or(default);
        if row.frozen {
            flags &= !(CONFIGURE | WRITE);
        }
        if row.sealed {
            flags &= !CONFIGURE;
        }
        flags
    }
    pub(super) fn extensible(&self, object: V) -> Run<bool> {
        if object.handle_id(K::ModuleNamespace).is_some() {
            return Ok(false);
        }
        let own = self.own_object(object)?;
        Ok(object.is_object()
            && !own
                .reference()
                .and_then(|(_, id)| self.state.attributes.get(&id))
                .is_some_and(|row| row.frozen || row.sealed || row.sealed_extensions))
    }
    pub(super) fn writable(&self, obj: V, slot: Option<usize>) -> Run<()> {
        if slot.is_some() {
            if self.flags(obj, slot, 7) & WRITE == 0 {
                return Err(type_error());
            }
        } else if !self.extensible(obj)? {
            return Err(type_error());
        }
        Ok(())
    }
    pub(super) fn set_integrity(&mut self, object: V, freeze: bool, seal: bool) -> Run<V> {
        if object.handle_id(K::ModuleNamespace).is_some() {
            if freeze && self.state.heap.bytes(object)?.len() > 16 {
                return Err(type_error());
            }
            return Ok(object);
        }
        if object.is_object() {
            let own = self.ensure_own_object(object)?;
            self.materialize_record(own)?;
            let row = self.attrs(own)?;
            row.sealed_extensions = true;
            row.sealed |= seal;
            row.frozen |= freeze;
            if self.kind_matches(object, K::Array) {
                let row = self.attrs(object)?;
                row.sealed_extensions = true;
                row.sealed |= seal;
                row.frozen |= freeze;
                row.length_read_only |= freeze;
            }
            self.changed(own);
        }
        Ok(object)
    }
    fn has_integrity(&mut self, object: V, frozen: bool, host: &mut dyn Host) -> Run<bool> {
        if self.internal_extensible(object, host)? {
            return Ok(false);
        }
        if !object.is_object() {
            return Ok(true);
        }
        for key in self.internal_keys(object, true, false, host)? {
            if let Some(p) = self.internal_descriptor(object, key, host)? {
                if p.flags & CONFIGURE != 0
                    || frozen && p.flags & WRITE != 0 && !self.kind_matches(p.value, K::Getter)
                {
                    return Ok(false);
                }
            }
        }
        Ok(true)
    }
    pub(super) fn delete_slot(&mut self, obj: V, slot: usize) -> Run<()> {
        let (_, id) = obj.reference().ok_or_else(type_error)?;
        if self.flags(obj, Some(slot), 7) & CONFIGURE == 0 {
            return Err(type_error());
        }
        let shape = self.object_shape(obj)?;
        let count = 2 * self.field_count(obj)?;
        self.pay_work(count)?;
        self.materialize_record(obj)?;
        let next = if shape != shape::DICTIONARY && slot == count {
            self.state.shapes.parent(shape)
        } else {
            shape::DICTIONARY
        };
        let pairs = if shape == shape::DICTIONARY {
            self.state
                .heap
                .words(obj)?
                .skip(1)
                .enumerate()
                .filter_map(|(i, w)| (!(slot - 2..slot).contains(&i)).then_some(w))
                .collect::<Vec<_>>()
        } else {
            let mut pairs = self.pairs(obj)?;
            self.pay_work(count - slot)?;
            pairs.drain(slot - 2..slot);
            pairs
        };
        self.pay_work(pairs.len() + 1)?;
        let flags = self
            .state
            .attributes
            .get(&id)
            .map_or(0, |row| row.flags.len());
        self.pay_work(flags)?;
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
    pub(super) fn own_keys(&mut self, object: V, include_symbols: bool) -> Run<Vec<V>> {
        self.property_keys(object, include_symbols, true)
    }

    pub(super) fn property_keys(
        &mut self,
        object: V,
        include_symbols: bool,
        enumerable: bool,
    ) -> Run<Vec<V>> {
        Ok(self
            .property_key_slots(object, include_symbols, enumerable)?
            .into_iter()
            .map(|(key, _)| key)
            .collect())
    }

    pub(super) fn property_key_slots(
        &mut self,
        object: V,
        include_symbols: bool,
        enumerable: bool,
    ) -> Run<Vec<(V, Option<usize>)>> {
        self.key_slots(object, include_symbols, enumerable, false)
    }

    /// The keys of `object` with their slots. With `paid`, the keys of a
    /// sparse array are paid for a batch at a time before they are read, as
    /// a spread of fuel schedule 10 does (LLP 1189 §12.5); the helpers every
    /// schedule has read them unpaid, as they always have.
    pub(super) fn key_slots(
        &mut self,
        object: V,
        include_symbols: bool,
        enumerable: bool,
        paid: bool,
    ) -> Run<Vec<(V, Option<usize>)>> {
        if object.handle_id(K::ModuleNamespace).is_some() {
            let keys = self.namespace_keys(object, include_symbols && !enumerable)?;
            if enumerable {
                // An enumerable-key request reads each export's own
                // descriptor, which throws for a binding not yet initialized
                // (ECMA-262 §7.3.23 EnumerableOwnProperties).
                for &(key, _) in &keys {
                    self.namespace_descriptor(object, Key::Word(key))?;
                }
            }
            return Ok(keys);
        }
        if matches!(object, V::UNDEFINED | V::NULL) {
            return Err(type_error());
        }
        let base = self.primitive_value(object)?;
        let kind = base.reference().map(|(k, _)| k);
        let mut indexed = BTreeMap::new();
        let mut keys = Vec::new();
        let mut symbols = Vec::new();
        let length = match kind {
            Some(K::Array) => Some(self.array_length(base)?),
            Some(K::String) => Some(self.str_parts(base)?.1.len as usize),
            Some(K::TypedArray) => self
                .typed()?
                .property(self, base, b"length")?
                .and_then(Self::index),
            _ => None,
        };
        if let Some(length) = length {
            let mut sparse = Vec::new();
            let dense = kind != Some(K::Array)
                || self.state.heap.get(base)?.elements != ElementKind::Dictionary;
            if !dense {
                let count = self.state.heap.bytes(base)?.len() / 16;
                for at in (0..count).step_by(work::BATCH) {
                    let batch = work::BATCH.min(count - at);
                    if paid {
                        self.pay_sized(batch)?;
                    }
                    self.doing(batch);
                    let words = self.state.heap.bytes(base)?.as_chunks::<8>().0;
                    for word in words[1 + 2 * at..].iter().step_by(2).take(batch) {
                        let key = V::word(u64::from_le_bytes(*word));
                        sparse.push(Self::index(key).ok_or_else(type_error)?);
                    }
                }
            }
            for i in (0..if dense { length } else { 0 }).chain(sparse) {
                self.spend(1)?;
                if kind == Some(K::Array) && dense && self.element(base, i)?.is_none() {
                    continue;
                }
                let key = self.text(i.to_string().as_bytes())?;
                self.root(key)?;
                indexed.insert(i, (key, None));
            }
            if !enumerable && matches!(kind, Some(K::Array | K::String)) {
                let key = self.text(b"length")?;
                self.root(key)?;
                keys.push((key, None));
            }
        }
        let own = if self.kind_matches(object, K::Closure) {
            self.ordinary_function_own(object)?
        } else {
            self.own_object(object)?
        };
        if self.kind_matches(own, K::Object) {
            let own_keys = self.keys_in_order(own)?;
            if self.object_shape(own)? == shape::DICTIONARY {
                self.root_all(&own_keys)?;
            }
            for (i, key) in own_keys.into_iter().enumerate() {
                self.spend(1)?;
                if enumerable && self.flags(own, Some(2 * i + 2), 7) & ENUMERATE == 0 {
                    continue;
                }
                let entry = (key, Some(2 * i + 2));
                let position = self.element_index(key)?.filter(|&i| i < u32::MAX as usize);
                if let Some(position) = position {
                    indexed.insert(position, entry);
                } else if self.kind_matches(key, K::String) {
                    keys.push(entry);
                } else if include_symbols {
                    symbols.push(entry);
                }
            }
        }
        Ok(indexed.into_values().chain(keys).chain(symbols).collect())
    }
    pub(super) fn same_value(&mut self, x: V, y: V) -> Run<bool> {
        match (x.as_number(), y.as_number()) {
            (Some(a), Some(b)) => Ok(a.to_bits() == b.to_bits() || a.is_nan() && b.is_nan()),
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
            Op::Is => Ok(V::bool(self.same_value(x, y)?)),
            Op::ToString => self.object_string(recv, host),
            Op::ToLocaleString => {
                let method = self.get_value(recv, Key::Name(b"toString"), host)?;
                self.callback(method, recv, &[], host)
            }
            Op::IsPrototypeOf => {
                if !x.is_object() {
                    return Ok(V::bool(false));
                }
                let proto = self.to_object(recv)?;
                self.root(proto)?;
                let mut current = x;
                loop {
                    self.spend(1)?;
                    current = self.internal_proto(current, host)?;
                    if current == V::NULL || current == proto {
                        return Ok(V::bool(current == proto));
                    }
                    self.root(current)?;
                }
            }
            Op::FromEntries => self.object_from_entries(x, host),
            Op::GroupBy => self.collection_group_by(x, y, false, host),
            Op::DefineGetter | Op::DefineSetter | Op::LookupGetter | Op::LookupSetter => {
                self.legacy_accessor(name, recv, x, y, host)
            }
            Op::GetLegacyProto => {
                let object = self.to_object(recv)?;
                self.root(object)?;
                self.internal_proto(object, host)
            }
            Op::SetLegacyProto => {
                if matches!(recv, V::NULL | V::UNDEFINED) {
                    return Err(type_error());
                }
                if recv.is_object()
                    && (x == V::NULL || x.is_object())
                    && !self.internal_set_proto(recv, x, host)?
                {
                    return Err(type_error());
                }
                Ok(V::UNDEFINED)
            }
            Op::ValueOf => {
                if recv.is_object() {
                    Ok(recv)
                } else if matches!(recv, V::NULL | V::UNDEFINED) {
                    Err(type_error())
                } else {
                    self.box_primitive(recv)
                }
            }
            Op::Create => {
                if x != V::NULL && !x.is_object() {
                    return Err(type_error());
                }
                let object = self.instance(x)?;
                if y != V::UNDEFINED {
                    self.root(object)?;
                    self.define_properties(object, y, host)?;
                }
                Ok(object)
            }
            Op::GetPrototypeOf => {
                if x == V::NULL || x == V::UNDEFINED {
                    return Err(type_error());
                }
                self.internal_proto(x, host)
            }
            Op::SetPrototypeOf => {
                if x == V::UNDEFINED || x == V::NULL || (y != V::NULL && !y.is_object()) {
                    return Err(type_error());
                }
                if !x.is_object() {
                    return Ok(x);
                }
                if self.internal_set_proto(x, y, host)? {
                    Ok(x)
                } else {
                    Err(type_error())
                }
            }
            Op::PreventExtensions => {
                if self.internal_prevent_extensions(x, host)? {
                    Ok(x)
                } else {
                    Err(type_error())
                }
            }
            Op::Seal | Op::Freeze => {
                let freeze = name == Op::Freeze;
                if x.handle_id(K::Proxy).is_none() {
                    return self.set_integrity(x, freeze, true);
                }
                if !self.internal_prevent_extensions(x, host)? {
                    return Err(type_error());
                }
                for key in self.internal_keys(x, true, false, host)? {
                    let mut desc = descriptors::Descriptor::empty();
                    desc.flag(CONFIGURE, false);
                    if freeze {
                        let Some(p) = self.internal_descriptor(x, key, host)? else {
                            continue;
                        };
                        if p.value.handle_id(K::Getter).is_none() {
                            desc.flag(WRITE, false);
                        }
                    }
                    if !self.internal_define(x, key, desc, host)? {
                        return Err(type_error());
                    }
                }
                Ok(x)
            }
            Op::IsExtensible => Ok(V::bool(self.internal_extensible(x, host)?)),
            Op::IsFrozen | Op::IsSealed => Ok(V::bool(self.has_integrity(
                x,
                name == Op::IsFrozen,
                host,
            )?)),
            Op::HasOwn | Op::HasOwnProperty | Op::PropertyIsEnumerable => {
                let (obj, key) = if name == Op::HasOwn {
                    (x, y)
                } else {
                    (recv, x)
                };
                let key = self.to_property_key(key, host)?;
                let desc = self.internal_descriptor(obj, key, host)?;
                Ok(V::bool(desc.is_some_and(|p| {
                    name != Op::PropertyIsEnumerable || p.flags & ENUMERATE != 0
                })))
            }
            Op::Assign => {
                let x = self.to_object(x)?;
                self.root(x)?;
                for &src in args.iter().skip(1) {
                    if src == V::NULL || src == V::UNDEFINED {
                        continue;
                    }
                    for key in self.internal_keys(src, true, false, host)? {
                        if self
                            .internal_descriptor(src, key, host)?
                            .is_none_or(|p| p.flags & ENUMERATE == 0)
                        {
                            continue;
                        }
                        let v = self.get_value(src, Key::Word(key), host)?;
                        self.root(v)?;
                        self.assign_property(x, key, v, host)?
                    }
                }
                Ok(x)
            }
            Op::DefineProperty => self.define_property(x, y, arg(args, 2), host),
            Op::DefineProperties => self.define_properties(x, y, host),
            Op::GetOwnPropertyDescriptor => self.get_own_descriptor(x, y, host),
            Op::GetOwnPropertyDescriptors => self.get_own_descriptors(x, host),
            Op::GetOwnPropertyNames | Op::GetOwnPropertySymbols => {
                let symbols = name == Op::GetOwnPropertySymbols;
                let mut keys = self.internal_keys(x, symbols, false, host)?;
                if symbols {
                    keys.retain(|&k| self.kind_matches(k, K::Symbol));
                }
                self.record(K::Array, &keys, None)
            }
            Op::Keys | Op::Values | Op::Entries => {
                let keys = self.internal_keys(x, false, name == Op::Keys, host)?;
                let mut out = Vec::new();
                for key in keys {
                    if name != Op::Keys
                        && self
                            .internal_descriptor(x, key, host)?
                            .is_none_or(|p| p.flags & ENUMERATE == 0)
                    {
                        continue;
                    }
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
        r.root(proto).unwrap();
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

impl Realm {
    fn object_from_entries(&mut self, entries: V, host: &mut dyn Host) -> Run<V> {
        let result = self.empty_object()?;
        self.root(result)?;
        let iterator = self.iterator_record(entries, host)?;
        self.root(iterator)?;
        let scope = self.roots.len();
        loop {
            let Some(entry) = self.iterator_take(iterator, true, host)? else {
                return Ok(result);
            };
            let step = (|| {
                if !entry.is_object() {
                    return Err(type_error());
                }
                self.root(entry)?;
                let key = self.get_value(entry, Key::Name(b"0"), host)?;
                self.root(key)?;
                let value = self.get_value(entry, Key::Name(b"1"), host)?;
                self.root(value)?;
                let key = self.to_property_key(key, host)?;
                self.define_class_data(result, key, value, CONFIGURE | ENUMERATE | WRITE, host)
            })();
            self.roots.truncate(scope);
            if let Err(error) = step {
                if let Failure::Thrown(_) = &error {
                    let thrown = self.thrown.take();
                    if let Some(thrown) = thrown {
                        self.root(thrown)?;
                    }
                    if let Err(abort @ (Failure::Limit(_) | Failure::Refused(_))) =
                        self.close_iterator_record(iterator, host)
                    {
                        return Err(abort);
                    }
                    self.thrown = thrown;
                }
                return Err(error);
            }
        }
    }
}
