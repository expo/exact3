//! The built-ins the whole programs call in their timed calls, by the name
//! `js/vm` gives each. A carried heap's built-in records take these; every
//! other built-in refuses its call by name.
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
unsafe fn is_array(_: &mut Vm, _: V, args: *mut V, argc: usize) -> Run<V> {
    Ok(boolean(is_kind(arg(args, argc, 0), K_ARR)))
}

unsafe fn number(v: V) -> Option<f64> {
    if is_num(v) {
        Some(to_f64(v))
    } else {
        None
    }
}
unsafe fn is_nan(_: &mut Vm, _: V, args: *mut V, argc: usize) -> Run<V> {
    Ok(boolean(number(arg(args, argc, 0)).is_some_and(f64::is_nan)))
}
unsafe fn is_finite(_: &mut Vm, _: V, args: *mut V, argc: usize) -> Run<V> {
    Ok(boolean(
        number(arg(args, argc, 0)).is_some_and(f64::is_finite),
    ))
}
unsafe fn is_integer(_: &mut Vm, _: V, args: *mut V, argc: usize) -> Run<V> {
    Ok(boolean(
        number(arg(args, argc, 0)).is_some_and(|n| n.is_finite() && n == n.trunc()),
    ))
}
unsafe fn is_safe_integer(_: &mut Vm, _: V, args: *mut V, argc: usize) -> Run<V> {
    Ok(boolean(number(arg(args, argc, 0)).is_some_and(|n| {
        n.is_finite() && n == n.trunc() && n.abs() <= 9007199254740991.
    })))
}
/// The own enumerable string keys, in the order the record holds them.
unsafe fn keys(vm: &mut Vm, _: V, args: *mut V, argc: usize) -> Run<V> {
    let o = arg(args, argc, 0);
    let mut out = vec![];
    if is_kind(o, K_ARR) {
        return Err(vm.leaves_out("the keys of an array are left out"));
    }
    if is_obj(o) {
        // Keys that are array indices come first, in ascending order.
        let mut indices = vec![];
        for (k, attrs) in vm.charged_keys(*ptr(o) as u32)? {
            let key = vm.atom_values[k as usize];
            if attrs & A_HIDDEN == 0 && kind_of(ptr(key)) == K_STR {
                let b = vm.bytes(key);
                let index = b.len() < 10
                    && !b.is_empty()
                    && b.iter().all(u8::is_ascii_digit)
                    && (b[0] != b'0' || b.len() == 1);
                if index {
                    indices.push((std::str::from_utf8(b).unwrap().parse::<u32>().unwrap(), key));
                } else {
                    out.push(key);
                }
            }
        }
        indices.sort_by_key(|&(n, _)| n);
        out.splice(0..0, indices.into_iter().map(|(_, key)| key));
    }
    vm.make_room(8 + out.len())?;
    Ok(vm.array_from(&out))
}

/// `(array, iterable)`: the iterable's items appended; an array is the
/// one iterable taken.
unsafe fn append_iterable(vm: &mut Vm, _: V, args: *mut V, argc: usize) -> Run<V> {
    let from = arg(args, argc, 1);
    if !is_kind(from, K_ARR) || !is_kind(arg(args, argc, 0), K_ARR) {
        return Err(vm.leaves_out("spreading a value that is not an array is left out"));
    }
    let n = vm.array_len(from);
    vm.make_room(16 + 2 * (n + vm.array_len(arg(args, argc, 0))))?;
    for i in 0..n {
        vm.visit(1)?;
        let v = vm.array_get(*args.add(1), i);
        vm.array_push(*args, if v == HOLE { UNDEF } else { v });
    }
    Ok(*args)
}

/// `(items)`: the arguments object is the array of the arguments.
unsafe fn arguments(_: &mut Vm, _: V, args: *mut V, argc: usize) -> Run<V> {
    Ok(arg(args, argc, 0))
}
/// The calling function's argument count, its receiver not counted.
unsafe fn argument_count(vm: &mut Vm, _: V, _: *mut V, _: usize) -> Run<V> {
    Ok(int(((*vm.fp).argc as i32 - 1).max(0)))
}

unsafe fn require_coercible(vm: &mut Vm, _: V, args: *mut V, argc: usize) -> Run<V> {
    match arg(args, argc, 0) {
        UNDEF | NULL => Err(vm.type_error("the value is undefined or null")),
        v => Ok(v),
    }
}
/// The session's clock, which `js/vm` reads as zero in these readings.
unsafe fn now(_: &mut Vm, _: V, _: *mut V, _: usize) -> Run<V> {
    Ok(int(0))
}
/// An argument as a number without running a program: a primitive is
/// converted; an object, whose conversion would call its methods, is left
/// out here.
pub unsafe fn plain_number(vm: &mut Vm, v: V) -> Run<f64> {
    if is_obj(v) {
        return Err(vm.leaves_out("an object converted to a number here is left out"));
    }
    vm.to_number(v)
}
unsafe fn math(vm: &mut Vm, args: *mut V, argc: usize, f: fn(f64) -> f64) -> Run<V> {
    Ok(num(f(plain_number(vm, arg(args, argc, 0))?)))
}
unsafe fn floor(vm: &mut Vm, _: V, args: *mut V, argc: usize) -> Run<V> {
    math(vm, args, argc, f64::floor)
}
unsafe fn ceil(vm: &mut Vm, _: V, args: *mut V, argc: usize) -> Run<V> {
    math(vm, args, argc, f64::ceil)
}
unsafe fn trunc(vm: &mut Vm, _: V, args: *mut V, argc: usize) -> Run<V> {
    math(vm, args, argc, f64::trunc)
}
unsafe fn abs(vm: &mut Vm, _: V, args: *mut V, argc: usize) -> Run<V> {
    math(vm, args, argc, f64::abs)
}
unsafe fn sqrt(vm: &mut Vm, _: V, args: *mut V, argc: usize) -> Run<V> {
    math(vm, args, argc, f64::sqrt)
}
unsafe fn round(vm: &mut Vm, _: V, args: *mut V, argc: usize) -> Run<V> {
    math(vm, args, argc, |x| {
        if !x.is_finite() || x == 0.0 {
            x
        } else if (-0.5..0.0).contains(&x) {
            -0.0
        } else {
            let r = x.floor();
            if x - r >= 0.5 {
                r + 1.0
            } else {
                r
            }
        }
    })
}
/// `Math.min` and `Math.max`: every argument converted, in order; `-0` is
/// less than `+0`.
unsafe fn fold(vm: &mut Vm, args: *mut V, argc: usize, from: f64, less: bool) -> Run<V> {
    let mut out = from;
    for i in 0..argc {
        let x = plain_number(vm, *args.add(i))?;
        let before = |a: f64, b: f64| a < b || (a == 0.0 && b == 0.0 && a.is_sign_negative());
        out = if x.is_nan() || out.is_nan() {
            f64::NAN
        } else if before(x, out) == less {
            x
        } else {
            out
        };
    }
    Ok(num(out))
}
unsafe fn min(vm: &mut Vm, _: V, args: *mut V, argc: usize) -> Run<V> {
    fold(vm, args, argc, f64::INFINITY, true)
}
unsafe fn max(vm: &mut Vm, _: V, args: *mut V, argc: usize) -> Run<V> {
    fold(vm, args, argc, f64::NEG_INFINITY, false)
}
/// `%IteratorPrototype%[Symbol.iterator]`: the receiver, as it is.
unsafe fn identity(_: &mut Vm, this: V, _: *mut V, _: usize) -> Run<V> {
    Ok(this)
}
/// `Object.prototype.valueOf`: ToObject of the receiver.
unsafe fn value_of(vm: &mut Vm, this: V, _: *mut V, _: usize) -> Run<V> {
    if this == UNDEF || this == NULL {
        return Err(vm.type_error("Object.prototype.valueOf of undefined or null"));
    }
    if is_obj(this) {
        return Ok(this);
    }
    vm.wrapper(this)
}
unsafe fn has_own(vm: &mut Vm, this: V, args: *mut V, argc: usize) -> Run<V> {
    if !is_obj(this) {
        return Err(vm.leaves_out("hasOwnProperty of a value that is not a record is left out"));
    }
    Ok(boolean(match vm.key(arg(args, argc, 0))? {
        Err(atom) => vm.own(this, atom).is_some() || vm.lazy_own(this, atom)?,
        Ok(index) if is_kind(this, K_ARR) => {
            index < vm.array_len(this) && vm.array_get(this, index) != HOLE
        }
        Ok(_) if is_kind(this, K_OBJ) && *ptr(this) & (crate::typed::F_TYPED << 40) != 0 => {
            return Err(vm.leaves_out("hasOwnProperty of a typed array's index is left out"));
        }
        Ok(index) => {
            // A record's index key is its text's atom.
            let atom = vm.atom(index.to_string().as_bytes());
            vm.own(this, atom).is_some()
        }
    }))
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
unsafe fn stringify(vm: &mut Vm, _: V, args: *mut V, argc: usize) -> Run<V> {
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
/// The receiver's text as the sixteen-bit units a program indexes.
unsafe fn units(vm: &mut Vm, this: V) -> Run<Vec<u16>> {
    if !is_str(this) || kind_of(ptr(this)) != K_STR {
        return Err(vm.leaves_out("a string method on a value that is not a string is left out"));
    }
    vm.visit(*ptr(this).add(1))?;
    vm.counted(*ptr(this).add(1));
    Ok(crate::wtf8::units(vm.bytes(this)))
}
unsafe fn char_code_at(vm: &mut Vm, this: V, args: *mut V, argc: usize) -> Run<V> {
    let at = plain_number(vm, arg(args, argc, 0))?;
    let at = if at.is_nan() { 0.0 } else { at.trunc() };
    if is_str(this) && kind_of(ptr(this)) == K_STR && ascii(this) {
        // One byte a unit.
        let b = vm.bytes(this);
        return Ok(if at >= 0.0 && (at as usize) < b.len() {
            int(b[at as usize] as i32)
        } else {
            num(f64::NAN)
        });
    }
    let all = units(vm, this)?;
    Ok(if at >= 0.0 && (at as usize) < all.len() {
        int(all[at as usize] as i32)
    } else {
        num(f64::NAN)
    })
}
unsafe fn pop(vm: &mut Vm, this: V, _: *mut V, _: usize) -> Run<V> {
    crate::arrays::array(vm, this, "pop")?;
    let n = vm.array_len(this);
    if n == 0 {
        return Ok(UNDEF);
    }
    let v = vm.array_get(this, n - 1);
    *ptr(this).add(3) = (n - 1) as u64;
    Ok(if v == HOLE { UNDEF } else { v })
}
/// The receiver, an array, with room for `words` more: a built-in
/// allocates only after this, and holds no other record across it.
unsafe fn array_with_room(vm: &mut Vm, this: V, words: usize) -> Run<V> {
    crate::arrays::array(vm, this, "an array method")?;
    let at = vm.scratch.len();
    vm.scratch.push(this);
    let room = vm.make_room(words + 2 * vm.array_len(this) + 16);
    let a = vm.scratch[at];
    vm.scratch.truncate(at);
    room?;
    Ok(a)
}
unsafe fn items(vm: &Vm, a: V) -> Vec<V> {
    (0..vm.array_len(a)).map(|i| vm.array_get(a, i)).collect()
}
/// An index counted from the end when negative, held to the length.
unsafe fn relative(vm: &mut Vm, v: V, len: usize, absent: usize) -> Run<usize> {
    if v == UNDEF {
        return Ok(absent);
    }
    let n = plain_number(vm, v)?;
    let n = if n.is_nan() { 0.0 } else { n.trunc() };
    Ok(if n < 0.0 {
        (len as f64 + n).max(0.0) as usize
    } else {
        n.min(len as f64) as usize
    })
}
unsafe fn refill(vm: &mut Vm, a: V, with: &[V]) {
    *ptr(a).add(3) = 0;
    for &v in with {
        vm.array_push(a, v);
    }
}
unsafe fn splice(vm: &mut Vm, this: V, args: *mut V, argc: usize) -> Run<V> {
    let this = crate::arrays::plain_species(vm, this)?;
    if is_kind(this, K_ARR) {
        vm.visit(vm.array_len(this) as u64 + argc as u64)?;
    }
    let a = array_with_room(vm, this, 2 * argc)?;
    let all = items(vm, a);
    let start = relative(vm, arg(args, argc, 0), all.len(), 0)?;
    let delete = match argc {
        0 => 0,
        1 => all.len() - start,
        _ => {
            let n = plain_number(vm, arg(args, argc, 1))?;
            let n = if n.is_nan() { 0.0 } else { n.trunc() };
            n.max(0.0).min((all.len() - start) as f64) as usize
        }
    };
    let removed = vm.array_from(&all[start..start + delete]);
    let mut kept = all[..start].to_vec();
    for i in 2..argc {
        vm.visit(1)?;
        kept.push(*args.add(i));
    }
    kept.extend_from_slice(&all[start + delete..]);
    refill(vm, a, &kept);
    Ok(removed)
}
unsafe fn slice(vm: &mut Vm, this: V, args: *mut V, argc: usize) -> Run<V> {
    let this = crate::arrays::plain_species(vm, this)?;
    let a = array_with_room(vm, this, 0)?;
    let all = items(vm, a);
    let from = relative(vm, arg(args, argc, 0), all.len(), 0)?;
    let to = relative(vm, arg(args, argc, 1), all.len(), all.len())?.max(from);
    Ok(vm.array_from(&all[from..to]))
}
unsafe fn shift(vm: &mut Vm, this: V, _: *mut V, _: usize) -> Run<V> {
    let a = array_with_room(vm, this, 0)?;
    let all = items(vm, a);
    let Some((&first, rest)) = all.split_first() else {
        return Ok(UNDEF);
    };
    refill(vm, a, rest);
    Ok(if first == HOLE { UNDEF } else { first })
}
unsafe fn unshift(vm: &mut Vm, this: V, args: *mut V, argc: usize) -> Run<V> {
    let a = array_with_room(vm, this, 2 * argc)?;
    let mut all: Vec<V> = (0..argc).map(|i| *args.add(i)).collect();
    all.extend(items(vm, a));
    refill(vm, a, &all);
    Ok(int(all.len() as i32))
}
unsafe fn concat(vm: &mut Vm, this: V, args: *mut V, argc: usize) -> Run<V> {
    // The floor spreads arrays and nothing else: a value that says
    // otherwise is refused.
    let spreadable = vm.atom(b"\0Symbol.isConcatSpreadable");
    for v in std::iter::once(this).chain((0..argc).map(|i| *args.add(i))) {
        if is_obj(v) && vm.find(v, spreadable).is_some() {
            return Err(vm.leaves_out("Symbol.isConcatSpreadable is left out"));
        }
    }
    let this = crate::arrays::plain_species(vm, this)?;
    let mut words = 0;
    for i in 0..argc {
        vm.visit(1)?;
        let v = *args.add(i);
        words += if is_kind(v, K_ARR) {
            vm.array_len(v)
        } else {
            1
        };
    }
    let a = array_with_room(vm, this, words)?;
    let mut all = items(vm, a);
    for i in 0..argc {
        vm.visit(1)?;
        let v = *args.add(i);
        if is_kind(v, K_ARR) {
            all.extend(items(vm, v));
        } else {
            all.push(v);
        }
    }
    Ok(vm.array_from(&all))
}
// A map is its keys and values in insertion order, searched in order: the
// whole programs' maps are small and their timed calls barely touch them.
const MAP_ROWS: usize = 2;
const MAP_USED: usize = 3;
/// Equal as a map's keys are: as `===`, and a NaN is a NaN.
unsafe fn same(vm: &Vm, a: V, b: V) -> bool {
    vm.strict_eq(a, b) || (number(a).is_some_and(f64::is_nan) && number(b).is_some_and(f64::is_nan))
}
unsafe fn map_find(vm: &mut Vm, m: V, key: V) -> Option<usize> {
    let rows = *ptr(m).add(MAP_ROWS);
    let used = as_int(*ptr(m).add(MAP_USED)) as usize;
    (0..used)
        .step_by(2)
        .find(|&i| same(vm, *ptr(rows).add(2 + i), key))
}
pub unsafe fn map_put(vm: &mut Vm, m: V, key: V, value: V) {
    if let Some(i) = map_find(vm, m, key) {
        *ptr(*ptr(m).add(MAP_ROWS)).add(3 + i) = value;
        return;
    }
    let used = as_int(*ptr(m).add(MAP_USED)) as usize;
    let rows = *ptr(m).add(MAP_ROWS);
    let cap = if rows == UNDEF {
        0
    } else {
        *ptr(rows).add(1) as usize
    };
    if used + 2 > cap {
        let grown = vm.new_slots((cap * 2).max(8));
        if cap > 0 {
            let rows = *ptr(m).add(MAP_ROWS);
            std::ptr::copy_nonoverlapping(ptr(rows).add(2), ptr(grown).add(2), used);
        }
        *ptr(m).add(MAP_ROWS) = grown;
    }
    let rows = *ptr(m).add(MAP_ROWS);
    *ptr(rows).add(2 + used) = key;
    *ptr(rows).add(3 + used) = value;
    *ptr(m).add(MAP_USED) = int(used as i32 + 2);
}
/// A collection record's kind, in its header's flags: a set's bit and a
/// weak collection's bit (a map has neither).
pub const F_SET: u64 = F_CLASS;
pub const F_WEAK: u64 = F_ASYNC;
/// The receiver, when it is a collection of the kind the method is of.
unsafe fn collection_of(vm: &mut Vm, this: V, set: bool, weak: bool) -> Run<()> {
    if is_kind(this, K_MAP) {
        let f = *ptr(this) >> 40;
        if (f & F_SET != 0) == set && (f & F_WEAK != 0) == weak {
            return Ok(());
        }
    }
    Err(vm.type_error("the receiver is not a collection of the method's kind"))
}
/// A weak collection's key: a record; a symbol is left out.
unsafe fn weak_key(vm: &mut Vm, args: *mut V, argc: usize) -> Run<()> {
    let k = arg(args, argc, 0);
    if is_obj(k) {
        Ok(())
    } else if is_heap(k) && kind_of(ptr(k)) == K_SYM {
        Err(vm.leaves_out("a symbol held weakly is left out"))
    } else {
        Err(vm.type_error("a weak collection's key that is not an object"))
    }
}
macro_rules! of_kind {
    ($($name:ident = $f:path, $set:expr, $weak:expr, $key:expr;)*) => {$(
        unsafe fn $name(vm: &mut Vm, this: V, args: *mut V, argc: usize) -> Run<V> {
            collection_of(vm, this, $set, $weak)?;
            if $key {
                weak_key(vm, args, argc)?;
            }
            $f(vm, this, args, argc)
        }
    )*};
}
of_kind! {
    map_get_ = map_get, false, false, false;
    map_has_ = map_has, false, false, false;
    map_set_ = map_set, false, false, false;
    map_delete_ = map_delete, false, false, false;
    map_size_ = map_size, false, false, false;
    map_clear_ = map_clear, false, false, false;
    map_for_each_ = map_for_each, false, false, false;
    map_keys_ = crate::reflect::keys, false, false, false;
    map_values_ = crate::reflect::values, false, false, false;
    map_entries_ = crate::reflect::entries, false, false, false;
    set_has_ = map_has, true, false, false;
    set_add_ = set_add, true, false, false;
    set_delete_ = map_delete, true, false, false;
    set_size_ = map_size, true, false, false;
    set_clear_ = map_clear, true, false, false;
    set_for_each_ = map_for_each, true, false, false;
    set_values_ = crate::reflect::values, true, false, false;
    set_entries_ = crate::reflect::entries, true, false, false;
    weak_map_get_ = map_get, false, true, false;
    weak_map_has_ = map_has, false, true, false;
    weak_map_set_ = map_set, false, true, true;
    weak_map_delete_ = map_delete, false, true, false;
    weak_set_has_ = map_has, true, true, false;
    weak_set_add_ = set_add, true, true, true;
    weak_set_delete_ = map_delete, true, true, false;
}
unsafe fn map_of(vm: &mut Vm, this: V) -> Run<V> {
    if is_kind(this, K_MAP) {
        Ok(this)
    } else {
        Err(vm.type_error("the receiver is not a map or a set"))
    }
}
unsafe fn map_get(vm: &mut Vm, this: V, args: *mut V, argc: usize) -> Run<V> {
    let m = map_of(vm, this)?;
    Ok(match map_find(vm, m, arg(args, argc, 0)) {
        Some(i) => *ptr(*ptr(m).add(MAP_ROWS)).add(3 + i),
        None => UNDEF,
    })
}
unsafe fn map_has(vm: &mut Vm, this: V, args: *mut V, argc: usize) -> Run<V> {
    let m = map_of(vm, this)?;
    Ok(boolean(map_find(vm, m, arg(args, argc, 0)).is_some()))
}
unsafe fn map_set(vm: &mut Vm, this: V, args: *mut V, argc: usize) -> Run<V> {
    map_of(vm, this)?;
    let at = vm.scratch.len();
    vm.scratch.push(this);
    let room = vm.make_room(16 + 4 * as_int(*ptr(this).add(MAP_USED)) as usize);
    let m = vm.scratch[at];
    vm.scratch.truncate(at);
    room?;
    map_put(vm, m, arg(args, argc, 0), arg(args, argc, 1));
    Ok(m)
}
unsafe fn set_add(vm: &mut Vm, this: V, args: *mut V, argc: usize) -> Run<V> {
    map_of(vm, this)?;
    let at = vm.scratch.len();
    vm.scratch.push(this);
    let room = vm.make_room(16 + 4 * as_int(*ptr(this).add(MAP_USED)) as usize);
    let m = vm.scratch[at];
    vm.scratch.truncate(at);
    room?;
    map_put(vm, m, arg(args, argc, 0), arg(args, argc, 0));
    Ok(m)
}
unsafe fn map_delete(vm: &mut Vm, this: V, args: *mut V, argc: usize) -> Run<V> {
    let m = map_of(vm, this)?;
    let Some(i) = map_find(vm, m, arg(args, argc, 0)) else {
        return Ok(FALSE);
    };
    let rows = ptr(*ptr(m).add(MAP_ROWS)).add(2);
    let used = as_int(*ptr(m).add(MAP_USED)) as usize;
    std::ptr::copy(rows.add(i + 2), rows.add(i), used - i - 2);
    *ptr(m).add(MAP_USED) = int(used as i32 - 2);
    Ok(TRUE)
}
/// `clear()`: no entries left.
unsafe fn map_clear(vm: &mut Vm, this: V, _: *mut V, _: usize) -> Run<V> {
    let m = map_of(vm, this)?;
    vm.visit(as_int(*ptr(m).add(MAP_USED)) as u64)?;
    *ptr(m).add(MAP_USED) = int(0);
    Ok(UNDEF)
}
unsafe fn map_size(vm: &mut Vm, this: V, _: *mut V, _: usize) -> Run<V> {
    let m = map_of(vm, this)?;
    Ok(int(as_int(*ptr(m).add(MAP_USED)) / 2))
}
/// `forEach(callback)`: the callback takes the value, the key and the map.
unsafe fn map_for_each(vm: &mut Vm, this: V, args: *mut V, argc: usize) -> Run<V> {
    map_of(vm, this)?;
    if argc == 0 {
        return Err(vm.type_error("forEach without a callback"));
    }
    let at = vm.scratch.len();
    vm.scratch.push(this);
    let mut i = 0;
    while i < as_int(*ptr(vm.scratch[at]).add(MAP_USED)) as usize {
        vm.visit(1)?;
        let m = vm.scratch[at];
        let rows = ptr(*ptr(m).add(MAP_ROWS));
        let (k, v) = (*rows.add(2 + i), *rows.add(3 + i));
        if let Err(e) = vm.call(*args, UNDEF, &[v, k, m]) {
            vm.scratch.truncate(at);
            return Err(e);
        }
        i += 2;
    }
    vm.scratch.truncate(at);
    Ok(UNDEF)
}

/// `(object, key, value)`: an own, writable, enumerable property.
unsafe fn public_field(vm: &mut Vm, _: V, args: *mut V, argc: usize) -> Run<V> {
    vm.make_room(64)?;
    let atom = match vm.key(arg(args, argc, 1))? {
        Err(atom) => atom,
        Ok(index) => vm.atom(index.to_string().as_bytes()),
    };
    let o = arg(args, argc, 0);
    if !is_obj(o) || kind_of(ptr(o)) == K_ARR {
        return Err(vm.type_error("a field on a value that is not a plain record"));
    }
    vm.define(o, atom, 0, arg(args, argc, 2));
    Ok(UNDEF)
}
/// A private name is a symbol no program can reach, and a private field
/// a hidden property under it.
unsafe fn private_name(vm: &mut Vm, _: V, args: *mut V, argc: usize) -> Run<V> {
    vm.make_room(16)?;
    Ok(vm.new_symbol(arg(args, argc, 0)))
}
unsafe fn private_slot(vm: &mut Vm, args: *mut V, argc: usize) -> Run<Option<*mut V>> {
    let (o, k) = (arg(args, argc, 0), arg(args, argc, 1));
    if !is_obj(o) || !is_str(k) || kind_of(ptr(k)) != K_SYM {
        return Err(vm.type_error("a private field of a value that is not an object"));
    }
    let atom = vm.atom_of(k);
    Ok(match vm.own(o, atom) {
        Some((slot, attrs, _)) if attrs & A_ACCESSOR == 0 => Some(slot),
        _ => None,
    })
}
unsafe fn private_field(vm: &mut Vm, _: V, args: *mut V, argc: usize) -> Run<V> {
    vm.make_room(64)?;
    if private_slot(vm, args, argc)?.is_some() || kind_of(ptr(*args)) == K_ARR {
        return Err(vm.type_error("a private field defined twice"));
    }
    let atom = vm.atom_of(*args.add(1));
    vm.add(*args, atom, A_HIDDEN | A_FIXED, arg(args, argc, 2));
    Ok(arg(args, argc, 2))
}
unsafe fn private_get(vm: &mut Vm, _: V, args: *mut V, argc: usize) -> Run<V> {
    match private_slot(vm, args, argc)? {
        Some(slot) => Ok(*slot),
        None => Err(vm.type_error("a private field the object does not have")),
    }
}
unsafe fn private_set(vm: &mut Vm, _: V, args: *mut V, argc: usize) -> Run<V> {
    match private_slot(vm, args, argc)? {
        Some(slot) => {
            *slot = arg(args, argc, 2);
            Ok(*slot)
        }
        None => Err(vm.type_error("a private field the object does not have")),
    }
}
/// A string, a symbol or a number is its own property key.
unsafe fn property_key(vm: &mut Vm, _: V, args: *mut V, argc: usize) -> Run<V> {
    let k = arg(args, argc, 0);
    if is_str(k) || is_num(k) {
        Ok(k)
    } else {
        // ToPropertyKey: the key's text, or the symbol a record gives.
        let a = crate::forms::key_atom(vm, k)?;
        Ok(vm.atom_values[a as usize])
    }
}
/// `(target, source)`: the source's own enumerable properties copied.
unsafe fn copy_data(vm: &mut Vm, _: V, args: *mut V, argc: usize) -> Run<V> {
    let from = arg(args, argc, 1);
    if is_obj(from) {
        if kind_of(ptr(from)) != K_OBJ {
            return Err(vm.leaves_out("spreading a record that is not plain is left out"));
        }
        let keys = vm.charged_keys(*ptr(from) as u32)?;
        vm.make_room(64 + 4 * keys.len())?;
        for (i, (k, attrs)) in keys.into_iter().enumerate() {
            if attrs & A_HIDDEN != 0 {
                continue;
            }
            if attrs & A_ACCESSOR != 0 {
                return Err(vm.leaves_out("spreading an accessor is left out"));
            }
            let v = *vm.slot(ptr(*args.add(1)), i as u32);
            vm.define(*args, k, 0, v);
        }
    }
    Ok(arg(args, argc, 0))
}

// An iterator record is three slots: the iterator, its `next`, and whether
// it has finished. An array iterated by its own method is its own
// iterator, the second slot counting its index.
unsafe fn iterator_record(vm: &mut Vm, _: V, args: *mut V, argc: usize) -> Run<V> {
    vm.make_room(16)?;
    let from = arg(args, argc, 0);
    let quick = if is_kind(from, K_ARR) {
        vm.array_iterates_plainly(from)
    } else {
        None
    };
    let method = if quick == Some(true) {
        UNDEF
    } else {
        vm.get(from, vm.iterator_atom)?
    };
    if is_kind(*args, K_ARR) && (quick == Some(true) || vm.plain_array_iteration(method)) {
        // The array stepped by index, as its own iterator would step it.
        vm.make_room(16)?;
        let r = vm.new_slots(3);
        *ptr(r).add(2) = *args;
        *ptr(r).add(3) = int(0);
        *ptr(r).add(4) = FALSE;
        return Ok(r);
    }
    let iterator = vm.call(method, *args, &[])?;
    if !is_obj(iterator) {
        return Err(vm.type_error("an iterator that is not an object"));
    }
    let at = vm.scratch.len();
    vm.scratch.push(iterator);
    let next = vm.get(iterator, vm.next_atom);
    let iterator = vm.scratch[at];
    vm.scratch.truncate(at);
    let next = next?;
    vm.scratch.extend_from_slice(&[iterator, next]);
    let room = vm.make_room(16);
    let (iterator, next) = (vm.scratch[at], vm.scratch[at + 1]);
    vm.scratch.truncate(at);
    room?;
    let r = vm.new_slots(3);
    *ptr(r).add(2) = iterator;
    *ptr(r).add(3) = next;
    *ptr(r).add(4) = FALSE;
    Ok(r)
}
/// A sync iterator record of `v`, for a caller that is not a call.
pub unsafe fn sync_record(vm: &mut Vm, v: V) -> Run<V> {
    let at = vm.scratch.len();
    vm.scratch.push(v);
    let args = vm.scratch.as_mut_ptr().add(at);
    let out = iterator_record(vm, UNDEF, args, 1);
    vm.scratch.truncate(at);
    out
}
/// `(record, mode, received)`: the inner iterator's `next`, `return` or
/// `throw`, answering its result object.
unsafe fn delegate_next(vm: &mut Vm, _: V, args: *mut V, argc: usize) -> Run<V> {
    // The compiler passes the inner iterator itself; an older one passed
    // its record.
    let first = arg(args, argc, 0);
    let (mode, received) = (arg(args, argc, 1), arg(args, argc, 2));
    let record = is_kind(first, K_SLOTS);
    let iterator = if record { *ptr(first).add(2) } else { first };
    if is_kind(iterator, K_ARR) {
        return Err(vm.leaves_out("delegating to an array is left out"));
    }
    let at = vm.scratch.len();
    vm.scratch.extend_from_slice(&[iterator, received]);
    let out = (|| match as_int(mode) {
        0 if record => vm.call(*ptr(*args).add(3), vm.scratch[at], &[vm.scratch[at + 1]]),
        0 => {
            let next = vm.get(vm.scratch[at], vm.next_atom)?;
            vm.call(next, vm.scratch[at], &[vm.scratch[at + 1]])
        }
        kind => {
            let name = vm.atom(if kind == 1 { b"return" } else { b"throw" });
            let method = vm.get(vm.scratch[at], name)?;
            if method == UNDEF && kind == 1 {
                vm.make_room(8)?;
                return Ok(crate::generator::result(vm, vm.scratch[at + 1], true));
            }
            if method == UNDEF {
                return Err(vm.type_error("the inner iterator has no throw"));
            }
            vm.call(method, vm.scratch[at], &[vm.scratch[at + 1]])
        }
    })();
    vm.scratch.truncate(at);
    let out = out?;
    if !is_obj(out) {
        return Err(vm.type_error("an iterator result that is not an object"));
    }
    Ok(out)
}
/// `(record, used)`: the next value, undefined once the iterator is done.
unsafe fn iterator_next_value(vm: &mut Vm, _: V, args: *mut V, argc: usize) -> Run<V> {
    let record = arg(args, argc, 0);
    let p = ptr(record);
    if *p.add(4) == TRUE {
        return Ok(UNDEF);
    }
    let iterator = *p.add(2);
    if is_kind(iterator, K_ARR) {
        let i = as_int(*p.add(3)) as usize;
        if i >= vm.array_len(iterator) {
            *p.add(4) = TRUE;
            return Ok(UNDEF);
        }
        *p.add(3) = int(i as i32 + 1);
        let v = vm.array_get(iterator, i);
        return Ok(if v == HOLE { UNDEF } else { v });
    }
    // A step that throws, at `next`, `done` or `value`, leaves the record
    // done: no `return` is called for it.
    let stepped = (|| -> Run<V> {
        let out = vm.call(*p.add(3), iterator, &[])?;
        if !is_obj(out) {
            return Err(vm.type_error("an iterator result that is not an object"));
        }
        let at = vm.scratch.len();
        vm.scratch.push(out);
        let done = vm.get(out, vm.done_atom);
        let out = vm.scratch[at];
        vm.scratch.truncate(at);
        if vm.truthy(done?) {
            *ptr(*args).add(4) = TRUE;
            return Ok(UNDEF);
        }
        vm.get(out, vm.value_atom)
    })();
    if stepped.is_err() && vm.status == crate::heap::Status::Running {
        *ptr(*args).add(4) = TRUE;
    }
    stepped
}
unsafe fn iterator_close(vm: &mut Vm, _: V, args: *mut V, argc: usize) -> Run<V> {
    let p = ptr(arg(args, argc, 0));
    let iterator = *p.add(2);
    if *p.add(4) == TRUE || is_kind(iterator, K_ARR) {
        return Ok(UNDEF);
    }
    *p.add(4) = TRUE;
    let name = vm.atom(b"return");
    let method = vm.get(iterator, name)?;
    if method != UNDEF && method != NULL {
        // A `return` that answers no object is a TypeError; on a throw's
        // path the compiled handler keeps the first throw.
        let r = vm.call(method, *ptr(*args).add(2), &[])?;
        if !is_obj(r) {
            return Err(vm.type_error("an iterator's return answered no object"));
        }
    }
    Ok(UNDEF)
}

/// `Object.create(prototype)`, without a second argument.
unsafe fn create(vm: &mut Vm, _: V, args: *mut V, argc: usize) -> Run<V> {
    let proto = arg(args, argc, 0);
    if (!is_obj(proto) && proto != NULL) || arg(args, argc, 1) != UNDEF {
        return Err(vm.leaves_out("Object.create with properties is left out"));
    }
    vm.make_room(16)?;
    let shape = vm.root_shape(*args, K_OBJ, 4);
    Ok(vm.new_object(shape))
}
/// `Object.getPrototypeOf(v)`: a primitive's is its class's prototype.
unsafe fn get_prototype_of(vm: &mut Vm, _: V, args: *mut V, argc: usize) -> Run<V> {
    let v = arg(args, argc, 0);
    if v == UNDEF || v == NULL {
        return Err(vm.type_error("Object.getPrototypeOf of undefined or null"));
    }
    if !is_obj(v) {
        return Ok(if is_str(v) && kind_of(ptr(v)) == K_STR {
            vm.string_proto
        } else if is_num(v) {
            vm.collection_proto(b"Number")
        } else if v >> 48 == T_BOOL >> 48 {
            vm.collection_proto(b"Boolean")
        } else if crate::bigints::is_big(v) {
            vm.collection_proto(b"BigInt")
        } else {
            vm.collection_proto(b"Symbol")
        });
    }
    builtin_proto(vm, v)
}
/// `Reflect.getPrototypeOf(o)`: an object's only.
unsafe fn reflect_get_prototype_of(vm: &mut Vm, _: V, args: *mut V, argc: usize) -> Run<V> {
    let v = arg(args, argc, 0);
    if !is_obj(v) {
        return Err(vm.type_error("Reflect.getPrototypeOf of a value that is not an object"));
    }
    builtin_proto(vm, v)
}
/// A record's prototype; the floor keeps `Math`, `JSON` and `Reflect` as
/// built-in records under the function prototype, and every error class
/// alike, where the language has them under `Object.prototype` and under
/// `Error`.
unsafe fn builtin_proto(vm: &mut Vm, v: V) -> Run<V> {
    if is_kind(v, K_NATIVE) {
        let name = vm.bytes(*ptr(v).add(3)).to_vec();
        if matches!(name.as_slice(), b"Math" | b"JSON" | b"Reflect" | b"Atomics") {
            return Ok(vm.object_proto);
        }
        let text = String::from_utf8_lossy(&name);
        if text != "Error" && crate::objects::ERRORS.contains(&text.as_ref()) {
            return Ok(vm.error_ctor(b"Error"));
        }
    }
    Ok(vm.proto_of(v))
}
/// Sets a record's prototype as `[[SetPrototypeOf]]` does: whether it was
/// set (an unchanged prototype is), refusing a cycle, a record that is not
/// extensible, and the immutable `Object.prototype`.
pub unsafe fn try_set_proto(vm: &mut Vm, o: V, proto: V) -> Run<bool> {
    if vm.is_proxy(o) || (is_obj(proto) && vm.is_proxy(proto)) {
        return Err(vm.leaves_out("setting the prototype of a proxy is left out"));
    }
    if vm.proto_of(o) == proto {
        return Ok(true);
    }
    if o == vm.object_proto || *ptr(o) & (F_NOEXT << 40) != 0 {
        return Ok(false);
    }
    let mut p = proto;
    while is_obj(p) {
        vm.visit(1)?;
        if p == o {
            return Ok(false);
        }
        p = vm.proto_of(p);
    }
    vm.set_proto(o, proto);
    Ok(true)
}
/// `Object.is(x, y)`: SameValue.
unsafe fn object_is(vm: &mut Vm, _: V, args: *mut V, argc: usize) -> Run<V> {
    let (x, y) = (arg(args, argc, 0), arg(args, argc, 1));
    if is_num(x) && is_num(y) {
        let (a, b) = (to_f64(x), to_f64(y));
        return Ok(boolean(
            (a.is_nan() && b.is_nan()) || (a == b && a.is_sign_negative() == b.is_sign_negative()),
        ));
    }
    Ok(boolean(vm.strict_eq(x, y)))
}
/// `Object.setPrototypeOf(o, proto)`.
unsafe fn set_prototype_of(vm: &mut Vm, _: V, args: *mut V, argc: usize) -> Run<V> {
    let (o, proto) = (arg(args, argc, 0), arg(args, argc, 1));
    if o == UNDEF || o == NULL {
        return Err(vm.type_error("Object.setPrototypeOf of undefined or null"));
    }
    if !is_obj(proto) && proto != NULL {
        return Err(vm.type_error("a prototype that is neither an object nor null"));
    }
    if is_obj(o) && !try_set_proto(vm, o, proto)? {
        return Err(vm.type_error("the prototype cannot be set"));
    }
    Ok(o)
}
/// `String.prototype.normalize(form)`: ASCII text is its own form under
/// every form; other text is left out, as the normalizer's interface is
/// bound to js/vm's realm.
unsafe fn normalize(vm: &mut Vm, this: V, args: *mut V, argc: usize) -> Run<V> {
    let text = vm.to_text(this)?;
    let form = arg(args, argc, 0);
    if form != UNDEF {
        vm.scratch.push(this);
        let f = vm.to_text(form);
        vm.scratch.pop();
        if !matches!(f?.as_slice(), b"NFC" | b"NFD" | b"NFKC" | b"NFKD") {
            return Err(vm.type_error("RangeError: an unknown normalization form"));
        }
    }
    if !text.is_ascii() {
        return Err(vm.leaves_out("normalizing text that is not ASCII is left out"));
    }
    vm.make_room(4 + text.len() / 8)?;
    Ok(vm.new_string(&text))
}
/// `Symbol.prototype.valueOf`: the symbol, or the one its wrapper holds.
unsafe fn symbol_value_of(vm: &mut Vm, this: V, _: *mut V, _: usize) -> Run<V> {
    let v = vm.unwrapped(this);
    if is_str(v) && kind_of(ptr(v)) == K_SYM {
        Ok(v)
    } else {
        Err(vm.type_error("Symbol.prototype.valueOf of a value that is not a symbol"))
    }
}
/// `\0protoLiteral(object, value)`: an object literal's `__proto__: value`
/// sets the fresh literal's prototype when the value is an object or
/// null, and is ignored otherwise.
pub unsafe fn proto_literal(vm: &mut Vm, _: V, args: *mut V, argc: usize) -> Run<V> {
    let (o, proto) = (arg(args, argc, 0), arg(args, argc, 1));
    if is_obj(o) && (is_obj(proto) || proto == NULL) && !try_set_proto(vm, o, proto)? {
        return Err(vm.type_error("the prototype cannot be set"));
    }
    Ok(UNDEF)
}
/// `Reflect.setPrototypeOf(o, proto)`.
unsafe fn reflect_set_prototype_of(vm: &mut Vm, _: V, args: *mut V, argc: usize) -> Run<V> {
    let (o, proto) = (arg(args, argc, 0), arg(args, argc, 1));
    if !is_obj(o) {
        return Err(vm.type_error("Reflect.setPrototypeOf of a value that is not an object"));
    }
    if !is_obj(proto) && proto != NULL {
        return Err(vm.type_error("a prototype that is neither an object nor null"));
    }
    Ok(boolean(try_set_proto(vm, o, proto)?))
}
/// `Object.assign(target, ...sources)` over plain sources.
unsafe fn assign(vm: &mut Vm, _: V, args: *mut V, argc: usize) -> Run<V> {
    for s in 1..argc {
        let from = *args.add(s);
        if !is_obj(from) {
            continue;
        }
        if kind_of(ptr(from)) != K_OBJ {
            return Err(vm.leaves_out("assigning from a record that is not plain is left out"));
        }
        let keys = vm.charged_keys(*ptr(from) as u32)?;
        for (i, (k, attrs)) in keys.into_iter().enumerate() {
            if attrs & A_HIDDEN != 0 {
                continue;
            }
            if attrs & A_ACCESSOR != 0 {
                return Err(vm.leaves_out("assigning from an accessor is left out"));
            }
            vm.make_room(64)?;
            let v = *vm.slot(ptr(*args.add(s)), i as u32);
            vm.set_site(std::ptr::null_mut(), *args, k, v)?;
        }
    }
    Ok(arg(args, argc, 0))
}

/// `String(v)`: the text of any value but a symbol, whose text is its
/// description.
unsafe fn string_call(vm: &mut Vm, _: V, args: *mut V, argc: usize) -> Run<V> {
    let v = arg(args, argc, 0);
    if argc == 0 {
        return Ok(vm.intern(b""));
    }
    if is_str(v) && kind_of(ptr(v)) == K_STR {
        return Ok(v);
    }
    if is_str(v) && kind_of(ptr(v)) == K_SYM {
        let description = *ptr(v).add(1);
        let mut text = b"Symbol(".to_vec();
        if is_str(description) && kind_of(ptr(description)) == K_STR {
            text.extend_from_slice(vm.bytes(description));
        }
        text.push(b')');
        vm.make_room(4 + text.len() / 8)?;
        return Ok(vm.new_string(&text));
    }
    let text = vm.to_text(v)?;
    vm.make_room(4 + text.len() / 8)?;
    Ok(vm.new_string(&text))
}
/// `Number(v)`.
unsafe fn number_call(vm: &mut Vm, _: V, args: *mut V, argc: usize) -> Run<V> {
    if argc == 0 {
        return Ok(int(0));
    }
    let v = vm.primitive(arg(args, argc, 0), false)?;
    if crate::bigints::is_big(v) {
        return Ok(num(vm.big_number(v)?));
    }
    Ok(num(vm.to_number(v)?))
}
/// `Boolean(v)`.
unsafe fn boolean_call(vm: &mut Vm, _: V, args: *mut V, argc: usize) -> Run<V> {
    Ok(boolean(vm.truthy(arg(args, argc, 0))))
}
pub const TABLE: &[(Native, &str)] = &[
    (crate::reflect::create, "Object.create"),
    (get_prototype_of, "Object.getPrototypeOf"),
    (set_prototype_of, "Object.setPrototypeOf"),
    (object_is, "Object.is"),
    (reflect_set_prototype_of, "Reflect.setPrototypeOf"),
    (assign, "Object.assign"),
    (public_field, "\0publicField"),
    (property_key, "\0propertyKey"),
    (private_name, "\0privateName"),
    (private_field, "\0privateField"),
    (private_get, "\0privateGet"),
    (private_set, "\0privateSet"),
    (copy_data, "\0copyDataProperties"),
    (crate::reflect::object_rest, "\0objectRest"),
    (iterator_record, "\0iteratorRecord"),
    (crate::asynciter::record, "\0asyncIteratorRecord"),
    (crate::asynciter::protocol, "\0asyncIteratorProtocol"),
    (crate::asynciter::next, "\0asyncIteratorNext"),
    (crate::asynciter::close, "\0asyncIteratorClose"),
    (crate::asynciter::from_sync_ok, "\0asyncFromSyncOk"),
    (crate::asynciter::from_sync_err, "\0asyncFromSyncErr"),
    (delegate_next, "\0delegateNext"),
    (iterator_next_value, "\0iteratorNextValue"),
    (iterator_close, "\0iteratorClose"),
    (require_coercible, "\0requireCoercible"),
    (now, "Date.now"),
    (crate::arrays::for_each, "array.forEach"),
    (pop, "array.pop"),
    (char_code_at, "string.charCodeAt"),
    (stringify, "JSON.stringify"),
    (crate::json::parse, "JSON.parse"),
    (value_of, "object.valueOf"),
    (identity, "global.\0iteratorIdentity"),
    (has_own, "object.hasOwnProperty"),
    (floor, "Math.floor"),
    (ceil, "Math.ceil"),
    (trunc, "Math.trunc"),
    (abs, "Math.abs"),
    (sqrt, "Math.sqrt"),
    (round, "Math.round"),
    (min, "Math.min"),
    (max, "Math.max"),
    (splice, "array.splice"),
    (slice, "array.slice"),
    (shift, "array.shift"),
    (unshift, "array.unshift"),
    (concat, "array.concat"),
    (crate::arrays::index_of, "array.indexOf"),
    (crate::arrays::includes, "array.includes"),
    (map_get_, "map.get"),
    (map_has_, "map.has"),
    (map_set_, "map.set"),
    (map_delete_, "map.delete"),
    (map_size_, "map.size"),
    (map_clear_, "map.clear"),
    (set_clear_, "set.clear"),
    (crate::dataview::get_int8, "dataView.getInt8"),
    (crate::dataview::get_big_int64, "dataView.getBigInt64"),
    (crate::dataview::set_big_int64, "dataView.setBigInt64"),
    (crate::dataview::get_big_uint64, "dataView.getBigUint64"),
    (crate::dataview::set_big_uint64, "dataView.setBigUint64"),
    (crate::dataview::set_int8, "dataView.setInt8"),
    (crate::dataview::get_uint8, "dataView.getUint8"),
    (crate::dataview::set_uint8, "dataView.setUint8"),
    (crate::dataview::get_int16, "dataView.getInt16"),
    (crate::dataview::set_int16, "dataView.setInt16"),
    (crate::dataview::get_uint16, "dataView.getUint16"),
    (crate::dataview::set_uint16, "dataView.setUint16"),
    (crate::dataview::get_int32, "dataView.getInt32"),
    (crate::dataview::set_int32, "dataView.setInt32"),
    (crate::dataview::get_uint32, "dataView.getUint32"),
    (crate::dataview::set_uint32, "dataView.setUint32"),
    (crate::dataview::get_float32, "dataView.getFloat32"),
    (crate::dataview::set_float32, "dataView.setFloat32"),
    (crate::dataview::get_float64, "dataView.getFloat64"),
    (crate::dataview::set_float64, "dataView.setFloat64"),
    (crate::dataview::get_buffer, "dataView.get buffer"),
    (crate::dataview::get_byte_length, "dataView.get byteLength"),
    (crate::dataview::get_byte_offset, "dataView.get byteOffset"),
    (crate::typed::get_length, "typed-array.get length"),
    (crate::typed::get_byte_length, "typed-array.get byteLength"),
    (crate::typed::get_byte_offset, "typed-array.get byteOffset"),
    (crate::typed::get_buffer, "typed-array.get buffer"),
    (
        crate::typed::get_buffer_byte_length,
        "arrayBuffer.get byteLength",
    ),
    (crate::typed::get_detached, "arrayBuffer.get detached"),
    (crate::typed::get_resizable, "arrayBuffer.get resizable"),
    (
        crate::typed::get_max_byte_length,
        "arrayBuffer.get maxByteLength",
    ),
    (crate::regexps::get_source, "regexp.get source"),
    (crate::regexps::get_flags, "regexp.get flags"),
    (crate::regexps::get_global, "regexp.get global"),
    (crate::regexps::get_ignore_case, "regexp.get ignoreCase"),
    (crate::regexps::get_multiline, "regexp.get multiline"),
    (crate::regexps::get_sticky, "regexp.get sticky"),
    (crate::regexps::get_unicode, "regexp.get unicode"),
    (crate::regexps::get_dot_all, "regexp.get dotAll"),
    (crate::regexps::get_has_indices, "regexp.get hasIndices"),
    (crate::regexps::get_unicode_sets, "regexp.get unicodeSets"),
    (map_for_each_, "map.forEach"),
    (set_has_, "set.has"),
    (set_add_, "set.add"),
    (set_delete_, "set.delete"),
    (set_size_, "set.size"),
    (set_for_each_, "set.forEach"),
    (weak_map_get_, "weakMap.get"),
    (weak_map_has_, "weakMap.has"),
    (weak_map_set_, "weakMap.set"),
    (weak_map_delete_, "weakMap.delete"),
    (weak_set_has_, "weakSet.has"),
    (weak_set_add_, "weakSet.add"),
    (weak_set_delete_, "weakSet.delete"),
    (arguments, "\0arguments"),
    (argument_count, "\0argumentCount"),
    (crate::reflect::append_iterable, "\0appendIterable"),
    (is_array, "Array.isArray"),
    (is_nan, "Number.isNaN"),
    (is_finite, "Number.isFinite"),
    (is_integer, "Number.isInteger"),
    (is_safe_integer, "Number.isSafeInteger"),
    (keys, "Object.keys"),
    (crate::helpers::bind, "function.bind"),
    (crate::helpers::function_to_string, "function.toString"),
    (crate::bigints::bigint_call, "BigInt"),
    (crate::strings::number_to_string, "number.toString"),
    (crate::strings::number_to_fixed, "number.toFixed"),
    (crate::strings::number_value_of, "number.valueOf"),
    (
        crate::reflect::own_descriptors,
        "Object.getOwnPropertyDescriptors",
    ),
    (crate::bigints::power, "\0power"),
    (crate::bigints::to_string, "bigint.toString"),
    (crate::bigints::value_of, "bigint.valueOf"),
    (crate::dates::set_full_year, "date.setFullYear"),
    (crate::dates::set_full_year, "date.setUTCFullYear"),
    (crate::dates::set_month, "date.setMonth"),
    (crate::dates::set_month, "date.setUTCMonth"),
    (crate::dates::set_date, "date.setDate"),
    (crate::dates::set_date, "date.setUTCDate"),
    (crate::dates::set_hours, "date.setHours"),
    (crate::dates::set_hours, "date.setUTCHours"),
    (crate::dates::set_minutes, "date.setMinutes"),
    (crate::dates::set_minutes, "date.setUTCMinutes"),
    (crate::dates::set_seconds, "date.setSeconds"),
    (crate::dates::set_seconds, "date.setUTCSeconds"),
    (crate::dates::set_millis, "date.setMilliseconds"),
    (crate::dates::set_millis, "date.setUTCMilliseconds"),
    (crate::reflect::from_entries, "Object.fromEntries"),
    (crate::reflect::own_symbols, "Object.getOwnPropertySymbols"),
    (crate::reflect::all, "Promise.all"),
    (crate::reflect::all_settled, "Promise.allSettled"),
    (crate::reflect::race, "Promise.race"),
    (crate::reflect::element_ok, "\0combinatorOk"),
    (crate::reflect::element_err, "\0combinatorErr"),
    (crate::reflect::reflect_construct, "Reflect.construct"),
    (crate::reflect::function_call, "Function"),
    (crate::asyncgen::next, "asyncGenerator.next"),
    (crate::asyncgen::return_, "asyncGenerator.return"),
    (crate::asyncgen::throw, "asyncGenerator.throw"),
    (crate::helpers::object_call, "Object"),
    (crate::typed::set, "typed-array.set"),
    (crate::typed::subarray, "typed-array.subarray"),
    (crate::typed::slice, "typed-array.slice"),
    (crate::typed::fill, "typed-array.fill"),
    (crate::typed::at, "typed-array.at"),
    (crate::typed::index_of, "typed-array.indexOf"),
    (crate::typed::includes, "typed-array.includes"),
    (crate::typed::join, "typed-array.join"),
    (crate::typed::is_view, "ArrayBuffer.isView"),
    (crate::typed::buffer_slice, "arrayBuffer.slice"),
    (crate::typed::resize, "arrayBuffer.resize"),
    (crate::typed::transfer, "arrayBuffer.transfer"),
    (
        crate::typed::transfer_fixed,
        "arrayBuffer.transferToFixedLength",
    ),
    (crate::strings::is_nan, "isNaN"),
    (crate::strings::is_finite, "isFinite"),
    (crate::strings::parse_int, "parseInt"),
    (crate::strings::parse_float, "parseFloat"),
    (crate::strings::parse_int, "Number.parseInt"),
    (crate::strings::parse_float, "Number.parseFloat"),
    (crate::dates::date_call, "Date"),
    (crate::dates::utc, "Date.UTC"),
    (crate::dates::date_parse, "Date.parse"),
    (crate::dates::get_time, "date.getTime"),
    (crate::dates::get_time, "date.valueOf"),
    (crate::dates::full_year_of, "date.getFullYear"),
    (crate::dates::full_year_of, "date.getUTCFullYear"),
    (crate::dates::month, "date.getMonth"),
    (crate::dates::month, "date.getUTCMonth"),
    (crate::dates::day_of_month, "date.getDate"),
    (crate::dates::day_of_month, "date.getUTCDate"),
    (crate::dates::weekday, "date.getDay"),
    (crate::dates::weekday, "date.getUTCDay"),
    (crate::dates::hours, "date.getHours"),
    (crate::dates::hours, "date.getUTCHours"),
    (crate::dates::minutes, "date.getMinutes"),
    (crate::dates::minutes, "date.getUTCMinutes"),
    (crate::dates::seconds, "date.getSeconds"),
    (crate::dates::seconds, "date.getUTCSeconds"),
    (crate::dates::millis, "date.getMilliseconds"),
    (crate::dates::millis, "date.getUTCMilliseconds"),
    (crate::dates::timezone_offset, "date.getTimezoneOffset"),
    (crate::dates::to_iso, "date.toISOString"),
    (crate::dates::to_json, "date.toJSON"),
    (crate::dates::to_string, "date.toString"),
    (crate::dates::to_utc, "date.toUTCString"),
    (crate::dates::to_date, "date.toDateString"),
    (crate::dates::to_time, "date.toTimeString"),
    (crate::dates::set_time, "date.setTime"),
    (map_keys_, "map.keys"),
    (map_values_, "map.values"),
    (map_entries_, "map.entries"),
    (set_values_, "set.values"),
    (set_values_, "set.keys"),
    (set_entries_, "set.entries"),
    (crate::reflect::object_entries, "Object.entries"),
    (crate::reflect::object_values, "Object.values"),
    (crate::reflect::own_keys, "Reflect.ownKeys"),
    (crate::reflect::has, "Reflect.has"),
    (crate::reflect::get, "Reflect.get"),
    (crate::reflect::apply, "Reflect.apply"),
    (crate::reflect::define_property, "Reflect.defineProperty"),
    (reflect_get_prototype_of, "Reflect.getPrototypeOf"),
    (
        crate::objects::own_descriptor,
        "Reflect.getOwnPropertyDescriptor",
    ),
    (crate::objects::is_extensible, "Reflect.isExtensible"),
    (crate::regexps::exec, "regexp.exec"),
    (crate::regexps::test, "regexp.test"),
    (crate::regexps::regexp_call, "RegExp"),
    (crate::regexps::string_match, "string.match"),
    (crate::regexps::search, "string.search"),
    (crate::regexps::replace, "string.replace"),
    (crate::regexps::replace_all, "string.replaceAll"),
    (crate::regexps::split, "string.split"),
    (crate::strings::code_point_at, "string.codePointAt"),
    (crate::strings::char_at, "string.charAt"),
    (crate::strings::at, "string.at"),
    (crate::strings::slice, "string.slice"),
    (crate::strings::substring, "string.substring"),
    (crate::strings::substr, "string.substr"),
    (crate::strings::index_of, "string.indexOf"),
    (crate::strings::last_index_of, "string.lastIndexOf"),
    (crate::strings::includes, "string.includes"),
    (crate::strings::starts_with, "string.startsWith"),
    (crate::strings::ends_with, "string.endsWith"),
    (crate::strings::trim, "string.trim"),
    (crate::strings::trim_start, "string.trimStart"),
    (crate::strings::trim_end, "string.trimEnd"),
    (crate::strings::pad_start, "string.padStart"),
    (crate::strings::pad_end, "string.padEnd"),
    (crate::strings::repeat, "string.repeat"),
    (crate::strings::to_upper, "string.toUpperCase"),
    (crate::strings::to_lower, "string.toLowerCase"),
    (crate::strings::to_upper, "string.toLocaleUpperCase"),
    (crate::strings::to_lower, "string.toLocaleLowerCase"),
    (crate::strings::to_string, "string.toString"),
    (crate::strings::to_string, "string.valueOf"),
    (crate::strings::encode_uri_component, "encodeURIComponent"),
    (crate::strings::encode_uri, "encodeURI"),
    (crate::strings::decode_uri_component, "decodeURIComponent"),
    (crate::strings::decode_uri, "decodeURI"),
    (crate::promises::promise_resolve, "Promise.resolve"),
    (crate::promises::promise_reject, "Promise.reject"),
    (crate::promises::then, "promise.then"),
    (crate::promises::catch, "promise.catch"),
    (crate::promises::queue_microtask, "queueMicrotask"),
    (crate::promises::resolve_fn, "\0promiseResolveFn"),
    (crate::promises::reject_fn, "\0promiseRejectFn"),
    (crate::arrays::every, "array.every"),
    (crate::arrays::some, "array.some"),
    (crate::arrays::find, "array.find"),
    (crate::arrays::find_index, "array.findIndex"),
    (crate::arrays::find_last, "array.findLast"),
    (crate::arrays::find_last_index, "array.findLastIndex"),
    (crate::arrays::map, "array.map"),
    (crate::arrays::filter, "array.filter"),
    (crate::arrays::reduce, "array.reduce"),
    (crate::arrays::reduce_right, "array.reduceRight"),
    (crate::arrays::join, "array.join"),
    (crate::arrays::to_string, "array.toString"),
    (crate::arrays::last_index_of, "array.lastIndexOf"),
    (crate::arrays::reverse, "array.reverse"),
    (crate::arrays::fill, "array.fill"),
    (crate::arrays::at, "array.at"),
    (crate::arrays::sort, "array.sort"),
    (crate::arrays::flat, "array.flat"),
    (crate::arrays::of, "Array.of"),
    (crate::arrays::from, "Array.from"),
    (crate::arrays::construct_array, "Array"),
    (crate::helpers::string_iterator, "string.@@iterator"),
    (crate::helpers::array_values, "array.values"),
    (crate::helpers::typed_values, "typed-array.values"),
    (crate::helpers::typed_keys, "typed-array.keys"),
    (crate::helpers::typed_entries, "typed-array.entries"),
    (crate::helpers::array_keys, "array.keys"),
    (crate::helpers::array_entries, "array.entries"),
    (crate::helpers::array_iterator_next, "arrayIterator.next"),
    (
        crate::helpers::property_is_enumerable,
        "object.propertyIsEnumerable",
    ),
    (crate::helpers::symbol, "Symbol"),
    (crate::helpers::symbol_for, "Symbol.for"),
    (crate::helpers::for_in, "\0forIn"),
    (crate::helpers::iterator_rest, "\0iteratorRest"),
    (crate::helpers::member_name, "\0memberName"),
    (crate::helpers::class_initializer, "\0classInitializer"),
    (crate::helpers::object_to_string, "object.toString"),
    (crate::helpers::from_code_point, "String.fromCodePoint"),
    (crate::helpers::from_char_code, "String.fromCharCode"),
    (crate::objects::define_property, "Object.defineProperty"),
    (crate::objects::error_to_string, "error.toString"),
    (symbol_value_of, "symbol.valueOf"),
    (normalize, "string.normalize"),
    (crate::iterhelp::map, "iterator.map"),
    (crate::iterhelp::filter, "iterator.filter"),
    (crate::iterhelp::take, "iterator.take"),
    (crate::iterhelp::drop, "iterator.drop"),
    (crate::iterhelp::flat_map, "iterator.flatMap"),
    (crate::iterhelp::reduce, "iterator.reduce"),
    (crate::iterhelp::to_array, "iterator.toArray"),
    (crate::iterhelp::for_each, "iterator.forEach"),
    (crate::iterhelp::some, "iterator.some"),
    (crate::iterhelp::every, "iterator.every"),
    (crate::iterhelp::find, "iterator.find"),
    (crate::iterhelp::from, "Iterator.from"),
    (crate::iterhelp::helper_next, "iteratorHelper.next"),
    (crate::iterhelp::helper_return, "iteratorHelper.return"),
    (crate::objects::define_properties, "Object.defineProperties"),
    (
        crate::objects::own_descriptor,
        "Object.getOwnPropertyDescriptor",
    ),
    (crate::objects::freeze, "Object.freeze"),
    (crate::objects::seal, "Object.seal"),
    (
        crate::objects::prevent_extensions,
        "Object.preventExtensions",
    ),
    (crate::objects::is_frozen, "Object.isFrozen"),
    (crate::objects::is_sealed, "Object.isSealed"),
    (crate::objects::is_extensible, "Object.isExtensible"),
    (crate::objects::own_names, "Object.getOwnPropertyNames"),
    (crate::objects::accessor, "\0accessor"),
    (string_call, "String"),
    (crate::helpers::boolean_value_of, "boolean.valueOf"),
    (crate::helpers::boolean_to_string, "boolean.toString"),
    (number_call, "Number"),
    (boolean_call, "Boolean"),
];
