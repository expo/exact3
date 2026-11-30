use super::*;
use exact_js_builtins_core::Operation;

/// Optional regular-expression implementation. The realm supplies object,
/// string and budget operations, and retains the compiled bytes in its heap.
pub trait RegExpProvider: Sync {
    fn has_unicode_properties(&self) -> bool;
    fn literal(&self, realm: &mut Realm, pattern: V, flags: V) -> Run<V>;
    fn call(
        &self,
        realm: &mut Realm,
        operation: Operation,
        receiver: V,
        arguments: &[V],
        construct: bool,
        host: &mut dyn Host,
    ) -> Run<V>;
    fn string_protocol(
        &self,
        realm: &mut Realm,
        operation: Operation,
        receiver: V,
        arguments: &[V],
        host: &mut dyn Host,
    ) -> Run<Option<V>>;
}

pub(super) fn unlinked() -> Refusal {
    Refusal::new("builtin.unlinked", "RegExp")
}

#[cold]
#[inline(never)]
pub(super) fn admit(
    units: u32,
    provider: Option<&'static dyn RegExpProvider>,
) -> Result<(), Refusal> {
    let provider = provider.ok_or_else(unlinked)?;
    if units & BuiltinUnit::RegExpProperties as u32 != 0 && !provider.has_unicode_properties() {
        return Err(Refusal::new("builtin.unlinked", "RegExpProperties"));
    }
    Ok(())
}

impl Realm {
    pub fn with_regexp(mut self, provider: &'static dyn RegExpProvider) -> Self {
        self.state.regexp = Some(provider);
        self
    }

    pub(super) fn regexp(&self) -> Run<&'static dyn RegExpProvider> {
        self.state.regexp.ok_or_else(|| unlinked().into())
    }
}

use heap::type_error;
use seam::Key;

pub(super) const PATTERN_SYMBOLS: [&[u8]; 5] =
    [b"match", b"matchAll", b"replace", b"search", b"split"];

impl Realm {
    #[cold]
    #[inline(never)]
    pub fn regexp_global(&mut self) -> Run<(V, V)> {
        self.regexp()?;
        let native = V::builtin("regexp", b"RegExp").ok_or_else(type_error)?;
        let key = u32::from(native.core_id().unwrap());
        let proto_key = (1 << 17) | key;
        if let Some(&constructor) = self.state.intrinsics.get(&key) {
            let prototype = self
                .state
                .intrinsics
                .get(&proto_key)
                .copied()
                .ok_or_else(type_error)?;
            return Ok((constructor, prototype));
        }
        self.standard_prototype()?;
        let prototype = self.empty_object()?;
        self.root(prototype)?;
        let constructor = self.builtin_function(native, b"RegExp", 2)?;
        self.root(constructor)?;
        self.named_flags(constructor, b"prototype", prototype, 0)?;
        self.named_hidden(prototype, b"constructor", constructor)?;
        for (name, length) in [(b"exec".as_slice(), 1), (b"test", 1), (b"toString", 0)] {
            let method = self.regexp_method(name, length)?;
            self.named_hidden(prototype, name, method)?;
        }
        for name in [
            b"source".as_slice(),
            b"flags",
            b"global",
            b"ignoreCase",
            b"multiline",
            b"dotAll",
            b"unicode",
            b"unicodeSets",
            b"sticky",
            b"hasIndices",
        ] {
            let mut display = b"get ".to_vec();
            display.extend(name);
            let native = V::builtin("regexp", name).ok_or_else(type_error)?;
            let method = self.builtin_function(native, &display, 0)?;
            let getter = self.record(K::Getter, &[method, V::UNDEFINED], None)?;
            self.named_flags(prototype, name, getter, 4)?;
        }
        let symbol = self.well_known_symbol(b"species")?;
        let native = V::builtin("regexp", b"[Symbol.species]").ok_or_else(type_error)?;
        let method = self.builtin_function(native, b"get [Symbol.species]", 0)?;
        let getter = self.record(K::Getter, &[method, V::UNDEFINED], None)?;
        self.root(getter)?;
        self.store_property(constructor, symbol, getter)?;
        let own = self.own_object(constructor)?;
        let (slot, _) = self
            .property(own, Key::Word(symbol))?
            .ok_or_else(type_error)?;
        self.set_flags(own, slot, 4)?;
        for (symbol, length) in PATTERN_SYMBOLS.into_iter().zip([1, 1, 2, 1, 2]) {
            let mut display = b"[Symbol.".to_vec();
            display.extend(symbol);
            display.push(b']');
            let method = self.regexp_method(&display, length)?;
            self.symbol_member(prototype, symbol, method, 5)?;
        }
        self.remember_intrinsic(proto_key, prototype)?;
        self.remember_intrinsic(key, constructor)?;
        Ok((constructor, prototype))
    }

    fn regexp_method(&mut self, name: &[u8], length: i32) -> Run<V> {
        let identity = V::builtin("regexp", name).ok_or_else(type_error)?;
        self.builtin_function(identity, name, length)
    }

    #[cold]
    #[inline(never)]
    pub(super) fn regexp_literal(&mut self, pattern: &[u8], flags: &[u8]) -> Run<V> {
        let pattern = self.text(pattern)?;
        self.root(pattern)?;
        let flags = self.text(flags)?;
        self.root(flags)?;
        self.regexp()?.literal(self, pattern, flags)
    }

    pub fn regexp_new(&mut self, source: V, flags: u8, code: Vec<u8>) -> Run<V> {
        self.root(source)?;
        let (_, prototype) = self.regexp_global()?;
        let object = self.empty_object()?;
        self.root(object)?;
        self.mark_proto(prototype)?;
        self.set_direct_proto(object, prototype)?;
        self.named_flags(object, b"lastIndex", V::int(0), 1)?;
        let bag = self.private_bag(object)?;
        let code = self.buffer(code.into(), false)?;
        self.root(code)?;
        self.named(bag, b"regexpCode", code)?;
        self.named(bag, b"regexpSource", source)?;
        self.named(bag, b"regexpFlags", V::int(flags.into()))?;
        Ok(object)
    }

    pub fn regexp_record(&mut self, object: V) -> Run<Option<(V, u8, HostBuffer)>> {
        let Some((kind, id)) = object.reference() else {
            return Ok(None);
        };
        if self.state.heap.entry_for(id, kind).is_none() {
            return Err(type_error());
        }
        let Some(&bag) = self.state.private.get(&id) else {
            return Ok(None);
        };
        let field = |r: &mut Self, key: &[u8]| {
            r.property(bag, Key::Name(key))
                .map(|value| value.map(|(_, v)| v))
        };
        let Some(code) = field(self, b"regexpCode")? else {
            return Ok(None);
        };
        let source = field(self, b"regexpSource")?.ok_or_else(type_error)?;
        self.kind(source, K::String)?;
        let flags = field(self, b"regexpFlags")?
            .and_then(Self::index)
            .and_then(|n| u8::try_from(n).ok())
            .ok_or_else(type_error)?;
        self.kind(code, K::ArrayBuffer)?;
        let code_id = code.handle_id(K::ArrayBuffer).ok_or_else(type_error)?;
        let entry = self.state.heap.get(code)?;
        if entry.detached() || entry.host_backing() {
            return Err(type_error());
        }
        let backing = self
            .state
            .heap
            .shared_arc(code_id)
            .ok_or_else(type_error)?
            .clone();
        Ok(Some((source, flags, backing)))
    }

    // Scratch is charged until the caller has dropped its transient storage.
    // Nested calls keep the outer charge and the usual explicit root scope.
    pub fn regexp_scope<T>(&mut self, f: impl FnOnce(&mut Self, usize) -> Run<T>) -> Run<T> {
        let base = self.scratch;
        let roots = self.roots.len();
        let result = f(self, base);
        self.scratch = base;
        self.sync_aux_charge();
        self.roots.truncate(roots);
        result
    }

    pub fn regexp_memory(&mut self, bytes: usize) -> Run<()> {
        if let Some(growth) = bytes.checked_sub(self.scratch).filter(|&n| n != 0) {
            self.reserve(growth)?;
        }
        self.scratch = bytes;
        self.sync_aux_charge();
        Ok(())
    }

    pub fn regexp_to_string(&mut self, value: V, host: &mut dyn Host) -> Run<V> {
        self.to_string(value, host)
    }

    pub fn regexp_units(&mut self, value: V) -> Run<Vec<u16>> {
        self.units_of(value)
    }

    pub fn regexp_string(&mut self, units: &[u16]) -> Run<V> {
        self.from_units(units)
    }

    pub fn regexp_symbol(&mut self, name: &[u8]) -> Run<V> {
        self.well_known_symbol(name)
    }

    pub fn regexp_is_callable(&self, value: V) -> bool {
        self.is_callable(value)
    }

    pub fn regexp_is_object(&self, value: V) -> bool {
        value.is_object()
    }

    pub fn regexp_get(&mut self, value: V, key: &[u8], host: &mut dyn Host) -> Run<V> {
        self.get_value(value, Key::Name(key), host)
    }

    pub fn regexp_get_symbol(&mut self, value: V, name: &[u8], host: &mut dyn Host) -> Run<V> {
        self.root(value)?;
        let key = self.well_known_symbol(name)?;
        self.get_value(value, Key::Word(key), host)
    }

    pub fn regexp_set(&mut self, value: V, name: &[u8], next: V, host: &mut dyn Host) -> Run<()> {
        let key = self.text(name)?;
        self.root(key)?;
        self.assign_property(value, key, next, host)
    }

    pub fn regexp_call(&mut self, function: V, this: V, args: &[V], host: &mut dyn Host) -> Run<V> {
        self.callback(function, this, args, host)
    }

    pub fn regexp_array(&mut self, values: &[V]) -> Run<V> {
        self.record(K::Array, values, None)
    }

    pub fn regexp_scratch_charge(&self) -> usize {
        self.scratch
    }

    pub fn regexp_data(&mut self, object: V, name: &[u8], value: V) -> Run<()> {
        self.named(object, name, value)
    }
}

impl Realm {
    pub(super) fn install_regexp_string_methods(&mut self, prototype: V) -> Run<()> {
        for name in [b"match".as_slice(), b"matchAll", b"search"] {
            let method = self.regexp_method(name, 1)?;
            self.named_hidden(prototype, name, method)?;
        }
        Ok(())
    }

    pub fn regexp_construct(&mut self, ctor: V, args: &[V], host: &mut dyn Host) -> Run<V> {
        self.construct(ctor, ctor, args, host)
    }

    pub fn regexp_same(&mut self, a: V, b: V) -> Run<bool> {
        self.same_value(a, b)
    }

    pub fn regexp_len(&self, text: V) -> Run<usize> {
        Ok(self.str_parts(text)?.1.len as usize)
    }

    /// Shares immutable ASCII backing through one matcher invocation.
    pub fn with_regexp_ascii<T>(
        &mut self,
        text: V,
        run: impl FnOnce(&mut Self, usize, Option<&[u8]>) -> Run<T>,
    ) -> Run<T> {
        let (_, utf16) = self.str_parts(text)?;
        let len = utf16.len as usize;
        let backing = if len > heap::CLASSES[heap::CLASSES.len() - 1]
            && utf16.offsets.is_empty()
            && !self.seeded(crate::counts::Seed::MatcherText)
        {
            text.handle_id(K::String).and_then(|id| {
                if let Some(b) = self.state.heap.shared_arc(id) {
                    Some((Some(b.clone()), None))
                } else {
                    self.state
                        .heap
                        .plan_text_str(id)
                        .map(|s| (None, Some(s.clone())))
                }
            })
        } else {
            None
        };
        let ascii = match &backing {
            Some((Some(bytes), None)) => Some(bytes.as_ref()),
            Some((None, Some(text))) => Some(text.as_bytes()),
            _ => None,
        };
        run(self, len, ascii)
    }

    pub fn regexp_unit_at(&self, text: V, index: usize) -> Option<u16> {
        let (bytes, utf16) = self.str_parts(text).ok()?;
        if utf16.offsets.is_empty() {
            bytes.get(index).copied().map(u16::from)
        } else {
            utf16.units(bytes, index.try_into().ok()?).next()
        }
    }

    pub fn regexp_slice(&mut self, text: V, start: usize, end: usize) -> Run<V> {
        let n = end.saturating_sub(start);
        self.spend(n as u64)?;
        self.reserve(n.checked_mul(3).ok_or_else(oom)?)?;
        let (bytes, utf16) = self.str_parts(text)?;
        let out = string::encode(utf16.units(bytes, start as u32).take(n));
        self.text(&out)
    }

    pub fn regexp_append_text(
        &mut self,
        dest: &mut Vec<u16>,
        value: V,
        start: usize,
        end: usize,
        base: usize,
    ) -> Run<()> {
        let n = end.saturating_sub(start);
        self.spend(n as u64)?;
        let len = dest.len().checked_add(n).ok_or_else(oom)?;
        // Growth and charges follow the requested length, never
        // `Vec::capacity`: the next power of two, at least 4.
        let requested = |len: usize| {
            if len == 0 {
                0
            } else {
                len.next_power_of_two().max(4)
            }
        };
        let old = requested(dest.len());
        if requested(len) > old {
            let capacity = requested(len);
            let bytes = capacity
                .saturating_add(old)
                .checked_mul(2)
                .ok_or_else(oom)?;
            self.regexp_memory(base.checked_add(bytes).ok_or_else(oom)?)?;
            dest.try_reserve_exact(capacity - dest.len())
                .map_err(|_| oom())?;
            self.regexp_memory(base.checked_add(capacity * 2).ok_or_else(oom)?)?;
        }
        let (bytes, utf16) = self.str_parts(value)?;
        dest.extend(utf16.units(bytes, start as u32).take(n));
        Ok(())
    }

    pub fn regexp_iterator(&mut self, matcher: V, input: V, flags: u8) -> Run<V> {
        const KEY: u32 = (1 << 18) | (1 << 17);
        self.root(matcher)?;
        self.root(input)?;
        let proto = if let Some(&p) = self.state.intrinsics.get(&KEY) {
            p
        } else {
            self.standard_prototype()?;
            // %RegExpStringIteratorPrototype% inherits [Symbol.iterator] from
            // %IteratorPrototype% (ECMA-262 §22.2.9.2).
            let parent = self.iterator_prototype(false)?;
            let p = self.empty_object()?;
            self.root(p)?;
            self.set_direct_proto(p, parent)?;
            let next = self.regexp_method(b"next", 0)?;
            self.named_hidden(p, b"next", next)?;
            let tag = self.text(b"RegExp String Iterator")?;
            self.symbol_member(p, b"toStringTag", tag, 4)?;
            self.remember_intrinsic(KEY, p)?;
            p
        };
        let iterator = self.instance(proto)?;
        self.root(iterator)?;
        let bag = self.private_bag(iterator)?;
        self.named(bag, b"regexpIteratorMatcher", matcher)?;
        self.named(bag, b"regexpIteratorInput", input)?;
        self.named(bag, b"regexpIteratorFlags", V::int(flags.into()))?;
        Ok(iterator)
    }

    pub fn regexp_iterator_record(&mut self, iterator: V) -> Run<(V, V, V, u8)> {
        let (_, id) = iterator.reference().ok_or_else(type_error)?;
        let bag = self
            .state
            .private
            .get(&id)
            .copied()
            .ok_or_else(type_error)?;
        let field = |r: &mut Self, key: &[u8]| {
            r.property(bag, Key::Name(key))?
                .map(|(_, v)| v)
                .ok_or_else(type_error)
        };
        let matcher = field(self, b"regexpIteratorMatcher")?;
        let input = field(self, b"regexpIteratorInput")?;
        let flags = Self::index(field(self, b"regexpIteratorFlags")?)
            .and_then(|n| u8::try_from(n).ok())
            .ok_or_else(type_error)?;
        Ok((bag, matcher, input, flags))
    }

    pub fn regexp_iterator_result(&mut self, result: V, done: bool) -> Run<V> {
        self.iterator_result(result, done)
    }

    pub fn regexp_null_object(&mut self) -> Run<V> {
        let object = self.empty_object()?;
        self.root(object)?;
        self.set_direct_proto(object, V::NULL)?;
        Ok(object)
    }

    pub fn regexp_store_key(&mut self, object: V, key: V, value: V) -> Run<()> {
        self.store_property(object, key, value)
    }
}

impl Realm {
    pub fn regexp_check_constructor(&mut self, constructor: V) -> Run<()> {
        self.require_constructor(constructor)
    }

    pub fn regexp_get_key(&mut self, value: V, key: V, host: &mut dyn Host) -> Run<V> {
        self.get_value(value, Key::Word(key), host)
    }
}
