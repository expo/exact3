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
        vm.visit(1)?;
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
    let mut from = from;
    let quick = if is_kind(from, K_ARR) {
        vm.array_iterates_plainly(from)
    } else {
        None
    };
    let plain = quick.unwrap_or(false)
        || quick.is_none() && is_kind(from, K_ARR) && {
            // The read may collect: the array is held where the collector
            // finds it.
            vm.scratch.push(from);
            let method = vm.get(from, vm.iterator_atom);
            from = vm.scratch.pop().unwrap();
            let method = method?;
            vm.plain_array_iteration(method)
        };
    if plain {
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
            vm.visit(1)?;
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
        vm.visit(1)?;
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
    let keys = vm.charged_keys(*ptr(o) as u32)?;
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
        vm.visit(1)?;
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
    let keys = vm.charged_keys(*ptr(o) as u32)?;
    vm.make_room(16 + keys.len())?;
    let (mut strings, mut symbols) = (vec![], vec![]);
    for (k, _) in keys {
        if let Some(s) = vm.symbol_key(k) {
            symbols.push(s);
            continue;
        }
        let v = vm.atom_values[k as usize];
        if is_str(v) && kind_of(ptr(v)) == K_STR && vm.bytes(v).first() != Some(&0) {
            strings.push(v);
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
    let Some((_, attrs, _)) = vm.own(o, atom) else {
        // A built-in member not yet made is deleted all the same.
        vm.mark_deleted(o, atom)?;
        return Ok(TRUE);
    };
    if attrs & A_FIXED != 0 {
        return Err(vm.type_error("deleting a property that is not configurable"));
    }
    vm.scratch.push(o);
    let marked = vm.mark_deleted(o, atom);
    let o = vm.scratch.pop().unwrap();
    marked?;
    let Some((_, _, index)) = vm.own(o, atom) else {
        return Ok(TRUE);
    };
    let p = ptr(o);
    let keys = vm.charged_keys(*p as u32)?;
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
/// Whether `v` has `[[Construct]]`: a constructor function or class, a
/// bound one, or a built-in constructor (a global's own name, not a
/// namespace's).
pub unsafe fn is_constructor(vm: &mut Vm, v: V) -> bool {
    if !is_obj(v) {
        return false;
    }
    let p = ptr(v);
    match kind_of(p) {
        K_FUN => *p & (F_CTOR << 40) != 0,
        K_BOUND => is_constructor(vm, *p.add(2)),
        K_NATIVE => {
            let name = *p.add(3);
            if !is_str(name) {
                return false;
            }
            let name = vm.bytes(name);
            name.first().is_some_and(u8::is_ascii_uppercase)
                && !name.contains(&b'.')
                && !matches!(name, b"Math" | b"JSON" | b"Reflect" | b"Atomics" | b"Intl")
        }
        _ => false,
    }
}
/// `Reflect.construct(target, arguments, newTarget)`.
pub unsafe fn reflect_construct(vm: &mut Vm, _: V, args: *mut V, argc: usize) -> Run<V> {
    let target = arg(args, argc, 0);
    let new_target = if argc > 2 { arg(args, argc, 2) } else { target };
    if !is_constructor(vm, target) || !is_constructor(vm, new_target) {
        return Err(vm.type_error("Reflect.construct of a value that is not a constructor"));
    }
    let list = arg(args, argc, 1);
    if !is_kind(list, K_ARR) {
        return Err(vm.type_error("Reflect.construct with arguments that are not an array"));
    }
    let mut all = vec![target, new_target];
    for i in 0..vm.array_len(list) {
        vm.visit(1)?;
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

/// `Object.fromEntries(iterable)`: each `[key, value]` defined.
pub unsafe fn from_entries(vm: &mut Vm, _: V, args: *mut V, argc: usize) -> Run<V> {
    let items = iterate_all(vm, arg(args, argc, 0))?;
    let at = vm.scratch.len();
    vm.scratch.extend_from_slice(&items);
    let made = vm.make_room(16);
    let o = vm.plain();
    vm.scratch.push(o);
    let out = made.and_then(|_| {
        for i in 0..items.len() {
            vm.visit(1)?;
            let entry = vm.scratch[at + i];
            if !is_obj(entry) {
                return Err(vm.type_error("an entry that is not an object"));
            }
            let k = vm.get_elem(entry, int(0))?;
            vm.scratch.push(k);
            let v = vm.get_elem(vm.scratch[at + i], int(1));
            let k = vm.scratch.pop().unwrap();
            let v = v?;
            let atom = crate::forms::key_atom(vm, k)?;
            vm.scratch.push(v);
            vm.make_room(64)?;
            let v = vm.scratch.pop().unwrap();
            let o = vm.scratch[at + items.len()];
            vm.define(o, atom, 0, v);
        }
        Ok(())
    });
    let o = vm.scratch[at + items.len()];
    vm.scratch.truncate(at);
    out.map(|_| o)
}
/// `Object.getOwnPropertySymbols(o)`.
pub unsafe fn own_symbols(vm: &mut Vm, _: V, args: *mut V, argc: usize) -> Run<V> {
    let o = arg(args, argc, 0);
    if !is_obj(o) || !matches!(kind_of(ptr(o)), K_OBJ | K_FUN | K_ARR) {
        return Err(vm.leaves_out("own symbols of a record that is not plain are left out"));
    }
    let keys = vm.charged_keys(*ptr(o) as u32)?;
    vm.make_room(16 + keys.len())?;
    let mut out = vec![];
    for (k, _) in keys {
        if let Some(s) = vm.symbol_key(k) {
            out.push(s);
        }
    }
    Ok(vm.array_from(&out))
}

/// The state a combinator's element functions share: the results, the
/// count still waiting, the promise answered, and the kind.
unsafe fn combinator(vm: &mut Vm, args: *mut V, argc: usize, kind: i32) -> Run<V> {
    match combine(vm, args, argc, kind) {
        // A throw while the items are read or subscribed rejects the
        // answer (IfAbruptRejectPromise); a stop goes on as a stop.
        Err(e) if vm.status == crate::heap::Status::Running => {
            vm.scratch.push(e);
            let room = vm.make_room(16);
            let e = vm.scratch.pop().unwrap();
            room?;
            let p = vm.new_promise();
            vm.scratch.push(p);
            let settled = vm.settle(p, 2, e);
            let p = vm.scratch.pop().unwrap();
            settled.map(|_| p)
        }
        out => out,
    }
}
unsafe fn combine(vm: &mut Vm, args: *mut V, argc: usize, kind: i32) -> Run<V> {
    let items = iterate_all(vm, arg(args, argc, 0))?;
    let at = vm.scratch.len();
    vm.scratch.extend_from_slice(&items);
    let out = (|| -> Run<V> {
        vm.make_room(64 + 8 * items.len())?;
        let p = vm.new_promise();
        vm.scratch.push(p);
        let results = vm.array_from(&vec![UNDEF; items.len()]);
        vm.scratch.push(results);
        let state = vm.new_slots(4);
        *ptr(state).add(2) = vm.scratch[at + items.len() + 1];
        *ptr(state).add(3) = int(items.len() as i32);
        *ptr(state).add(4) = vm.scratch[at + items.len()];
        *ptr(state).add(5) = int(kind);
        vm.scratch.push(state);
        let base = at + items.len();
        if items.is_empty() {
            let (p, results) = (vm.scratch[base], vm.scratch[base + 1]);
            if kind == 2 {
                return Ok(p);
            }
            vm.resolve_promise(p, results)?;
            return Ok(vm.scratch[base]);
        }
        for i in 0..items.len() {
            vm.visit(1)?;
            let q = vm.promise_of(vm.scratch[at + i])?;
            vm.scratch.push(q);
            vm.make_room(64)?;
            let mut fns = [UNDEF, UNDEF];
            for (j, name) in [&b"\0combinatorOk"[..], b"\0combinatorErr"]
                .into_iter()
                .enumerate()
            {
                let id = crate::native::carried(name);
                let a = vm.atom(name);
                let f = vm.native_perm(id, a);
                let cell = vm.new_slots(2);
                *ptr(cell).add(2) = vm.scratch[base + 2];
                *ptr(cell).add(3) = int(i as i32);
                vm.scratch.push(cell);
                let shape = vm.root_shape(vm.function_proto, K_BOUND, 0);
                let b = vm.alloc(5);
                *b = header(shape, K_BOUND, 0, 0);
                *b.add(1) = UNDEF;
                *b.add(2) = f;
                *b.add(3) = vm.scratch.pop().unwrap();
                *b.add(4) = UNDEF;
                fns[j] = obj(b);
                vm.scratch.push(fns[j]);
            }
            let (err, ok) = (vm.scratch.pop().unwrap(), vm.scratch.pop().unwrap());
            let q = vm.scratch.pop().unwrap();
            let (ok, err) = match kind {
                // race: the promise's own resolvers.
                2 => (UNDEF, UNDEF),
                _ => (ok, err),
            };
            if kind == 2 {
                vm.react(q, UNDEF, UNDEF, vm.scratch[base], UNDEF)?;
            } else {
                vm.react(q, ok, err, UNDEF, UNDEF)?;
            }
        }
        Ok(vm.scratch[base])
    })();
    vm.scratch.truncate(at);
    out
}
pub unsafe fn all(vm: &mut Vm, _: V, args: *mut V, argc: usize) -> Run<V> {
    combinator(vm, args, argc, 0)
}
pub unsafe fn all_settled(vm: &mut Vm, _: V, args: *mut V, argc: usize) -> Run<V> {
    combinator(vm, args, argc, 1)
}
pub unsafe fn race(vm: &mut Vm, _: V, args: *mut V, argc: usize) -> Run<V> {
    combinator(vm, args, argc, 2)
}
/// An element settled: `this` is `[state, index]`.
unsafe fn element(vm: &mut Vm, this: V, args: *mut V, argc: usize, ok: bool) -> Run<V> {
    let state = *ptr(this).add(2);
    let index = as_int(*ptr(this).add(3)) as usize;
    let kind = as_int(*ptr(state).add(5));
    let v = arg(args, argc, 0);
    if kind == 0 && !ok {
        let p = *ptr(state).add(4);
        vm.settle(p, 2, v)?;
        return Ok(UNDEF);
    }
    let at = vm.scratch.len();
    vm.scratch.extend_from_slice(&[this, v]);
    let out = (|| -> Run<()> {
        let value = if kind == 1 {
            vm.make_room(32)?;
            let o = vm.plain();
            vm.scratch.push(o);
            let (s, val) = (
                vm.atom(b"status"),
                vm.atom(if ok { &b"value"[..] } else { b"reason" }),
            );
            let text = vm.intern(if ok { b"fulfilled" } else { b"rejected" });
            let o = *vm.scratch.last().unwrap();
            vm.add(o, s, 0, text);
            vm.add(o, val, 0, vm.scratch[at + 1]);
            vm.scratch.pop().unwrap()
        } else {
            vm.scratch[at + 1]
        };
        let state = *ptr(vm.scratch[at]).add(2);
        let results = *ptr(state).add(2);
        *ptr(*ptr(results).add(2)).add(2 + index) = value;
        let left = as_int(*ptr(state).add(3)) - 1;
        *ptr(state).add(3) = int(left);
        if left == 0 {
            let p = *ptr(state).add(4);
            vm.resolve_promise(p, results)?;
        }
        Ok(())
    })();
    vm.scratch.truncate(at);
    out.map(|_| UNDEF)
}
pub unsafe fn element_ok(vm: &mut Vm, this: V, args: *mut V, argc: usize) -> Run<V> {
    element(vm, this, args, argc, true)
}
pub unsafe fn element_err(vm: &mut Vm, this: V, args: *mut V, argc: usize) -> Run<V> {
    element(vm, this, args, argc, false)
}

impl Vm {
    /// The symbol an atom names, a well-known one included: those are
    /// keyed by the floor's own `\0Symbol.` atoms.
    pub unsafe fn symbol_key(&mut self, k: u32) -> Option<V> {
        let v = self.atom_values[k as usize];
        if !is_str(v) {
            return None;
        }
        if kind_of(ptr(v)) == K_SYM {
            return Some(v);
        }
        let name = self.bytes(v).to_vec();
        let name = name.strip_prefix(b"\0Symbol.")?;
        self.well_known(name)
    }
}

/// A value rebuilt through a JSON replacer: a function called on each
/// holder and key, or an array naming the keys kept.
pub unsafe fn replace_for_json(vm: &mut Vm, value: V, replacer: V) -> Run<V> {
    let function = is_obj(replacer) && matches!(kind_of(ptr(replacer)), K_FUN | K_NATIVE | K_BOUND);
    let keep: Option<Vec<u32>> = if is_kind(replacer, K_ARR) {
        let mut out = vec![];
        for i in 0..vm.array_len(replacer) {
            vm.visit(1)?;
            let k = vm.array_get(replacer, i);
            if is_num(k) || (is_str(k) && kind_of(ptr(k)) == K_STR) {
                let t = vm.to_text(k)?;
                out.push(vm.atom(&t));
            }
        }
        Some(out)
    } else {
        None
    };
    if !function && keep.is_none() {
        return Ok(value);
    }
    let at = vm.scratch.len();
    vm.scratch.push(replacer);
    vm.make_room(16)?;
    let holder = vm.plain();
    vm.scratch.push(holder);
    let empty = vm.atom(b"");
    vm.add(vm.scratch[at + 1], empty, 0, value);
    let key = vm.intern(b"");
    let out = walk(vm, at, at + 1, key, function, keep.as_deref(), &mut vec![]);
    vm.scratch.truncate(at);
    out
}
/// One property of a holder (scratch `holder`) by key, rebuilt.
unsafe fn walk(
    vm: &mut Vm,
    at: usize,
    holder: usize,
    key: V,
    function: bool,
    keep: Option<&[u32]>,
    open: &mut Vec<usize>,
) -> Run<V> {
    let mut v = vm.get_elem(vm.scratch[holder], key)?;
    if is_obj(v) {
        let to_json = vm.atom(b"toJSON");
        let f = vm.get(v, to_json)?;
        if is_obj(f) && matches!(kind_of(ptr(f)), K_FUN | K_NATIVE | K_BOUND) {
            v = vm.call(f, v, &[key])?;
        }
    }
    if function {
        vm.scratch.push(v);
        let r = vm.call(vm.scratch[at], vm.scratch[holder], &[key, v]);
        vm.scratch.pop();
        v = r?;
    }
    if !is_obj(v) || !matches!(kind_of(ptr(v)), K_OBJ | K_ARR) {
        return Ok(v);
    }
    // The records being written, by their places among the scratch roots:
    // one met again is a cycle; past 4,096 levels the walk is left out,
    // as it is the native stack's.
    if open.iter().any(|&p| vm.scratch[p] == v) {
        return Err(vm.type_error("JSON.stringify of a cyclic structure"));
    }
    if open.len() >= 4096 {
        return Err(vm.leaves_out("JSON nested past 4,096 levels is left out"));
    }
    let base = vm.scratch.len();
    vm.scratch.push(v);
    open.push(base);
    let out = (|| -> Run<V> {
        vm.make_room(16)?;
        if is_kind(vm.scratch[base], K_ARR) {
            let a = vm.new_array(0);
            vm.scratch.push(a);
            for i in 0..vm.array_len(vm.scratch[base]) {
                vm.visit(1)?;
                let k = vm.intern(i.to_string().as_bytes());
                let x = walk(vm, at, base, k, function, None, open)?;
                vm.scratch.push(x);
                // A push that fills the copy's slots doubles them.
                let grows = 2 * vm.array_len(vm.scratch[base + 1]) + 8;
                vm.make_room(16 + grows)?;
                let x = vm.scratch.pop().unwrap();
                vm.array_push(vm.scratch[base + 1], x);
            }
            return Ok(vm.scratch[base + 1]);
        }
        let o = vm.plain();
        vm.scratch.push(o);
        let keys: Vec<u32> = match keep {
            Some(k) => k.to_vec(),
            None => vm
                .keys(*ptr(vm.scratch[base]) as u32)
                .into_iter()
                .filter(|&(k, a)| {
                    let n = vm.atom_values[k as usize];
                    a & A_HIDDEN == 0 && is_str(n) && kind_of(ptr(n)) == K_STR
                })
                .map(|(k, _)| k)
                .collect(),
        };
        for k in keys {
            if vm.find(vm.scratch[base], k).is_none() {
                continue;
            }
            let name = vm.atom_values[k as usize];
            let x = walk(vm, at, base, name, function, keep, open)?;
            if x == UNDEF || (is_obj(x) && matches!(kind_of(ptr(x)), K_FUN | K_NATIVE | K_BOUND)) {
                continue;
            }
            vm.scratch.push(x);
            vm.make_room(64)?;
            let x = vm.scratch.pop().unwrap();
            vm.define(vm.scratch[base + 1], k, 0, x);
        }
        Ok(vm.scratch[base + 1])
    })();
    open.pop();
    vm.scratch.truncate(base);
    out
}

/// `Object.getOwnPropertyDescriptors(o)`.
pub unsafe fn own_descriptors(vm: &mut Vm, _: V, args: *mut V, argc: usize) -> Run<V> {
    let o = arg(args, argc, 0);
    if !is_kind(o, K_OBJ) && !is_kind(o, K_FUN) {
        return Err(vm.leaves_out("descriptors of a record that is not plain are left out"));
    }
    let keys = vm.charged_keys(*ptr(o) as u32)?;
    let at = vm.scratch.len();
    vm.scratch.push(o);
    vm.make_room(16)?;
    let out = vm.plain();
    vm.scratch.push(out);
    let result = (|| -> Run<V> {
        for (k, _) in keys {
            let name = vm.atom_values[k as usize];
            if is_str(name) && kind_of(ptr(name)) == K_STR && vm.bytes(name).first() == Some(&0) {
                continue;
            }
            let key = vm.symbol_key(k).unwrap_or(name);
            let mut pair = [vm.scratch[at], key];
            let d = crate::objects::own_descriptor(vm, UNDEF, pair.as_mut_ptr(), 2)?;
            vm.scratch.push(d);
            vm.make_room(64)?;
            let d = vm.scratch.pop().unwrap();
            vm.define(vm.scratch[at + 1], k, 0, d);
        }
        Ok(vm.scratch[at + 1])
    })();
    vm.scratch.truncate(at);
    result
}

/// `\0objectRest(source, excluded)`: a new record with the source's own
/// enumerable properties but the keys excluded, read in order (a getter
/// runs).
pub unsafe fn object_rest(vm: &mut Vm, _: V, args: *mut V, argc: usize) -> Run<V> {
    let source = arg(args, argc, 0);
    if source == UNDEF || source == NULL {
        return Err(vm.type_error("destructuring undefined or null"));
    }
    let excluded = arg(args, argc, 1);
    let mut skip = std::collections::HashSet::new();
    if is_kind(excluded, K_ARR) {
        for i in 0..vm.array_len(excluded) {
            vm.visit(1)?;
            let k = vm.array_get(excluded, i);
            skip.insert(crate::forms::key_atom(vm, k)?);
        }
    }
    let at = vm.scratch.len();
    vm.scratch.push(*args);
    let out = (|| {
        vm.make_room(16)?;
        let target = vm.plain();
        vm.scratch.push(target);
        let from = vm.scratch[at];
        let keys: Vec<u32> = if is_kind(from, K_ARR) {
            let mut ks = vec![];
            for i in 0..vm.array_len(from) {
                vm.visit(1)?;
                if vm.array_get(vm.scratch[at], i) != HOLE {
                    ks.push(vm.atom(i.to_string().as_bytes()));
                }
            }
            ks
        } else if is_str(from) && kind_of(ptr(from)) == K_STR {
            let n = vm.code_units(from)?.len();
            (0..n).map(|i| vm.atom(i.to_string().as_bytes())).collect()
        } else if is_obj(from) && !vm.is_proxy(from) {
            vm.settle_own(from);
            vm.charged_keys(*ptr(vm.scratch[at]) as u32)?
                .into_iter()
                .filter(|&(k, attrs)| {
                    let name = vm.atom_values[k as usize];
                    attrs & A_HIDDEN == 0
                        && !(is_str(name)
                            && kind_of(ptr(name)) == K_STR
                            && vm.bytes(name).first() == Some(&0))
                })
                .map(|(k, _)| k)
                .collect()
        } else if is_obj(from) {
            return Err(vm.leaves_out("a rest of a proxy is left out"));
        } else {
            vec![]
        };
        for k in keys {
            if skip.contains(&k) {
                continue;
            }
            let v = vm.get(vm.scratch[at], k)?;
            vm.scratch.push(v);
            vm.make_room(16)?;
            let v = vm.scratch.pop().unwrap();
            vm.define(vm.scratch[at + 1], k, 0, v);
        }
        Ok(vm.scratch[at + 1])
    })();
    vm.scratch.truncate(at);
    out
}
