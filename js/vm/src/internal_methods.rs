use super::*;
use descriptors::{Descriptor, Property, CONFIGURE, ENUMERATE, WRITE};
use heap::type_error;
use proxy::Trap;
use seam::Key;

pub(super) enum Lookup {
    Ordinary(Option<V>),
    Exotic(V),
    Namespace(V),
}

impl Realm {
    pub(super) fn key_value(&mut self, key: Key<'_>) -> Run<V> {
        let value = match self.property_key(key)? {
            Key::Name(name) => self.text(name)?,
            Key::Word(value) => value,
        };
        self.root(value)?;
        Ok(value)
    }

    pub(super) fn get_with_receiver(
        &mut self,
        object: V,
        key: Key<'_>,
        receiver: V,
        host: &mut dyn Host,
    ) -> Run<V> {
        match self.lookup_until_proxy(object, key)? {
            Lookup::Exotic(proxy) => {
                let key = self.key_value(key)?;
                self.proxy_get(proxy, key, receiver, host)
            }
            Lookup::Namespace(namespace) => {
                Ok(self.namespace_get(namespace, key)?.unwrap_or(V::UNDEFINED))
            }
            Lookup::Ordinary(Some(value)) if value.handle_id(K::Getter).is_some() => {
                self.read_accessor(value, receiver, host)
            }
            Lookup::Ordinary(value) => Ok(value.unwrap_or(V::UNDEFINED)),
        }
    }

    pub(super) fn has_property(
        &mut self,
        object: V,
        key: Key<'_>,
        host: &mut dyn Host,
    ) -> Run<bool> {
        let before = self.state.fuel;
        let reservations = self.reservations;
        let (found, _, place) = self.lookup_walk::<false>(object, key)?;
        if self.core == crate::Core::All && reservations == self.reservations {
            if let (Key::Word(key), Some((owner, offset)), Lookup::Ordinary(Some(_))) =
                (key, place, &found)
            {
                self.remember_present(object, key, owner, offset, self.state.fuel - before);
            }
        }
        match found {
            Lookup::Exotic(proxy) => {
                let key = self.key_value(key)?;
                self.proxy_has(proxy, key, host)
            }
            Lookup::Namespace(namespace) => Ok(self.namespace_find(namespace, key)?.is_some()),
            Lookup::Ordinary(value) => Ok(value.is_some()),
        }
    }

    pub(super) fn internal_proto(&mut self, object: V, host: &mut dyn Host) -> Run<V> {
        if object.handle_id(K::Proxy).is_none() {
            return self.resolved_proto(object);
        }
        self.proxy_scope(|r| {
            let (target, result) = r.proxy_trap(object, Trap::GetPrototypeOf, &[], host)?;
            let Some(result) = result else {
                return r.internal_proto(target, host);
            };
            if (result != V::NULL && !result.is_object())
                || (!r.internal_extensible(target, host)?
                    && r.internal_proto(target, host)? != result)
            {
                return Err(type_error());
            }
            Ok(result)
        })
    }

    pub(super) fn internal_set_proto(
        &mut self,
        object: V,
        proto: V,
        host: &mut dyn Host,
    ) -> Run<bool> {
        if object.handle_id(K::Proxy).is_some() {
            return self.proxy_scope(|r| {
                let (target, result) =
                    r.proxy_trap(object, Trap::SetPrototypeOf, &[proto], host)?;
                let Some(result) = result else {
                    return r.internal_set_proto(target, proto, host);
                };
                let changed = r.builtin_truthy(result);
                if changed
                    && !r.internal_extensible(target, host)?
                    && r.internal_proto(target, host)? != proto
                {
                    return Err(type_error());
                }
                return Ok(changed);
            });
        }
        self.standard_prototype()?;
        if self.resolved_proto(object)? == proto {
            return Ok(true);
        }
        if object == self.state.object_proto || !self.extensible(object)? {
            return Ok(false);
        }
        let mut ancestor = proto;
        while ancestor != V::NULL && ancestor.handle_id(K::Proxy).is_none() {
            self.spend(1)?;
            if ancestor == object {
                return Ok(false);
            }
            ancestor = self.resolved_proto(ancestor)?;
        }
        self.mark_proto(proto)?;
        if object.handle_id(K::Instance).is_some() {
            self.state.heap.set_word(object, 1, proto)?;
        } else {
            self.attrs(object)?.prototype = Some(proto);
        }
        self.invalidate_prototypes();
        Ok(true)
    }

    pub(super) fn internal_extensible(&mut self, object: V, host: &mut dyn Host) -> Run<bool> {
        if object.handle_id(K::Proxy).is_none() {
            return self.extensible(object);
        }
        self.proxy_scope(|r| {
            let (target, result) = r.proxy_trap(object, Trap::IsExtensible, &[], host)?;
            let actual = r.internal_extensible(target, host)?;
            if result.is_some_and(|result| r.builtin_truthy(result) != actual) {
                return Err(type_error());
            }
            Ok(actual)
        })
    }

    pub(super) fn internal_prevent_extensions(
        &mut self,
        object: V,
        host: &mut dyn Host,
    ) -> Run<bool> {
        if object.handle_id(K::Proxy).is_none() {
            self.set_integrity(object, false, false)?;
            return Ok(true);
        }
        self.proxy_scope(|r| {
            let (target, result) = r.proxy_trap(object, Trap::PreventExtensions, &[], host)?;
            let Some(result) = result else {
                return r.internal_prevent_extensions(target, host);
            };
            let stopped = r.builtin_truthy(result);
            if stopped && r.internal_extensible(target, host)? {
                return Err(type_error());
            }
            Ok(stopped)
        })
    }

    pub(super) fn internal_delete(&mut self, object: V, key: V, host: &mut dyn Host) -> Run<bool> {
        if object.handle_id(K::Proxy).is_some() {
            return self.proxy_scope(|r| {
                let (target, result) = r.proxy_trap(object, Trap::DeleteProperty, &[key], host)?;
                let Some(result) = result else {
                    return r.internal_delete(target, key, host);
                };
                let removed = r.builtin_truthy(result);
                if removed {
                    if let Some(property) = r.internal_descriptor(target, key, host)? {
                        if property.flags & CONFIGURE == 0
                            || !r.internal_extensible(target, host)?
                        {
                            return Err(type_error());
                        }
                    }
                }
                return Ok(removed);
            });
        }
        if matches!(object, V::UNDEFINED | V::NULL) {
            // §13.5.1.2: ToObject of the base throws.
            return Err(type_error());
        }
        if object.handle_id(K::ModuleNamespace).is_some() {
            return Ok(self.namespace_find(object, Key::Word(key))?.is_none());
        }
        let Some(property) = self.own_descriptor(object, key)? else {
            return Ok(true);
        };
        if property.flags & CONFIGURE == 0 {
            return Ok(false);
        }
        if !object.is_object() {
            return Ok(true);
        }
        let own = self.own_object(object)?;
        if own.handle_id(K::Object).is_some() {
            if let Some((slot, _)) = self.property(own, Key::Word(key))? {
                self.delete_slot(own, slot)?;
                return Ok(true);
            }
        }
        if object.handle_id(K::Array).is_some() {
            if let Some(index) = self.element_index(key)? {
                self.array_set(object, index, V::HOLE)?;
            }
        } else if object.handle_id(K::TypedArray).is_some() && self.element_index(key)?.is_some() {
            return Ok(false);
        }
        Ok(true)
    }

    pub(super) fn internal_descriptor(
        &mut self,
        object: V,
        key: V,
        host: &mut dyn Host,
    ) -> Run<Option<Property>> {
        if object.handle_id(K::Proxy).is_none() {
            return self.own_descriptor(object, key);
        }
        self.proxy_descriptor(object, key, host)
    }

    pub(super) fn internal_define(
        &mut self,
        object: V,
        key: V,
        desc: Descriptor,
        host: &mut dyn Host,
    ) -> Run<bool> {
        if object.handle_id(K::Proxy).is_some() {
            return self.proxy_define(object, key, desc, host);
        }
        if object.handle_id(K::ModuleNamespace).is_some() {
            return self.namespace_define(object, key, desc);
        }
        if let Some(answer) = self.typed_define(object, key, &desc, host)? {
            return Ok(answer);
        }
        self.ordinary_define(object, key, desc, host)
    }

    pub(super) fn internal_keys(
        &mut self,
        object: V,
        symbols: bool,
        enumerable: bool,
        host: &mut dyn Host,
    ) -> Run<Vec<V>> {
        if object.handle_id(K::Proxy).is_none() {
            return self.property_keys(object, symbols, enumerable);
        }
        let all = self.proxy_keys(object, host)?;
        self.root_all(&all)?;
        let mut keys = Vec::new();
        for key in all {
            if (symbols || key.handle_id(K::Symbol).is_none())
                && (!enumerable
                    || self
                        .internal_descriptor(object, key, host)?
                        .is_some_and(|p| p.flags & ENUMERATE != 0))
            {
                keys.push(key);
            }
        }
        Ok(keys)
    }

    pub(super) fn internal_set(
        &mut self,
        object: V,
        key: V,
        value: V,
        receiver: V,
        host: &mut dyn Host,
    ) -> Run<bool> {
        let mut owner = object;
        loop {
            if owner.handle_id(K::ModuleNamespace).is_some() {
                return Ok(false);
            }
            if owner.handle_id(K::Proxy).is_some() {
                return self.proxy_set(owner, key, value, receiver, host);
            }
            if owner.handle_id(K::TypedArray).is_some() && owner == receiver {
                if let Some(index) = self.element_index(key)? {
                    self.typed()?.write(self, owner, index, value, host)?;
                    return Ok(true);
                }
            }
            if let Some(p) = self.own_descriptor(owner, key)? {
                if p.value.handle_id(K::Getter).is_some() {
                    let (_, set) = self.accessors(p.value)?;
                    if set == V::UNDEFINED {
                        return Ok(false);
                    }
                    self.callback(set, receiver, &[value], host)?;
                    return Ok(true);
                }
                if p.flags & WRITE == 0 {
                    return Ok(false);
                }
                break;
            }
            owner = self.resolved_proto(owner)?;
            if owner == V::NULL {
                break;
            }
            self.spend(1)?;
        }
        if !receiver.is_object() {
            return Ok(false);
        }
        let mut desc = Descriptor::with_value(value);
        match self.internal_descriptor(receiver, key, host)? {
            Some(p) if p.value.handle_id(K::Getter).is_some() || p.flags & WRITE == 0 => {
                return Ok(false);
            }
            Some(_) => {}
            None => desc.flag(CONFIGURE | ENUMERATE | WRITE, true),
        }
        self.internal_define(receiver, key, desc, host)
    }
}
