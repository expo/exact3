use super::*;
use core_builtin::{arg, range};
use exact_js_builtins_core::Operation as Op;
use seam::Key;

/// The most names `name_string` keeps in one string generation.
pub(crate) const NAMES: usize = 1024;

/// The 64-bit FNV-1a hash of a name: fixed, so which names share an entry
/// is the same on every target and run.
pub(crate) fn name_hash(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xcbf2_9ce4_8422_2325, |hash, &byte| {
        (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3)
    })
}

/// Sorted by hash. A hit is checked against the bytes of the live string.
#[derive(Default)]
pub(crate) struct Names(Vec<(u64, V)>);

impl Names {
    pub(crate) fn get(&self, hash: u64) -> Option<V> {
        let i = self.0.binary_search_by_key(&hash, |entry| entry.0).ok()?;
        Some(self.0[i].1)
    }
    /// Returns `true` if inserting replaced an existing entry with the same hash.
    pub(crate) fn insert(&mut self, hash: u64, value: V, heap: &Heap) -> bool {
        match self.0.binary_search_by_key(&hash, |entry| entry.0) {
            Ok(i) => {
                self.0[i].1 = value;
                true
            }
            Err(i) if self.0.len() < NAMES => {
                if self.0.len() == self.0.capacity() {
                    let live = heap.live.iter().sum::<usize>();
                    let capacity = (2 * self.0.len()).clamp(4, NAMES).min(live);
                    // Each distinct cached name has its own live string handle.
                    self.0.reserve_exact(capacity - self.0.len());
                }
                self.0.insert(i, (hash, value));
                false
            }
            Err(_) => false,
        }
    }
    #[cfg(test)]
    pub(crate) fn capacity(&self) -> usize {
        self.0.capacity()
    }
    #[cfg(debug_assertions)]
    pub(crate) fn len(&self) -> usize {
        self.0.len()
    }
    pub(crate) fn clear(&mut self) {
        self.0.clear()
    }
}
fn whitespace(u: u16) -> bool {
    matches!(u,9..=13|32|0xa0|0x1680|0x2000..=0x200a|0x2028|0x2029|0x202f|0x205f|0x3000|0xfeff)
}
impl Realm {
    pub(super) fn prepare_units(&mut self, v: V) -> Run<V> {
        let s = self.to_text(v)?;
        self.root(s)?;
        let n = self.str_parts(s)?.1.len as usize;
        self.reserve(n.checked_mul(2).ok_or_else(oom)?)?;
        self.spend(n as u64)?;
        Ok(s)
    }
    pub(super) fn units_of(&mut self, v: V) -> Run<Vec<u16>> {
        let s = self.prepare_units(v)?;
        let (b, idx) = self.str_parts(s)?;
        if idx.offsets.is_empty() {
            Ok(b.iter().copied().map(u16::from).collect())
        } else {
            Ok(idx.units(b, 0).collect())
        }
    }
    pub(super) fn extend_units(&mut self, out: &mut Vec<u16>, s: &[u16]) -> Run<()> {
        let n = out
            .len()
            .checked_add(s.len())
            .and_then(|n| n.checked_mul(2))
            .ok_or_else(oom)?;
        self.reserve(n)?;
        self.spend(s.len() as u64)?;
        out.extend_from_slice(s);
        Ok(())
    }
    /// ECMA-262 §19.2.6 Encode and Decode of `string`. The input and the
    /// output are charged as scratch for as long as both are live.
    pub(super) fn uri_transform(&mut self, string: V, encode: bool, component: bool) -> Run<V> {
        let length = self.state.heap.bytes(string)?.len();
        self.scratch_scope(length.checked_mul(2).ok_or_else(oom)?, |r| {
            let input = r.units_of(string)?;
            let mut out = Vec::new();
            let mut held = 0;
            let accepted =
                exact_js_builtins_core::uri::transform(&input, encode, component, |units| {
                    let bytes = out
                        .len()
                        .checked_add(units.len())
                        .and_then(|n| n.checked_mul(2))
                        .ok_or_else(oom)?;
                    r.scratch_grow(&mut held, bytes)?;
                    r.spend(units.len() as u64)?;
                    out.extend_from_slice(units);
                    Ok::<_, Failure>(())
                })?;
            if !accepted {
                return Err(Failure::Thrown("URIError: malformed URI".into()));
            }
            r.from_units(&out)
        })
    }
    pub(super) fn from_units(&mut self, s: &[u16]) -> Run<V> {
        self.reserve(s.len().checked_mul(3).ok_or_else(oom)?)?;
        self.text(&string::encode(s.iter().copied()))
    }
    fn append_string_value(
        &mut self,
        out: &mut Vec<u16>,
        value: V,
        host: &mut dyn Host,
    ) -> Run<()> {
        let start = self.roots.len();
        let string = self.to_string(value, host)?;
        let units = self.units_of(string)?;
        self.extend_units(out, &units)?;
        self.roots.truncate(start);
        Ok(())
    }
    fn string_raw(&mut self, args: &[V], host: &mut dyn Host) -> Run<V> {
        let template = self.to_object(arg(args, 0))?;
        self.root(template)?;
        let raw = self.get_value(template, Key::Name(b"raw"), host)?;
        let raw = self.to_object(raw)?;
        self.root(raw)?;
        let length = self.array_like_length(raw, host)?;
        let mut output = Vec::new();
        for index in 0..length {
            self.spend(1)?;
            let start = self.roots.len();
            let segment = self.get_value(raw, Key::Word(V::number(index as f64)), host)?;
            self.append_string_value(&mut output, segment, host)?;
            if index + 1 < length {
                let next = usize::try_from(index + 1).ok();
                if let Some(&substitution) = next.and_then(|next| args.get(next)) {
                    self.append_string_value(&mut output, substitution, host)?;
                }
            }
            self.roots.truncate(start);
        }
        self.from_units(&output)
    }
    pub(super) fn string_method(
        &mut self,
        name: Op,
        recv: V,
        args: &[V],
        host: &mut dyn Host,
    ) -> Run<V> {
        let x = arg(args, 0);
        let y = arg(args, 1);
        if let Some(rule) = legacy_strings::html(name) {
            return self.string_html(rule, recv, x, host);
        }
        if name == Op::Substr {
            return self.string_substr(recv, x, y, host);
        }
        let pattern_method = matches!(name, Op::Replace | Op::ReplaceAll | Op::Split);
        if pattern_method {
            if let Some(provider) = self.state.regexp {
                if let Some(value) = provider.string_protocol(self, name, recv, args, host)? {
                    return Ok(value);
                }
            }
        }
        if name == Op::Raw {
            return self.string_raw(args, host);
        }
        if name == Op::Concat {
            if matches!(recv, V::NULL | V::UNDEFINED) {
                return Err(heap::type_error());
            }
            let mut output = Vec::new();
            for value in std::iter::once(recv).chain(args.iter().copied()) {
                self.spend(1)?;
                self.append_string_value(&mut output, value, host)?;
            }
            return self.from_units(&output);
        }
        if matches!(name, Op::FromCharCode | Op::FromCodePoint) {
            self.pay_work(args.len())?;
            let mut units = Vec::new();
            for &v in args {
                let n = self.to_number(v, host)?;
                if name == Op::FromCharCode {
                    units.push((n.trunc() % 65536.) as i32 as u16)
                } else {
                    if !(0. ..=0x10ffff as f64).contains(&n) || n.fract() != 0. {
                        return Err(range());
                    }
                    if n < 65536. {
                        units.push(n as u16)
                    } else {
                        let p = n as u32 - 65536;
                        units.extend([(0xd800 + (p >> 10)) as u16, (0xdc00 + (p & 1023)) as u16])
                    }
                }
            }
            return self.from_units(&units);
        }
        let recv = if pattern_method {
            recv
        } else {
            self.primitive_value(recv)?
        };
        if matches!(name, Op::ToString | Op::ValueOf) {
            self.kind(recv, K::String)?;
            return Ok(recv);
        }
        if recv == V::NULL || recv == V::UNDEFINED {
            return Err(heap::type_error());
        }
        let string = self.to_string(recv, host)?;
        self.root(string)?;
        if name == Op::LocaleCompare && self.intl_selected() {
            return self.locale_primitive(IntlPrimitive::Compare, string, args, host);
        }
        if matches!(name, Op::ToLocaleLowerCase | Op::ToLocaleUpperCase) && self.intl_selected() {
            self.locale_primitive(IntlPrimitive::CaseLocales, string, args, host)?;
        }
        if name == Op::SymbolIterator {
            return self.record(
                K::Iterator,
                &[string, V::int(arrays::ITER_STRING), V::int(0)],
                None,
            );
        }
        let s = self.units_of(string)?;
        let len = s.len();
        // The first argument is an integer for these; the others convert their
        // arguments where the specification does, below.
        let integer_first = matches!(
            name,
            Op::CharAt
                | Op::CharCodeAt
                | Op::CodePointAt
                | Op::Slice
                | Op::Substring
                | Op::Repeat
                | Op::PadStart
                | Op::PadEnd
        );
        let position = if integer_first {
            self.to_integer_or_infinity(x, host)?
        } else {
            0.
        };
        let endpoint = |n: f64, relative: bool| {
            if n < 0. && relative {
                (len as f64 + n).max(0.) as usize
            } else {
                (n as usize).min(len)
            }
        };
        match name {
            Op::CharAt | Op::CharCodeAt | Op::CodePointAt => {
                let u = (position >= 0. || position.is_nan())
                    .then(|| s.get(position as usize))
                    .flatten()
                    .copied();
                if name == Op::CharAt {
                    return self.from_units(u.as_slice());
                }
                let Some(u) = u else {
                    return Ok(if name == Op::CharCodeAt {
                        V::number(f64::NAN)
                    } else {
                        V::UNDEFINED
                    });
                };
                if name == Op::CodePointAt && (0xd800..=0xdbff).contains(&u) {
                    if let Some(&v) = s
                        .get(position as usize + 1)
                        .filter(|v| (0xdc00..=0xdfff).contains(*v))
                    {
                        return Ok(V::number(
                            (0x10000 + (u as u32 - 0xd800) * 1024 + (v as u32 - 0xdc00)) as f64,
                        ));
                    }
                }
                Ok(V::int(u as i32))
            }
            Op::Slice | Op::Substring => {
                let relative = name == Op::Slice;
                let mut a = endpoint(position, relative);
                let mut b = if y == V::UNDEFINED {
                    len
                } else {
                    endpoint(self.to_integer_or_infinity(y, host)?, relative)
                };
                if a > b {
                    if relative {
                        b = a
                    } else {
                        std::mem::swap(&mut a, &mut b)
                    }
                }
                self.from_units(&s[a..b])
            }
            Op::Trim | Op::TrimStart | Op::TrimEnd => {
                let a = if name == Op::TrimEnd {
                    0
                } else {
                    s.iter().position(|&u| !whitespace(u)).unwrap_or(len)
                };
                let b = if name == Op::TrimStart {
                    len
                } else {
                    s.iter().rposition(|&u| !whitespace(u)).map_or(a, |i| i + 1)
                };
                self.from_units(&s[a..b])
            }
            Op::LocaleCompare => {
                let other = self.to_string(x, host)?;
                let other = self.units_of(other)?;
                Ok(V::int(match s.cmp(&other) {
                    std::cmp::Ordering::Less => -1,
                    std::cmp::Ordering::Equal => 0,
                    std::cmp::Ordering::Greater => 1,
                }))
            }
            Op::ToLowerCase | Op::ToUpperCase | Op::ToLocaleLowerCase | Op::ToLocaleUpperCase => {
                // A unit maps to at most three, held as UTF-8 then UTF-16.
                self.reserve(len.checked_mul(10).ok_or_else(oom)?)?;
                self.pay_work(len.checked_mul(3).ok_or_else(oom)?)?;
                let mut out = Vec::with_capacity(len);
                let mut span = String::new();
                let flush = |span: &mut String, out: &mut Vec<u16>| {
                    let text = if matches!(name, Op::ToLowerCase | Op::ToLocaleLowerCase) {
                        span.to_lowercase()
                    } else {
                        span.to_uppercase()
                    };
                    out.extend(text.encode_utf16());
                    span.clear()
                };
                for ch in char::decode_utf16(s) {
                    match ch {
                        Ok(c) => span.push(c),
                        Err(e) => {
                            flush(&mut span, &mut out);
                            out.push(e.unpaired_surrogate())
                        }
                    }
                }
                flush(&mut span, &mut out);
                self.from_units(&out)
            }
            Op::Repeat | Op::PadStart | Op::PadEnd => {
                if name == Op::Repeat && (position < 0. || position == f64::INFINITY) {
                    return Err(range());
                }
                let target = if name == Op::Repeat {
                    len.checked_mul(position as usize).ok_or_else(oom)?
                } else {
                    (position as usize).max(len)
                };
                if name != Op::Repeat && target == len {
                    return Ok(string);
                }
                let fill = if name == Op::Repeat {
                    s.clone()
                } else if y == V::UNDEFINED {
                    vec![32]
                } else {
                    let fill = self.to_string(y, host)?;
                    self.root(fill)?;
                    self.units_of(fill)?
                };
                if fill.is_empty() {
                    return Ok(string);
                }
                self.reserve(target.checked_mul(3).ok_or_else(oom)?)?;
                let mut out = Vec::with_capacity(target);
                if name == Op::PadEnd {
                    out.extend(&s)
                }
                let n = if name == Op::Repeat {
                    target
                } else {
                    target - len
                };
                let mut units = fill.iter().copied().cycle();
                for offset in (0..n).step_by(4096) {
                    let count = (n - offset).min(4096);
                    self.spend(count as u64)?;
                    out.extend(units.by_ref().take(count));
                }
                if name == Op::PadStart {
                    out.extend(&s)
                }
                self.from_units(&out)
            }
            _ => {
                let limit = if name != Op::Split || y == V::UNDEFINED {
                    u32::MAX as usize
                } else {
                    (self.to_number(y, host)?.trunc() % 4294967296.) as i64 as u32 as usize
                };
                if matches!(name, Op::Includes | Op::StartsWith | Op::EndsWith)
                    && self.is_regexp(x, host)?
                {
                    return Err(heap::type_error());
                }
                let needle_value = self.to_string(x, host)?;
                self.root(needle_value)?;
                if name == Op::Split && limit == 0 {
                    return self.record(K::Array, &[], None);
                }
                if name == Op::Split && x == V::UNDEFINED {
                    return self.record(K::Array, &[string], None);
                }
                let needle = self.units_of(needle_value)?;
                let pos = if name == Op::EndsWith && y == V::UNDEFINED
                    || !matches!(
                        name,
                        Op::IndexOf
                            | Op::LastIndexOf
                            | Op::Includes
                            | Op::StartsWith
                            | Op::EndsWith
                    ) {
                    len
                } else if name == Op::LastIndexOf {
                    let n = self.to_number(y, host)?;
                    if n.is_nan() {
                        len
                    } else {
                        endpoint(n.trunc(), false)
                    }
                } else {
                    endpoint(self.to_integer_or_infinity(y, host)?, false)
                };
                if name == Op::StartsWith {
                    return Ok(V::bool(s[pos..].starts_with(&needle)));
                }
                if name == Op::EndsWith {
                    return Ok(V::bool(s[..pos].ends_with(&needle)));
                }
                let m = needle.len();
                let matches = |i: usize| s.get(i..).is_some_and(|tail| tail.starts_with(&needle));
                if matches!(name, Op::LastIndexOf | Op::IndexOf | Op::Includes) {
                    let mut found = None;
                    for off in 0..=len {
                        let i = if name == Op::LastIndexOf {
                            let Some(i) = pos.checked_sub(off) else { break };
                            i
                        } else {
                            let i = off + pos;
                            if i > len {
                                break;
                            }
                            i
                        };
                        self.spend(m.max(1) as u64)?;
                        if matches(i) {
                            found = Some(i);
                            break;
                        }
                    }
                    return Ok(if name == Op::Includes {
                        V::bool(found.is_some())
                    } else {
                        V::number(found.map_or(-1., |i| i as f64))
                    });
                }
                let mut parts = Vec::new();
                let mut out = Vec::new();
                let replacement = if name == Op::Split || self.is_callable(y) {
                    vec![]
                } else {
                    let replacement = self.to_string(y, host)?;
                    self.units_of(replacement)?
                };
                let mut start = 0;
                let mut i = 0;
                while i <= len {
                    self.spend(m.max(1) as u64)?;
                    if !matches(i) || (name == Op::Split && m == 0 && (i == 0 || i == len)) {
                        i += 1;
                        continue;
                    }
                    if name == Op::Split {
                        let val = self.from_units(&s[start..i])?;
                        self.root(val)?;
                        parts.push(val);
                        if parts.len() >= limit {
                            break;
                        }
                    } else {
                        self.extend_units(&mut out, &s[start..i])?;
                        if self.is_callable(y) {
                            let text = self.callback(
                                y,
                                V::UNDEFINED,
                                &[needle_value, V::number(i as f64), string],
                                host,
                            )?;
                            let text = self.to_string(text, host)?;
                            let units = self.units_of(text)?;
                            self.extend_units(&mut out, &units)?;
                        }
                        let mut j = 0;
                        while j < replacement.len() {
                            let sub = if replacement[j] == 36 {
                                match replacement.get(j + 1) {
                                    Some(36) => Some(&[36][..]),
                                    Some(38) => Some(&s[i..i + m]),
                                    Some(96) => Some(&s[..i]),
                                    Some(39) => Some(&s[i + m..]),
                                    _ => None,
                                }
                            } else {
                                None
                            };
                            if let Some(sub) = sub {
                                self.extend_units(&mut out, sub)?;
                                j += 2
                            } else {
                                self.extend_units(&mut out, &replacement[j..j + 1])?;
                                j += 1
                            }
                        }
                    }
                    start = i + m;
                    i += m.max(1);
                    if name == Op::Replace {
                        break;
                    }
                }
                if name == Op::Split {
                    if parts.len() < limit && !(s.is_empty() && m == 0) {
                        let v = self.from_units(&s[start..])?;
                        self.root(v)?;
                        parts.push(v)
                    }
                    self.record(K::Array, &parts, None)
                } else {
                    self.extend_units(&mut out, &s[start..])?;
                    self.from_units(&out)
                }
            }
        }
    }
}

impl Realm {
    /// IsRegExp (ECMA-262 §7.2.6), as far as a program can observe it: an
    /// object whose `@@match` is truthy, or a pattern object without one.
    pub(super) fn is_regexp(&mut self, value: V, host: &mut dyn Host) -> Run<bool> {
        if !value.is_object() {
            return Ok(false);
        }
        if !self
            .state
            .globals
            .get(4)
            .is_some_and(|&r| self.kind_matches(r, K::Object))
        {
            return Ok(false);
        }
        let symbol = self.well_known_symbol(b"match")?;
        let matcher = self.get_value(value, Key::Word(symbol), host)?;
        if matcher != V::UNDEFINED {
            return Ok(self.builtin_truthy(matcher));
        }
        Ok(false)
    }
}
