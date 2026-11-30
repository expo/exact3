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
        return Err(vm.type_error("the keys of an array are left out"));
    }
    if is_obj(o) {
        for (k, attrs) in vm.keys(*ptr(o) as u32) {
            let key = vm.atom_values[k as usize];
            if attrs & A_HIDDEN == 0 && kind_of(ptr(key)) == K_STR {
                out.push(key);
            }
        }
    }
    vm.make_room(8 + out.len())?;
    Ok(vm.array_from(&out))
}

/// `(array, iterable)`: the iterable's items appended; an array is the
/// one iterable taken.
unsafe fn append_iterable(vm: &mut Vm, _: V, args: *mut V, argc: usize) -> Run<V> {
    let from = arg(args, argc, 1);
    if !is_kind(from, K_ARR) || !is_kind(arg(args, argc, 0), K_ARR) {
        return Err(vm.type_error("spreading a value that is not an array is left out"));
    }
    let n = vm.array_len(from);
    vm.make_room(16 + 2 * (n + vm.array_len(arg(args, argc, 0))))?;
    for i in 0..n {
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

pub const TABLE: &[(Native, &str)] = &[
    (arguments, "\0arguments"),
    (argument_count, "\0argumentCount"),
    (append_iterable, "\0appendIterable"),
    (is_array, "Array.isArray"),
    (is_nan, "Number.isNaN"),
    (is_finite, "Number.isFinite"),
    (is_integer, "Number.isInteger"),
    (is_safe_integer, "Number.isSafeInteger"),
    (keys, "Object.keys"),
];
