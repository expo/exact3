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
        if self.callback_depth >= 32 {
            return Err(Failure::Thrown("RangeError: builtin callback depth".into()));
        }
        let base = self.roots.len();
        self.root(cb)?;
        self.root(receiver)?;
        for &v in args {
            self.root(v)?
        }
        self.callback_depth += 1;
        let res = (|| {
            if self.kind_matches(cb, K::BoundFn) {
                return self.call_bound(cb, args, construct.then_some(receiver), host);
            }
            if self.kind_matches(cb, K::Class) {
                let ctor = self.word(cb, K::Class, 0)?;
                let method = ctor
                    .core_operation()
                    .filter(|(group, _)| *group == Group::Errors)
                    .ok_or_else(type_error)?;
                let object = self.instance(self.word(cb, K::Class, 2)?)?;
                self.root(object)?;
                return self.core_call(method, object, args, host);
            }
            let identity = self.builtin_identity(cb)?.unwrap_or(cb);
            if let Some(method) = identity.core_operation() {
                return self.call_core(method, receiver, args, construct, host);
            }
            if let Some(id) = identity.typed_id() {
                let typed = self.typed()?;
                if typed.is_constructor(id) != construct {
                    return Err(type_error());
                }
                return typed.call(self, id, receiver, args, host);
            }
            if self.kind_matches(cb, K::NativeFn) {
                return self.call_resolver(cb, arg(args, 0), host);
            }
            let f = self.function(cb)?;
            let mut argv = vec![receiver];
            argv.extend_from_slice(args);
            self.run(f, cb, &argv, host)
        })();
        self.callback_depth -= 1;
        self.roots.truncate(base);
        res
    }
    pub(super) fn call_core(
        &mut self,
        method: (Group, Op),
        receiver: V,
        args: &[V],
        construct: bool,
        host: &mut dyn Host,
    ) -> Run<V> {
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
    pub(super) fn core_call(
        &mut self,
        (group, name): (Group, Op),
        recv: V,
        args: &[V],
        host: &mut dyn Host,
    ) -> Run<V> {
        let x = arg(args, 0);
        self.spend(args.len() as u64)?;
        match group {
            Group::Function => self.function_builtin(name, recv, args, host),
            Group::Global if name == Op::InitializeFunction => self.initialize_function(args),
            Group::Global if name == Op::StrictArguments => self.strict_arguments(x),
            Group::Global
                if matches!(
                    name,
                    Op::ClassDefinition
                        | Op::ClassMethod
                        | Op::ClassInitializer
                        | Op::InitializeInstance
                        | Op::PublicField
                        | Op::PrivateName
                        | Op::PrivateField
                        | Op::PrivateGet
                        | Op::PrivateSet
                        | Op::PrivateHas
                        | Op::Construct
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
            Group::Global if name == Op::IteratorRecord => self.iterator_record(x, host),
            Group::Global if name == Op::IteratorNextValue => {
                self.iterator_next_value(x, arg(args, 1) == V::bool(true), host)
            }
            Group::Global if name == Op::IteratorClose => self.close_iterator_record(x, host),
            Group::Global if name == Op::DelegateNext => {
                self.delegate_next(x, arg(args, 1), arg(args, 2), host)
            }
            Group::Global
                if matches!(
                    name,
                    Op::AppendIterable
                        | Op::CallArray
                        | Op::ConstructArray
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
            Group::Generator => self.generator_method(name, recv, x, host),
            Group::AsyncGenerator => self.async_generator_method(name, recv, x, host),
            Group::Global if name == Op::InitializeAccessor => self.initialize_accessor(args, host),
            Group::Global if name == Op::InitializeMethod => self.initialize_method(args, host),
            Group::Global if name == Op::ConvertPropertyKey && x.as_number().is_some() => Ok(x),
            Group::Global if name == Op::ConvertPropertyKey => self.to_property_key(x, host),
            Group::Global if name == Op::EnumerateProperties => self.enumeration(x),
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
                let mut header = name.name().as_bytes().to_vec();
                let msg = arg(args, start);
                if msg != V::UNDEFINED {
                    let msg = self.to_string(msg, host)?;
                    self.named_hidden(obj, b"message", msg)?;
                    header.extend(b": ");
                    header.extend(self.state.heap.bytes(msg)?);
                }
                let options = arg(args, start + 1);
                if options.is_object() && self.lookup(options, Key::Name(b"cause"))?.is_some() {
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
                let stack = self.stack_text(&header)?;
                self.named_hidden(obj, b"stack", stack)?;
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
            Group::Array | Group::StaticArray => self.array_method(name, recv, args, host),
            Group::String | Group::StaticString => self.string_method(name, recv, args, host),
            Group::StaticObject | Group::Object => self.object_builtin(name, recv, args, host),
            Group::Iterator => {
                self.kind(recv, K::Iterator)?;
                let val = if self.word(recv, K::Iterator, 1)? == V::int(3) {
                    self.array_iterator_next(recv, host)?
                } else {
                    self.iterator_step(recv, 0)?.0
                };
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
            Group::StaticPromise | Group::Promise => {
                self.promise_builtin(group, name, recv, args, host)
            }
            Group::JSON => self.json_builtin(name, args, host),
            Group::Math => {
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
                let n = if group == Group::Global
                    && matches!(name, Op::IsNaN | Op::IsFinite | Op::NewNumber)
                {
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
        }
    }
    pub(super) fn to_text(&mut self, v: V) -> Run<V> {
        if self.kind_matches(v, K::Array) {
            self.join_array(v, &[44])
        } else if self.kind_matches(v, K::String) {
            Ok(v)
        } else {
            self.text(self.describe(v).as_bytes())
        }
    }
}
