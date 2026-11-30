use super::*;
use core_builtin::arg;
use exact_js_builtins_core::{Group, Operation as Op};
use heap::type_error;
use seam::Key;

// Existing captures keep their layout. Compiled function objects append
// metadata after the captures, and older closures acquire it on first use.
pub(super) const FUNCTION_FIELDS: usize = 5;

impl Realm {
    pub(super) fn function_offset(&self, f: V) -> Run<usize> {
        let body = self.function(f)? as usize;
        Ok(1 + self.program()?.functions[body].captures as usize)
    }

    pub(super) fn function_fields(&self, f: V) -> Run<Option<[V; FUNCTION_FIELDS]>> {
        let start = self.function_offset(f)?;
        let mut fields = [V::UNDEFINED; FUNCTION_FIELDS];
        let mut words = self.state.heap.words(f)?.skip(start);
        let Some(first) = words.next() else {
            return Ok(None);
        };
        fields[0] = first;
        for field in &mut fields[1..] {
            *field = words.next().ok_or_else(type_error)?;
        }
        Ok(Some(fields))
    }

    fn append_function_fields(&mut self, f: V, fields: [V; FUNCTION_FIELDS]) -> Run<()> {
        let mut words = self.state.heap.words(f)?.collect::<Vec<_>>();
        words.extend(fields);
        self.record(K::Closure, &words, Some(f))?;
        Ok(())
    }

    pub(super) fn initialize_function(&mut self, args: &[V]) -> Run<V> {
        let f = arg(args, 0);
        let name = arg(args, 1);
        let length = arg(args, 2);
        let source = arg(args, 3);
        let constructable = arg(args, 4);
        self.kind(f, K::Closure)?;
        self.kind(name, K::String)?;
        self.kind(source, K::String)?;
        if Self::index(length).is_none()
            || constructable.as_bool().is_none()
            || self.function_fields(f)?.is_some()
        {
            return Err(type_error());
        }
        self.append_function_fields(f, [V::UNDEFINED, name, length, source, constructable])?;
        Ok(f)
    }

    pub(super) fn ordinary_function_own(&mut self, f: V) -> Run<V> {
        let fields = self.function_fields(f)?;
        let [current, name, length, source, constructable] = fields.unwrap_or([
            V::UNDEFINED,
            V::UNDEFINED,
            V::int(0),
            V::UNDEFINED,
            V::bool(true),
        ]);
        if current != V::UNDEFINED {
            return Ok(current);
        }
        let own = self.empty_object()?;
        self.root(own)?;
        let name = if name == V::UNDEFINED {
            self.text(b"")?
        } else {
            name
        };
        self.function_metadata(own, name, length)?;
        if constructable == V::bool(true) {
            let prototype = self.empty_object()?;
            self.root(prototype)?;
            self.named_hidden(prototype, b"constructor", f)?;
            self.named_flags(own, b"prototype", prototype, 1)?;
        }
        if fields.is_some() {
            let offset = self.function_offset(f)?;
            self.state.heap.set_word(f, offset, own)?;
        } else {
            self.append_function_fields(f, [own, name, length, source, constructable])?;
        }
        Ok(own)
    }

    pub(super) fn function_metadata(&mut self, own: V, name: V, length: V) -> Run<()> {
        self.root(name)?;
        self.named_flags(own, b"length", length, 4)?;
        self.named_flags(own, b"name", name, 4)
    }

    pub(super) fn builtin_function(&mut self, identity: V, name: &[u8], length: i32) -> Run<V> {
        let own = self.empty_object()?;
        self.root(own)?;
        let name = self.text(name)?;
        self.function_metadata(own, name, V::int(length))?;
        self.record(K::BuiltinFn, &[identity, own], None)
    }

    pub(super) fn function_prototype(&mut self) -> Run<V> {
        if self.state.function_proto == V::NULL {
            let obj_proto = self.standard_prototype()?;
            let method = |name| V::builtin("function", name).ok_or_else(type_error);
            let proto = self.builtin_function(method(b"")?, b"", 0)?;
            self.root(proto)?;
            self.set_direct_proto(proto, obj_proto)?;
            let constructor = self.builtin_function(
                V::builtin("global", b"Function").ok_or_else(type_error)?,
                b"Function",
                1,
            )?;
            self.root(constructor)?;
            self.named_flags(constructor, b"prototype", proto, 0)?;
            self.named_hidden(proto, b"constructor", constructor)?;
            for (name, len) in [
                (b"apply".as_slice(), 2),
                (b"bind", 1),
                (b"call", 1),
                (b"toString", 0),
            ] {
                let builtin = self.builtin_function(method(name)?, name, len)?;
                self.named_hidden(proto, name, builtin)?;
            }
            if self
                .state
                .globals
                .get(4)
                .is_some_and(|&v| self.kind_matches(v, K::Object))
            {
                let symbol = self.well_known_symbol(b"hasInstance")?;
                let identity = method(b"").and_then(|_| {
                    V::builtin("function-keyed", b"[Symbol.hasInstance]").ok_or_else(type_error)
                })?;
                let has_instance = self.builtin_function(identity, b"[Symbol.hasInstance]", 1)?;
                self.root(has_instance)?;
                let own = self.own_object(proto)?;
                self.store_property(own, symbol, has_instance)?;
                let (slot, _) = self
                    .property(own, Key::Word(symbol))?
                    .ok_or_else(type_error)?;
                self.set_flags(own, slot, 0)?;
            }
            self.reserve(16)?;
            self.state.function_proto = proto;
            self.state.function_ctor = constructor;
            self.state.sync_tables_charge();
        }
        Ok(self.state.function_proto)
    }

    pub(super) fn strict_arguments(&mut self, items: V) -> Run<V> {
        let n = self.array_length(items)?;
        let own = self.empty_object()?;
        self.root(own)?;
        self.mark_slot(own, errors::PARAMETER_MAP)?;
        for i in 0..n {
            self.spend(1)?;
            let v = self.element(items, i)?.unwrap_or(V::UNDEFINED);
            self.named(own, i.to_string().as_bytes(), v)?;
        }
        self.named_hidden(own, b"length", V::number(n as f64))?;
        let poison = V::builtin("function", b"throwTypeError").ok_or_else(type_error)?;
        let getter = self.record(K::Getter, &[poison, poison], None)?;
        self.named_flags(own, b"callee", getter, 0)?;
        if self.fuel_version() >= 6 && !self.seeded(counts::Seed::ArgumentsIterator) {
            self.install_arguments_iterator(own)?;
        } else {
            self.install_array_iterator(own)?;
        }
        Ok(own)
    }

    pub(super) fn function_builtin(
        &mut self,
        name: Op,
        recv: V,
        args: &[V],
        host: &mut dyn Host,
    ) -> Run<V> {
        if name == Op::ThrowTypeError {
            return Err(type_error());
        }
        if name == Op::SymbolHasInstance {
            return self
                .ordinary_has_instance(recv, arg(args, 0), host)
                .map(V::bool);
        }
        if name == Op::FunctionPrototype {
            return Ok(V::UNDEFINED);
        }
        if !self.is_callable(recv) {
            return Err(type_error());
        }
        let this = arg(args, 0);
        let suffix = args.get(1..).unwrap_or_default();
        match name {
            Op::Bind => {
                let own = self.empty_object()?;
                self.root(own)?;
                // §20.2.3.2: only an own `length` counts, and only a number.
                let key = self.text(b"length")?;
                self.root(key)?;
                let length = if self.internal_descriptor(recv, key, host)?.is_some() {
                    match self
                        .get_value(recv, Key::Name(b"length"), host)?
                        .as_number()
                    {
                        Some(n) if n.is_nan() => 0.,
                        Some(n) => n.trunc(),
                        None => 0.,
                    }
                } else {
                    0.
                };
                let name = self.get_value(recv, Key::Name(b"name"), host)?;
                let mut label = b"bound ".to_vec();
                if self.kind_matches(name, K::String) {
                    label.extend_from_slice(self.state.heap.bytes(name)?);
                }
                let name = self.text(&label)?;
                self.function_metadata(
                    own,
                    name,
                    V::number((length - suffix.len() as f64).max(0.)),
                )?;
                let mut words = vec![recv, this, own];
                words.extend_from_slice(suffix);
                self.record(K::BoundFn, &words, None)
            }
            Op::ToString => {
                if self.kind_matches(recv, K::Closure) {
                    if let Some([_, _, _, source, _]) = self.function_fields(recv)? {
                        if source != V::UNDEFINED {
                            return Ok(source);
                        }
                    }
                }
                let name = self
                    .builtin_identity(recv)?
                    .and_then(|v| v.native())
                    .map_or("", |(_, name)| name);
                self.text(format!("function {name}() {{ [native code] }}").as_bytes())
            }
            _ => Err(type_error()),
        }
    }

    pub(super) fn apply_arguments(&mut self, list: V, host: &mut dyn Host) -> Run<Vec<V>> {
        if list == V::NULL || list == V::UNDEFINED {
            return Ok(Vec::new());
        }
        if !list.is_object() {
            return Err(type_error());
        }
        let len = self.array_like_length(list, host)?;
        let bytes = len.checked_mul(8).ok_or_else(oom)?;
        // A list too long for the target's addresses meets the same heap
        // refusal, after the same collection, as one too long for the heap.
        self.reserve(usize::try_from(bytes).unwrap_or(usize::MAX))?;
        let len = len as usize;
        let mut values = Vec::with_capacity(len);
        for i in 0..len {
            self.spend(1)?;
            let key = self.text(i.to_string().as_bytes())?;
            self.root(key)?;
            let v = self.get_value(list, Key::Word(key), host)?;
            self.root(v)?;
            values.push(v);
        }
        Ok(values)
    }

    pub(super) fn builtin_identity(&self, f: V) -> Run<Option<V>> {
        if self.kind_matches(f, K::BuiltinFn) {
            Ok(Some(self.word(f, K::BuiltinFn, 0)?))
        } else if f.native().is_some() || f.typed_id().is_some() {
            Ok(Some(f))
        } else {
            Ok(None)
        }
    }

    pub(super) fn bound_target(&self, f: V) -> Run<V> {
        self.word(f, K::BoundFn, 0)
    }

    /// InstanceofOperator (ECMA-262 §13.10.2).
    /// InstanceofOperator (ECMA-262 §13.10.2). A bound target is followed
    /// in a loop: each `@@hasInstance` found is looked up at its target, and
    /// from fuel schedule 7 each one that is the realm's own
    /// `Function.prototype[@@hasInstance]` is not called but counted against
    /// the native callback depth, as the call it stands in for would be.
    /// Fast `instanceof` when `instance_checks` remembers both the realm's
    /// ordinary `@@hasInstance` handler and `target.prototype`, and no `Proxy`
    /// sits on `value`'s prototype chain.
    pub(crate) fn fast_instance_of(&mut self, value: V, target: V) -> Run<Option<bool>> {
        if self.fuel_version() < 7
            || self.seeded(counts::Seed::InstanceOfCall)
            || !target.is_object()
            || !self
                .state
                .globals
                .get(4)
                .is_some_and(|&r| self.kind_matches(r, K::Object))
        {
            return Ok(None);
        }
        let Some(check) = self.remembered_check(target) else {
            return Ok(None);
        };
        let (handler, handler_fuel) = check.handler();
        if handler.handle_id(K::BuiltinFn).is_none()
            || !matches!(
                self.word(handler, K::BuiltinFn, 0)?.core_operation(),
                Some((Group::Function, Op::SymbolHasInstance))
            )
            || self.callback_depth >= call::NATIVE_LIMIT
            || !self.is_callable(target)
            || self.kind_matches(target, K::BoundFn)
        {
            return Ok(None);
        }
        if !value.is_object() {
            #[cfg(debug_assertions)]
            counts::bump(&self.state.counts.instance_checks, 1);
            debit(&mut self.remaining, &mut self.state.fuel, handler_fuel)?;
            return Ok(Some(false));
        }
        let Some((storage, slot, proto_fuel)) = check.prototype() else {
            return Ok(None);
        };
        let proto = self.slot_value(storage, slot)?;
        if proto.handle_id(K::Getter).is_some() || !proto.is_object() {
            return Ok(None);
        }
        // Verify no Proxy sits on `value`'s prototype chain before debiting.
        let mut scan = value;
        let mut hops = 0usize;
        while scan != V::NULL {
            if scan.handle_id(K::Proxy).is_some() || hops > 64 {
                return Ok(None);
            }
            let next = self.resolved_proto(scan)?;
            if next == proto {
                break;
            }
            scan = next;
            hops += 1;
        }
        #[cfg(debug_assertions)]
        counts::bump(&self.state.counts.instance_checks, 1);
        debit(&mut self.remaining, &mut self.state.fuel, handler_fuel)?;
        debit(&mut self.remaining, &mut self.state.fuel, proto_fuel)?;
        let mut current = self.resolved_proto(value)?;
        while current != V::NULL && current != proto {
            self.spend(1)?;
            current = self.resolved_proto(current)?;
        }
        Ok(Some(current == proto))
    }

    pub(super) fn instance_of(
        &mut self,
        value: V,
        mut target: V,
        host: &mut dyn Host,
    ) -> Run<bool> {
        if let Some(answer) = self.fast_instance_of(value, target)? {
            return Ok(answer);
        }
        // The ordinary handler calls this `instanceof` stands in for.
        let mut depth = 0u32;
        loop {
            if !target.is_object() {
                return Err(type_error());
            }
            let registry = self.state.globals.get(4).copied();
            if registry.is_some_and(|r| self.kind_matches(r, K::Object)) {
                // A remembered check spends what the lookups spent.
                let remembered = self.remembered_check(target);
                let handler = if let Some((handler, fuel)) = remembered.map(|check| check.handler())
                {
                    #[cfg(debug_assertions)]
                    counts::bump(&self.state.counts.instance_checks, 1);
                    debit(&mut self.remaining, &mut self.state.fuel, fuel)?;
                    handler
                } else {
                    let (fuel, reservations) = (self.state.fuel, self.reservations);
                    let symbol = self.well_known_symbol(b"hasInstance")?;
                    let handler = self.get_value(target, Key::Word(symbol), host)?;
                    let spent = self.state.fuel - fuel;
                    self.remember_check(target, symbol, handler, spent, reservations)?;
                    handler
                };
                let ordinary = V::builtin("function-keyed", b"[Symbol.hasInstance]");
                if self.fuel_version() >= 7
                    && !self.seeded(counts::Seed::InstanceOfCall)
                    && handler.handle_id(K::BuiltinFn).is_some()
                    && Some(self.word(handler, K::BuiltinFn, 0)?) == ordinary
                {
                    if self.callback_depth.saturating_add(depth) >= call::NATIVE_LIMIT {
                        return Err(Failure::Thrown("RangeError: builtin callback depth".into()));
                    }
                    depth += 1;
                    if !self.is_callable(target) {
                        return Ok(false);
                    }
                    if self.kind_matches(target, K::BoundFn) {
                        self.spend(1)?;
                        target = self.bound_target(target)?;
                        continue;
                    }
                    return self.ordinary_has_instance_from(target, value, remembered, host);
                }
                if !matches!(handler, V::UNDEFINED | V::NULL) && Some(handler) != ordinary {
                    if !self.is_callable(handler) {
                        return Err(type_error());
                    }
                    self.callback_depth += depth;
                    let answer = self.callback(handler, target, &[value], host);
                    self.callback_depth -= depth;
                    let answer = answer?;
                    return Ok(self.builtin_truthy(answer));
                }
            }
            if !self.is_callable(target) {
                return Err(type_error());
            }
            if self.kind_matches(target, K::BoundFn) {
                self.spend(1)?;
                target = self.bound_target(target)?;
                continue;
            }
            return self.ordinary_has_instance(target, value, host);
        }
    }

    /// OrdinaryHasInstance (ECMA-262 §7.3.21).
    pub(super) fn ordinary_has_instance(&mut self, c: V, o: V, host: &mut dyn Host) -> Run<bool> {
        self.ordinary_has_instance_from(c, o, None, host)
    }

    /// OrdinaryHasInstance, given the remembered check of `c` the caller
    /// found holding, if any.
    fn ordinary_has_instance_from(
        &mut self,
        c: V,
        o: V,
        check: Option<instance_checks::Check>,
        host: &mut dyn Host,
    ) -> Run<bool> {
        if !self.is_callable(c) {
            return Ok(false);
        }
        if self.kind_matches(c, K::BoundFn) {
            self.spend(1)?;
            let target = self.bound_target(c)?;
            return self.instance_of(o, target, host);
        }
        if !o.is_object() {
            return Ok(false);
        }
        let check = check.or_else(|| self.remembered_check(c));
        let mut remembered = None;
        if let Some((storage, slot, fuel)) = check.and_then(|check| check.prototype()) {
            // A `prototype` redefined as an accessor keeps its slot and the
            // layout; the general path calls its getter or throws.
            let word = self.slot_value(storage, slot)?;
            if word.handle_id(K::Getter).is_none() {
                debit(&mut self.remaining, &mut self.state.fuel, fuel)?;
                remembered = Some(word);
            }
        }
        let proto = match remembered {
            Some(proto) => proto,
            None => {
                let (fuel, reservations) = (self.state.fuel, self.reservations);
                let proto = self.get_value(c, Key::Name(b"prototype"), host)?;
                let spent = self.state.fuel - fuel;
                self.remember_prototype(c, spent, reservations);
                proto
            }
        };
        if !proto.is_object() {
            return Err(type_error());
        }
        self.root(proto)?;
        let mut current = self.internal_proto(o, host)?;
        while current != V::NULL && current != proto {
            self.spend(1)?;
            current = self.internal_proto(current, host)?;
        }
        Ok(current == proto)
    }

    pub(super) fn unbind_constructor(&mut self, mut f: V) -> Run<V> {
        while self.kind_matches(f, K::BoundFn) {
            self.spend(1)?;
            f = self.bound_target(f)?;
        }
        Ok(f)
    }

    pub(super) fn bound_arguments(&mut self, f: V, args: &[V]) -> Run<Vec<V>> {
        let len = self.state.heap.bytes(f)?.len() / 8 - 3;
        self.spend(len as u64)?;
        let size = len.checked_add(args.len()).ok_or_else(oom)?;
        self.reserve(size.checked_mul(8).ok_or_else(oom)?)?;
        let mut all = Vec::with_capacity(size);
        all.extend(self.state.heap.words(f)?.skip(3));
        all.extend_from_slice(args);
        Ok(all)
    }
}
