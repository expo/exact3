//! The array methods the floor keeps of its own, on its own arrays: each
//! reads its receiver from a scratch root, since a callback may collect.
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

/// The receiver as an array, or a refusal: generic array-likes are left out.
pub(crate) unsafe fn array(vm: &mut Vm, this: V, what: &str) -> Run<()> {
    if is_kind(this, K_ARR) {
        Ok(())
    } else if this == UNDEF || this == NULL {
        Err(vm.type_error(&format!("{what} of undefined or null")))
    } else {
        Err(vm.leaves_out(&format!(
            "{what} of a value that is not an array is left out"
        )))
    }
}
/// A generic method's receiver as a record and its length: an array is
/// itself; anything else is ToObject'd and its `length` read once.
unsafe fn receiver(vm: &mut Vm, this: V, what: &str) -> Run<(V, usize)> {
    if is_kind(this, K_ARR) {
        return Ok((this, vm.array_len(this)));
    }
    if this == UNDEF || this == NULL {
        return Err(vm.type_error(&format!("{what} of undefined or null")));
    }
    let o = if is_obj(this) {
        this
    } else {
        vm.wrapper(this)?
    };
    if vm.is_proxy(o) {
        return Err(vm.leaves_out(&format!("{what} of a proxy is left out")));
    }
    vm.scratch.push(o);
    let len = vm.get(o, vm.length_atom);
    let o = vm.scratch.pop().unwrap();
    vm.scratch.push(o);
    let n = vm.to_number(len?);
    let o = vm.scratch.pop().unwrap();
    let n = n?;
    let n = if n.is_nan() || n <= 0.0 {
        0.0
    } else {
        n.trunc().min(9007199254740991.0)
    };
    Ok((o, n as usize))
}
/// Element `i` of a generic receiver, or a hole where it has none.
unsafe fn element(vm: &mut Vm, o: V, i: usize, len_now: bool) -> Run<V> {
    if is_kind(o, K_ARR) {
        return Ok(if !len_now || i < vm.array_len(o) {
            vm.array_get(o, i)
        } else {
            HOLE
        });
    }
    let at = vm.scratch.len();
    vm.scratch.push(o);
    let k = num(i as f64);
    let out = match vm.has(o, k) {
        Ok(true) => vm.get_elem(vm.scratch[at], k),
        Ok(false) => Ok(HOLE),
        Err(e) => Err(e),
    };
    vm.scratch.truncate(at);
    out
}
unsafe fn callable(vm: &mut Vm, f: V, what: &str) -> Run<()> {
    if is_obj(f) && matches!(kind_of(ptr(f)), K_FUN | K_NATIVE | K_BOUND) {
        Ok(())
    } else {
        Err(vm.type_error(&format!("{what} with a callback that is not a function")))
    }
}
unsafe fn slot(vm: &Vm, a: V, i: usize) -> *mut V {
    let _ = vm;
    ptr(*ptr(a).add(2)).add(2 + i)
}
/// An integer argument relative to `len`: negative counts from the end.
unsafe fn relative(vm: &mut Vm, v: V, len: usize, absent: usize) -> Run<usize> {
    if v == UNDEF {
        return Ok(absent);
    }
    let n = vm.to_number(v)?;
    let n = if n.is_nan() { 0.0 } else { n.trunc() };
    Ok(if n < 0.0 {
        (len as f64 + n).max(0.0) as usize
    } else {
        n.min(len as f64) as usize
    })
}

/// Runs `f(callback, this, [value, index, array])` over the receiver's
/// present elements in order, stopping where `step` answers `Some`.
unsafe fn each(
    vm: &mut Vm,
    this: V,
    args: *mut V,
    argc: usize,
    what: &str,
    reverse: bool,
    holes: bool,
    step: impl FnMut(&mut Vm, usize, V, V) -> Run<Option<V>>,
) -> Run<Option<V>> {
    let (this, len) = receiver(vm, this, what)?;
    each_on(vm, this, len, args, argc, what, reverse, holes, step)
}
/// `each` over a receiver already a record, of a length already read.
#[allow(clippy::too_many_arguments)]
unsafe fn each_on(
    vm: &mut Vm,
    this: V,
    len: usize,
    args: *mut V,
    argc: usize,
    what: &str,
    reverse: bool,
    holes: bool,
    mut step: impl FnMut(&mut Vm, usize, V, V) -> Run<Option<V>>,
) -> Run<Option<V>> {
    callable(vm, arg(args, argc, 0), what)?;
    let at = vm.scratch.len();
    vm.scratch.push(this);
    let mut out = Ok(None);
    for k in 0..len {
        if let Err(e) = vm.visit(1) {
            out = Err(e);
            break;
        }
        let i = if reverse { len - 1 - k } else { k };
        let list = vm.scratch[at];
        let v = match element(vm, list, i, true) {
            Ok(v) => v,
            Err(e) => {
                out = Err(e);
                break;
            }
        };
        let list = vm.scratch[at];
        if v == HOLE && !holes {
            continue;
        }
        let v = if v == HOLE { UNDEF } else { v };
        let r = vm.call(*args, arg(args, argc, 1), &[v, int(i as i32), list]);
        let r = match r {
            Ok(r) => r,
            Err(e) => {
                out = Err(e);
                break;
            }
        };
        match step(vm, i, v, r) {
            Ok(Some(found)) => {
                out = Ok(Some(found));
                break;
            }
            Ok(None) => {}
            Err(e) => {
                out = Err(e);
                break;
            }
        }
    }
    vm.scratch.truncate(at);
    out
}

pub unsafe fn every(vm: &mut Vm, this: V, args: *mut V, argc: usize) -> Run<V> {
    let r = each(
        vm,
        this,
        args,
        argc,
        "every",
        false,
        false,
        |vm, _, _, r| Ok((!vm.truthy(r)).then_some(FALSE)),
    )?;
    Ok(r.unwrap_or(TRUE))
}
pub unsafe fn some(vm: &mut Vm, this: V, args: *mut V, argc: usize) -> Run<V> {
    let r = each(vm, this, args, argc, "some", false, false, |vm, _, _, r| {
        Ok(vm.truthy(r).then_some(TRUE))
    })?;
    Ok(r.unwrap_or(FALSE))
}
pub unsafe fn find(vm: &mut Vm, this: V, args: *mut V, argc: usize) -> Run<V> {
    let r = each(vm, this, args, argc, "find", false, true, |vm, _, v, r| {
        Ok(vm.truthy(r).then_some(v))
    })?;
    Ok(r.unwrap_or(UNDEF))
}
pub unsafe fn find_index(vm: &mut Vm, this: V, args: *mut V, argc: usize) -> Run<V> {
    let r = each(
        vm,
        this,
        args,
        argc,
        "findIndex",
        false,
        true,
        |vm, i, _, r| Ok(vm.truthy(r).then_some(int(i as i32))),
    )?;
    Ok(r.unwrap_or(int(-1)))
}
pub unsafe fn find_last(vm: &mut Vm, this: V, args: *mut V, argc: usize) -> Run<V> {
    let r = each(
        vm,
        this,
        args,
        argc,
        "findLast",
        true,
        true,
        |vm, _, v, r| Ok(vm.truthy(r).then_some(v)),
    )?;
    Ok(r.unwrap_or(UNDEF))
}
pub unsafe fn find_last_index(vm: &mut Vm, this: V, args: *mut V, argc: usize) -> Run<V> {
    let r = each(
        vm,
        this,
        args,
        argc,
        "findLastIndex",
        true,
        true,
        |vm, i, _, r| Ok(vm.truthy(r).then_some(int(i as i32))),
    )?;
    Ok(r.unwrap_or(int(-1)))
}
/// ArraySpeciesCreate's constructor for `o` where the floor makes a plain
/// array: an array whose `constructor` is neither the realm's `Array` nor
/// `undefined` is refused.
/// The receiver comes back, read again after the `constructor` getter a
/// program may have given it.
pub(crate) unsafe fn plain_species(vm: &mut Vm, o: V) -> Run<V> {
    if !is_kind(o, K_ARR) {
        return Ok(o);
    }
    vm.scratch.push(o);
    let c = vm.get(o, vm.constructor_atom);
    let o = vm.scratch.pop().unwrap();
    let c = c?;
    if c == UNDEF || c == vm.core_global(b"Array") {
        Ok(o)
    } else {
        Err(vm.leaves_out("an array's species constructor is left out"))
    }
}
/// `map` and `filter`: the results gathered in a rooted array.
unsafe fn gather(vm: &mut Vm, this: V, args: *mut V, argc: usize, keep: bool) -> Run<V> {
    let (this, len) = receiver(vm, this, if keep { "filter" } else { "map" })?;
    callable(vm, arg(args, argc, 0), if keep { "filter" } else { "map" })?;
    let this = plain_species(vm, this)?;
    if !keep && len > u32::MAX as usize {
        return Err(vm.type_error("RangeError: an invalid array length"));
    }
    // `map` answers `len` elements; `filter` grows its answer as it keeps.
    let cap = if keep { len.min(16) } else { len };
    let at = vm.scratch.len();
    vm.scratch.push(this);
    if let Err(e) = vm.make_room(16 + cap) {
        vm.scratch.truncate(at);
        return Err(e);
    }
    let out = vm.new_array(cap);
    vm.scratch.push(out);
    let r = each_on(
        vm,
        vm.scratch[at],
        len,
        args,
        argc,
        "map",
        false,
        false,
        |vm, i, v, r| {
            let out = vm.scratch[at + 1];
            // A push that fills the answer's slots doubles them: room for
            // that first.
            let grows = {
                let e = *ptr(out).add(2);
                let cap = if e == UNDEF {
                    0
                } else {
                    *ptr(e).add(1) as usize
                };
                if vm.array_len(out) == cap {
                    2 * cap + 8
                } else {
                    0
                }
            };
            vm.scratch.push(r);
            vm.scratch.push(v);
            let room = vm.make_room(16 + grows);
            let v = vm.scratch.pop().unwrap();
            let r = vm.scratch.pop().unwrap();
            room?;
            let out_now = vm.scratch[at + 1];
            let _ = out;
            if keep {
                if vm.truthy(r) {
                    vm.array_push(out_now, v);
                }
            } else {
                while vm.array_len(out_now) < i {
                    vm.array_push(out_now, HOLE);
                }
                vm.array_push(out_now, r);
            }
            Ok(None)
        },
    );
    let out = vm.scratch[at + 1];
    if r.is_ok() && !keep {
        vm.make_room(16 + len)?;
        let out = vm.scratch[at + 1];
        while vm.array_len(out) < len {
            vm.array_push(out, HOLE);
        }
    }
    vm.scratch.truncate(at);
    r.map(|_| out)
}
pub unsafe fn map(vm: &mut Vm, this: V, args: *mut V, argc: usize) -> Run<V> {
    gather(vm, this, args, argc, false)
}
pub unsafe fn filter(vm: &mut Vm, this: V, args: *mut V, argc: usize) -> Run<V> {
    gather(vm, this, args, argc, true)
}
/// `reduce` and `reduceRight`; the accumulator is a scratch root.
unsafe fn fold(vm: &mut Vm, this: V, args: *mut V, argc: usize, right: bool) -> Run<V> {
    let (this, len) = receiver(vm, this, "reduce")?;
    callable(vm, arg(args, argc, 0), "reduce")?;
    let at = vm.scratch.len();
    vm.scratch.push(this);
    vm.scratch.push(arg(args, argc, 1));
    let mut have = argc > 1;
    let mut out = Ok(());
    for k in 0..len {
        if let Err(e) = vm.visit(1) {
            out = Err(e);
            break;
        }
        let i = if right { len - 1 - k } else { k };
        let list = vm.scratch[at];
        let v = match element(vm, list, i, true) {
            Ok(v) => v,
            Err(e) => {
                out = Err(e);
                break;
            }
        };
        if v == HOLE {
            continue;
        }
        let list = vm.scratch[at];
        if !have {
            vm.scratch[at + 1] = v;
            have = true;
            continue;
        }
        let acc = vm.scratch[at + 1];
        match vm.call(*args, UNDEF, &[acc, v, int(i as i32), list]) {
            Ok(r) => vm.scratch[at + 1] = r,
            Err(e) => {
                out = Err(e);
                break;
            }
        }
    }
    let acc = vm.scratch[at + 1];
    vm.scratch.truncate(at);
    out?;
    if have {
        Ok(acc)
    } else {
        Err(vm.type_error("reduce of an empty array with no initial value"))
    }
}
pub unsafe fn reduce(vm: &mut Vm, this: V, args: *mut V, argc: usize) -> Run<V> {
    fold(vm, this, args, argc, false)
}
pub unsafe fn reduce_right(vm: &mut Vm, this: V, args: *mut V, argc: usize) -> Run<V> {
    fold(vm, this, args, argc, true)
}
/// `join(separator)`: each element's text, `undefined` and `null` empty.
pub unsafe fn join(vm: &mut Vm, this: V, args: *mut V, argc: usize) -> Run<V> {
    array(vm, this, "join")?;
    let sep = match arg(args, argc, 0) {
        UNDEF => b",".to_vec(),
        s => vm.to_text(s)?,
    };
    let at = vm.scratch.len();
    vm.scratch.push(this);
    let mut text = vec![];
    let mut out = Ok(());
    let len = vm.array_len(this);
    for i in 0..len {
        if let Err(e) = vm.visit(1 + if i > 0 { sep.len() as u64 } else { 0 }) {
            out = Err(e);
            break;
        }
        if i > 0 {
            vm.counted(sep.len() as u64);
            text.extend_from_slice(&sep);
        }
        let list = vm.scratch[at];
        let v = if i < vm.array_len(list) {
            vm.array_get(list, i)
        } else {
            HOLE
        };
        if matches!(v, HOLE | UNDEF | NULL) {
            continue;
        }
        if is_kind(v, K_ARR) && v == list {
            continue;
        }
        match vm.to_text(v) {
            Ok(t) => text.extend(t),
            Err(e) => {
                out = Err(e);
                break;
            }
        }
    }
    vm.scratch.truncate(at);
    out?;
    vm.make_room(4 + text.len() / 8)?;
    Ok(vm.new_string(&text))
}
pub unsafe fn to_string(vm: &mut Vm, this: V, _: *mut V, _: usize) -> Run<V> {
    join(vm, this, std::ptr::null_mut(), 0)
}
pub unsafe fn last_index_of(vm: &mut Vm, this: V, args: *mut V, argc: usize) -> Run<V> {
    array(vm, this, "lastIndexOf")?;
    let len = vm.array_len(this);
    if len == 0 {
        return Ok(int(-1));
    }
    let from = if argc > 1 {
        // A `valueOf` may collect: the receiver is read again after it.
        let at = vm.scratch.len();
        vm.scratch.push(this);
        let n = vm.to_number(*args.add(1));
        vm.scratch.truncate(at + 1);
        let n = n.inspect_err(|_| vm.scratch.truncate(at))?;
        let n = if n.is_nan() { 0.0 } else { n.trunc() };
        if n < 0.0 {
            len as f64 + n
        } else {
            n.min(len as f64 - 1.0)
        }
    } else {
        len as f64 - 1.0
    };
    let this = if argc > 1 {
        vm.scratch.pop().unwrap()
    } else {
        this
    };
    let x = arg(args, argc, 0);
    let mut i = from;
    while i >= 0.0 {
        vm.visit(1)?;
        // A `valueOf` may have shortened the array: what it cut is absent.
        if (i as usize) < vm.array_len(this) {
            let v = vm.array_get(this, i as usize);
            if v != HOLE && vm.strict_eq(v, x) {
                return Ok(int(i as i32));
            }
        }
        i -= 1.0;
    }
    Ok(int(-1))
}
/// `indexOf` and `includes` over any array-like: `includes` compares by
/// SameValueZero and reads holes as `undefined`.
unsafe fn search(
    vm: &mut Vm,
    this: V,
    args: *mut V,
    argc: usize,
    includes: bool,
) -> Run<Option<usize>> {
    let what = if includes { "includes" } else { "indexOf" };
    let (o, len) = receiver(vm, this, what)?;
    if len == 0 {
        return Ok(None);
    }
    let at = vm.scratch.len();
    vm.scratch.push(o);
    let from = relative(vm, arg(args, argc, 1), len, 0);
    let from = match from {
        Ok(n) => n,
        Err(e) => {
            vm.scratch.truncate(at);
            return Err(e);
        }
    };
    let x = arg(args, argc, 0);
    let nan = is_num(x) && to_f64(x).is_nan();
    let mut out = Ok(None);
    for i in from..len {
        if let Err(e) = vm.visit(1) {
            out = Err(e);
            break;
        }
        let o = vm.scratch[at];
        let v = match element(vm, o, i, true) {
            Ok(v) => v,
            Err(e) => {
                out = Err(e);
                break;
            }
        };
        let x = arg(args, argc, 0);
        let found = if v == HOLE {
            includes && x == UNDEF
        } else {
            vm.strict_eq(v, x) || (includes && nan && is_num(v) && to_f64(v).is_nan())
        };
        if found {
            out = Ok(Some(i));
            break;
        }
    }
    vm.scratch.truncate(at);
    out
}
pub unsafe fn index_of(vm: &mut Vm, this: V, args: *mut V, argc: usize) -> Run<V> {
    let at = search(vm, this, args, argc, false)?;
    Ok(at.map_or(int(-1), |i| num(i as f64)))
}
pub unsafe fn includes(vm: &mut Vm, this: V, args: *mut V, argc: usize) -> Run<V> {
    Ok(if search(vm, this, args, argc, true)?.is_some() {
        TRUE
    } else {
        FALSE
    })
}
pub unsafe fn for_each(vm: &mut Vm, this: V, args: *mut V, argc: usize) -> Run<V> {
    each(
        vm,
        this,
        args,
        argc,
        "forEach",
        false,
        false,
        |_, _, _, _| Ok(None),
    )?;
    Ok(UNDEF)
}
pub unsafe fn reverse(vm: &mut Vm, this: V, _: *mut V, _: usize) -> Run<V> {
    array(vm, this, "reverse")?;
    let len = vm.array_len(this);
    vm.visit(len as u64)?;
    vm.counted(len as u64);
    for i in 0..len / 2 {
        let (a, b) = (slot(vm, this, i), slot(vm, this, len - 1 - i));
        std::ptr::swap(a, b);
    }
    Ok(this)
}
pub unsafe fn fill(vm: &mut Vm, this: V, args: *mut V, argc: usize) -> Run<V> {
    array(vm, this, "fill")?;
    let len = vm.array_len(this);
    let start = relative(vm, arg(args, argc, 1), len, 0)?;
    let end = relative(vm, arg(args, argc, 2), len, len)?;
    vm.visit(end.saturating_sub(start) as u64)?;
    vm.counted(end.saturating_sub(start) as u64);
    for i in start..end.max(start) {
        *slot(vm, this, i) = arg(args, argc, 0);
    }
    Ok(this)
}
pub unsafe fn at(vm: &mut Vm, this: V, args: *mut V, argc: usize) -> Run<V> {
    array(vm, this, "at")?;
    let len = vm.array_len(this) as f64;
    let n = vm.to_number(arg(args, argc, 0))?;
    let n = if n.is_nan() { 0.0 } else { n.trunc() };
    let i = if n < 0.0 { len + n } else { n };
    if i < 0.0 || i >= len {
        return Ok(UNDEF);
    }
    let v = vm.array_get(this, i as usize);
    Ok(if v == HOLE { UNDEF } else { v })
}
/// `sort(compare)`: a stable merge of the present values, `undefined`
/// after them and holes last.
pub unsafe fn sort(vm: &mut Vm, this: V, args: *mut V, argc: usize) -> Run<V> {
    array(vm, this, "sort")?;
    let cmp = arg(args, argc, 0);
    if cmp != UNDEF {
        callable(vm, cmp, "sort")?;
    }
    let at = vm.scratch.len();
    vm.scratch.push(this);
    let len = vm.array_len(this);
    if let Err(e) = vm.visit(len as u64) {
        vm.scratch.truncate(at);
        return Err(e);
    }
    let (mut values, mut undefs, mut holes) = (vec![], 0, 0);
    for i in 0..len {
        match vm.array_get(this, i) {
            HOLE => holes += 1,
            UNDEF => undefs += 1,
            v => values.push(v),
        }
    }
    // The values are rooted while comparisons run.
    let base = vm.scratch.len();
    vm.scratch.extend_from_slice(&values);
    let mut order: Vec<usize> = (0..values.len()).collect();
    let mut failure = None;
    let mut texts: Vec<Option<Vec<u16>>> = vec![None; values.len()];
    if cmp == UNDEF {
        for (k, t) in texts.iter_mut().enumerate() {
            match vm.to_text(vm.scratch[base + k]) {
                Ok(b) => *t = Some(String::from_utf8_lossy(&b).encode_utf16().collect()),
                Err(e) => {
                    failure = Some(e);
                    break;
                }
            }
        }
    }
    if failure.is_none() {
        // A bottom-up merge: stable, each comparison and each move charged.
        let n = order.len();
        let mut from = order.clone();
        let mut to = vec![0usize; n];
        let mut width = 1;
        'merge: while width < n {
            let mut lo = 0;
            while lo < n {
                let mid = (lo + width).min(n);
                let hi = (lo + 2 * width).min(n);
                let (mut i, mut j) = (lo, mid);
                for slot in to.iter_mut().take(hi).skip(lo) {
                    let take_right = if i >= mid {
                        true
                    } else if j >= hi {
                        false
                    } else {
                        let (a, b) = (from[i], from[j]);
                        // The right one goes first only if it is strictly before.
                        let before = if cmp == UNDEF {
                            let (x, y) = (texts[b].as_ref().unwrap(), texts[a].as_ref().unwrap());
                            let units = x.len().min(y.len()) as u64 + 1;
                            if let Err(e) = vm.visit(units) {
                                failure = Some(e);
                                break 'merge;
                            }
                            vm.counted(units);
                            x < y
                        } else {
                            if let Err(e) = vm.visit(1) {
                                failure = Some(e);
                                break 'merge;
                            }
                            let (x, y) = (vm.scratch[base + b], vm.scratch[base + a]);
                            match vm.call(*args, UNDEF, &[x, y]).and_then(|r| vm.to_number(r)) {
                                Ok(n) => n < 0.0,
                                Err(e) => {
                                    failure = Some(e);
                                    break 'merge;
                                }
                            }
                        };
                        before
                    };
                    if take_right {
                        *slot = from[j];
                        j += 1;
                    } else {
                        *slot = from[i];
                        i += 1;
                    }
                }
                lo = hi;
            }
            if let Err(e) = vm.visit(n as u64) {
                failure = Some(e);
                break;
            }
            vm.counted(n as u64);
            std::mem::swap(&mut from, &mut to);
            width *= 2;
        }
        order = from;
    }
    if let Some(e) = failure {
        vm.scratch.truncate(at);
        return Err(e);
    }
    let list = vm.scratch[at];
    let n = vm.array_len(list).min(len);
    let mut i = 0;
    for &k in &order {
        if i < n {
            *slot(vm, list, i) = vm.scratch[base + k];
        }
        i += 1;
    }
    for _ in 0..undefs {
        if i < n {
            *slot(vm, list, i) = UNDEF;
        }
        i += 1;
    }
    for _ in 0..holes {
        if i < n {
            *slot(vm, list, i) = HOLE;
        }
        i += 1;
    }
    vm.scratch.truncate(at);
    Ok(list)
}
/// `flat(depth)`, of arrays nested in arrays.
pub unsafe fn flat(vm: &mut Vm, this: V, args: *mut V, argc: usize) -> Run<V> {
    let this = plain_species(vm, this)?;
    array(vm, this, "flat")?;
    let depth = match arg(args, argc, 0) {
        UNDEF => 1,
        d => vm.to_number(d)?.max(0.0).min(64.0) as usize,
    };
    unsafe fn spread(vm: &Vm, a: V, depth: usize, out: &mut Vec<V>) {
        for i in 0..vm.array_len(a) {
            let v = vm.array_get(a, i);
            if v == HOLE {
                continue;
            }
            if depth > 0 && is_kind(v, K_ARR) {
                spread(vm, v, depth - 1, out);
            } else {
                out.push(v);
            }
        }
    }
    let mut items = vec![];
    spread(vm, this, depth, &mut items);
    vm.make_room(16 + items.len())?;
    Ok(vm.array_from(&items))
}
/// `Array.of(...items)`.
pub unsafe fn of(vm: &mut Vm, _: V, args: *mut V, argc: usize) -> Run<V> {
    vm.make_room(16 + argc)?;
    let items = std::slice::from_raw_parts(args, argc).to_vec();
    Ok(vm.array_from(&items))
}
/// `Array(...)` and `new Array(...)`: a length, or the items.
pub unsafe fn construct_array(vm: &mut Vm, _: V, args: *mut V, argc: usize) -> Run<V> {
    if argc == 1 && is_num(*args) {
        let n = to_f64(*args);
        if n < 0.0 || n.fract() != 0.0 || n > 4294967295.0 {
            return Err(vm.type_error("RangeError: an invalid array length"));
        }
        if n > (1 << 24) as f64 {
            return Err(vm.leaves_out("an array of more than 2^24 holes is left out"));
        }
        vm.make_room(16 + n as usize)?;
        let a = vm.new_array(n as usize);
        for _ in 0..n as usize {
            vm.array_push(a, HOLE);
        }
        return Ok(a);
    }
    of(vm, UNDEF, args, argc)
}
/// The elements of an array-like: its `length`, then each index read.
pub unsafe fn array_like(vm: &mut Vm, source: V) -> Run<Vec<V>> {
    let at = vm.scratch.len();
    vm.scratch.push(source);
    let out = (|| {
        let len = vm.get(vm.scratch[at], vm.length_atom)?;
        let n = vm.to_number(len)?;
        let n = if n.is_nan() || n <= 0.0 {
            0.0
        } else {
            n.trunc().min(9007199254740991.0)
        };
        if n > (1 << 24) as f64 {
            return Err(vm.leaves_out("an array-like of more than 2^24 elements is left out"));
        }
        let base = vm.scratch.len();
        for i in 0..n as usize {
            let v = vm.get_elem(vm.scratch[at], num(i as f64))?;
            vm.scratch.push(v);
        }
        Ok(vm.scratch[base..].to_vec())
    })();
    vm.scratch.truncate(at);
    out
}
/// `Array.from(items, map)`: from an array, a string, an iterable or an
/// array-like.
pub unsafe fn from(vm: &mut Vm, _: V, args: *mut V, argc: usize) -> Run<V> {
    let source = arg(args, argc, 0);
    let mapper = arg(args, argc, 1);
    if mapper != UNDEF {
        callable(vm, mapper, "Array.from")?;
    }
    if source == UNDEF || source == NULL {
        return Err(vm.type_error("Array.from of undefined or null"));
    }
    let items = if is_obj(source) && !matches!(kind_of(ptr(source)), K_ARR) {
        let at = vm.scratch.len();
        vm.scratch.push(source);
        let method = vm.get(source, vm.iterator_atom);
        let source = vm.scratch.pop().unwrap();
        let _ = at;
        match method? {
            UNDEF | NULL => array_like(vm, source)?,
            _ => crate::reflect::iterate_all(vm, source)?,
        }
    } else {
        crate::reflect::iterate_all(vm, source)?
    };
    let at = vm.scratch.len();
    vm.scratch.extend_from_slice(&items);
    if mapper != UNDEF {
        for k in 0..items.len() {
            let item = vm.scratch[at + k];
            match vm.call(
                arg(args, argc, 1),
                arg(args, argc, 2),
                &[item, int(k as i32)],
            ) {
                Ok(v) => vm.scratch[at + k] = v,
                Err(e) => {
                    vm.scratch.truncate(at);
                    return Err(e);
                }
            }
        }
    }
    let made = vm.make_room(16 + items.len());
    let items = vm.scratch[at..].to_vec();
    vm.scratch.truncate(at);
    made?;
    Ok(vm.array_from(&items))
}
