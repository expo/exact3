use super::*;

pub fn builtin_map_ctor(vm: &mut Vm, args: &[Value]) -> Result<Value, Value> {
    let init_arg = args.first().copied().unwrap_or(Value::UNDEFINED);
    let saved = vm.push_root(init_arg);
    let mp = vm.roots.intrinsics.map_proto;
    let m = alloc_collection(vm, CellKind::Map, mp).map_err(|_| {
        vm.pop_roots(saved);
        vm.make_range_error("Out of memory")
    })?;
    let m_root = vm.push_root(Value::from_object(m));
    let init = vm.root_at(saved);
    if !init.is_undefined() && !init.is_null() {
        let items = match collect_iterable(vm, init) {
            Ok(v) => v,
            Err(e) => {
                vm.pop_roots(saved);
                return Err(e);
            }
        };
        let base = vm.roots.handles.len();
        for &it in &items {
            vm.push_root(it);
        }
        for i in 0..items.len() {
            let entry = vm.root_at(base + i);
            if !entry.is_object() {
                vm.pop_roots(saved);
                return Err(vm.make_type_error("Iterator value is not an entry object"));
            }
            let (k, v) = {
                let p = entry.as_ptr().unwrap();
                let hdr = unsafe { *(vm.heap.ptr_to_raw(p) as *const CellHeader) };
                if hdr.kind() == Some(CellKind::Array) {
                    (array_get(vm, p, 0), array_get(vm, p, 1))
                } else {
                    let a0 = vm.roots.atoms.intern("0");
                    let a1 = vm.roots.atoms.intern("1");
                    let k0 = get_prop_result(vm, entry, a0, None).inspect_err(|_| {
                        vm.pop_roots(saved);
                    })?;
                    let kr = vm.push_root(k0);
                    let v0 =
                        get_prop_result(vm, vm.root_at(base + i), a1, None).inspect_err(|_| {
                            vm.pop_roots(saved);
                        })?;
                    let k_live = vm.root_at(kr);
                    vm.pop_roots(kr);
                    (k_live, v0)
                }
            };
            let m_live = vm.root_at(m_root).as_ptr().unwrap();
            map_set(vm, m_live, k, v, false).map_err(|_| {
                vm.pop_roots(saved);
                vm.make_range_error("Out of memory")
            })?;
        }
    }
    let out = vm.root_at(m_root);
    vm.pop_roots(saved);
    Ok(out)
}

pub fn builtin_set_ctor(vm: &mut Vm, args: &[Value]) -> Result<Value, Value> {
    let init_arg = args.first().copied().unwrap_or(Value::UNDEFINED);
    let saved = vm.push_root(init_arg);
    let sp = vm.roots.intrinsics.set_proto;
    let s = alloc_collection(vm, CellKind::Set, sp).map_err(|_| {
        vm.pop_roots(saved);
        vm.make_range_error("Out of memory")
    })?;
    let s_root = vm.push_root(Value::from_object(s));
    let init = vm.root_at(saved);
    if !init.is_undefined() && !init.is_null() {
        let items = match collect_iterable(vm, init) {
            Ok(v) => v,
            Err(e) => {
                vm.pop_roots(saved);
                return Err(e);
            }
        };
        let base = vm.roots.handles.len();
        for &it in &items {
            vm.push_root(it);
        }
        for i in 0..items.len() {
            let item = vm.root_at(base + i);
            let s_live = vm.root_at(s_root).as_ptr().unwrap();
            set_add(vm, s_live, item, false).map_err(|_| {
                vm.pop_roots(saved);
                vm.make_range_error("Out of memory")
            })?;
        }
    }
    let out = vm.root_at(s_root);
    vm.pop_roots(saved);
    Ok(out)
}

pub fn builtin_weakmap_ctor(vm: &mut Vm, args: &[Value]) -> Result<Value, Value> {
    let init_arg = args.first().copied().unwrap_or(Value::UNDEFINED);
    let saved = vm.push_root(init_arg);
    let wp = vm.roots.intrinsics.weakmap_proto;
    let wm = alloc_collection(vm, CellKind::WeakMap, wp).map_err(|_| {
        vm.pop_roots(saved);
        vm.make_range_error("Out of memory")
    })?;
    let wm_root = vm.push_root(Value::from_object(wm));
    let init = vm.root_at(saved);
    if !init.is_undefined() && !init.is_null() {
        let items = match collect_iterable(vm, init) {
            Ok(v) => v,
            Err(e) => {
                vm.pop_roots(saved);
                return Err(e);
            }
        };
        let base = vm.roots.handles.len();
        for &it in &items {
            vm.push_root(it);
        }
        for i in 0..items.len() {
            let entry = vm.root_at(base + i);
            if !entry.is_object() {
                vm.pop_roots(saved);
                return Err(vm.make_type_error("Iterator value is not an entry object"));
            }
            let (k, v) = {
                let p = entry.as_ptr().unwrap();
                let hdr = unsafe { *(vm.heap.ptr_to_raw(p) as *const CellHeader) };
                if hdr.kind() == Some(CellKind::Array) {
                    (array_get(vm, p, 0), array_get(vm, p, 1))
                } else {
                    let a0 = vm.roots.atoms.intern("0");
                    let a1 = vm.roots.atoms.intern("1");
                    let k0 = get_prop_result(vm, entry, a0, None).inspect_err(|_| {
                        vm.pop_roots(saved);
                    })?;
                    let kr = vm.push_root(k0);
                    let v0 =
                        get_prop_result(vm, vm.root_at(base + i), a1, None).inspect_err(|_| {
                            vm.pop_roots(saved);
                        })?;
                    let k_live = vm.root_at(kr);
                    vm.pop_roots(kr);
                    (k_live, v0)
                }
            };
            if !can_be_held_weakly(vm, k) {
                vm.pop_roots(saved);
                return Err(vm.make_type_error("Invalid value used as weak map key"));
            }
            let wm_live = vm.root_at(wm_root).as_ptr().unwrap();
            map_set(vm, wm_live, k, v, true).map_err(|_| {
                vm.pop_roots(saved);
                vm.make_range_error("Out of memory")
            })?;
        }
    }
    let out = vm.root_at(wm_root);
    vm.pop_roots(saved);
    Ok(out)
}

pub fn builtin_weakset_ctor(vm: &mut Vm, args: &[Value]) -> Result<Value, Value> {
    let init_arg = args.first().copied().unwrap_or(Value::UNDEFINED);
    let saved = vm.push_root(init_arg);
    let wp = vm.roots.intrinsics.weakset_proto;
    let ws = alloc_collection(vm, CellKind::WeakSet, wp).map_err(|_| {
        vm.pop_roots(saved);
        vm.make_range_error("Out of memory")
    })?;
    let ws_root = vm.push_root(Value::from_object(ws));
    let init = vm.root_at(saved);
    if !init.is_undefined() && !init.is_null() {
        let items = match collect_iterable(vm, init) {
            Ok(v) => v,
            Err(e) => {
                vm.pop_roots(saved);
                return Err(e);
            }
        };
        let base = vm.roots.handles.len();
        for &it in &items {
            vm.push_root(it);
        }
        for i in 0..items.len() {
            let item = vm.root_at(base + i);
            if !can_be_held_weakly(vm, item) {
                vm.pop_roots(saved);
                return Err(vm.make_type_error("Invalid value used in weak set"));
            }
            let ws_live = vm.root_at(ws_root).as_ptr().unwrap();
            set_add(vm, ws_live, item, true).map_err(|_| {
                vm.pop_roots(saved);
                vm.make_range_error("Out of memory")
            })?;
        }
    }
    let out = vm.root_at(ws_root);
    vm.pop_roots(saved);
    Ok(out)
}

pub fn builtin_map_method(
    vm: &mut Vm,
    this: Value,
    args: &[Value],
    op: u8,
) -> Result<Value, Value> {
    let Some(ptr) = check_collection_kind(vm, this, CellKind::Map) else {
        return Err(vm.make_type_error("Map method called on non-Map"));
    };
    let k = args.first().copied().unwrap_or(Value::UNDEFINED);
    let v = args.get(1).copied().unwrap_or(Value::UNDEFINED);
    match op {
        0 => Ok(map_get(vm, ptr, k).unwrap_or(Value::UNDEFINED)),
        1 => {
            let saved = vm.push_root(this);
            map_set(vm, ptr, k, v, false).map_err(|_| vm.make_range_error("Out of memory"))?;
            let out = vm.root_at(saved);
            vm.pop_roots(saved);
            Ok(out)
        }
        2 => Ok(Value::from_bool(map_get(vm, ptr, k).is_some())),
        3 => Ok(Value::from_bool(map_delete(vm, ptr, k))),
        4 => {
            collection_clear(vm, ptr);
            Ok(Value::UNDEFINED)
        }
        5 => {
            // forEach(cb, thisArg)
            let cb = k;
            let this_arg = v;
            let saved = vm.push_root(this);
            vm.push_root(cb);
            vm.push_root(this_arg);
            let mut idx = 0usize;
            let mut last_epoch =
                unsafe { (*(vm.heap.ptr_to_raw(ptr) as *const CollectionCell)).clear_epoch };
            loop {
                let col = vm.root_at(saved).as_ptr().unwrap();
                let (entries, cur_epoch) = unsafe {
                    let c = &*(vm.heap.ptr_to_raw(col) as *const CollectionCell);
                    (c.entries, c.clear_epoch)
                };
                if cur_epoch != last_epoch {
                    idx = 0;
                    last_epoch = cur_epoch;
                }
                if entries.is_null() {
                    break;
                }
                let raw = vm.heap.ptr_to_raw(entries);
                let len = unsafe { (*(raw as *const SmallValueArrayCell)).len as usize };
                if idx + 2 > len {
                    break;
                }
                let (sk, sv) = unsafe {
                    let s =
                        raw.add(core::mem::size_of::<SmallValueArrayCell>()) as *const SmallValue;
                    (*s.add(idx), *s.add(idx + 1))
                };
                idx += 2;
                if sk != SmallValue::EMPTY {
                    let kv = vm.unpack_small_value(sk);
                    let vv = vm.unpack_small_value(sv);
                    vm.call_value(
                        vm.root_at(saved + 1),
                        vm.root_at(saved + 2),
                        &[vv, kv, vm.root_at(saved)],
                    )?;
                }
            }
            vm.pop_roots(saved);
            Ok(Value::UNDEFINED)
        }
        6 => make_iterator_obj(vm, IterKind::MapKeys, this)
            .map_err(|_| vm.make_range_error("Out of memory")),
        7 => make_iterator_obj(vm, IterKind::MapValues, this)
            .map_err(|_| vm.make_range_error("Out of memory")),
        8 => make_iterator_obj(vm, IterKind::MapEntries, this)
            .map_err(|_| vm.make_range_error("Out of memory")),
        _ => Ok(Value::UNDEFINED),
    }
}

pub fn builtin_set_method(
    vm: &mut Vm,
    this: Value,
    args: &[Value],
    op: u8,
) -> Result<Value, Value> {
    let Some(ptr) = check_collection_kind(vm, this, CellKind::Set) else {
        return Err(vm.make_type_error("Set method called on non-Set"));
    };
    let k = args.first().copied().unwrap_or(Value::UNDEFINED);
    let this_arg = args.get(1).copied().unwrap_or(Value::UNDEFINED);
    match op {
        0 => {
            let saved = vm.push_root(this);
            set_add(vm, ptr, k, false).map_err(|_| vm.make_range_error("Out of memory"))?;
            let out = vm.root_at(saved);
            vm.pop_roots(saved);
            Ok(out)
        }
        1 => Ok(Value::from_bool(set_has(vm, ptr, k))),
        2 => Ok(Value::from_bool(set_delete(vm, ptr, k))),
        3 => {
            collection_clear(vm, ptr);
            Ok(Value::UNDEFINED)
        }
        4 => {
            // forEach(cb, thisArg)
            let saved = vm.push_root(this);
            vm.push_root(k);
            vm.push_root(this_arg);
            let mut idx = 0usize;
            let mut last_epoch =
                unsafe { (*(vm.heap.ptr_to_raw(ptr) as *const CollectionCell)).clear_epoch };
            loop {
                let col = vm.root_at(saved).as_ptr().unwrap();
                let (entries, cur_epoch) = unsafe {
                    let c = &*(vm.heap.ptr_to_raw(col) as *const CollectionCell);
                    (c.entries, c.clear_epoch)
                };
                if cur_epoch != last_epoch {
                    idx = 0;
                    last_epoch = cur_epoch;
                }
                if entries.is_null() {
                    break;
                }
                let raw = vm.heap.ptr_to_raw(entries);
                let len = unsafe { (*(raw as *const SmallValueArrayCell)).len as usize };
                if idx >= len {
                    break;
                }
                let sv = unsafe {
                    *(raw.add(core::mem::size_of::<SmallValueArrayCell>()) as *const SmallValue)
                        .add(idx)
                };
                idx += 1;
                if sv != SmallValue::EMPTY {
                    let vv = vm.unpack_small_value(sv);
                    vm.call_value(
                        vm.root_at(saved + 1),
                        vm.root_at(saved + 2),
                        &[vv, vv, vm.root_at(saved)],
                    )?;
                }
            }
            vm.pop_roots(saved);
            Ok(Value::UNDEFINED)
        }
        5 => make_iterator_obj(vm, IterKind::SetValues, this)
            .map_err(|_| vm.make_range_error("Out of memory")),
        6 => make_iterator_obj(vm, IterKind::SetEntries, this)
            .map_err(|_| vm.make_range_error("Out of memory")),
        _ => Ok(Value::UNDEFINED),
    }
}

pub fn builtin_weakmap_method(
    vm: &mut Vm,
    this: Value,
    args: &[Value],
    op: u8,
) -> Result<Value, Value> {
    let Some(ptr) = check_collection_kind(vm, this, CellKind::WeakMap) else {
        return Err(vm.make_type_error("WeakMap method called on non-WeakMap"));
    };
    let k = args.first().copied().unwrap_or(Value::UNDEFINED);
    let v = args.get(1).copied().unwrap_or(Value::UNDEFINED);
    match op {
        0 => Ok(if can_be_held_weakly(vm, k) {
            map_get(vm, ptr, k).unwrap_or(Value::UNDEFINED)
        } else {
            Value::UNDEFINED
        }),
        1 => {
            if !can_be_held_weakly(vm, k) {
                return Err(vm.make_type_error("Invalid value used as weak map key"));
            }
            let saved = vm.push_root(this);
            map_set(vm, ptr, k, v, true).map_err(|_| vm.make_range_error("Out of memory"))?;
            let out = vm.root_at(saved);
            vm.pop_roots(saved);
            Ok(out)
        }
        2 => Ok(Value::from_bool(
            can_be_held_weakly(vm, k) && map_get(vm, ptr, k).is_some(),
        )),
        3 => Ok(Value::from_bool(
            can_be_held_weakly(vm, k) && map_delete(vm, ptr, k),
        )),
        _ => Ok(Value::UNDEFINED),
    }
}

pub fn builtin_weakset_method(
    vm: &mut Vm,
    this: Value,
    args: &[Value],
    op: u8,
) -> Result<Value, Value> {
    let Some(ptr) = check_collection_kind(vm, this, CellKind::WeakSet) else {
        return Err(vm.make_type_error("WeakSet method called on non-WeakSet"));
    };
    let k = args.first().copied().unwrap_or(Value::UNDEFINED);
    match op {
        0 => {
            if !can_be_held_weakly(vm, k) {
                return Err(vm.make_type_error("Invalid value used in weak set"));
            }
            let saved = vm.push_root(this);
            set_add(vm, ptr, k, true).map_err(|_| vm.make_range_error("Out of memory"))?;
            let out = vm.root_at(saved);
            vm.pop_roots(saved);
            Ok(out)
        }
        1 => Ok(Value::from_bool(
            can_be_held_weakly(vm, k) && set_has(vm, ptr, k),
        )),
        2 => Ok(Value::from_bool(
            can_be_held_weakly(vm, k) && set_delete(vm, ptr, k),
        )),
        _ => Ok(Value::UNDEFINED),
    }
}

pub fn builtin_symbol_ctor(vm: &mut Vm, args: &[Value]) -> Result<Value, Value> {
    let desc = match args.first().copied() {
        None => None,
        Some(v) if v.is_undefined() => None,
        Some(v) => Some(vm.format_value(v)),
    };
    let id = vm.symbols.create(desc);
    Ok(Value::from_symbol(id))
}

pub fn builtin_symbol_for(vm: &mut Vm, args: &[Value]) -> Result<Value, Value> {
    let key = vm.format_value(args.first().copied().unwrap_or(Value::UNDEFINED));
    Ok(Value::from_symbol(vm.symbols.symbol_for(&key)))
}

pub fn builtin_symbol_key_for(vm: &mut Vm, args: &[Value]) -> Result<Value, Value> {
    let v = args.first().copied().unwrap_or(Value::UNDEFINED);
    let Some(sym) = v.as_symbol() else {
        return Err(vm.make_type_error("Symbol.keyFor requires a symbol"));
    };
    match vm.symbols.key_for(sym).map(|s| s.to_string()) {
        Some(k) => {
            let p = vm
                .alloc_str(&k)
                .map_err(|_| vm.make_range_error("Out of memory"))?;
            Ok(Value::from_string(p))
        }
        None => Ok(Value::UNDEFINED),
    }
}

pub use crate::proxy::*;
