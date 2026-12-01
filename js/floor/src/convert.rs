//! The language's conversions on the floor's values: ToNumber, ToInt32,
//! ToPrimitive by its hint, ToString as bytes, and the comparisons that
//! convert (IsLessThan and loose equality). Each holds the values it still
//! needs across a conversion that may run a program and collect.
use crate::heap::*;
use crate::value::*;

type Run<T> = Result<T, V>;

/// A finite number's text: its shortest digits that read back the same,
/// in positional form from 1e-6 up to 1e21 and exponent form beyond.
fn number_text(f: f64) -> String {
    if f == 0.0 {
        return "0".into();
    }
    let shortest = format!("{:e}", f.abs());
    let (mantissa, exponent) = shortest.split_once('e').unwrap();
    let digits: String = mantissa.chars().filter(|c| *c != '.').collect();
    let (k, n) = (digits.len() as i32, exponent.parse::<i32>().unwrap() + 1);
    let body = if k <= n && n <= 21 {
        format!("{digits}{}", "0".repeat((n - k) as usize))
    } else if 0 < n && n <= 21 {
        format!("{}.{}", &digits[..n as usize], &digits[n as usize..])
    } else if -6 < n && n <= 0 {
        format!("0.{}{digits}", "0".repeat(-n as usize))
    } else {
        let sign = if n > 0 { '+' } else { '-' };
        let (first, rest) = digits.split_at(1);
        let point = if rest.is_empty() { "" } else { "." };
        format!("{first}{point}{rest}e{sign}{}", (n - 1).abs())
    };
    if f < 0.0 {
        format!("-{body}")
    } else {
        body
    }
}

/// ToPrimitive's hints.
pub const HINT_DEFAULT: u8 = 0;
pub const HINT_NUMBER: u8 = 1;
pub const HINT_STRING: u8 = 2;

impl Vm {
    pub unsafe fn to_number(&mut self, v: V) -> Run<f64> {
        Ok(if is_num(v) {
            to_f64(v)
        } else if v == UNDEF {
            f64::NAN
        } else if v == NULL || v == FALSE {
            0.
        } else if v == TRUE {
            1.
        } else if is_str(v) && kind_of(ptr(v)) == K_STR {
            exact_js_builtins_core::string_number(&String::from_utf8_lossy(self.bytes(v)))
        } else if is_obj(v) {
            let p = self.primitive(v, false)?;
            return self.to_number(p);
        } else if crate::bigints::is_big(v) {
            return Err(self.type_error("a BigInt cannot become a number"));
        } else {
            return Err(self.type_error("a symbol has no number"));
        })
    }
    pub unsafe fn to_int32(&mut self, v: V) -> Run<i32> {
        if is_int(v) {
            return Ok(as_int(v));
        }
        let f = self.to_number(v)?;
        Ok(if f.is_finite() {
            (f.trunc() % 4294967296.) as i64 as i32
        } else {
            0
        })
    }
    /// A record's primitive: what its `toString` or its `valueOf` answers,
    /// asked in that order when text is wanted.
    pub unsafe fn primitive(&mut self, v: V, text: bool) -> Run<V> {
        self.to_primitive(v, if text { HINT_STRING } else { HINT_NUMBER })
    }
    /// ToPrimitive with its hint: a `Symbol.toPrimitive` the program gave
    /// the value first; then `valueOf` and `toString`, in the hint's
    /// order, a date's default hint being text.
    pub unsafe fn to_primitive(&mut self, v: V, hint: u8) -> Run<V> {
        if !is_obj(v) {
            return Ok(v);
        }
        let tp = self.atom(b"\0Symbol.toPrimitive");
        if let Some((_, slot, attrs, _)) = self.find(v, tp) {
            if attrs & A_ACCESSOR != 0 {
                return Err(self.leaves_out("a Symbol.toPrimitive getter is left out"));
            }
            let method = *slot;
            if method != UNDEF && method != NULL {
                if !(is_obj(method) && matches!(kind_of(ptr(method)), K_FUN | K_NATIVE | K_BOUND)) {
                    return Err(self.type_error("a Symbol.toPrimitive that is not a function"));
                }
                let name: &[u8] = match hint {
                    HINT_STRING => b"string",
                    HINT_NUMBER => b"number",
                    _ => b"default",
                };
                let at = self.scratch.len();
                self.scratch.extend_from_slice(&[v, method]);
                let room = self.make_room(8);
                let out = room.and_then(|_| {
                    let h = self.intern(name);
                    self.call(self.scratch[at + 1], self.scratch[at], &[h])
                });
                self.scratch.truncate(at);
                let r = out?;
                if is_obj(r) {
                    return Err(self.type_error("a Symbol.toPrimitive that answered a record"));
                }
                return Ok(r);
            }
        }
        let text = hint == HINT_STRING || (hint == HINT_DEFAULT && self.is_date(v));
        let at = self.scratch.len();
        self.scratch.push(v);
        let names: [&[u8]; 2] = if text {
            [b"toString", b"valueOf"]
        } else {
            [b"valueOf", b"toString"]
        };
        let mut out = Ok(HOLE);
        for name in names {
            let atom = self.atom(name);
            out = self.get(self.scratch[at], atom);
            let Ok(method) = out else { break };
            out = Ok(HOLE);
            if is_obj(method) && matches!(kind_of(ptr(method)), K_FUN | K_NATIVE | K_BOUND) {
                out = self.call(method, self.scratch[at], &[]);
                if !matches!(out, Ok(r) if is_obj(r)) {
                    break;
                }
                out = Ok(HOLE);
            }
        }
        self.scratch.truncate(at);
        match out {
            Ok(HOLE) => Err(self.type_error("a record with no primitive value")),
            out => out,
        }
    }
    pub unsafe fn to_text(&mut self, v: V) -> Run<Vec<u8>> {
        let v = self.primitive(v, true)?;
        Ok(if is_str(v) && kind_of(ptr(v)) == K_STR {
            self.visit(*ptr(v).add(1))?;
            self.counted(*ptr(v).add(1));
            self.bytes(v).to_vec()
        } else if is_int(v) {
            as_int(v).to_string().into_bytes()
        } else if is_dbl(v) {
            let f = f64::from_bits(v);
            if f.is_nan() {
                b"NaN".to_vec()
            } else if f.is_infinite() {
                (if f > 0. { "Infinity" } else { "-Infinity" }).into()
            } else {
                number_text(f).into_bytes()
            }
        } else if v == UNDEF {
            b"undefined".to_vec()
        } else if v == NULL {
            b"null".to_vec()
        } else if v == TRUE {
            b"true".to_vec()
        } else if v == FALSE {
            b"false".to_vec()
        } else if crate::bigints::is_big(v) {
            self.big_text(v, 10)?
        } else {
            return Err(self.type_error("a symbol has no text"));
        })
    }
    /// IsLessThan's order of two values: each converted by the number
    /// hint, the left first; two strings by their code units.
    pub unsafe fn compare(&mut self, x: V, y: V) -> Run<Option<std::cmp::Ordering>> {
        let at = self.scratch.len();
        self.scratch.push(y);
        let px = self.to_primitive(x, HINT_NUMBER);
        let px = px.inspect_err(|_| self.scratch.truncate(at))?;
        self.scratch.push(px);
        let py = self.to_primitive(self.scratch[at], HINT_NUMBER);
        let px = self.scratch[at + 1];
        self.scratch.truncate(at);
        let py = py?;
        let text = |v: V| is_str(v) && kind_of(ptr(v)) == K_STR;
        if text(px) && text(py) {
            return Ok(Some(if ascii(px) && ascii(py) {
                self.bytes(px).cmp(self.bytes(py))
            } else {
                crate::wtf8::units(self.bytes(px)).cmp(&crate::wtf8::units(self.bytes(py)))
            }));
        }
        if crate::bigints::is_big(px) || crate::bigints::is_big(py) {
            return self.big_order(px, py);
        }
        let nx = self.to_number(px)?;
        Ok(nx.partial_cmp(&self.to_number(py)?))
    }
    pub unsafe fn loose_eq(&mut self, x: V, y: V) -> Run<bool> {
        let nullish = |v: V| v == NULL || v == UNDEF;
        if !nullish(x) && !nullish(y) && is_obj(x) != is_obj(y) {
            // A record against a primitive: the record's primitive, by the
            // default hint; the primitive is held while it runs.
            let (o, p) = if is_obj(x) { (x, y) } else { (y, x) };
            self.scratch.push(p);
            let q = self.to_primitive(o, HINT_DEFAULT);
            let p = self.scratch.pop().unwrap();
            let q = q?;
            return if is_obj(x) {
                self.loose_eq(q, p)
            } else {
                self.loose_eq(p, q)
            };
        }
        if crate::bigints::is_big(x) || crate::bigints::is_big(y) {
            if crate::bigints::is_big(x) && crate::bigints::is_big(y) {
                return Ok(self.strict_eq(x, y));
            }
            let other = if crate::bigints::is_big(x) { y } else { x };
            if other == NULL || other == UNDEF || is_obj(other) {
                return Ok(false);
            }
            return Ok(self.big_order(x, y)? == Some(std::cmp::Ordering::Equal));
        }
        let nullish = |v: V| v == NULL || v == UNDEF;
        if nullish(x) || nullish(y) {
            return Ok(nullish(x) && nullish(y));
        }
        if (is_num(x) || x >> 48 == T_BOOL >> 48) && is_str(y)
            || (is_num(y) || y >> 48 == T_BOOL >> 48) && is_str(x)
            || (is_num(x) && y >> 48 == T_BOOL >> 48)
            || (is_num(y) && x >> 48 == T_BOOL >> 48)
        {
            return Ok(self.to_number(x)? == self.to_number(y)?);
        }
        Ok(self.strict_eq(x, y))
    }
}
