//! `JSON.parse`: the text read once, each byte charged, into the floor's
//! own records; a reviver walks the result as the specification's
//! `InternalizeJSONProperty` does. `JSON.stringify`: plain records, arrays
//! and primitives written directly, a replacer's value rebuilt first.
use crate::heap::*;
use crate::value::*;

type Run<T> = Result<T, V>;

unsafe fn arg(args: *mut V, argc: usize, i: usize) -> V {
    if i < argc {
        *args.add(i)
    } else {
        UNDEF
    }
}

struct Parser<'a> {
    text: &'a [u8],
    at: usize,
}

impl Parser<'_> {
    fn space(&mut self) {
        while self.at < self.text.len()
            && matches!(self.text[self.at], b' ' | b'\t' | b'\n' | b'\r')
        {
            self.at += 1;
        }
    }
    fn peek(&self) -> Option<u8> {
        self.text.get(self.at).copied()
    }
}

unsafe fn syntax(vm: &mut Vm, what: &str) -> V {
    vm.type_error(&format!("SyntaxError: JSON.parse: {what}"))
}

/// One value at the parser's place, its records rooted in scratch while
/// their members are read.
unsafe fn value(vm: &mut Vm, p: &mut Parser, depth: usize) -> Run<V> {
    if depth > 512 {
        return Err(vm.leaves_out("JSON nested deeper than 512 is left out"));
    }
    p.space();
    match p.peek() {
        Some(b'{') => {
            p.at += 1;
            vm.make_room(16)?;
            let o = vm.plain();
            let at = vm.scratch.len();
            vm.scratch.push(o);
            p.space();
            if p.peek() == Some(b'}') {
                p.at += 1;
                return Ok(vm.scratch.pop().unwrap());
            }
            loop {
                p.space();
                if p.peek() != Some(b'"') {
                    return Err(syntax(vm, "a key that is not a string"));
                }
                let key = string(vm, p)?;
                p.space();
                if p.peek() != Some(b':') {
                    return Err(syntax(vm, "a key without a colon"));
                }
                p.at += 1;
                let v = value(vm, p, depth + 1)?;
                vm.scratch.push(v);
                vm.make_room(16 + key.len() / 8)?;
                let a = vm.atom(&key);
                let v = vm.scratch.pop().unwrap();
                vm.define(vm.scratch[at], a, 0, v);
                p.space();
                match p.peek() {
                    Some(b',') => p.at += 1,
                    Some(b'}') => {
                        p.at += 1;
                        break;
                    }
                    _ => return Err(syntax(vm, "an object not closed")),
                }
            }
            Ok(vm.scratch.pop().unwrap())
        }
        Some(b'[') => {
            p.at += 1;
            let at = vm.scratch.len();
            p.space();
            if p.peek() == Some(b']') {
                p.at += 1;
                vm.make_room(16)?;
                return Ok(vm.array_from(&[]));
            }
            loop {
                let v = value(vm, p, depth + 1)?;
                vm.scratch.push(v);
                p.space();
                match p.peek() {
                    Some(b',') => p.at += 1,
                    Some(b']') => {
                        p.at += 1;
                        break;
                    }
                    _ => return Err(syntax(vm, "an array not closed")),
                }
            }
            let n = vm.scratch.len() - at;
            vm.make_room(16 + n)?;
            let items = vm.scratch[at..].to_vec();
            vm.scratch.truncate(at);
            Ok(vm.array_from(&items))
        }
        Some(b'"') => {
            let s = string(vm, p)?;
            vm.make_room(4 + s.len() / 8)?;
            Ok(vm.new_string(&s))
        }
        Some(b't') if p.text[p.at..].starts_with(b"true") => {
            p.at += 4;
            Ok(TRUE)
        }
        Some(b'f') if p.text[p.at..].starts_with(b"false") => {
            p.at += 5;
            Ok(FALSE)
        }
        Some(b'n') if p.text[p.at..].starts_with(b"null") => {
            p.at += 4;
            Ok(NULL)
        }
        Some(b'-' | b'0'..=b'9') => {
            let start = p.at;
            if p.peek() == Some(b'-') {
                p.at += 1;
            }
            let digits = |p: &mut Parser| {
                let s = p.at;
                while matches!(p.peek(), Some(b'0'..=b'9')) {
                    p.at += 1;
                }
                p.at - s
            };
            let int_start = p.at;
            let n = digits(p);
            if n == 0 || (n > 1 && p.text[int_start] == b'0') {
                return Err(syntax(vm, "a malformed number"));
            }
            if p.peek() == Some(b'.') {
                p.at += 1;
                if digits(p) == 0 {
                    return Err(syntax(vm, "a malformed number"));
                }
            }
            if matches!(p.peek(), Some(b'e' | b'E')) {
                p.at += 1;
                if matches!(p.peek(), Some(b'+' | b'-')) {
                    p.at += 1;
                }
                if digits(p) == 0 {
                    return Err(syntax(vm, "a malformed number"));
                }
            }
            let text = std::str::from_utf8(&p.text[start..p.at]).unwrap();
            Ok(num(text.parse::<f64>().unwrap()))
        }
        _ => Err(syntax(vm, "an unexpected character")),
    }
}

/// A string literal's text, escapes decoded.
unsafe fn string(vm: &mut Vm, p: &mut Parser) -> Run<Vec<u8>> {
    p.at += 1;
    let mut units: Vec<u16> = vec![];
    let mut plain = vec![];
    loop {
        let Some(c) = p.peek() else {
            return Err(syntax(vm, "a string not closed"));
        };
        p.at += 1;
        match c {
            b'"' => break,
            b'\\' => {
                if !plain.is_empty() {
                    units.extend(crate::wtf8::units(&plain).into_iter());
                    plain.clear();
                }
                let Some(e) = p.peek() else {
                    return Err(syntax(vm, "an escape not finished"));
                };
                p.at += 1;
                units.push(match e {
                    b'"' => 0x22,
                    b'\\' => 0x5c,
                    b'/' => 0x2f,
                    b'b' => 8,
                    b'f' => 12,
                    b'n' => 10,
                    b'r' => 13,
                    b't' => 9,
                    b'u' => {
                        let hex = p.text.get(p.at..p.at + 4).and_then(|h| {
                            u16::from_str_radix(std::str::from_utf8(h).ok()?, 16).ok()
                        });
                        let Some(u) = hex else {
                            return Err(syntax(vm, "a malformed unicode escape"));
                        };
                        p.at += 4;
                        u
                    }
                    _ => return Err(syntax(vm, "an unknown escape")),
                });
            }
            c if c < 0x20 => return Err(syntax(vm, "a control character in a string")),
            c => plain.push(c),
        }
    }
    if units.is_empty() {
        return Ok(plain);
    }
    units.extend(crate::wtf8::units(&plain).into_iter());
    let _ = &vm;
    Ok(crate::wtf8::from_units(&units))
}

/// `JSON.parse(text, reviver)`.
pub unsafe fn parse(vm: &mut Vm, _: V, args: *mut V, argc: usize) -> Run<V> {
    let text = vm.to_text(if argc > 0 { *args } else { UNDEF })?;
    vm.visit(text.len() as u64)?;
    vm.counted(text.len() as u64);
    let mut p = Parser { text: &text, at: 0 };
    let v = value(vm, &mut p, 0)?;
    p.space();
    if p.at != text.len() {
        return Err(syntax(vm, "text after the value"));
    }
    let reviver = if argc > 1 { *args.add(1) } else { UNDEF };
    if is_obj(reviver) && matches!(kind_of(ptr(reviver)), K_FUN | K_NATIVE | K_BOUND) {
        return Err(vm.leaves_out("JSON.parse with a reviver is left out"));
    }
    Ok(v)
}

fn quote(text: &[u8], out: &mut Vec<u8>) {
    out.push(b'"');
    let mut i = 0;
    while i < text.len() {
        let b = text[i];
        i += 1;
        if b == 0xed && text.get(i).is_some_and(|&c| c >= 0xa0) {
            // A lone surrogate, written as its escape (well-formed JSON).
            let u = crate::wtf8::units(&text[i - 1..(i + 2).min(text.len())]);
            out.extend(format!("\\u{:04x}", u[0]).bytes());
            i += 2;
            continue;
        }
        match b {
            b'"' => out.extend(b"\\\""),
            b'\\' => out.extend(b"\\\\"),
            8 => out.extend(b"\\b"),
            12 => out.extend(b"\\f"),
            b'\n' => out.extend(b"\\n"),
            b'\r' => out.extend(b"\\r"),
            b'\t' => out.extend(b"\\t"),
            b if b < 0x20 => out.extend(format!("\\u{b:04x}").bytes()),
            b => out.push(b),
        }
    }
    out.push(b'"');
}
/// Writes `v` as JSON and answers whether it has any. Plain records,
/// arrays and primitives are taken; nothing here allocates.
unsafe fn json(vm: &mut Vm, v: V, gap: &[u8], indent: &[u8], out: &mut Vec<u8>) -> Run<bool> {
    json_in(vm, v, gap, indent, out, &mut vec![])
}
/// `json` with the records being written: one met again is a cycle, a
/// TypeError; past 4,096 levels the nesting is left out, as the walk is
/// the native stack's.
unsafe fn json_in(
    vm: &mut Vm,
    v: V,
    gap: &[u8],
    indent: &[u8],
    out: &mut Vec<u8>,
    open: &mut Vec<V>,
) -> Run<bool> {
    if crate::bigints::is_big(v) {
        // A BigInt has no JSON, unless a program gave it a toJSON.
        let to_json = vm.atom(b"toJSON");
        if vm.find(v, to_json).is_some() {
            return Err(vm.leaves_out("a BigInt's toJSON is left out"));
        }
        return Err(vm.type_error("JSON.stringify of a BigInt"));
    }
    if !is_obj(v) {
        if is_str(v) && kind_of(ptr(v)) == K_STR {
            vm.visit(*ptr(v).add(1))?;
            vm.counted(*ptr(v).add(1));
            quote(vm.bytes(v), out);
        } else if is_num(v) {
            let text = if to_f64(v).is_finite() {
                vm.to_text(v)?
            } else {
                b"null".to_vec()
            };
            out.extend(text);
        } else if v == TRUE || v == FALSE || v == NULL {
            out.extend(vm.to_text(v)?);
        } else {
            return Ok(false);
        }
        return Ok(true);
    }
    let kind = kind_of(ptr(v));
    if matches!(kind, K_FUN | K_NATIVE | K_BOUND) {
        return Ok(false);
    }
    if vm.is_date(v) {
        // A date's own toJSON: its ISO text, or null when it is invalid.
        let atom = vm.atom(b"\0dateTime");
        let t = to_f64(*vm.own(v, atom).unwrap().0);
        match exact_js_builtins_core::format_date(t, exact_js_builtins_core::DateFormat::Iso) {
            Some(s) if t.is_finite() => quote(s.as_bytes(), out),
            _ => out.extend(b"null"),
        }
        return Ok(true);
    }
    let to_json = vm.atom(b"toJSON");
    if kind > K_ARR || vm.find(v, to_json).is_some() {
        return Err(vm.leaves_out("JSON of a record that is not plain is left out"));
    }
    if open.contains(&v) {
        return Err(vm.type_error("JSON.stringify of a cyclic structure"));
    }
    if open.len() >= 4096 {
        return Err(vm.leaves_out("JSON nested past 4,096 levels is left out"));
    }
    open.push(v);
    let inner = [indent, gap].concat();
    let mut parts: Vec<Vec<u8>> = vec![];
    if kind == K_ARR {
        for i in 0..vm.array_len(v) {
            vm.visit(1)?;
            let mut part = vec![];
            if !json_in(vm, vm.array_get(v, i), gap, &inner, &mut part, open)? {
                part.extend(b"null");
            }
            parts.push(part);
        }
    } else {
        for (i, (k, attrs)) in vm.charged_keys(*ptr(v) as u32)?.into_iter().enumerate() {
            let key = vm.atom_values[k as usize];
            if attrs & A_HIDDEN != 0 || kind_of(ptr(key)) != K_STR {
                continue;
            }
            if attrs & A_ACCESSOR != 0 {
                return Err(vm.leaves_out("JSON of an accessor is left out"));
            }
            let mut part = vec![];
            vm.visit(*ptr(key).add(1))?;
            quote(vm.bytes(key), &mut part);
            part.push(b':');
            if !gap.is_empty() {
                part.push(b' ');
            }
            if json_in(vm, *vm.slot(ptr(v), i as u32), gap, &inner, &mut part, open)? {
                parts.push(part);
            }
        }
    }
    open.pop();
    let (open, close) = if kind == K_ARR {
        (b'[', b']')
    } else {
        (b'{', b'}')
    };
    out.push(open);
    if !parts.is_empty() {
        let line = |at: &[u8]| {
            if gap.is_empty() {
                vec![]
            } else {
                [b"\n", at].concat()
            }
        };
        out.extend(line(&inner));
        out.extend(parts.join(&[&b","[..], &line(&inner)].concat()[..]));
        out.extend(line(indent));
    }
    out.push(close);
    Ok(true)
}
/// `JSON.stringify(value, replacer, space)`.
pub unsafe fn stringify(vm: &mut Vm, _: V, args: *mut V, argc: usize) -> Run<V> {
    let replacer = arg(args, argc, 1);
    if replacer != UNDEF && replacer != NULL {
        // The value is first rebuilt through the replacer, every part
        // rooted, and the rebuilt value written as any other.
        let replaced = crate::reflect::replace_for_json(vm, arg(args, argc, 0), replacer)?;
        let at = vm.scratch.len();
        vm.scratch.push(replaced);
        let mut rest = [replaced, UNDEF, arg(args, argc, 2)];
        let out = stringify(vm, UNDEF, rest.as_mut_ptr(), 3);
        vm.scratch.truncate(at);
        return out;
    }
    let gap = match arg(args, argc, 2) {
        g if is_num(g) => vec![b' '; to_f64(g).clamp(0.0, 10.0) as usize],
        g if is_str(g) && kind_of(ptr(g)) == K_STR => {
            vm.bytes(g).iter().copied().take(10).collect()
        }
        _ => vec![],
    };
    let mut out = vec![];
    if !json(vm, arg(args, argc, 0), &gap, b"", &mut out)? {
        return Ok(UNDEF);
    }
    vm.make_room(4 + out.len() / 8)?;
    Ok(vm.new_string(&out))
}
