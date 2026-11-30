use super::*;
use exact_js_builtins_core::{Group, Operation as Op};
use heap::type_error;
use seam::Key;
pub(super) fn arg(args: &[V], i: usize) -> V {
    args.get(i).copied().unwrap_or(V::UNDEFINED)
}
pub(super) fn range() -> Failure {
    Failure::Thrown("RangeError".into())
}
impl Realm {
    pub(super) fn callback(
        &mut self,
        cb: V,
        receiver: V,
        args: &[V],
        host: &mut dyn Host,
    ) -> Run<V> {
        self.callback_with_receiver(cb, receiver, args, false, host)
    }
    pub(super) fn callback_with_receiver(
        &mut self,
        cb: V,
        receiver: V,
        args: &[V],
        construct: bool,
        host: &mut dyn Host,
    ) -> Run<V> {
        if self.callback_depth >= call::NATIVE_LIMIT {
            return Err(Failure::Thrown("RangeError: builtin callback depth".into()));
        }
        let base = self.roots.len();
        let boundary = self.frames.len();
        self.count_call(counts::CALLBACK);
        self.callback_depth += 1;
        let result = (|| {
            let mut incoming = Vec::with_capacity(args.len() + 1);
            incoming.push(receiver);
            incoming.extend_from_slice(args);
            self.ensure_roots(&incoming, Some(cb), |_| (incoming.len() + 1) * 8)?;
            self.roots.push(cb);
            self.roots.extend_from_slice(&incoming);
            incoming.remove(0);
            match self.dispatch_call(cb, receiver, incoming, construct, 0, host)? {
                Some(value) => Ok(value),
                None => self.run_current(boundary, host),
            }
        })();
        self.callback_depth -= 1;
        self.roots.truncate(base);
        result
    }
    pub(super) fn call_core(
        &mut self,
        method: (Group, Op),
        receiver: V,
        args: &[V],
        construct: bool,
        host: &mut dyn Host,
    ) -> Run<V> {
        if method.0 == Group::RegExp {
            return self
                .regexp()?
                .call(self, method.1, receiver, args, construct, host);
        }
        if method == (Group::Global, Op::NewDate) {
            return self.date_constructor(args, construct, host);
        }
        if method == (Group::Proxy, Op::NewProxy) {
            if !construct {
                return Err(type_error());
            }
            return self.new_proxy(arg(args, 0), arg(args, 1));
        }
        let requires_new = matches!(
            method,
            (
                Group::Global,
                Op::NewMap | Op::NewSet | Op::NewWeakMap | Op::NewWeakSet | Op::NewPromise
            )
        );
        if requires_new && !construct
            || construct
                && !requires_new
                && !matches!(
                    method,
                    (
                        Group::Global,
                        Op::NewObject
                            | Op::NewArray
                            | Op::NewString
                            | Op::NewNumber
                            | Op::NewBoolean
                            | Op::NewFunction
                    ) | (Group::Errors, _)
                )
        {
            return Err(type_error());
        }
        if construct
            && method == (Group::Global, Op::NewString)
            && arg(args, 0).handle_id(K::Symbol).is_some()
        {
            return Err(type_error());
        }
        let value = self.core_call(method, receiver, args, host)?;
        if construct
            && matches!(
                method,
                (
                    Group::Global,
                    Op::NewBoolean | Op::NewNumber | Op::NewString
                )
            )
        {
            self.box_primitive(value)
        } else {
            Ok(value)
        }
    }
    /// Whether this realm has run core identity `(group, name)`; development
    /// builds only.
    #[cfg(debug_assertions)]
    pub fn executed(&self, group: Group, name: Op) -> bool {
        self.executed
            .contains(&(((group as u32) << 16) | name as u32))
    }
    /// A core operation. A family that is one call is sent from here, so a
    /// native callback under it nests this frame and not the arms of
    /// `core_arm` (LLP 1189 E1).
    pub(super) fn core_call(
        &mut self,
        (group, name): (Group, Op),
        recv: V,
        args: &[V],
        host: &mut dyn Host,
    ) -> Run<V> {
        let x = arg(args, 0);
        #[cfg(debug_assertions)]
        self.executed.insert(((group as u32) << 16) | name as u32);
        self.spend(args.len() as u64)?;
        match group {
            Group::Function => self.function_builtin(name, recv, args, host),
            Group::Reflect => self.reflect(name, args, host),
            Group::StaticBigInt => self.bigint_static(name, args, host),
            Group::BigInt => self.bigint_proto(name, recv, args, host),
            Group::StaticDate => self.date_static(name, args, host),
            Group::Date => self.date_method(name, recv, args, host),
            Group::ErrorStack => self.error_stack(name, recv, x, host),
            Group::Array | Group::StaticArray => self.array_method(name, recv, args, host),
            Group::String | Group::StaticString => self.string_method(name, recv, args, host),
            Group::Normalize => self.normalize_string(recv, x, host),
            Group::StructuredClone => self.structured_clone(args, host),
            Group::StaticTypedArray => self.typed_static(name, recv, args, host),
            Group::TypedArrayTag => self.typed_array_tag(recv),
            Group::StaticObject | Group::Object => self.object_builtin(name, recv, args, host),
            Group::StaticMap => self.collection_group_by(x, arg(args, 1), true, host),
            Group::StaticIterator if name == Op::Concat => self.iterator_concat(args, host),
            Group::StaticIterator if matches!(name, Op::Zip | Op::ZipKeyed) => {
                self.iterator_zip(name, x, arg(args, 1), host)
            }
            Group::StaticIterator => self.iterator_from(x, host),
            Group::IteratorPrototype
                if matches!(
                    name,
                    Op::Map | Op::Filter | Op::Take | Op::Drop | Op::FlatMap
                ) =>
            {
                self.iterator_lazy(name, recv, x, host)
            }
            Group::IteratorPrototype => self.iterator_consume(name, recv, args, host),
            Group::IteratorWrapper => self.iterator_wrapper_method(name, recv, host),
            Group::IteratorHelper => self.iterator_helper_method(name, recv, host),
            Group::StaticPromise | Group::Promise => {
                self.promise_builtin(group, name, recv, args, host)
            }
            Group::JSON => self.json_builtin(name, args, host),
            Group::RegExp => self.regexp()?.call(self, name, recv, args, false, host),
            Group::Proxy
            | Group::Global
            | Group::TypedArray
            | Group::Generator
            | Group::AsyncGenerator
            | Group::Errors
            | Group::StaticSymbol
            | Group::Iterator
            | Group::Map
            | Group::Set
            | Group::WeakMap
            | Group::WeakSet
            | Group::Math
            | Group::Number
            | Group::Boolean
            | Group::Symbol
            | Group::StaticNumber => self.core_arm(group, name, recv, args, host),
        }
    }

    /// The families whose operations are arms here; `core_call` sends every
    /// other family itself.
    #[cfg_attr(debug_assertions, inline(never))]
    #[cfg_attr(not(debug_assertions), inline(always))]
    fn core_arm(
        &mut self,
        group: Group,
        name: Op,
        recv: V,
        args: &[V],
        host: &mut dyn Host,
    ) -> Run<V> {
        let x = arg(args, 0);
        match group {
            Group::Proxy => match name {
                Op::Revocable => self.revocable_proxy(x, arg(args, 1)),
                _ => Err(type_error()),
            },
            Group::Global if name == Op::NewBigInt => self.bigint_constructor(x, host),
            Group::TypedArray => {
                let view = self.view(recv)?;
                if view.kind == 1 {
                    return Err(type_error());
                }
                self.buffer_bytes(view.buffer)?;
                match arrays::array_iterator_mode(name) {
                    Some(mode) => self.record(K::Iterator, &[recv, V::int(mode), V::int(0)], None),
                    None => self.array_locale_string(recv, args, Some(view.length as u64), host),
                }
            }
            Group::Global if name == Op::InitializeFunction => self.initialize_function(args),
            Group::Global if name == Op::StrictArguments => self.strict_arguments(x),
            // The calling frame's argument count, for `arguments.length` read
            // before the function has made its arguments object.
            Group::Global if name == Op::ArgumentCount => {
                self.spend(1)?;
                // A frame's count includes its receiver; the helper is only
                // called from the function whose count it reads.
                let frame = self.frames.last().ok_or_else(type_error)?;
                Ok(V::number(frame.argc().saturating_sub(1) as f64))
            }
            Group::Global
                if matches!(
                    name,
                    Op::ClassDefinition
                        | Op::ClassMethod
                        | Op::ClassInitializer
                        | Op::PublicField
                        | Op::PrivateName
                        | Op::PrivateField
                        | Op::NewTarget
                        | Op::SuperBase
                        | Op::CheckedThis
                        | Op::BindDerivedThis
                        | Op::DerivedResult
                ) =>
            {
                self.class_operation(name, args, host)
            }
            Group::Global if name == Op::GeneratorFunction => {
                self.generator_function(x, arg(args, 1) == V::bool(true))
            }
            Group::Global if name == Op::AsyncFunction => self.async_function(x),
            Group::Global if name == Op::AsyncIteratorRecord => self.async_iterator_record(x, host),
            Group::Global if name == Op::AsyncIteratorNext => {
                self.async_iterator_next(x, arg(args, 1), host)
            }
            Group::Global if name == Op::AsyncIteratorClose => {
                self.async_iterator_close(x, arg(args, 1), host)
            }
            Group::Global if name == Op::AsyncIteratorProtocol => self.async_iterator_protocol(x),
            Group::Global if name == Op::IteratorIdentity => Ok(recv),
            Group::Global if name == Op::ResumeKind => Ok(V::int(self.resumption()? as i32)),
            Group::Global if name == Op::IteratorRecord => {
                // From fuel schedule 11 a delegation that has read the
                // value's `@@iterator` method passes it, so it is read once.
                let read = (args.len() == 2 && self.fuel_version() >= 11).then(|| args[1]);
                self.iterator_record_with(x, read, host)
            }
            Group::Global if name == Op::IteratorNextValue => {
                self.iterator_next_value(x, arg(args, 1) == V::bool(true), host)
            }
            Group::Global if name == Op::IteratorClose => self.close_iterator_record(x, host),
            Group::Global if name == Op::DefineGlobal => {
                let key = arg(args, 1);
                let value = arg(args, 2);
                let flags = Self::index(arg(args, 3)).ok_or_else(type_error)? as u8;
                self.root(value)?;
                self.store_property(x, key, value)?;
                let (slot, _) = self.property(x, Key::Word(key))?.ok_or_else(type_error)?;
                self.set_flags(x, slot, flags)?;
                Ok(V::UNDEFINED)
            }
            Group::Global if name == Op::AwaitAll => self.await_all(x),
            Group::Global if name == Op::SettledModule => self.settled_module(x),
            Group::Global if name == Op::ProtoLiteral => {
                // §13.2.5.5: an object or null becomes the prototype; any other
                // value is ignored.
                let value = arg(args, 1);
                if value.is_object() || value == V::NULL {
                    self.internal_set_proto(x, value, host)?;
                }
                Ok(x)
            }
            Group::Global
                if matches!(
                    name,
                    Op::AppendIterable
                        | Op::CopyDataProperties
                        | Op::IteratorRest
                        | Op::ObjectRest
                        | Op::RequireCoercible
                        | Op::Power
                        | Op::TemplateObject
                        | Op::MemberName
                ) =>
            {
                self.literal_operation(name, args, host)
            }
            Group::Generator | Group::AsyncGenerator => Err(type_error()),
            Group::Global if name == Op::InitializeAccessor => self.initialize_accessor(args, host),
            Group::Global if name == Op::InitializeMethod => self.initialize_method(args, host),
            Group::Global if name == Op::ConvertPropertyKey && x.as_number().is_some() => Ok(x),
            Group::Global if name == Op::ConvertPropertyKey => self.to_property_key(x, host),
            Group::Global if name == Op::EnumerateProperties => self.enumeration(x, host),
            Group::Global if name == Op::NewFunction => Err(Failure::Thrown(
                "EvalError: Dynamic code generation is disabled".into(),
            )),
            Group::Global
                if matches!(
                    name,
                    Op::NewObject
                        | Op::NewArray
                        | Op::NewMap
                        | Op::NewSet
                        | Op::NewWeakMap
                        | Op::NewWeakSet
                        | Op::NewPromise
                        | Op::NewSymbol
                        | Op::QueueMicrotask
                ) =>
            {
                match name {
                    Op::NewObject => {
                        if x.is_object() {
                            Ok(x)
                        } else if matches!(x, V::NULL | V::UNDEFINED) {
                            self.empty_object()
                        } else {
                            self.box_primitive(x)
                        }
                    }
                    Op::NewArray if args.len() == 1 && x.as_number().is_some() => {
                        let n = Self::index(x).ok_or_else(range)?;
                        let a = self.record(K::Array, &[], None)?;
                        self.root(a)?;
                        self.resize_array(a, n)?;
                        Ok(a)
                    }
                    Op::NewArray => self.record(K::Array, args, None),
                    Op::NewSymbol => {
                        let desc = if x == V::UNDEFINED {
                            self.text(b"")?
                        } else {
                            self.to_string(x, host)?
                        };
                        self.root(desc)?;
                        self.record(K::Symbol, &[desc], None)
                    }
                    Op::QueueMicrotask => {
                        if !self.is_callable(x) {
                            return Err(type_error());
                        }
                        self.reserve(32)?;
                        self.jobs.push_back(Job {
                            callback: x,
                            arg: V::UNDEFINED,
                            target: V::UNDEFINED,
                            reject: false,
                        });
                        Ok(V::UNDEFINED)
                    }
                    Op::NewPromise => self.promise_construct(x, host),
                    _ => self.collection_new(name, x, host),
                }
            }
            Group::Errors => {
                let obj = recv;
                if !obj.is_object() {
                    return Err(type_error());
                }
                let start = usize::from(name == Op::NewAggregateError);
                let msg = arg(args, start);
                let message = if msg != V::UNDEFINED {
                    let msg = self.to_string(msg, host)?;
                    self.named_hidden(obj, b"message", msg)?;
                    Some(msg)
                } else {
                    None
                };
                let options = arg(args, start + 1);
                if options.is_object() && self.has_property(options, Key::Name(b"cause"), host)? {
                    let cause = self.get_value(options, Key::Name(b"cause"), host)?;
                    self.named_hidden(obj, b"cause", cause)?
                }
                if start == 1 {
                    let mut it = self.iterator(x, false, host)?;
                    let mut vals = Vec::new();
                    while let Some(v) = self.next_value(&mut it, host)? {
                        self.root(v)?;
                        vals.push(v)
                    }
                    let arr = self.record(K::Array, &vals, None)?;
                    self.named_hidden(obj, b"errors", arr)?
                }
                // The header is copied after every read that can throw, and
                // its bytes are charged before the copy.
                let label = name.name().as_bytes();
                let length = match message {
                    Some(msg) => label.len() + 2 + self.state.heap.bytes(msg)?.len(),
                    None => label.len(),
                };
                self.spend(length as u64)?;
                self.reserve(length)?;
                let mut header = Vec::with_capacity(length);
                header.extend(label);
                if let Some(msg) = message {
                    header.extend(b": ");
                    header.extend(self.state.heap.bytes(msg)?);
                }
                self.save_error_stack(obj, &header)?;
                Ok(obj)
            }
            Group::StaticSymbol => {
                let registry = *self.state.globals.get(3).ok_or_else(type_error)?;
                if name == Op::KeyFor {
                    self.kind(x, K::Symbol)?;
                    let key = self.word(x, K::Symbol, 0)?;
                    Ok(
                        if self
                            .property(registry, Key::Word(key))?
                            .is_some_and(|(_, v)| v == x)
                        {
                            key
                        } else {
                            V::UNDEFINED
                        },
                    )
                } else {
                    let key = self.to_string(x, host)?;
                    self.root(key)?;
                    if let Some((_, v)) = self.property(registry, Key::Word(key))? {
                        return Ok(v);
                    }
                    let v = self.record(K::Symbol, &[key], None)?;
                    self.root(v)?;
                    self.store_property(registry, key, v)?;
                    Ok(v)
                }
            }
            Group::Global
                if matches!(
                    name,
                    Op::EncodeUri | Op::EncodeUriComponent | Op::DecodeUri | Op::DecodeUriComponent
                ) =>
            {
                let string = self.to_string(x, host)?;
                self.root(string)?;
                let encode = matches!(name, Op::EncodeUri | Op::EncodeUriComponent);
                let component = matches!(name, Op::EncodeUriComponent | Op::DecodeUriComponent);
                self.uri_transform(string, encode, component)
            }
            Group::Global if name == Op::NewIterator => Err(type_error()),
            Group::Iterator => {
                self.kind(recv, K::Iterator)?;
                let val = self.iterator_step(recv, 0, host)?.0;
                self.iterator_result(val.unwrap_or(V::UNDEFINED), val.is_none())
            }
            Group::Map | Group::Set | Group::WeakMap | Group::WeakSet => {
                self.kind(
                    recv,
                    match group {
                        Group::Map => K::Map,
                        Group::Set => K::Set,
                        Group::WeakMap => K::WeakMap,
                        _ => K::WeakSet,
                    },
                )?;
                self.collection_method(name, recv, args, host)
            }
            Group::Math => {
                if name == Op::SumPrecise {
                    return self.math_sum_precise(x, host);
                }
                if name == Op::Random {
                    self.allow_session_access()?;
                    let v = exact_js_builtins_core::random(
                        &self.state.random,
                        self.state.random_position,
                    );
                    self.state.random_position =
                        self.state.random_position.checked_add(1).ok_or_else(oom)?;
                    return Ok(V::number(v));
                }
                let count = match name {
                    Op::Max | Op::Min | Op::Hypot => args.len(),
                    Op::Atan2 | Op::Pow | Op::Imul => 2,
                    _ => 1,
                };
                let mut numbers = Vec::with_capacity(count);
                for i in 0..count {
                    numbers.push(self.to_number(arg(args, i), host)?);
                }
                Ok(V::number(
                    exact_js_builtins_core::math(name, &numbers).ok_or_else(type_error)?,
                ))
            }
            Group::Number => {
                let recv = self.primitive_value(recv)?;
                let n = recv.as_number().ok_or_else(type_error)?;
                if name == Op::ValueOf {
                    return Ok(recv);
                }
                if name == Op::ToLocaleString {
                    if self.intl_selected() {
                        return self.locale_primitive(IntlPrimitive::Number, recv, args, host);
                    }
                    return self.text(exact_js_builtins_core::number_to_string(n).as_bytes());
                }
                let precision = if x == V::UNDEFINED {
                    0.
                } else {
                    self.to_number(x, host)?.trunc()
                };
                let s = if name == Op::ToFixed {
                    if !(0. ..=100.).contains(&precision) && !precision.is_nan() {
                        return Err(range());
                    }
                    if n.abs() >= 1e21 || !n.is_finite() {
                        exact_js_builtins_core::number_to_string(n)
                    } else {
                        exact_js_builtins_core::fixed(n, precision as usize)
                    }
                } else if x == V::UNDEFINED || precision == 10. {
                    exact_js_builtins_core::number_to_string(n)
                } else {
                    if !(2. ..=36.).contains(&precision) {
                        return Err(range());
                    }
                    exact_js_builtins_core::radix_string(n, precision as u32)
                };
                self.text(s.as_bytes())
            }
            Group::Boolean => {
                let value = self
                    .primitive_value(recv)?
                    .as_bool()
                    .ok_or_else(type_error)?;
                if name == Op::ToString {
                    self.text(if value { b"true" } else { b"false" })
                } else {
                    Ok(V::bool(value))
                }
            }
            Group::Symbol => {
                let value = self.primitive_value(recv)?;
                self.kind(value, K::Symbol)?;
                if name == Op::ToString {
                    self.symbol_string(value)
                } else {
                    Ok(value)
                }
            }
            Group::StaticNumber | Group::Global => {
                let n = if (group, name) == (Group::Global, Op::NewNumber) {
                    let value = self.to_primitive(x, conversions::Hint::Number, host)?;
                    if value.handle_id(K::BigInt).is_some() {
                        self.bigint_to_number(value)?
                    } else {
                        self.to_number(value, host)?
                    }
                } else if group == Group::Global && matches!(name, Op::IsNaN | Op::IsFinite) {
                    self.to_number(x, host)?
                } else {
                    x.as_number().unwrap_or(f64::NAN)
                };
                Ok(match name {
                    Op::IsNaN => {
                        V::bool((group == Group::Global || x.as_number().is_some()) && n.is_nan())
                    }
                    Op::IsFinite => V::bool(n.is_finite()),
                    Op::IsInteger => V::bool(n.fract() == 0.),
                    Op::IsSafeInteger => V::bool(n.fract() == 0. && n.abs() <= 9007199254740991.),
                    Op::ParseInt | Op::ParseFloat => {
                        let input = self.to_string(x, host)?;
                        self.root(input)?;
                        let s = self.describe(input);
                        self.spend(s.len() as u64)?;
                        V::number(if name == Op::ParseInt {
                            exact_js_builtins_core::parse_int(
                                &s,
                                (self.to_number(arg(args, 1), host)?.trunc() % 4294967296.) as i64
                                    as i32,
                            )
                        } else {
                            exact_js_builtins_core::parse_float(&s)
                        })
                    }
                    Op::NewNumber => V::number(if args.is_empty() { 0. } else { n }),
                    Op::NewBoolean => V::bool(self.builtin_truthy(x)),
                    Op::NewString if args.is_empty() => return self.text(b""),
                    Op::NewString if x.handle_id(K::Symbol).is_some() => {
                        return self.symbol_string(x);
                    }
                    Op::NewString => return self.to_string(x, host),
                    _ => return Err(type_error()),
                })
            }
            _ => unreachable!("a family `core_call` sends itself"),
        }
    }
    pub(super) fn to_text(&mut self, v: V) -> Run<V> {
        if self.kind_matches(v, K::Array) {
            self.join_array(v, &[44])
        } else if self.kind_matches(v, K::String) {
            Ok(v)
        } else if v.handle_id(K::BigInt).is_some() {
            self.bigint_string(v, 10)
        } else {
            self.text(self.describe(v).as_bytes())
        }
    }
}

impl Realm {
    fn math_sum_precise(&mut self, input: V, host: &mut dyn Host) -> Run<V> {
        use exact_js_builtins_core::PreciseSum;
        let iterator = self.iterator_record(input, host)?;
        self.root(iterator)?;
        self.scratch_scope(2 * std::mem::size_of::<PreciseSum>(), |r| {
            let mut sum = PreciseSum::default();
            let mut seen = 0u64;
            let start = r.roots.len();
            while let Some(value) = r.iterator_take(iterator, true, host)? {
                let Some(value) = value.as_number() else {
                    return r.iterator_abrupt(iterator, Err(type_error()), host);
                };
                seen += 1;
                if seen >= 1 << 53 {
                    return r.iterator_abrupt(iterator, Err(type_error()), host);
                }
                r.pay_work(PreciseSum::ITEM_WORK)?;
                sum.add(value);
                r.roots.truncate(start);
            }
            r.pay_work(3 * PreciseSum::ITEM_WORK)?;
            Ok(V::number(sum.finish()))
        })
    }
}
