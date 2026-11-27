use super::*;
use core_builtin::{arg, range};
use exact_js_builtins_core::Operation as Op;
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
    fn from_units(&mut self, s: &[u16]) -> Run<V> {
        self.reserve(s.len().checked_mul(3).ok_or_else(oom)?)?;
        self.text(&string::encode(s.iter().copied()))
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
        if matches!(name, Op::FromCharCode | Op::FromCodePoint) {
            let mut units = Vec::new();
            for &v in args {
                let n = self.numeric(v);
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
        let recv = self.primitive_value(recv)?;
        if matches!(name, Op::ToString | Op::ValueOf) {
            self.kind(recv, K::String)?;
            return Ok(recv);
        }
        if recv == V::NULL || recv == V::UNDEFINED {
            return Err(heap::type_error());
        }
        let string = self.to_string(recv, host)?;
        self.root(string)?;
        let s = self.units_of(string)?;
        let len = s.len();
        let position = self.numeric(x).trunc();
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
                    endpoint(self.numeric(y).trunc(), relative)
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
            Op::ToLowerCase | Op::ToUpperCase => {
                let mut out = Vec::new();
                let mut span = String::new();
                let flush = |span: &mut String, out: &mut Vec<u16>| {
                    let text = if name == Op::ToLowerCase {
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
                    return Ok(recv);
                }
                let fill = if name == Op::Repeat {
                    s.clone()
                } else if y == V::UNDEFINED {
                    vec![32]
                } else {
                    self.units_of(y)?
                };
                if fill.is_empty() {
                    return Ok(recv);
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
                if name == Op::Split
                    && (y != V::UNDEFINED
                        && (self.numeric(y).trunc() % 4294967296.) as i64 as u32 == 0)
                {
                    return self.record(K::Array, &[], None);
                }
                if name == Op::Split && x == V::UNDEFINED {
                    return self.record(K::Array, &[recv], None);
                }
                let needle = self.units_of(x)?;
                let pos = if name == Op::LastIndexOf && self.numeric(y).is_nan()
                    || name == Op::EndsWith && y == V::UNDEFINED
                {
                    len
                } else {
                    endpoint(self.numeric(y).trunc(), false)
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
                    self.units_of(y)?
                };
                let limit = if y == V::UNDEFINED {
                    u32::MAX
                } else {
                    (self.numeric(y).trunc() % 4294967296.) as i64 as u32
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
                        if parts.len() >= limit as usize {
                            break;
                        }
                    } else {
                        self.extend_units(&mut out, &s[start..i])?;
                        if self.is_callable(y) {
                            let text = self.callback(
                                y,
                                V::UNDEFINED,
                                &[x, V::number(i as f64), recv],
                                host,
                            )?;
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
                    if parts.len() < limit as usize && !(s.is_empty() && m == 0) {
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
