use super::*;
use core_builtin::arg;
use exact_js_builtins_core::Operation as Op;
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

    fn function_metadata(&mut self, own: V, name: V, length: V) -> Run<()> {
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
            self.reserve(16)?;
            self.state.function_proto = proto;
            self.state.function_ctor = constructor;
        }
        Ok(self.state.function_proto)
    }

    pub(super) fn strict_arguments(&mut self, items: V) -> Run<V> {
        let n = self.array_length(items)?;
        let own = self.empty_object()?;
        self.root(own)?;
        for i in 0..n {
            self.spend(1)?;
            let v = self.element(items, i)?.unwrap_or(V::UNDEFINED);
            self.named(own, i.to_string().as_bytes(), v)?;
        }
        self.named_hidden(own, b"length", V::number(n as f64))?;
        let poison = V::builtin("function", b"throwTypeError").ok_or_else(type_error)?;
        let getter = self.record(K::Getter, &[poison, poison], None)?;
        self.named_flags(own, b"callee", getter, 0)?;
        self.install_array_iterator(own)?;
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
        if name == Op::FunctionPrototype {
            return Ok(V::UNDEFINED);
        }
        if !self.is_callable(recv) {
            return Err(type_error());
        }
        let this = arg(args, 0);
        let suffix = args.get(1..).unwrap_or_default();
        match name {
            Op::Call => self.callback(recv, this, suffix, host),
            Op::Apply => {
                let list = arg(args, 1);
                if list == V::NULL || list == V::UNDEFINED {
                    return self.callback(recv, this, &[], host);
                }
                if !list.is_object() {
                    return Err(type_error());
                }
                let length = self.get_value(list, Key::Name(b"length"), host)?;
                let len = self
                    .numeric(length)
                    .max(0.)
                    .trunc()
                    .min(9_007_199_254_740_991.) as usize;
                let bytes = len.checked_mul(8).ok_or_else(oom)?;
                self.reserve(bytes)?;
                let mut values = Vec::with_capacity(len);
                for i in 0..len {
                    self.spend(1)?;
                    let key = self.text(i.to_string().as_bytes())?;
                    self.root(key)?;
                    let v = self.get_value(list, Key::Word(key), host)?;
                    self.root(v)?;
                    values.push(v);
                }
                self.callback(recv, this, &values, host)
            }
            Op::Bind => {
                let own = self.empty_object()?;
                self.root(own)?;
                let length = self.get_value(recv, Key::Name(b"length"), host)?;
                let length = length.as_number().unwrap_or(0.).trunc();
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

    pub(super) fn call_bound(
        &mut self,
        f: V,
        args: &[V],
        receiver: Option<V>,
        host: &mut dyn Host,
    ) -> Run<V> {
        let target = self.bound_target(f)?;
        let this = receiver.unwrap_or(self.word(f, K::BoundFn, 1)?);
        let all = self.bound_arguments(f, args)?;
        if receiver.is_some() && self.kind_matches(target, K::Class) {
            let ctor = self.constructor(target)?;
            if ctor == V::UNDEFINED {
                return Ok(this);
            }
            return self.callback(ctor, this, &all, host);
        }
        self.callback_with_receiver(target, this, &all, receiver.is_some(), host)
    }
}
