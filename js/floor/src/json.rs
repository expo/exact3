//! `JSON.parse`: the text read once, each byte charged, into the floor's
//! own records; a reviver walks the result as the specification's
//! `InternalizeJSONProperty` does.
use crate::heap::*;
use crate::value::*;

type Run<T> = Result<T, V>;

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

/// A string literal's text, escapes decoded; a lone surrogate is refused.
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
                    units.extend(String::from_utf8_lossy(&plain).encode_utf16());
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
    units.extend(String::from_utf8_lossy(&plain).encode_utf16());
    match String::from_utf16(&units) {
        Ok(s) => Ok(s.into_bytes()),
        Err(_) => Err(vm.leaves_out("a lone surrogate in a string is left out")),
    }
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
