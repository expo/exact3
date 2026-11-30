//! Module namespace exotic objects (ECMA-262 §10.4.6).
use super::*;
use descriptors::{Descriptor, Property, CONFIGURE, ENUMERATE, WRITE};
use heap::type_error;
use seam::Key;

pub(super) enum Binding {
    Export(usize),
    Tag(V),
}

impl Realm {
    pub(super) fn check_import_options(&mut self, options: V, host: &mut dyn Host) -> Run<()> {
        if options == V::UNDEFINED {
            return Ok(());
        }
        if !options.is_object() {
            return Err(type_error());
        }
        let attributes = self.get_value(options, Key::Name(b"with"), host)?;
        if attributes == V::UNDEFINED {
            return Ok(());
        }
        if !attributes.is_object() {
            return Err(type_error());
        }
        self.root(attributes)?;
        let entries = self.internal_keys(attributes, false, true, host)?;
        self.root_all(&entries)?;
        for &key in &entries {
            let value = self.get_value(attributes, Key::Word(key), host)?;
            self.kind(value, K::String)?;
        }
        if !entries.is_empty() {
            return Err(Failure::Thrown(
                "TypeError: the bundle supplies JavaScript modules without import attributes"
                    .into(),
            ));
        }
        Ok(())
    }
    pub(super) fn make_module_namespace(&mut self, start: usize, count: usize) -> Run<V> {
        if !count.is_multiple_of(2) {
            return Err(type_error());
        }
        self.pay_work(count)?;
        self.reserve((count + 2) * 8)?;
        let in_place = self.frames.last().is_some_and(Frame::in_place);
        {
            let slice = if in_place {
                &self.active_regs()[start..start + count]
            } else {
                &self.regs[start..start + count]
            };
            for pair in slice.chunks_exact(2) {
                self.kind(pair[0], K::String)?;
                if !Self::index(pair[1])
                    .is_some_and(|slot| (5..self.state.globals.len()).contains(&slot))
                {
                    return Err(type_error());
                }
            }
        }
        let symbol = self.well_known_symbol(b"toStringTag")?;
        let tag = self.text(b"Module")?;
        let mut words = Vec::with_capacity(count + 2);
        words.extend([symbol, tag]);
        if in_place {
            words.extend_from_slice(&self.active_regs()[start..start + count]);
        } else {
            words.extend_from_slice(&self.regs[start..start + count]);
        }
        self.record(K::ModuleNamespace, &words, None)
    }

    pub(super) fn namespace_find(&mut self, object: V, key: Key<'_>) -> Run<Option<Binding>> {
        if let Key::Word(value) = key {
            if value.handle_id(K::Symbol).is_some() {
                let mut words = self.state.heap.words(object)?;
                return Ok(if words.next() == Some(value) {
                    words.next().map(Binding::Tag)
                } else {
                    None
                });
            }
        }
        let key = self.property_key(key)?;
        let count = self.state.heap.bytes(object)?.len() / 8;
        for slot in (2..count).step_by(2) {
            self.spend(1)?;
            let name = self.word(object, K::ModuleNamespace, slot)?;
            let equal = match key {
                Key::Name(key) => {
                    let len = self.state.heap.bytes(name)?.len();
                    if len == key.len() {
                        self.pay_work(len)?;
                        self.state.heap.bytes(name)? == key
                    } else {
                        false
                    }
                }
                Key::Word(key) => self.equal(name, key)?,
            };
            if equal {
                let binding = self.word(object, K::ModuleNamespace, slot + 1)?;
                return Ok(Self::index(binding).map(Binding::Export));
            }
        }
        Ok(None)
    }

    pub(super) fn namespace_descriptor(
        &mut self,
        object: V,
        key: Key<'_>,
    ) -> Run<Option<Property>> {
        match self.namespace_find(object, key)? {
            Some(Binding::Tag(value)) => Ok(Some(Property { value, flags: 0 })),
            Some(Binding::Export(slot)) => {
                let value = self.state.globals[slot];
                if Some(&value) == self.state.globals.get(3) {
                    return Err(Failure::Thrown(
                        "ReferenceError: module binding is uninitialized".into(),
                    ));
                }
                Ok(Some(Property {
                    value,
                    flags: ENUMERATE | WRITE,
                }))
            }
            None => Ok(None),
        }
    }

    pub(super) fn namespace_get(&mut self, object: V, key: Key<'_>) -> Run<Option<V>> {
        Ok(self.namespace_descriptor(object, key)?.map(|p| p.value))
    }

    pub(super) fn namespace_define(&mut self, object: V, key: V, desc: Descriptor) -> Run<bool> {
        let prop = self.namespace_descriptor(object, Key::Word(key))?;
        let Some(prop) = prop else {
            return Ok(false);
        };
        if desc.accessor()
            || (desc.flags ^ prop.flags) & desc.specified & (WRITE | ENUMERATE | CONFIGURE) != 0
        {
            return Ok(false);
        }
        if let Some(value) = desc.value {
            return self.same_value(value, prop.value);
        }
        Ok(true)
    }

    pub(super) fn namespace_keys(
        &mut self,
        object: V,
        include_symbol: bool,
    ) -> Run<Vec<(V, Option<usize>)>> {
        let count = self.state.heap.bytes(object)?.len() / 16;
        self.pay_work(count)?;
        self.ensure_roots(&[], Some(object), |_| count * 16)?;
        let mut words = self.state.heap.words(object)?;
        let tag = words.next().ok_or_else(type_error)?;
        let mut keys: Vec<_> = words.skip(1).step_by(2).map(|key| (key, None)).collect();
        if include_symbol {
            keys.push((tag, None));
        }
        Ok(keys)
    }
}
