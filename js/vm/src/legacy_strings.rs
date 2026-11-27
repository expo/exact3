use super::*;
use exact_js_builtins_core::Operation as Op;
use heap::type_error;

pub(super) type Html = (&'static [u8], &'static [u8]);

pub(super) fn html(method: Op) -> Option<Html> {
    Some(match method {
        Op::Anchor => (b"a", b"name"),
        Op::Big => (b"big", b""),
        Op::Blink => (b"blink", b""),
        Op::Bold => (b"b", b""),
        Op::Fixed => (b"tt", b""),
        Op::FontColor => (b"font", b"color"),
        Op::FontSize => (b"font", b"size"),
        Op::Italics => (b"i", b""),
        Op::Link => (b"a", b"href"),
        Op::Small => (b"small", b""),
        Op::Strike => (b"strike", b""),
        Op::Sub => (b"sub", b""),
        Op::Sup => (b"sup", b""),
        _ => return None,
    })
}

impl Realm {
    fn legacy_string(&mut self, recv: V, host: &mut dyn Host) -> Run<V> {
        if matches!(recv, V::NULL | V::UNDEFINED) {
            return Err(type_error());
        }
        let string = self.to_string(recv, host)?;
        self.root(string)?;
        Ok(string)
    }

    /// Annex B CreateHTML. The receiver converts first, and only a double
    /// quote in an attribute value produces an entity.
    pub(super) fn string_html(
        &mut self,
        (tag, attr): Html,
        recv: V,
        arg: V,
        host: &mut dyn Host,
    ) -> Run<V> {
        let body = self.legacy_string(recv, host)?;
        let mut len = self
            .state
            .heap
            .bytes(body)?
            .len()
            .checked_add(2 * tag.len() + 5)
            .ok_or_else(oom)?;
        let argument = if attr.is_empty() {
            None
        } else {
            let arg = self.to_string(arg, host)?;
            self.root(arg)?;
            self.pay_work(self.state.heap.bytes(arg)?.len())?;
            let bytes = self.state.heap.bytes(arg)?;
            let quotes = bytes.iter().filter(|&&byte| byte == b'"').count();
            let extra = quotes
                .checked_mul(5)
                .and_then(|n| n.checked_add(4 + attr.len()))
                .ok_or_else(oom)?;
            len = len
                .checked_add(bytes.len())
                .and_then(|len| len.checked_add(extra))
                .ok_or_else(oom)?;
            Some(arg)
        };
        self.pay_work(len)?;
        self.scratch_scope(len, |r| {
            let mut out = Vec::with_capacity(len);
            out.push(b'<');
            out.extend_from_slice(tag);
            if let Some(argument) = argument {
                out.push(b' ');
                out.extend_from_slice(attr);
                out.extend_from_slice(b"=\"");
                for &byte in r.state.heap.bytes(argument)? {
                    if byte == b'"' {
                        out.extend_from_slice(b"&quot;");
                    } else {
                        out.push(byte);
                    }
                }
                out.push(b'"');
            }
            out.push(b'>');
            out.extend_from_slice(r.state.heap.bytes(body)?);
            out.extend_from_slice(b"</");
            out.extend_from_slice(tag);
            out.push(b'>');
            r.text(&out)
        })
    }

    pub(super) fn string_substr(
        &mut self,
        recv: V,
        start: V,
        length: V,
        host: &mut dyn Host,
    ) -> Run<V> {
        let text = self.legacy_string(recv, host)?;
        let start = self.to_integer_or_infinity(start, host)?;
        let limit = if length == V::UNDEFINED {
            usize::MAX
        } else {
            self.to_integer_or_infinity(length, host)?.max(0.) as usize
        };
        let units = self.units_of(text)?;
        let first = if start < 0. {
            (units.len() as f64 + start).max(0.) as usize
        } else {
            (start as usize).min(units.len())
        };
        let end = first + limit.min(units.len() - first);
        self.from_units(&units[first..end])
    }
}
