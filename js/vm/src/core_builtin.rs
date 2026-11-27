use super::*;
use heap::type_error;
use seam::Key;
pub(super) fn arg(args: &[V], i: usize) -> V {
    args.get(i).copied().unwrap_or(V::UNDEFINED)
}
pub(super) fn range() -> Failure {
    Failure::Thrown("RangeError".into())
}
impl Realm {
    pub(super) fn object_method(&self, key: Key<'_>) -> Run<Option<V>> {
        let bytes = match key {
            Key::Name(b) => b,
            Key::Word(v) if self.kind_matches(v, K::String) => self.state.heap.bytes(v)?,
            _ => return Ok(None),
        };
        Ok(V::builtin("object", bytes))
    }
    pub(super) fn core_member(&self, obj: V, name: &[u8]) -> Run<Option<V>> {
        let group = if let Some(("global", group)) = obj.native() {
            group
        } else if obj.as_number().is_some() {
            "number"
        } else {
            match obj.reference().map(|(k, _)| k) {
                Some(K::Array) => "array",
                Some(K::String) => "string",
                Some(K::Promise) => "promise",
                Some(K::Map) => "map",
                Some(K::Iterator) => "iterator",
                Some(K::Set) => "set",
                Some(K::WeakMap) => "weakMap",
                Some(K::WeakSet) => "weakSet",
                _ => return Ok(None),
            }
        };
        if matches!(group, "map" | "set") && name == b"size" {
            return Ok(Some(V::number(self.collection_size(obj)? as f64)));
        }
        Ok(exact_js_builtins_core::constant(group, name)
            .map(V::number)
            .or_else(|| V::builtin(group, name)))
    }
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
            if !construct && self.kind_matches(cb, K::Class) {
                return Err(type_error());
            }
            let identity = self.builtin_identity(cb)?.unwrap_or(cb);
            if let Some(method) = identity.native() {
                return self.core_call(method, receiver, args, host);
            }
            if let Some(id) = identity.typed_id() {
                return self.typed()?.call(self, id, receiver, args);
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
    pub(super) fn core_call(
        &mut self,
        (group, name): (&str, &str),
        recv: V,
        args: &[V],
        host: &mut dyn Host,
    ) -> Run<V> {
        let x = arg(args, 0);
        self.spend(args.len() as u64)?;
        match group {
            "function" => self.function_builtin(name, recv, args, host),
            "global" if name == "\0function" => self.initialize_function(args),
            "global" if name == "\0arguments" => self.strict_arguments(x),
            "global" if name == "Function" => Err(Failure::Thrown(
                "EvalError: Dynamic code generation is disabled".into(),
            )),
            "global"
                if matches!(
                    name,
                    "Object"
                        | "Array"
                        | "Map"
                        | "Set"
                        | "WeakMap"
                        | "WeakSet"
                        | "Promise"
                        | "Symbol"
                        | "queueMicrotask"
                ) =>
            {
                match name {
                    "Object" => {
                        if x.is_object() {
                            Ok(x)
                        } else {
                            self.empty_object()
                        }
                    }
                    "Array" if args.len() == 1 && x.as_number().is_some() => {
                        let n = Self::index(x).ok_or_else(range)?;
                        let a = self.record(K::Array, &[], None)?;
                        self.root(a)?;
                        self.resize_array(a, n)?;
                        Ok(a)
                    }
                    "Array" => self.record(K::Array, args, None),
                    "Symbol" => {
                        let desc = if x == V::UNDEFINED {
                            self.text(b"")?
                        } else {
                            self.to_text(x)?
                        };
                        self.root(desc)?;
                        self.record(K::Symbol, &[desc], None)
                    }
                    "queueMicrotask" => {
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
                    "Promise" => self.promise_construct(x, host),
                    _ => self.collection_new(name, x, host),
                }
            }
            "errors" => {
                let obj = recv;
                if !obj.is_object() {
                    return Err(type_error());
                }
                let start = usize::from(name == "AggregateError");
                let mut header = name.as_bytes().to_vec();
                let msg = arg(args, start);
                if msg != V::UNDEFINED {
                    let msg = self.to_text(msg)?;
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
            "Symbol" => {
                let registry = *self.state.globals.get(3).ok_or_else(type_error)?;
                if name == "keyFor" {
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
                    let key = self.to_text(x)?;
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
            "array" | "Array" => self.array_method(name, recv, args, host),
            "string" | "String" => self.string_method(name, recv, args, host),
            "Object" | "object" => self.object_builtin(name, recv, args, host),
            "iterator" => {
                self.kind(recv, K::Iterator)?;
                let (val, _) = self.iterator_step(recv, 0)?;
                self.root(val.unwrap_or(V::UNDEFINED))?;
                let result = self.empty_object()?;
                self.root(result)?;
                self.named(result, b"done", V::bool(val.is_none()))?;
                self.named(result, b"value", val.unwrap_or(V::UNDEFINED))?;
                Ok(result)
            }
            "map" | "set" | "weakMap" | "weakSet" => self.collection_method(name, recv, args, host),
            "Promise" | "promise" => self.promise_builtin(group, name, recv, args, host),
            "JSON" => self.json_builtin(name, args, host),
            "Math" => {
                if name == "random" {
                    self.allow_session_access()?;
                    let v = exact_js_builtins_core::random(
                        &self.state.random,
                        self.state.random_position,
                    );
                    self.state.random_position =
                        self.state.random_position.checked_add(1).ok_or_else(oom)?;
                    return Ok(V::number(v));
                }
                let numbers = args.iter().map(|&v| self.numeric(v)).collect::<Vec<_>>();
                Ok(V::number(
                    exact_js_builtins_core::math(name, &numbers).ok_or_else(type_error)?,
                ))
            }
            "number" => {
                let n = recv.as_number().ok_or_else(type_error)?;
                let precision = if x == V::UNDEFINED {
                    0.
                } else {
                    self.numeric(x).trunc()
                };
                let s = if name == "toFixed" {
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
            "Number" | "global" => {
                let n = if group == "global" {
                    self.numeric(x)
                } else {
                    x.as_number().unwrap_or(f64::NAN)
                };
                Ok(match name {
                    "isNaN" => {
                        V::bool((group == "global" || x.as_number().is_some()) && n.is_nan())
                    }
                    "isFinite" => V::bool(n.is_finite()),
                    "isInteger" => V::bool(n.fract() == 0.),
                    "isSafeInteger" => V::bool(n.fract() == 0. && n.abs() <= 9007199254740991.),
                    "parseInt" | "parseFloat" => {
                        let s = self.describe(x);
                        self.spend(s.len() as u64)?;
                        V::number(if name == "parseInt" {
                            exact_js_builtins_core::parse_int(
                                &s,
                                (self.numeric(arg(args, 1)).trunc() % 4294967296.) as i64 as i32,
                            )
                        } else {
                            exact_js_builtins_core::parse_float(&s)
                        })
                    }
                    "Number" => V::number(if args.is_empty() { 0. } else { n }),
                    "String" if args.is_empty() => return self.text(b""),
                    "String" => return self.to_text(x),
                    _ => return Err(type_error()),
                })
            }
            _ => Err(type_error()),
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
