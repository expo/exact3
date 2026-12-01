//! Collection iterators, spreading any iterable, `Object.entries` and
//! `values`, construction from an array of arguments, and `Reflect`.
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

/// The entries of a map or the members of a set, as an array iterator
/// over a copy: keys, values or pairs by `kind` 1, 0, 2.
unsafe fn collection_iterator(vm: &mut Vm, this: V, kind: i32) -> Run<V> {
    if !is_kind(this, K_MAP) {
        return Err(vm.type_error("a collection iterator of a value that is not one"));
    }
    let used = as_int(*ptr(this).add(3)) as usize;
    vm.scratch.push(this);
    let made = vm.make_room(32 + 4 * used);
    let this = vm.scratch.pop().unwrap();
    made?;
    let rows = *ptr(this).add(2);
    let mut items = vec![];
    let mut i = 0;
    while i < used {
        let (k, v) = (*ptr(rows).add(2 + i), *ptr(rows).add(3 + i));
        items.push(match kind {
            1 => k,
            0 => v,
            _ => vm.array_from(&[k, v]),
        });
        i += 2;
    }
    let array = vm.array_from(&items);
    vm.array_iterator(array, 0, 0)
}
pub unsafe fn keys(vm: &mut Vm, this: V, _: *mut V, _: usize) -> Run<V> {
    collection_iterator(vm, this, 1)
}
pub unsafe fn values(vm: &mut Vm, this: V, _: *mut V, _: usize) -> Run<V> {
    collection_iterator(vm, this, 0)
}
pub unsafe fn entries(vm: &mut Vm, this: V, _: *mut V, _: usize) -> Run<V> {
    collection_iterator(vm, this, 2)
}

/// Every item an iterable gives: an array's elements, a string's code
/// points, or what its iterator steps through.
pub unsafe fn iterate_all(vm: &mut Vm, from: V) -> Run<Vec<V>> {
    if is_kind(from, K_ARR) {
        return Ok((0..vm.array_len(from))
            .map(|i| match vm.array_get(from, i) {
                HOLE => UNDEF,
                v => v,
            })
            .collect());
    }
    if is_str(from) && kind_of(ptr(from)) == K_STR {
        let text = String::from_utf8_lossy(vm.bytes(from)).into_owned();
        let mut out = vec![];
        for c in text.chars() {
            let mut b = [0u8; 4];
            out.push(vm.intern(c.encode_utf8(&mut b).as_bytes()));
        }
        return Ok(out);
    }
    let at = vm.scratch.len();
    vm.scratch.push(from);
    let out = (|| {
        let method = vm.get(vm.scratch[at], vm.iterator_atom)?;
        let iterator = vm.call(method, vm.scratch[at], &[])?;
        if !is_obj(iterator) {
            return Err(vm.type_error("an iterator that is not an object"));
        }
        vm.scratch.push(iterator);
        let next = vm.get(iterator, vm.next_atom)?;
        vm.scratch.push(next);
        let base = vm.scratch.len();
        loop {
            let r = vm.call(vm.scratch[at + 2], vm.scratch[at + 1], &[])?;
            if !is_obj(r) {
                return Err(vm.type_error("an iterator result that is not an object"));
            }
            vm.scratch.push(r);
            let done = vm.get(r, vm.done_atom)?;
            if vm.truthy(done) {
                vm.scratch.pop();
                break;
            }
            let r = vm.scratch.pop().unwrap();
            let v = vm.get(r, vm.value_atom)?;
            vm.scratch.push(v);
        }
        Ok(vm.scratch[base..].to_vec())
    })();
    vm.scratch.truncate(at);
    out
}

/// `\0appendIterable(array, iterable)`.
pub unsafe fn append_iterable(vm: &mut Vm, _: V, args: *mut V, argc: usize) -> Run<V> {
    if !is_kind(arg(args, argc, 0), K_ARR) {
        return Err(vm.type_error("appending to a value that is not an array"));
    }
    let items = iterate_all(vm, arg(args, argc, 1))?;
    let at = vm.scratch.len();
    vm.scratch.extend_from_slice(&items);
    let made = vm.make_room(16 + 2 * (items.len() + vm.array_len(*args)));
    let items = vm.scratch[at..].to_vec();
    vm.scratch.truncate(at);
    made?;
    for v in items {
        vm.array_push(*args, v);
    }
    Ok(*args)
}

/// `Object.entries` and `Object.values`: own enumerable string keys.
unsafe fn own_pairs(vm: &mut Vm, args: *mut V, argc: usize, pairs: bool) -> Run<V> {
    let o = arg(args, argc, 0);
    if !is_kind(o, K_OBJ) {
        return Err(vm.leaves_out("entries of a record that is not plain is left out"));
    }
    let keys = vm.keys(*ptr(o) as u32);
    vm.make_room(32 + 4 * keys.len())?;
    let o = arg(args, argc, 0);
    let mut out = vec![];
    for (i, (k, attrs)) in keys.into_iter().enumerate() {
        let name = vm.atom_values[k as usize];
        if attrs & A_HIDDEN != 0 || !(is_str(name) && kind_of(ptr(name)) == K_STR) {
            continue;
        }
        if attrs & A_ACCESSOR != 0 {
            return Err(vm.leaves_out("entries through an accessor are left out"));
        }
        let v = *vm.slot(ptr(o), i as u32);
        out.push(if pairs { vm.array_from(&[name, v]) } else { v });
    }
    Ok(vm.array_from(&out))
}
pub unsafe fn object_entries(vm: &mut Vm, _: V, args: *mut V, argc: usize) -> Run<V> {
    own_pairs(vm, args, argc, true)
}
pub unsafe fn object_values(vm: &mut Vm, _: V, args: *mut V, argc: usize) -> Run<V> {
    own_pairs(vm, args, argc, false)
}

/// `\0constructArray(target, newTarget, arguments)`: construction with an
/// array's items as the arguments.
pub unsafe fn construct_array(
    vm: &mut Vm,
    dst: *mut V,
    args: *mut V,
    argc: usize,
    ret: *mut u64,
) -> Run<*mut u64> {
    let list = arg(args, argc, 2);
    if !is_kind(list, K_ARR) {
        return Err(vm.type_error("construction from arguments that are not an array"));
    }
    let at = vm.scratch.len();
    vm.scratch.push(arg(args, argc, 0));
    vm.scratch.push(arg(args, argc, 1));
    for i in 0..vm.array_len(list) {
        let v = vm.array_get(list, i);
        vm.scratch.push(if v == HOLE { UNDEF } else { v });
    }
    let n = vm.scratch.len() - at;
    let from = vm.scratch.as_mut_ptr().add(at);
    let out = crate::native::construct(vm, dst, from, n, ret);
    vm.scratch.truncate(at);
    out
}

/// `Reflect.ownKeys(o)`: string keys, then symbols.
pub unsafe fn own_keys(vm: &mut Vm, _: V, args: *mut V, argc: usize) -> Run<V> {
    let o = arg(args, argc, 0);
    if !matches!(o, v if is_kind(v, K_OBJ)) {
        return Err(vm.leaves_out("ownKeys of a record that is not plain is left out"));
    }
    let keys = vm.keys(*ptr(o) as u32);
    vm.make_room(16 + keys.len())?;
    let (mut strings, mut symbols) = (vec![], vec![]);
    for (k, _) in keys {
        let v = vm.atom_values[k as usize];
        if is_str(v) && kind_of(ptr(v)) == K_STR {
            if vm.bytes(v).first() != Some(&0) {
                strings.push(v);
            }
        } else {
            symbols.push(v);
        }
    }
    strings.extend(symbols);
    Ok(vm.array_from(&strings))
}
/// `Reflect.has(o, key)`.
pub unsafe fn has(vm: &mut Vm, _: V, args: *mut V, argc: usize) -> Run<V> {
    if !is_obj(arg(args, argc, 0)) {
        return Err(vm.type_error("Reflect.has of a value that is not an object"));
    }
    Ok(boolean(vm.has(arg(args, argc, 0), arg(args, argc, 1))?))
}
/// `Reflect.get(o, key)`, the receiver being the record itself.
pub unsafe fn get(vm: &mut Vm, _: V, args: *mut V, argc: usize) -> Run<V> {
    if !is_obj(arg(args, argc, 0)) {
        return Err(vm.type_error("Reflect.get of a value that is not an object"));
    }
    if argc > 2 && arg(args, argc, 2) != arg(args, argc, 0) {
        return Err(vm.leaves_out("Reflect.get with another receiver is left out"));
    }
    vm.get_elem(arg(args, argc, 0), arg(args, argc, 1))
}
/// `Reflect.apply(f, receiver, arguments)`.
pub unsafe fn apply(vm: &mut Vm, _: V, args: *mut V, argc: usize) -> Run<V> {
    let list = arg(args, argc, 2);
    if !is_kind(list, K_ARR) {
        return Err(vm.type_error("Reflect.apply with arguments that are not an array"));
    }
    let items: Vec<V> = (0..vm.array_len(list))
        .map(|i| match vm.array_get(list, i) {
            HOLE => UNDEF,
            v => v,
        })
        .collect();
    vm.call(arg(args, argc, 0), arg(args, argc, 1), &items)
}
/// `Reflect.defineProperty(o, key, descriptor)`: whether it was defined.
pub unsafe fn define_property(vm: &mut Vm, this: V, args: *mut V, argc: usize) -> Run<V> {
    match crate::objects::define_property(vm, this, args, argc) {
        Ok(_) => Ok(TRUE),
        Err(e) if vm.status == Status::Running && is_obj(e) => Ok(FALSE),
        Err(e) => Err(e),
    }
}

/// `delete o[key]`: a configurable own property removed and the record's
/// shape rebuilt without it; an array's element becomes a hole.
pub unsafe fn delete(vm: &mut Vm, o: V, key: V) -> Run<V> {
    if !is_obj(o) {
        if o == UNDEF || o == NULL {
            return Err(vm.type_error("deleting a property of undefined or null"));
        }
        return Ok(TRUE);
    }
    if is_kind(o, K_ARR) {
        if let Ok(i) = vm.key(key)? {
            if i < vm.array_len(o) {
                *ptr(*ptr(o).add(2)).add(2 + i) = HOLE;
            }
            return Ok(TRUE);
        }
    }
    if vm.is_proxy(o) || vm.view(o).is_some() {
        return Err(vm.leaves_out("deleting from a proxy or a typed array is left out"));
    }
    let atom = match vm.key(key)? {
        Ok(i) => vm.atom(i.to_string().as_bytes()),
        Err(atom) => atom,
    };
    let Some((_, attrs, index)) = vm.own(o, atom) else {
        return Ok(TRUE);
    };
    if attrs & A_FIXED != 0 {
        return Err(vm.type_error("deleting a property that is not configurable"));
    }
    let p = ptr(o);
    let keys = vm.keys(*p as u32);
    let values: Vec<V> = (0..keys.len()).map(|i| *vm.slot(p, i as u32)).collect();
    let s = &vm.shapes[*p as u32 as usize];
    let (proto, kind, cap) = (s.proto, s.kind, s.cap as usize);
    let mut shape = vm.root_shape(proto, kind, cap);
    let mut kept = vec![];
    for (i, &(k, a)) in keys.iter().enumerate() {
        if i as u32 != index {
            shape = vm.transition(shape, k, a);
            kept.push(values[i]);
        }
    }
    let p = ptr(o);
    *p = (*p & !0xffff_ffff) | shape as u64;
    for (i, v) in kept.into_iter().enumerate() {
        *vm.slot(p, i as u32) = v;
    }
    vm.epoch += 1;
    Ok(TRUE)
}
/// `Reflect.construct(target, arguments, newTarget)`.
pub unsafe fn reflect_construct(vm: &mut Vm, _: V, args: *mut V, argc: usize) -> Run<V> {
    let list = arg(args, argc, 1);
    if !is_kind(list, K_ARR) {
        return Err(vm.type_error("Reflect.construct with arguments that are not an array"));
    }
    let target = arg(args, argc, 0);
    let new_target = if argc > 2 { arg(args, argc, 2) } else { target };
    let mut all = vec![target, new_target];
    for i in 0..vm.array_len(list) {
        let v = vm.array_get(list, i);
        all.push(if v == HOLE { UNDEF } else { v });
    }
    vm.construct_nested(&all)
}
/// `Object.create(prototype, properties)`.
pub unsafe fn create(vm: &mut Vm, _: V, args: *mut V, argc: usize) -> Run<V> {
    let proto = arg(args, argc, 0);
    if !is_obj(proto) && proto != NULL {
        return Err(vm.type_error("Object.create with a prototype that is not an object or null"));
    }
    vm.make_room(16)?;
    let shape = vm.root_shape(*args, K_OBJ, 4);
    let o = vm.new_object(shape);
    let props = arg(args, argc, 1);
    if props == UNDEF {
        return Ok(o);
    }
    let at = vm.scratch.len();
    vm.scratch.extend_from_slice(&[o, props]);
    let from = vm.scratch.as_mut_ptr().add(at);
    let out = crate::objects::define_properties(vm, UNDEF, from, 2);
    let o = vm.scratch[at];
    vm.scratch.truncate(at);
    out.map(|_| o)
}
/// `Function(...)` and `new Function(...)`: no code is made from text.
pub unsafe fn function_call(vm: &mut Vm, _: V, _: *mut V, _: usize) -> Run<V> {
    Err(vm.type_error("EvalError: Dynamic code generation is disabled"))
}
