use super::*;
use core_builtin::arg;
use descriptors::{Descriptor, Property, CONFIGURE, WRITE};
use exact_js_builtins_core::Operation as Op;
use heap::type_error;
use seam::Key;
use std::collections::BTreeMap;

use snapshot::PROXY_REVOKE;

pub(super) enum Trap {
    Apply,
    Construct,
    DefineProperty,
    DeleteProperty,
    Get,
    GetOwnPropertyDescriptor,
    GetPrototypeOf,
    Has,
    IsExtensible,
    OwnKeys,
    PreventExtensions,
    Set,
    SetPrototypeOf,
}

impl Trap {
    fn name(&self) -> &'static [u8] {
        match self {
            Self::Apply => b"apply",
            Self::Construct => b"construct",
            Self::DefineProperty => b"defineProperty",
            Self::DeleteProperty => b"deleteProperty",
            Self::Get => b"get",
            Self::GetOwnPropertyDescriptor => b"getOwnPropertyDescriptor",
            Self::GetPrototypeOf => b"getPrototypeOf",
            Self::Has => b"has",
            Self::IsExtensible => b"isExtensible",
            Self::OwnKeys => b"ownKeys",
            Self::PreventExtensions => b"preventExtensions",
            Self::Set => b"set",
            Self::SetPrototypeOf => b"setPrototypeOf",
        }
    }
}

impl Realm {
    pub(super) fn install_proxy_globals(&mut self, global: V) -> Run<()> {
        self.root(global)?;
        let proxy = self.builtin_function(
            V::builtin("Proxy", b"Proxy").ok_or_else(type_error)?,
            b"Proxy",
            2,
        )?;
        self.root(proxy)?;
        let revocable = self.builtin_function(
            V::builtin("Proxy", b"revocable").ok_or_else(type_error)?,
            b"revocable",
            2,
        )?;
        self.named_hidden(proxy, b"revocable", revocable)?;
        self.named_hidden(global, b"Proxy", proxy)?;
        let reflect = self.empty_object()?;
        self.root(reflect)?;
        self.install_core_members(reflect, "Reflect")?;
        let tag = self.well_known_symbol(b"toStringTag")?;
        let label = self.text(b"Reflect")?;
        self.root(label)?;
        self.store_property(reflect, tag, label)?;
        let (slot, _) = self
            .property(reflect, Key::Word(tag))?
            .ok_or_else(type_error)?;
        self.set_flags(reflect, slot, CONFIGURE)?;
        self.named_hidden(global, b"Reflect", reflect)?;
        Ok(())
    }

    pub(super) fn proxy_is_array(&mut self, mut object: V) -> Run<bool> {
        while object.handle_id(K::Proxy).is_some() {
            self.spend(1)?;
            object = self.word(object, K::Proxy, 0)?;
            if object == V::UNDEFINED {
                return Err(type_error());
            }
        }
        Ok(object.handle_id(K::Array).is_some())
    }

    pub(super) fn proxy_scope<T>(&mut self, run: impl FnOnce(&mut Self) -> Run<T>) -> Run<T> {
        if self.callback_depth >= call::NATIVE_LIMIT {
            return Err(core_builtin::range());
        }
        let base = self.roots.len();
        self.callback_depth += 1;
        let outcome = run(self);
        self.callback_depth -= 1;
        self.roots.truncate(base);
        outcome
    }

    pub(super) fn proxy_flags(&self, proxy: V) -> u8 {
        self.word(proxy, K::Proxy, 2)
            .ok()
            .and_then(V::as_number)
            .unwrap_or(0.) as u8
    }

    pub(super) fn new_proxy(&mut self, target: V, handler: V) -> Run<V> {
        if !target.is_object() || !handler.is_object() {
            return Err(type_error());
        }
        let flags = i32::from(self.is_callable(target))
            | if self.require_constructor(target).is_ok() {
                2
            } else {
                0
            };
        self.record(K::Proxy, &[target, handler, V::int(flags)], None)
    }

    pub(super) fn revocable_proxy(&mut self, target: V, handler: V) -> Run<V> {
        let proxy = self.new_proxy(target, handler)?;
        self.root(proxy)?;
        let revoke = self.record(K::NativeFn, &[V::int(PROXY_REVOKE), proxy], None)?;
        self.root(revoke)?;
        self.named_flags(revoke, b"length", V::int(0), CONFIGURE)?;
        let name = self.text(b"")?;
        self.named_flags(revoke, b"name", name, CONFIGURE)?;
        let pair = self.empty_object()?;
        self.root(pair)?;
        self.named(pair, b"proxy", proxy)?;
        self.named(pair, b"revoke", revoke)?;
        Ok(pair)
    }

    pub(super) fn revoke_proxy(&mut self, proxy: V) -> Run<V> {
        if self.word(proxy, K::Proxy, 1)? != V::UNDEFINED {
            let flags = self.word(proxy, K::Proxy, 2)?;
            self.record(K::Proxy, &[V::UNDEFINED, V::UNDEFINED, flags], Some(proxy))?;
        }
        Ok(V::UNDEFINED)
    }

    // A trap can revoke its own proxy and collect. Keep the captured target
    // and handler live until the invariant checks have completed.
    pub(super) fn trap_method(
        &mut self,
        proxy: V,
        trap: Trap,
        host: &mut dyn Host,
    ) -> Run<(V, V, V)> {
        self.spend(1)?;
        let target = self.word(proxy, K::Proxy, 0)?;
        let handler = self.word(proxy, K::Proxy, 1)?;
        if handler == V::UNDEFINED {
            return Err(type_error());
        }
        self.root_all(&[target, handler])?;
        let method = self.get_value(handler, Key::Name(trap.name()), host)?;
        if !matches!(method, V::UNDEFINED | V::NULL) && !self.is_callable(method) {
            return Err(type_error());
        }
        self.root(method)?;
        Ok((target, handler, method))
    }

    pub(super) fn proxy_trap(
        &mut self,
        proxy: V,
        trap: Trap,
        args: &[V],
        host: &mut dyn Host,
    ) -> Run<(V, Option<V>)> {
        let (target, handler, method) = self.trap_method(proxy, trap, host)?;
        if matches!(method, V::NULL | V::UNDEFINED) {
            return Ok((target, None));
        }
        let mut argv = [V::UNDEFINED; 4];
        argv[0] = target;
        argv[1..=args.len()].copy_from_slice(args);
        let result = self.callback(method, handler, &argv[..1 + args.len()], host)?;
        self.root(result)?;
        Ok((target, Some(result)))
    }

    fn proxy_invocation(
        &mut self,
        proxy: V,
        receiver: V,
        args: &[V],
        construct: bool,
        host: &mut dyn Host,
    ) -> Run<V> {
        let trap = if construct {
            Trap::Construct
        } else {
            Trap::Apply
        };
        let (target, handler, method) = self.trap_method(proxy, trap, host)?;
        if matches!(method, V::NULL | V::UNDEFINED) {
            return if construct {
                self.construct(target, receiver, args, host)
            } else {
                self.callback(target, receiver, args, host)
            };
        }
        self.spend(args.len() as u64)?;
        let list = self.record(K::Array, args, None)?;
        let args = if construct {
            [target, list, receiver]
        } else {
            [target, receiver, list]
        };
        let result = self.callback(method, handler, &args, host)?;
        if construct && !result.is_object() {
            return Err(type_error());
        }
        Ok(result)
    }

    pub(super) fn proxy_call(
        &mut self,
        proxy: V,
        receiver: V,
        args: &[V],
        host: &mut dyn Host,
    ) -> Run<V> {
        if self.proxy_flags(proxy) & 1 == 0 {
            return Err(type_error());
        }
        self.proxy_invocation(proxy, receiver, args, false, host)
    }

    pub(super) fn proxy_construct(
        &mut self,
        proxy: V,
        new_target: V,
        args: &[V],
        host: &mut dyn Host,
    ) -> Run<V> {
        self.proxy_invocation(proxy, new_target, args, true, host)
    }

    pub(super) fn proxy_get(
        &mut self,
        proxy: V,
        key: V,
        receiver: V,
        host: &mut dyn Host,
    ) -> Run<V> {
        self.proxy_scope(|r| {
            let (target, result) = r.proxy_trap(proxy, Trap::Get, &[key, receiver], host)?;
            let Some(result) = result else {
                return r.get_with_receiver(target, Key::Word(key), receiver, host);
            };
            if let Some(p) = r.internal_descriptor(target, key, host)? {
                if p.flags & CONFIGURE == 0 {
                    if p.value.handle_id(K::Getter).is_some() {
                        if r.accessors(p.value)?.0 == V::UNDEFINED && result != V::UNDEFINED {
                            return Err(type_error());
                        }
                    } else if p.flags & WRITE == 0 && !r.same_value(p.value, result)? {
                        return Err(type_error());
                    }
                }
            }
            Ok(result)
        })
    }

    pub(super) fn proxy_has(&mut self, proxy: V, key: V, host: &mut dyn Host) -> Run<bool> {
        self.proxy_scope(|r| {
            let (target, result) = r.proxy_trap(proxy, Trap::Has, &[key], host)?;
            let Some(result) = result else {
                return r.has_property(target, Key::Word(key), host);
            };
            let present = r.builtin_truthy(result);
            if !present {
                if let Some(p) = r.internal_descriptor(target, key, host)? {
                    if p.flags & CONFIGURE == 0 || !r.internal_extensible(target, host)? {
                        return Err(type_error());
                    }
                }
            }
            Ok(present)
        })
    }

    pub(super) fn proxy_set(
        &mut self,
        proxy: V,
        key: V,
        value: V,
        receiver: V,
        host: &mut dyn Host,
    ) -> Run<bool> {
        self.proxy_scope(|r| {
            let (target, result) = r.proxy_trap(proxy, Trap::Set, &[key, value, receiver], host)?;
            let Some(result) = result else {
                return r.internal_set(target, key, value, receiver, host);
            };
            let stored = r.builtin_truthy(result);
            if stored {
                if let Some(p) = r.internal_descriptor(target, key, host)? {
                    if p.flags & CONFIGURE == 0 {
                        if p.value.handle_id(K::Getter).is_some() {
                            if r.accessors(p.value)?.1 == V::UNDEFINED {
                                return Err(type_error());
                            }
                        } else if p.flags & WRITE == 0 && !r.same_value(p.value, value)? {
                            return Err(type_error());
                        }
                    }
                }
            }
            Ok(stored)
        })
    }

    pub(super) fn proxy_descriptor(
        &mut self,
        proxy: V,
        key: V,
        host: &mut dyn Host,
    ) -> Run<Option<Property>> {
        self.proxy_scope(|r| {
            let (target, result) =
                r.proxy_trap(proxy, Trap::GetOwnPropertyDescriptor, &[key], host)?;
            let Some(result) = result else {
                return r.internal_descriptor(target, key, host);
            };
            if result != V::UNDEFINED && !result.is_object() {
                return Err(type_error());
            }
            let current = r.internal_descriptor(target, key, host)?;
            if let Some(current) = current {
                r.root(current.value)?;
            }
            if result == V::UNDEFINED {
                if let Some(p) = current {
                    if p.flags & CONFIGURE == 0 || !r.internal_extensible(target, host)? {
                        return Err(type_error());
                    }
                }
                return Ok(None);
            }
            let extensible = r.internal_extensible(target, host)?;
            let desc = r.descriptor_source(result, host)?.complete();
            let config = desc.flags & CONFIGURE != 0;
            let write = desc.flags & WRITE != 0;
            if (!extensible && current.is_none())
                || !r.descriptor_compatible(&desc, current)?
                || !config && current.is_none_or(|p| p.flags & CONFIGURE != 0)
                || !config && desc.data() && !write && current.is_some_and(|p| p.flags & WRITE != 0)
            {
                return Err(type_error());
            }
            r.resolve_descriptor(desc, None).map(Some)
        })
    }

    pub(super) fn proxy_define(
        &mut self,
        proxy: V,
        key: V,
        desc: Descriptor,
        host: &mut dyn Host,
    ) -> Run<bool> {
        self.proxy_scope(|r| {
            let (target, handler, method) = r.trap_method(proxy, Trap::DefineProperty, host)?;
            if matches!(method, V::NULL | V::UNDEFINED) {
                return r.internal_define(target, key, desc, host);
            }
            let descriptor = r.descriptor_object(&desc)?;
            let result = r.callback(method, handler, &[target, key, descriptor], host)?;
            if !r.builtin_truthy(result) {
                return Ok(false);
            }
            let current = r.internal_descriptor(target, key, host)?;
            if let Some(current) = current {
                r.root(current.value)?;
            }
            let extensible = r.internal_extensible(target, host)?;
            let explicit_fixed = desc.specified & CONFIGURE != 0 && desc.flags & CONFIGURE == 0;
            let explicit_read_only = desc.specified & WRITE != 0 && desc.flags & WRITE == 0;
            match current {
                None if !extensible || explicit_fixed => return Err(type_error()),
                Some(p) => {
                    if !r.descriptor_compatible(&desc, current)?
                        || explicit_fixed && p.flags & CONFIGURE != 0
                        || p.flags & CONFIGURE == 0 && p.flags & WRITE != 0 && explicit_read_only
                    {
                        return Err(type_error());
                    }
                }
                None => {}
            }
            Ok(true)
        })
    }

    fn own_key_identity(&mut self, key: V, comparisons: u64) -> Run<(bool, Vec<u8>)> {
        if key.handle_id(K::Symbol).is_some() {
            self.spend(comparisons)?;
            return Ok((true, key.bits().to_le_bytes().to_vec()));
        }
        if key.handle_id(K::String).is_none() {
            return Err(type_error());
        }
        let len = self.state.heap.bytes(key)?.len() as u64;
        self.spend((1 + len).saturating_mul(comparisons))?;
        Ok((false, self.state.heap.bytes(key)?.to_vec()))
    }

    pub(super) fn proxy_keys(&mut self, proxy: V, host: &mut dyn Host) -> Run<Vec<V>> {
        self.proxy_scope(|r| {
            let (target, result) = r.proxy_trap(proxy, Trap::OwnKeys, &[], host)?;
            let Some(result) = result else {
                return r.internal_keys(target, true, false, host);
            };
            let keys = r.reflect_list(result, true, host)?;
            let mut remaining = BTreeMap::new();
            // A B-tree node compares at most eleven keys per level.
            let comparisons = 12 * u64::from(keys.len().max(1).ilog2() + 1);
            for &key in &keys {
                if remaining
                    .insert(r.own_key_identity(key, comparisons)?, ())
                    .is_some()
                {
                    return Err(type_error());
                }
            }
            let extensible = r.internal_extensible(target, host)?;
            let actual = r.internal_keys(target, true, false, host)?;
            let mut fixed = Vec::new();
            let mut configurable = Vec::new();
            for key in actual {
                let prop = r.internal_descriptor(target, key, host)?;
                if prop.is_some_and(|p| p.flags & CONFIGURE == 0) {
                    fixed.push(key);
                } else if !extensible {
                    configurable.push(key);
                }
            }
            for key in fixed.into_iter().chain(configurable) {
                if remaining
                    .remove(&r.own_key_identity(key, comparisons)?)
                    .is_none()
                {
                    return Err(type_error());
                }
            }
            if !extensible && !remaining.is_empty() {
                return Err(type_error());
            }
            Ok(keys)
        })
    }

    fn reflect_list(&mut self, object: V, keys: bool, host: &mut dyn Host) -> Run<Vec<V>> {
        if !object.is_object() {
            return Err(type_error());
        }
        let len = self.array_like_length(object, host)?;
        let mut list = Vec::new();
        for i in 0..len {
            self.spend(1)?;
            let value = self.get_value(object, Key::Word(V::number(i as f64)), host)?;
            if keys && !matches!(value.reference(), Some((K::String | K::Symbol, _))) {
                return Err(type_error());
            }
            self.root(value)?;
            list.push(value);
        }
        Ok(list)
    }

    pub(super) fn reflect(&mut self, op: Op, args: &[V], host: &mut dyn Host) -> Run<V> {
        let target = arg(args, 0);
        let second = arg(args, 1);
        let third = arg(args, 2);
        if !target.is_object() {
            return Err(type_error());
        }
        match op {
            Op::Apply => {
                if !self.is_callable(target) {
                    return Err(type_error());
                }
                let list = self.reflect_list(third, false, host)?;
                self.callback(target, second, &list, host)
            }
            Op::ConstructReflect => {
                let new_target = args.get(2).copied().unwrap_or(target);
                self.require_constructor(target)?;
                self.require_constructor(new_target)?;
                let list = self.reflect_list(second, false, host)?;
                self.construct(target, new_target, &list, host)
            }
            Op::GetPrototypeOf => self.internal_proto(target, host),
            Op::SetPrototypeOf if second == V::NULL || second.is_object() => {
                self.internal_set_proto(target, second, host).map(V::bool)
            }
            Op::IsExtensible => self.internal_extensible(target, host).map(V::bool),
            Op::PreventExtensions => self.internal_prevent_extensions(target, host).map(V::bool),
            Op::OwnKeys => {
                let keys = self.internal_keys(target, true, false, host)?;
                self.record(K::Array, &keys, None)
            }
            Op::Get
            | Op::Set
            | Op::Has
            | Op::DeleteProperty
            | Op::DefineProperty
            | Op::GetOwnPropertyDescriptor => {
                let key = self.to_property_key(second, host)?;
                match op {
                    Op::Get => self.get_with_receiver(
                        target,
                        Key::Word(key),
                        args.get(2).copied().unwrap_or(target),
                        host,
                    ),
                    Op::Set => self
                        .internal_set(
                            target,
                            key,
                            third,
                            args.get(3).copied().unwrap_or(target),
                            host,
                        )
                        .map(V::bool),
                    Op::Has => self.has_property(target, Key::Word(key), host).map(V::bool),
                    Op::DeleteProperty => self.internal_delete(target, key, host).map(V::bool),
                    Op::DefineProperty => {
                        let desc = self.descriptor_source(third, host)?;
                        self.internal_define(target, key, desc, host).map(V::bool)
                    }
                    _ => match self.internal_descriptor(target, key, host)? {
                        Some(property) => self.property_descriptor(property),
                        None => Ok(V::UNDEFINED),
                    },
                }
            }
            _ => Err(type_error()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use exact_js_vm_api::bytecode::BytecodeArtifact;
    use sha2::{Digest, Sha256};
    use std::time::Instant;

    struct NoHost;
    impl Host for NoHost {
        fn call_sync(
            &mut self,
            _: u32,
            _: Vec<exact_js_vm_api::HostArg>,
        ) -> Result<exact_js_vm_api::HostValue, String> {
            Err("synchronous operation unavailable".into())
        }
        fn post(&mut self, _: RequestId, _: u32, _: Vec<HostArg>) {
            unreachable!()
        }
    }

    #[test]
    fn proxy_traps_keep_a_fixed_property_and_restore_revocation() {
        let limits = Limits::default();
        let mut r = Realm::new(limits, Default::default());
        let mut program = BytecodeArtifact::new(vec![]);
        program.required_units |= BuiltinUnit::Proxy as u32;
        program.globals = 2;
        r.load(Realm::verify_bytecode(&program.encode()).unwrap())
            .unwrap();

        let target = r.empty_object().unwrap();
        r.root(target).unwrap();
        r.named_flags(target, b"fixed", V::int(7), 0).unwrap();
        let handler = r.empty_object().unwrap();
        r.root(handler).unwrap();
        let pair = r.revocable_proxy(target, handler).unwrap();
        r.root(pair).unwrap();
        let proxy = r.get_value(pair, Key::Name(b"proxy"), &mut NoHost).unwrap();
        let revoke = r
            .get_value(pair, Key::Name(b"revoke"), &mut NoHost)
            .unwrap();
        let key = r.text(b"fixed").unwrap();
        r.root(key).unwrap();

        assert_eq!(r.proxy_get(proxy, key, proxy, &mut NoHost), Ok(V::int(7)));
        let wrong = r.core_global(b"Boolean").unwrap();
        r.named(handler, b"get", wrong).unwrap();
        assert_eq!(
            r.proxy_get(proxy, key, proxy, &mut NoHost),
            Err(type_error())
        );
        assert_eq!(
            r.get_value(target, Key::Word(key), &mut NoHost),
            Ok(V::int(7))
        );
        r.internal_delete(handler, key, &mut NoHost).unwrap();
        let get = r.text(b"get").unwrap();
        r.internal_delete(handler, get, &mut NoHost).unwrap();

        r.state.globals.copy_from_slice(&[pair, key]);
        r.finish(Ok(())).unwrap();
        let snapshot = r.snapshot().unwrap();
        let encoded = Realm::encode_snapshot(&snapshot);
        assert_eq!(encoded.bytes[4], 16);
        let mut restored = Realm::from_checkpoint(&encoded, limits).unwrap();
        assert_eq!(
            restored.proxy_get(proxy, key, proxy, &mut NoHost),
            Ok(V::int(7))
        );
        restored
            .callback(revoke, V::UNDEFINED, &[], &mut NoHost)
            .unwrap();
        assert_eq!(
            restored.proxy_get(proxy, key, proxy, &mut NoHost),
            Err(type_error())
        );
        assert_eq!(r.proxy_get(proxy, key, proxy, &mut NoHost), Ok(V::int(7)));
        let mut seed = encoded;
        seed.bytes[4] = 12;
        seed.digest = Sha256::digest(&seed.bytes).into();
        assert!(Realm::from_checkpoint(&seed, limits)
            .err()
            .unwrap()
            .message
            .contains("invalid record layout"));
    }

    #[test]
    fn seeded_proxy_forwarded_reads_debit_each_handler_and_prototype_visit_once() {
        for size in [8, 64] {
            let mut r = Realm::new(Default::default(), Default::default());
            let target = r.empty_object().unwrap();
            r.root(target).unwrap();
            r.named(target, b"x", V::int(7)).unwrap();
            let handler = r.empty_object().unwrap();
            r.root(handler).unwrap();
            let proxy = r.new_proxy(target, handler).unwrap();
            r.root(proxy).unwrap();
            let key = r.text(b"x").unwrap();
            r.root(key).unwrap();
            r.standard_prototype().unwrap();

            let inherited_names = r.field_count(r.state.object_proto).unwrap() as u64;
            let check = |spent| spent == (2 + inherited_names + 2) * size;
            let start = Instant::now();
            let before = r.fuel_spent();
            let read = |r: &mut Realm| {
                assert_eq!(r.proxy_get(proxy, key, proxy, &mut NoHost), Ok(V::int(7)))
            };
            for _ in 0..size {
                read(&mut r);
            }
            let spent = r.fuel_spent() - before;
            assert!(check(spent), "{size} reads spent {spent}");
            let elapsed = start.elapsed();
            // The same reads with their debits removed are refused.
            r.debit_scale = 0;
            let seed_start = r.fuel_spent();
            for _ in 0..size {
                read(&mut r);
            }
            let seeded = r.fuel_spent() - seed_start;
            r.debit_scale = 1;
            assert!(!check(seeded));
            eprintln!("{size} forwarded reads, {spent} fuel, {elapsed:?}, seed refused {seeded}");
        }
    }
}
