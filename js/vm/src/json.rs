//! JSON strings are decoded as UTF-16, including isolated surrogate escapes.
use super::*;
use core_builtin::arg;
use heap::type_error;
use seam::Key;
fn syntax() -> Failure {
    Failure::Thrown("SyntaxError: invalid JSON".into())
}
struct Parser<'a> {
    s: &'a [u16],
    i: usize,
}
impl Parser<'_> {
    fn take(&mut self) -> Run<u16> {
        let c = *self.s.get(self.i).ok_or_else(syntax)?;
        self.i += 1;
        Ok(c)
    }
    fn eat(&mut self, c: u8) -> bool {
        if self.s.get(self.i) == Some(&(c as u16)) {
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
                let token = String::from_utf16(&self.s[start..self.i]).map_err(|_| syntax())?;
                Ok(V::number(token.parse().map_err(|_| syntax())?))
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
            let s = self.units_of(text)?;
            let mut p = Parser { s: &s, i: 0 };
            let v = p.value(self, 0)?;
            p.space();
            if p.i != s.len() {
                return Err(syntax());
            }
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
        };
        let wrapper = self.empty_object()?;
        self.root(wrapper)?;
        let key = self.text(b"")?;
        self.root(key)?;
        self.store_property(wrapper, key, input)?;
        if !w.value(self, wrapper, key, input, host)? {
            return Ok(V::UNDEFINED);
        }
        self.text(&string::encode(w.out.into_iter()))
    }
}
struct Writer {
    out: Vec<u16>,
    ancestors: Vec<V>,
    indent: Vec<u16>,
    replacer: V,
    keys: Option<Vec<V>>,
}
impl Writer {
    fn append(&mut self, r: &mut Realm, s: &[u16]) -> Run<()> {
        r.extend_units(&mut self.out, s)
    }
    fn ascii(&mut self, r: &mut Realm, s: &str) -> Run<()> {
        self.append(r, &s.encode_utf16().collect::<Vec<_>>())
    }
    fn quote(&mut self, r: &mut Realm, v: V) -> Run<()> {
        let units = r.units_of(v)?;
        self.ascii(r, "\"")?;
        for ch in char::decode_utf16(units) {
            match ch {
                Ok(c) => match c {
                    '"' => self.ascii(r, "\\\"")?,
                    '\\' => self.ascii(r, "\\\\")?,
                    '\n' => self.ascii(r, "\\n")?,
                    '\r' => self.ascii(r, "\\r")?,
                    '\t' => self.ascii(r, "\\t")?,
                    '\u{8}' => self.ascii(r, "\\b")?,
                    '\u{c}' => self.ascii(r, "\\f")?,
                    c if c < ' ' => self.ascii(r, &format!("\\u{:04x}", c as u32))?,
                    _ => self.append(r, c.encode_utf16(&mut [0; 2]))?,
                },
                Err(e) => self.ascii(r, &format!("\\u{:04x}", e.unpaired_surrogate()))?,
            }
        }
        self.ascii(r, "\"")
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
