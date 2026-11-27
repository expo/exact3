//! JSON strings are decoded as UTF-16, including isolated surrogate escapes.
use super::*;
use core_builtin::arg;
use heap::type_error;
use seam::Key;
fn syntax() -> Failure {
    Failure::Thrown("SyntaxError: invalid JSON".into())
}
struct Parser<'a> {
    s: Input<'a>,
    i: usize,
}
enum Input<'a> {
    Bytes(&'a [u8]),
    Units(&'a [u16]),
}
impl Input<'_> {
    fn get(&self, i: usize) -> Option<u16> {
        match self {
            Self::Bytes(bytes) => bytes.get(i).copied().map(u16::from),
            Self::Units(units) => units.get(i).copied(),
        }
    }

    fn len(&self) -> usize {
        match self {
            Self::Bytes(bytes) => bytes.len(),
            Self::Units(units) => units.len(),
        }
    }
}

fn quoted_run(bytes: &[u8]) -> usize {
    bytes
        .iter()
        .position(|&byte| matches!(byte, 0..=31 | b'"' | b'\\'))
        .unwrap_or(bytes.len())
}

impl Parser<'_> {
    fn parse(mut self, r: &mut Realm) -> Run<V> {
        let v = self.value(r, 0)?;
        self.space();
        if self.i != self.s.len() {
            return Err(syntax());
        }
        Ok(v)
    }
    fn take(&mut self) -> Run<u16> {
        let c = self.s.get(self.i).ok_or_else(syntax)?;
        self.i += 1;
        Ok(c)
    }
    fn eat(&mut self, c: u8) -> bool {
        if self.s.get(self.i) == Some(u16::from(c)) {
            self.i += 1;
            true
        } else {
            false
        }
    }
    fn space(&mut self) {
        while matches!(self.s.get(self.i), Some(9 | 10 | 13 | 32)) {
            self.i += 1
        }
    }
    fn string(&mut self, r: &mut Realm) -> Run<V> {
        if let Input::Bytes(bytes) = self.s {
            let bytes = &bytes[self.i..];
            let len = quoted_run(bytes);
            if bytes.get(len) == Some(&b'"') {
                self.i += len + 1;
                return r.text(&bytes[..len]);
            }
        }
        let mut out = Vec::new();
        loop {
            let c = self.take()?;
            if c == 34 {
                break;
            }
            if c < 32 {
                return Err(syntax());
            }
            let c = if c == 92 {
                match self.take()? {
                    c @ (34 | 47 | 92) => c,
                    98 => 8,
                    102 => 12,
                    110 => 10,
                    114 => 13,
                    116 => 9,
                    117 => {
                        let mut n = 0;
                        for _ in 0..4 {
                            let digit = char::from_u32(self.take()? as u32)
                                .and_then(|c| c.to_digit(16))
                                .ok_or_else(syntax)?;
                            n = (n << 4) | digit
                        }
                        n as u16
                    }
                    _ => return Err(syntax()),
                }
            } else {
                c
            };
            out.push(c)
        }
        r.text(&string::encode(out.into_iter()))
    }
    fn value(&mut self, r: &mut Realm, d: usize) -> Run<V> {
        if d > 64 {
            return Err(Failure::Thrown("RangeError: JSON depth".into()));
        }
        self.space();
        let c = self.take()?;
        match c {
            34 => self.string(r),
            123 | 91 => {
                let object = c == 123;
                let end = if object { b'}' } else { b']' };
                let v = if object {
                    r.empty_object()?
                } else {
                    r.record(K::Array, &[], None)?
                };
                r.root(v)?;
                self.space();
                if self.eat(end) {
                    return Ok(v);
                }
                loop {
                    let base = r.roots.len();
                    let key = if object {
                        if !self.eat(b'"') {
                            return Err(syntax());
                        }
                        let k = self.string(r)?;
                        r.root(k)?;
                        self.space();
                        if !self.eat(b':') {
                            return Err(syntax());
                        }
                        k
                    } else {
                        V::UNDEFINED
                    };
                    let value = self.value(r, d + 1)?;
                    r.root(value)?;
                    if object {
                        r.store_property(v, key, value)?
                    } else {
                        r.push(v, value)?
                    }
                    r.roots.truncate(base);
                    self.space();
                    if self.eat(end) {
                        break;
                    }
                    if !self.eat(b',') {
                        return Err(syntax());
                    }
                    self.space();
                }
                Ok(v)
            }
            116 | 102 | 110 => {
                let (tail, v) = match c {
                    116 => ("rue", V::bool(true)),
                    102 => ("alse", V::bool(false)),
                    _ => ("ull", V::NULL),
                };
                for u in tail.encode_utf16() {
                    if self.take()? != u {
                        return Err(syntax());
                    }
                }
                Ok(v)
            }
            45 | 48..=57 => {
                let start = self.i - 1;
                self.i = start;
                self.eat(b'-');
                if !self.eat(b'0') {
                    self.digits()?
                }
                if self.eat(b'.') {
                    self.digits()?
                }
                if self.eat(b'e') || self.eat(b'E') {
                    if !self.eat(b'+') {
                        self.eat(b'-');
                    }
                    self.digits()?
                }
                let number = match self.s {
                    Input::Bytes(bytes) => std::str::from_utf8(&bytes[start..self.i])
                        .map_err(|_| syntax())?
                        .parse(),
                    Input::Units(units) => String::from_utf16(&units[start..self.i])
                        .map_err(|_| syntax())?
                        .parse(),
                };
                Ok(V::number(number.map_err(|_| syntax())?))
            }
            _ => Err(syntax()),
        }
    }
    fn digits(&mut self) -> Run<()> {
        let start = self.i;
        while matches!(self.s.get(self.i), Some(48..=57)) {
            self.i += 1
        }
        if self.i == start {
            Err(syntax())
        } else {
            Ok(())
        }
    }
}
impl Realm {
    fn revive(&mut self, parent: V, key: V, f: V, host: &mut dyn Host, depth: u32) -> Run<V> {
        if depth > 64 {
            return Err(Failure::Thrown("RangeError".into()));
        }
        let v = self.lookup(parent, Key::Word(key))?.unwrap_or(V::UNDEFINED);
        if matches!(v.reference(), Some((K::Array | K::Object, _))) {
            self.root(v)?;
            for k in self.own_keys(v, false)? {
                let child = self.revive(v, k, f, host, depth + 1)?;
                self.root(child)?;
                if self.kind_matches(v, K::Array) {
                    let i = self.numeric(k) as usize;
                    self.array_set(
                        v,
                        i,
                        if child == V::UNDEFINED {
                            V::HOLE
                        } else {
                            child
                        },
                    )?
                } else if child != V::UNDEFINED {
                    self.store_property(v, k, child)?
                } else if let Some((i, _)) = self.property(v, Key::Word(k))? {
                    self.delete_slot(v, i)?;
                }
            }
        }
        self.callback(f, parent, &[key, v], host)
    }
    pub(super) fn json_builtin(&mut self, name: &str, args: &[V], host: &mut dyn Host) -> Run<V> {
        let input = arg(args, 0);
        let callback = arg(args, 1);
        if name == "parse" {
            let text = self.to_text(input)?;
            self.root(text)?;
            self.spend(self.state.heap.bytes(text)?.len() as u64)?;
            let text = self.prepare_units(text)?;
            let (bytes, index) = self.str_parts(text)?;
            let v = if index.offsets.is_empty() {
                let bytes = bytes.to_vec();
                Parser {
                    s: Input::Bytes(&bytes),
                    i: 0,
                }
                .parse(self)?
            } else {
                let units: Vec<_> = index.units(bytes, 0).collect();
                Parser {
                    s: Input::Units(&units),
                    i: 0,
                }
                .parse(self)?
            };
            if !self.is_callable(callback) {
                return Ok(v);
            }
            self.root(v)?;
            let wrapper = self.empty_object()?;
            self.root(wrapper)?;
            let key = self.text(b"")?;
            self.root(key)?;
            self.store_property(wrapper, key, v)?;
            return self.revive(wrapper, key, callback, host, 0);
        }
        let gap = arg(args, 2);
        let indent = if let Some(n) = gap.as_number() {
            vec![32; (n as usize).min(10)]
        } else if self.kind_matches(gap, K::String) {
            self.str_parts(gap)?
                .1
                .units(self.state.heap.bytes(gap)?, 0)
                .take(10)
                .collect()
        } else {
            vec![]
        };
        let mut keys = None;
        if self.kind_matches(callback, K::Array) {
            let mut list = Vec::new();
            for i in 0..self.array_length(callback)? {
                self.spend(1)?;
                let v = self.array_element(callback, i)?;
                if v.as_number().is_some() || self.kind_matches(v, K::String) {
                    let k = self.to_text(v)?;
                    self.root(k)?;
                    self.spend(list.len() as u64)?;
                    if !list.iter().any(|&v| self.equal(k, v)) {
                        list.push(k)
                    }
                }
            }
            keys = Some(list)
        }
        let mut w = Writer {
            out: Vec::new(),
            ancestors: Vec::new(),
            indent,
            replacer: callback,
            keys,
            #[cfg(test)]
            spans: 0,
        };
        let wrapper = self.empty_object()?;
        self.root(wrapper)?;
        let key = self.text(b"")?;
        self.root(key)?;
        self.store_property(wrapper, key, input)?;
        if !w.value(self, wrapper, key, input, host)? {
            return Ok(V::UNDEFINED);
        }
        let bytes = if w.out.iter().all(|&unit| unit < 128) {
            w.out.into_iter().map(|unit| unit as u8).collect()
        } else {
            string::encode(w.out.into_iter())
        };
        self.text(&bytes)
    }
}
struct Writer {
    out: Vec<u16>,
    ancestors: Vec<V>,
    indent: Vec<u16>,
    replacer: V,
    keys: Option<Vec<V>>,
    #[cfg(test)]
    spans: usize,
}
impl Writer {
    fn append(&mut self, r: &mut Realm, s: &[u16]) -> Run<()> {
        r.extend_units(&mut self.out, s)
    }
    fn ascii(&mut self, r: &mut Realm, s: &str) -> Run<()> {
        debug_assert!(s.is_ascii());
        self.reserve_ascii(r, s.len())?;
        self.out.extend(s.bytes().map(u16::from));
        Ok(())
    }

    fn reserve_ascii(&self, r: &mut Realm, n: usize) -> Run<()> {
        let bytes = self
            .out
            .len()
            .checked_add(n)
            .and_then(|size| size.checked_mul(2))
            .ok_or_else(heap::oom)?;
        r.reserve(bytes)?;
        r.spend(n as u64)
    }

    fn quote(&mut self, r: &mut Realm, v: V) -> Run<()> {
        if r.str_parts(v)?.1.offsets.is_empty() {
            let v = r.prepare_units(v)?;
            self.ascii(r, "\"")?;
            self.quote_ascii(r, v)?;
            self.ascii(r, "\"")
        } else {
            let units = r.units_of(v)?;
            self.quote_units(r, units)
        }
    }

    fn quote_ascii(&mut self, r: &mut Realm, v: V) -> Run<()> {
        let n = r.str_parts(v)?.0.len();
        let mut at = 0;
        while at < n {
            // Stop before the next reserve that can collect. Take that step
            // alone so GC and its fuel occur at the same output position.
            let ceiling = r
                .state
                .limits
                .heap_bytes
                .min(usize::try_from(r.state.threshold).unwrap_or(usize::MAX));
            let room = (ceiling.saturating_sub(r.charged()) / 2).saturating_sub(self.out.len());
            let end = at + (n - at).min(room.clamp(1, 4096));
            let bytes = &r.str_parts(v)?.0[at..end];
            let run = quoted_run(bytes);
            if run == 0 {
                self.quote_char(r, char::from(bytes[0]))?;
                at += 1;
            } else {
                self.reserve_ascii(r, run)?;
                #[cfg(test)]
                {
                    self.spans += 1;
                }
                let bytes = &r.str_parts(v)?.0[at..at + run];
                self.out.extend(bytes.iter().copied().map(u16::from));
                at += run;
            }
        }
        Ok(())
    }

    fn quote_units(&mut self, r: &mut Realm, units: Vec<u16>) -> Run<()> {
        self.ascii(r, "\"")?;
        for ch in char::decode_utf16(units) {
            match ch {
                Ok(c) => self.quote_char(r, c)?,
                Err(e) => self.ascii(r, &format!("\\u{:04x}", e.unpaired_surrogate()))?,
            }
        }
        self.ascii(r, "\"")
    }

    fn quote_char(&mut self, r: &mut Realm, c: char) -> Run<()> {
        match c {
            '"' => self.ascii(r, "\\\""),
            '\\' => self.ascii(r, "\\\\"),
            '\n' => self.ascii(r, "\\n"),
            '\r' => self.ascii(r, "\\r"),
            '\t' => self.ascii(r, "\\t"),
            '\u{8}' => self.ascii(r, "\\b"),
            '\u{c}' => self.ascii(r, "\\f"),
            c if c < ' ' => self.ascii(r, &format!("\\u{:04x}", c as u32)),
            _ => self.append(r, c.encode_utf16(&mut [0; 2])),
        }
    }
    fn line(&mut self, r: &mut Realm) -> Run<()> {
        if !self.indent.is_empty() {
            self.out.push(10);
            for _ in &self.ancestors {
                r.extend_units(&mut self.out, &self.indent)?
            }
        }
        Ok(())
    }
    fn value(
        &mut self,
        r: &mut Realm,
        parent: V,
        key: V,
        mut v: V,
        host: &mut dyn Host,
    ) -> Run<bool> {
        if v.is_object() {
            let f = r.get_value(v, Key::Name(b"toJSON"), host)?;
            if r.is_callable(f) {
                v = r.callback(f, v, &[key], host)?;
                r.root(v)?
            }
        }
        if r.is_callable(self.replacer) {
            v = r.callback(self.replacer, parent, &[key, v], host)?;
            r.root(v)?
        }
        if v == V::NULL {
            self.ascii(r, "null")?
        } else if let Some(n) = v.as_number() {
            self.ascii(
                r,
                &if n.is_finite() {
                    exact_js_builtins_core::number_to_string(n)
                } else {
                    "null".into()
                },
            )?
        } else if let Some(b) = v.as_bool() {
            self.ascii(r, if b { "true" } else { "false" })?
        } else if r.kind_matches(v, K::String) {
            self.quote(r, v)?
        } else if v == V::UNDEFINED
            || matches!(
                v.reference(),
                Some((K::Closure | K::Symbol | K::NativeFn, _))
            )
            || v.native().is_some()
        {
            return Ok(false);
        } else if v.is_object() {
            if self.ancestors.contains(&v) {
                return Err(type_error());
            }
            if self.ancestors.len() > 64 {
                return Err(Failure::Thrown("RangeError".into()));
            }
            self.ancestors.push(v);
            let arr = r.kind_matches(v, K::Array);
            self.ascii(r, if arr { "[" } else { "{" })?;
            let keys = if matches!(v.reference(), Some((K::Object | K::Instance, _))) {
                if self.keys.is_none() {
                    r.own_keys(v, false)?
                } else {
                    self.keys.clone().unwrap_or_default()
                }
            } else {
                vec![]
            };
            let n = if arr { r.array_length(v)? } else { keys.len() };
            let mut any = false;
            for i in 0..n {
                let base = r.roots.len();
                let k = if arr {
                    let k = r.text(i.to_string().as_bytes())?;
                    r.root(k)?;
                    k
                } else {
                    keys[i]
                };
                let value = r.get_value(v, Key::Word(k), host)?;
                r.root(value)?;
                let at = self.out.len();
                if any {
                    self.ascii(r, ",")?
                }
                self.line(r)?;
                if !arr {
                    self.quote(r, k)?;
                    self.ascii(r, if self.indent.is_empty() { ":" } else { ": " })?
                }
                if self.value(r, v, k, value, host)? {
                    any = true
                } else if arr {
                    self.ascii(r, "null")?;
                    any = true
                } else {
                    self.out.truncate(at)
                }
                r.roots.truncate(base)
            }
            self.ancestors.pop();
            if any {
                self.line(r)?
            }
            self.ascii(r, if arr { "]" } else { "}" })?
        } else {
            return Ok(false);
        }
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    fn writer() -> Writer {
        Writer {
            out: Vec::new(),
            ancestors: Vec::new(),
            indent: Vec::new(),
            replacer: V::UNDEFINED,
            keys: None,
            spans: 0,
        }
    }

    #[test]
    fn byte_and_utf16_parsers_agree_on_escapes_and_refusals() {
        fn parse(input: Input<'_>) -> (Run<(V, Vec<u8>)>, u64) {
            let mut r = Realm::new(Default::default(), Default::default());
            let value = Parser { s: input, i: 0 }.parse(&mut r).map(|value| {
                if r.kind_matches(value, K::String) {
                    (V::UNDEFINED, r.state.heap.bytes(value).unwrap().to_vec())
                } else {
                    (value, vec![])
                }
            });
            (value, r.state.fuel)
        }
        for input in [
            &b"\"plain ASCII\""[..],
            br#""an escaped \" quote and a surrogate \uD800\t""#,
            br#""an escaped \q is invalid""#,
            b"\"an unquoted newline\n is invalid\"",
            b"\"missing closing quote",
            b"-10.125e+3",
        ] {
            let units = input.iter().copied().map(u16::from).collect::<Vec<_>>();
            assert_eq!(parse(Input::Bytes(input)), parse(Input::Units(&units)));
        }
    }

    #[test]
    fn quoted_spans_preserve_fuel_and_collection_at_the_scalar_boundary() {
        let run = |input: &[u8], fuel, fast| {
            let mut r = Realm::new(Default::default(), Default::default());
            let text = r.text(input).unwrap();
            // Leave room for the source units, but force collection during quoting.
            r.state.threshold = (r.charged() + 2 * input.len() + 24) as u64;
            r.remaining = fuel;
            let mut w = writer();
            let result = if fast {
                w.quote(&mut r, text)
            } else {
                r.units_of(text)
                    .and_then(|units| w.quote_units(&mut r, units))
            };
            let result = r.finish(result).map(|()| w.out);
            let snapshot = r
                .snapshot()
                .map(|image| Realm::encode_snapshot(&image).bytes);
            (result, r.state.fuel, r.charged(), snapshot)
        };
        let input = b"x\\y\nz\t".repeat(256);
        let n = input.len() as u64;
        for fuel in [0, n, n + 1, n * 2, n * 3, 50_000] {
            assert_eq!(
                run(&input, fuel, true),
                run(&input, fuel, false),
                "fuel {fuel}"
            );
        }
    }

    #[test]
    fn plain_ascii_uses_one_span_at_two_sizes() {
        for n in [256, 2048] {
            let mut r = Realm::new(Default::default(), Default::default());
            let text = r.text(&vec![b'a'; n]).unwrap();
            let mut w = writer();
            let start = Instant::now();
            w.quote(&mut r, text).unwrap();
            println!("{n} bytes, {} span in {:?}", w.spans, start.elapsed());
            assert_eq!(w.spans, 1);
            assert_eq!(w.out.len(), n + 2);
            assert_eq!(r.state.fuel, 3 * n as u64 + 2);
        }
    }
}
