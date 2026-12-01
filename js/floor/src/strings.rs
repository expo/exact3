//! String methods, the floor's own, over a string's UTF-16 code units; and
//! the URI functions through the core built-ins crate's shared transform.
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
/// The receiver's text as code units: `undefined` and `null` refused.
unsafe fn this_units(vm: &mut Vm, this: V, what: &str) -> Run<Vec<u16>> {
    if this == UNDEF || this == NULL {
        return Err(vm.type_error(&format!("{what} of undefined or null")));
    }
    if is_str(this) && kind_of(ptr(this)) == K_STR {
        vm.visit(*ptr(this).add(1))?;
        return Ok(vm.units(this));
    }
    let t = vm.to_text(this)?;
    Ok(String::from_utf8_lossy(&t).encode_utf16().collect())
}
unsafe fn units_of(vm: &mut Vm, v: V) -> Run<Vec<u16>> {
    let t = vm.to_text(v)?;
    Ok(String::from_utf8_lossy(&t).encode_utf16().collect())
}
unsafe fn text(vm: &mut Vm, units: &[u16]) -> Run<V> {
    vm.visit(units.len() as u64)?;
    vm.counted(units.len() as u64);
    let Ok(s) = String::from_utf16(units) else {
        return Err(vm.leaves_out("a lone surrogate in a string is left out"));
    };
    vm.make_room(4 + s.len() / 8)?;
    Ok(vm.new_string(s.as_bytes()))
}
/// An integer argument, NaN as zero, truncated.
unsafe fn integer(vm: &mut Vm, v: V, absent: f64) -> Run<f64> {
    if v == UNDEF {
        return Ok(absent);
    }
    let n = vm.to_number(v)?;
    Ok(if n.is_nan() { 0.0 } else { n.trunc() })
}
fn clamp(n: f64, len: usize) -> usize {
    if n < 0.0 {
        (len as f64 + n).max(0.0) as usize
    } else {
        n.min(len as f64) as usize
    }
}
/// The first place from `from` where `needle` is, each place tried
/// charged by the needle's length.
unsafe fn find(vm: &mut Vm, hay: &[u16], needle: &[u16], from: usize) -> Run<Option<usize>> {
    if needle.len() > hay.len() {
        return Ok(None);
    }
    for i in from..=hay.len() - needle.len() {
        vm.visit(needle.len().max(1) as u64)?;
        vm.counted(needle.len().max(1) as u64);
        if hay[i..i + needle.len()] == needle[..] {
            return Ok(Some(i));
        }
    }
    Ok(None)
}
fn white(u: u16) -> bool {
    matches!(
        u,
        0x09 | 0x0a | 0x0b | 0x0c | 0x0d | 0x20 | 0xa0 | 0x1680 | 0x2000
            ..=0x200a | 0x2028 | 0x2029 | 0x202f | 0x205f | 0x3000 | 0xfeff
    )
}

pub unsafe fn code_point_at(vm: &mut Vm, this: V, args: *mut V, argc: usize) -> Run<V> {
    let u = this_units(vm, this, "codePointAt")?;
    let i = integer(vm, arg(args, argc, 0), 0.0)?;
    if i < 0.0 || i as usize >= u.len() {
        return Ok(UNDEF);
    }
    let i = i as usize;
    let c = u[i];
    if (0xd800..0xdc00).contains(&c) && i + 1 < u.len() && (0xdc00..0xe000).contains(&u[i + 1]) {
        let cp = 0x10000 + ((c as u32 - 0xd800) << 10) + (u[i + 1] as u32 - 0xdc00);
        return Ok(int(cp as i32));
    }
    Ok(int(c as i32))
}
pub unsafe fn char_at(vm: &mut Vm, this: V, args: *mut V, argc: usize) -> Run<V> {
    let u = this_units(vm, this, "charAt")?;
    let i = integer(vm, arg(args, argc, 0), 0.0)?;
    if i < 0.0 || i as usize >= u.len() {
        return Ok(vm.intern(b""));
    }
    text(vm, &u[i as usize..i as usize + 1])
}
pub unsafe fn at(vm: &mut Vm, this: V, args: *mut V, argc: usize) -> Run<V> {
    let u = this_units(vm, this, "at")?;
    let n = integer(vm, arg(args, argc, 0), 0.0)?;
    let i = if n < 0.0 { u.len() as f64 + n } else { n };
    if i < 0.0 || i as usize >= u.len() {
        return Ok(UNDEF);
    }
    text(vm, &u[i as usize..i as usize + 1])
}
pub unsafe fn slice(vm: &mut Vm, this: V, args: *mut V, argc: usize) -> Run<V> {
    let u = this_units(vm, this, "slice")?;
    let start = clamp(integer(vm, arg(args, argc, 0), 0.0)?, u.len());
    let end = clamp(integer(vm, arg(args, argc, 1), u.len() as f64)?, u.len());
    text(vm, &u[start..end.max(start)])
}
pub unsafe fn substring(vm: &mut Vm, this: V, args: *mut V, argc: usize) -> Run<V> {
    let u = this_units(vm, this, "substring")?;
    let a = integer(vm, arg(args, argc, 0), 0.0)?.clamp(0.0, u.len() as f64) as usize;
    let b = integer(vm, arg(args, argc, 1), u.len() as f64)?.clamp(0.0, u.len() as f64) as usize;
    text(vm, &u[a.min(b)..a.max(b)])
}
pub unsafe fn substr(vm: &mut Vm, this: V, args: *mut V, argc: usize) -> Run<V> {
    let u = this_units(vm, this, "substr")?;
    let start = clamp(integer(vm, arg(args, argc, 0), 0.0)?, u.len());
    let len = integer(vm, arg(args, argc, 1), f64::INFINITY)?.max(0.0);
    let end = (start as f64 + len).min(u.len() as f64) as usize;
    text(vm, &u[start..end.max(start)])
}
pub unsafe fn index_of(vm: &mut Vm, this: V, args: *mut V, argc: usize) -> Run<V> {
    let u = this_units(vm, this, "indexOf")?;
    let n = units_of(vm, arg(args, argc, 0))?;
    let from = integer(vm, arg(args, argc, 1), 0.0)?.clamp(0.0, u.len() as f64) as usize;
    Ok(int(find(vm, &u, &n, from)?.map_or(-1, |i| i as i32)))
}
pub unsafe fn last_index_of(vm: &mut Vm, this: V, args: *mut V, argc: usize) -> Run<V> {
    let u = this_units(vm, this, "lastIndexOf")?;
    let n = units_of(vm, arg(args, argc, 0))?;
    let pos = match arg(args, argc, 1) {
        UNDEF => f64::INFINITY,
        v => {
            let x = vm.to_number(v)?;
            if x.is_nan() {
                f64::INFINITY
            } else {
                x.trunc()
            }
        }
    };
    if n.len() > u.len() {
        return Ok(int(-1));
    }
    let start = pos.clamp(0.0, (u.len() - n.len()) as f64) as usize;
    for i in (0..=start).rev() {
        vm.visit(n.len().max(1) as u64)?;
        vm.counted(n.len().max(1) as u64);
        if u[i..i + n.len()] == n[..] {
            return Ok(int(i as i32));
        }
    }
    Ok(int(-1))
}
pub unsafe fn includes(vm: &mut Vm, this: V, args: *mut V, argc: usize) -> Run<V> {
    if vm.is_regexp(arg(args, argc, 0)) {
        return Err(vm.type_error("includes with a regexp"));
    }
    let u = this_units(vm, this, "includes")?;
    let n = units_of(vm, arg(args, argc, 0))?;
    let from = integer(vm, arg(args, argc, 1), 0.0)?.clamp(0.0, u.len() as f64) as usize;
    Ok(boolean(find(vm, &u, &n, from)?.is_some()))
}
pub unsafe fn starts_with(vm: &mut Vm, this: V, args: *mut V, argc: usize) -> Run<V> {
    if vm.is_regexp(arg(args, argc, 0)) {
        return Err(vm.type_error("startsWith with a regexp"));
    }
    let u = this_units(vm, this, "startsWith")?;
    let n = units_of(vm, arg(args, argc, 0))?;
    vm.visit(n.len() as u64)?;
    let at = integer(vm, arg(args, argc, 1), 0.0)?.clamp(0.0, u.len() as f64) as usize;
    Ok(boolean(u[at..].starts_with(&n)))
}
pub unsafe fn ends_with(vm: &mut Vm, this: V, args: *mut V, argc: usize) -> Run<V> {
    if vm.is_regexp(arg(args, argc, 0)) {
        return Err(vm.type_error("endsWith with a regexp"));
    }
    let u = this_units(vm, this, "endsWith")?;
    let n = units_of(vm, arg(args, argc, 0))?;
    vm.visit(n.len() as u64)?;
    let end = integer(vm, arg(args, argc, 1), u.len() as f64)?.clamp(0.0, u.len() as f64) as usize;
    Ok(boolean(u[..end].ends_with(&n)))
}
unsafe fn trimmed(vm: &mut Vm, this: V, start: bool, end: bool) -> Run<V> {
    let u = this_units(vm, this, "trim")?;
    let mut a = 0;
    let mut b = u.len();
    if start {
        while a < b && white(u[a]) {
            a += 1;
        }
    }
    if end {
        while b > a && white(u[b - 1]) {
            b -= 1;
        }
    }
    text(vm, &u[a..b])
}
pub unsafe fn trim(vm: &mut Vm, this: V, _: *mut V, _: usize) -> Run<V> {
    trimmed(vm, this, true, true)
}
pub unsafe fn trim_start(vm: &mut Vm, this: V, _: *mut V, _: usize) -> Run<V> {
    trimmed(vm, this, true, false)
}
pub unsafe fn trim_end(vm: &mut Vm, this: V, _: *mut V, _: usize) -> Run<V> {
    trimmed(vm, this, false, true)
}
unsafe fn pad(vm: &mut Vm, this: V, args: *mut V, argc: usize, start: bool) -> Run<V> {
    let u = this_units(vm, this, "pad")?;
    let len = integer(vm, arg(args, argc, 0), 0.0)?;
    let filler = match arg(args, argc, 1) {
        UNDEF => vec![0x20],
        f => units_of(vm, f)?,
    };
    if len <= u.len() as f64 || filler.is_empty() {
        return text(vm, &u);
    }
    if len > (1 << 24) as f64 {
        return Err(vm.leaves_out("a string of more than 2^24 units is left out"));
    }
    let need = len as usize - u.len();
    vm.visit(need as u64)?;
    let fill: Vec<u16> = filler.iter().copied().cycle().take(need).collect();
    let out = if start {
        [fill, u].concat()
    } else {
        [u, fill].concat()
    };
    text(vm, &out)
}
pub unsafe fn pad_start(vm: &mut Vm, this: V, args: *mut V, argc: usize) -> Run<V> {
    pad(vm, this, args, argc, true)
}
pub unsafe fn pad_end(vm: &mut Vm, this: V, args: *mut V, argc: usize) -> Run<V> {
    pad(vm, this, args, argc, false)
}
pub unsafe fn repeat(vm: &mut Vm, this: V, args: *mut V, argc: usize) -> Run<V> {
    let u = this_units(vm, this, "repeat")?;
    let n = integer(vm, arg(args, argc, 0), 0.0)?;
    if !(0.0..f64::INFINITY).contains(&n) {
        return Err(vm.type_error("RangeError: an invalid repeat count"));
    }
    if n * u.len() as f64 > (1 << 24) as f64 {
        return Err(vm.leaves_out("a string of more than 2^24 units is left out"));
    }
    vm.visit(n as u64 * u.len() as u64)?;
    text(vm, &u.repeat(n as usize))
}
unsafe fn cased(vm: &mut Vm, this: V, upper: bool) -> Run<V> {
    let u = this_units(vm, this, "case")?;
    vm.visit(u.len() as u64)?;
    let Ok(s) = String::from_utf16(&u) else {
        return Err(vm.leaves_out("a lone surrogate in a string is left out"));
    };
    let out = if upper {
        s.to_uppercase()
    } else {
        s.to_lowercase()
    };
    vm.make_room(4 + out.len() / 8)?;
    Ok(vm.new_string(out.as_bytes()))
}
pub unsafe fn to_upper(vm: &mut Vm, this: V, _: *mut V, _: usize) -> Run<V> {
    cased(vm, this, true)
}
pub unsafe fn to_lower(vm: &mut Vm, this: V, _: *mut V, _: usize) -> Run<V> {
    cased(vm, this, false)
}
pub unsafe fn to_string(vm: &mut Vm, this: V, _: *mut V, _: usize) -> Run<V> {
    let this = vm.unwrapped(this);
    if is_str(this) && kind_of(ptr(this)) == K_STR {
        return Ok(this);
    }
    Err(vm.type_error("String.prototype.toString of a value that is not a string"))
}
/// The URI functions, by the core built-ins' transform.
unsafe fn uri(vm: &mut Vm, args: *mut V, argc: usize, encode: bool, component: bool) -> Run<V> {
    let u = units_of(vm, arg(args, argc, 0))?;
    vm.visit(u.len() as u64 * 4)?;
    let mut out: Vec<u16> = vec![];
    let ok = exact_js_builtins_core::uri::transform::<()>(&u, encode, component, |e| {
        out.extend_from_slice(e);
        Ok(())
    });
    if ok != Ok(true) {
        return Err(vm.type_error("URIError: a malformed URI"));
    }
    text(vm, &out)
}
pub unsafe fn encode_uri_component(vm: &mut Vm, _: V, args: *mut V, argc: usize) -> Run<V> {
    uri(vm, args, argc, true, true)
}
pub unsafe fn encode_uri(vm: &mut Vm, _: V, args: *mut V, argc: usize) -> Run<V> {
    uri(vm, args, argc, true, false)
}
pub unsafe fn decode_uri_component(vm: &mut Vm, _: V, args: *mut V, argc: usize) -> Run<V> {
    uri(vm, args, argc, false, true)
}
pub unsafe fn decode_uri(vm: &mut Vm, _: V, args: *mut V, argc: usize) -> Run<V> {
    uri(vm, args, argc, false, false)
}

/// The global number functions, by the core built-ins' parsers.
pub unsafe fn is_nan(vm: &mut Vm, _: V, args: *mut V, argc: usize) -> Run<V> {
    Ok(boolean(vm.to_number(arg(args, argc, 0))?.is_nan()))
}
pub unsafe fn is_finite(vm: &mut Vm, _: V, args: *mut V, argc: usize) -> Run<V> {
    Ok(boolean(vm.to_number(arg(args, argc, 0))?.is_finite()))
}
pub unsafe fn parse_int(vm: &mut Vm, _: V, args: *mut V, argc: usize) -> Run<V> {
    let t = vm.to_text(arg(args, argc, 0))?;
    let radix = vm.to_int32(arg(args, argc, 1))?;
    Ok(num(exact_js_builtins_core::parse_int(
        &String::from_utf8_lossy(&t),
        radix,
    )))
}
pub unsafe fn parse_float(vm: &mut Vm, _: V, args: *mut V, argc: usize) -> Run<V> {
    let t = vm.to_text(arg(args, argc, 0))?;
    Ok(num(exact_js_builtins_core::parse_float(
        &String::from_utf8_lossy(&t),
    )))
}

/// `number.toString(radix)`, `toFixed(digits)` and `valueOf`, by the core
/// built-ins' formatters.
pub unsafe fn number_to_string(vm: &mut Vm, this: V, args: *mut V, argc: usize) -> Run<V> {
    let this = vm.unwrapped(this);
    if !is_num(this) {
        return Err(vm.type_error("Number.prototype.toString of a value that is not a number"));
    }
    let radix = match arg(args, argc, 0) {
        UNDEF => 10,
        r => vm.to_int32(r)?,
    };
    if !(2..=36).contains(&radix) {
        return Err(vm.type_error("RangeError: a radix out of range"));
    }
    if radix == 10 {
        let t = vm.to_text(this)?;
        vm.make_room(4 + t.len() / 8)?;
        return Ok(vm.new_string(&t));
    }
    let t = exact_js_builtins_core::radix_string(to_f64(this), radix as u32);
    vm.make_room(4 + t.len() / 8)?;
    Ok(vm.new_string(t.as_bytes()))
}
pub unsafe fn number_to_fixed(vm: &mut Vm, this: V, args: *mut V, argc: usize) -> Run<V> {
    let this = vm.unwrapped(this);
    if !is_num(this) {
        return Err(vm.type_error("Number.prototype.toFixed of a value that is not a number"));
    }
    let digits = vm.to_number(arg(args, argc, 0))?;
    let digits = if digits.is_nan() { 0.0 } else { digits.trunc() };
    if !(0.0..=100.0).contains(&digits) {
        return Err(vm.type_error("RangeError: toFixed digits out of range"));
    }
    let x = to_f64(this);
    if !x.is_finite() || x.abs() >= 1e21 {
        let t = vm.to_text(this)?;
        vm.make_room(4 + t.len() / 8)?;
        return Ok(vm.new_string(&t));
    }
    let t = exact_js_builtins_core::fixed(x, digits as usize);
    vm.make_room(4 + t.len() / 8)?;
    Ok(vm.new_string(t.as_bytes()))
}
pub unsafe fn number_value_of(vm: &mut Vm, this: V, _: *mut V, _: usize) -> Run<V> {
    let this = vm.unwrapped(this);
    if !is_num(this) {
        return Err(vm.type_error("Number.prototype.valueOf of a value that is not a number"));
    }
    Ok(this)
}
