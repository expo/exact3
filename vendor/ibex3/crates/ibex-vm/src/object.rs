//! Heap object, array (`ElementsKind`), typed-array, and property-access operations
//! with 4-entry PIC population and capability-safe `immutable_prototype` / `frozen` enforcement.
//!
//! @ref LLP 0001#33-object-model-hidden-classes-and-inline-caches — PICs and ElementsKind arrays
//! @ref LLP 0001#5-capability-security-invariants-phase-1 — override-safe immutable_prototype

use crate::abi::{
    PIC_ABSENT, PIC_ADD_INLINE, PIC_OWN_INLINE, PIC_OWN_OVERFLOW, PIC_PROTO_INLINE, Pic4, PicEntry,
};
use crate::shape::{
    PROP_ACCESSOR, PROP_CONFIGURABLE, PROP_DEFAULT, PROP_WRITABLE, SHAPE_FLAG_IS_PROTO,
};
use crate::string::{heap_string_to_rust, heap_strings_equal, js_str_to_f64};
use crate::vm::Vm;
use ibex_heap::{
    ArrayCell, CellHeader, CellKind, ClosureCell, FLAG_FROZEN, FLAG_IMMUTABLE_PROTO, NativeFnCell,
    ObjectCell, OutOfMemory, SmallValueArrayCell, object_size, sv_array_size,
};
use ibex_value::{HeapPtr32, SmallValue, Value};

pub use crate::array::{
    alloc_array, array_delete, array_get, array_has, array_len, array_pop, array_push, array_set,
    array_set_length,
};
pub use crate::descriptor::{freeze_object, is_object_frozen, is_object_sealed, seal_object};
pub use crate::typed_array::{
    alloc_array_buffer, alloc_typed_array, typed_array_get, typed_array_set,
};

/// Mutable slice over an `ObjectCell`'s inline `SmallValue` slots.
///
/// # Safety
/// `ptr` must point to a valid `ObjectCell` inside `cage_base` with no overlapping aliases.
#[inline(always)]
pub unsafe fn object_inline_slots_mut<'a>(
    cage_base: *mut u8,
    ptr: HeapPtr32,
) -> &'a mut [SmallValue] {
    let raw = unsafe { cage_base.add(ptr.raw() as usize) };
    let hdr = unsafe { *(raw as *const CellHeader) };
    let cap = hdr.aux() as usize;
    unsafe {
        core::slice::from_raw_parts_mut(
            raw.add(core::mem::size_of::<ObjectCell>()) as *mut SmallValue,
            cap,
        )
    }
}

/// Return the root `shape_id` uniquely associated with `proto`.
/// Shape 1 is reserved exclusively for objects whose prototype is `Object.prototype`.
pub fn root_shape_for_proto(vm: &mut Vm, proto: HeapPtr32) -> u32 {
    let obj_proto = vm.roots.intrinsics.object_proto;
    if !proto.is_null() && proto == obj_proto {
        return vm.shapes.root_shape_id();
    }
    if proto.is_null() {
        if vm.null_proto_root_shape == 0 {
            vm.null_proto_root_shape = vm.shapes.new_root_shape();
        }
        return vm.null_proto_root_shape;
    }
    for &(p, sh) in &vm.roots.proto_root_shapes {
        if p == proto {
            return sh;
        }
    }
    let sh = vm.shapes.new_root_shape();
    if vm.roots.proto_root_shapes.len() < 256 {
        vm.roots.proto_root_shapes.push((proto, sh));
    }
    sh
}

/// Mark every mutable object along `proto`'s prototype chain with `SHAPE_FLAG_IS_PROTO`
/// so future structural mutations (property adds/deletes/redefinitions) invalidate proto PICs.
pub fn mark_as_prototype_chain(vm: &mut Vm, mut cur: HeapPtr32) {
    while !cur.is_null() {
        let raw = vm.heap.ptr_to_raw(cur);
        let hdr = unsafe { *(raw as *const CellHeader) };
        match hdr.kind() {
            Some(CellKind::Object) => {
                let sh = hdr.extra;
                if vm.shapes.is_proto(sh) {
                    break;
                }
                if !vm.shapes.is_frozen(sh) && !vm.shapes.is_immutable_proto(sh) {
                    let new_sh = vm
                        .shapes
                        .derive_with_attrs_cleared(sh, SHAPE_FLAG_IS_PROTO, 0);
                    unsafe {
                        (*(vm.heap.ptr_to_raw(cur) as *mut ObjectCell)).header.extra = new_sh;
                    }
                }
                cur = unsafe { (*(vm.heap.ptr_to_raw(cur) as *const ObjectCell)).proto };
            }
            Some(CellKind::Closure) => {
                let (props, next) = unsafe {
                    let c = &*(raw as *const ClosureCell);
                    (c.props, c.proto)
                };
                if !props.is_null() {
                    mark_as_prototype_chain(vm, props);
                }
                cur = next;
            }
            Some(CellKind::NativeFn) => {
                let (props, next) = unsafe {
                    let c = &*(raw as *const NativeFnCell);
                    (c.props, c.proto)
                };
                if !props.is_null() {
                    mark_as_prototype_chain(vm, props);
                }
                cur = next;
            }
            Some(CellKind::Array) => {
                let (props, next) = unsafe {
                    let c = &*(raw as *const ArrayCell);
                    (c.props, c.proto)
                };
                if !props.is_null() {
                    mark_as_prototype_chain(vm, props);
                }
                cur = next;
            }
            _ => break,
        }
    }
}

/// Allocate an empty `ObjectCell` with given prototype and inline slot capacity.
///
/// @ref LLP 0005.001#tier-1--rootscope-scope-branded-handlescope-and-from-space-poisoning — RootScope in object allocation
pub fn alloc_object_with_proto(
    vm: &mut Vm,
    proto: HeapPtr32,
    inline_cap: u16,
) -> Result<HeapPtr32, OutOfMemory> {
    let mut scope = vm.root_scope();
    let h_proto = (!proto.is_null()).then(|| scope.root(Value::from_object(proto)));
    let sz = object_size(inline_cap);
    let ptr = scope.vm().alloc_gc(sz)?;
    let proto_live = h_proto.map_or(HeapPtr32::NULL, |h| scope.get_ptr(h));
    let vm = scope.vm();

    let root_shape = root_shape_for_proto(vm, proto_live);
    if !proto_live.is_null() && proto_live != vm.roots.intrinsics.object_proto {
        mark_as_prototype_chain(vm, proto_live);
    }
    unsafe {
        let raw = vm.heap.ptr_to_raw(ptr);
        let obj = raw as *mut ObjectCell;
        (*obj).header = CellHeader::new(CellKind::Object, 0, inline_cap, root_shape);
        (*obj).overflow = HeapPtr32::NULL;
        (*obj).proto = proto_live;
        let slots = core::slice::from_raw_parts_mut(
            raw.add(core::mem::size_of::<ObjectCell>()) as *mut SmallValue,
            inline_cap as usize,
        );
        slots.fill(SmallValue::EMPTY);
    }
    Ok(ptr)
}

/// Allocate a `NativeFnCell` backed by a builtin ID.
pub fn alloc_native_fn(
    vm: &mut Vm,
    builtin_id: u32,
    name: &str,
    bound_cap: u32,
) -> Result<HeapPtr32, OutOfMemory> {
    let mut scope = vm.root_scope();
    let name_ptr = scope.vm().alloc_str(name)?;
    let h_name = scope.root(Value::from_string(name_ptr));
    let ptr = scope.vm().alloc_gc(core::mem::size_of::<NativeFnCell>())?;
    let name_live = scope.get_ptr(h_name);
    let vm = scope.vm();
    let fproto = vm.roots.intrinsics.function_proto;
    unsafe {
        let cell = vm.heap.ptr_to_raw(ptr) as *mut NativeFnCell;
        (*cell).header = CellHeader::new(CellKind::NativeFn, 0, 0, builtin_id);
        (*cell).proto = fproto;
        (*cell).bound_cap = bound_cap;
        (*cell).props = HeapPtr32::NULL;
        (*cell).name_str = name_live;
    }
    Ok(ptr)
}

/// Freeze an intrinsic object/function recursively with `FLAG_FROZEN | FLAG_IMMUTABLE_PROTO`
/// on cell headers AND `SHAPE_FLAG_IMMUTABLE_PROTO | SHAPE_FLAG_FROZEN` on shapes.
///
/// @ref LLP 0006.005#phase-0-prerequisites-two-live-lockdown-gaps-in-ibex3-fix-first — header freeze on intrinsics
pub fn freeze_intrinsic(vm: &mut Vm, ptr: HeapPtr32) {
    let raw = vm.heap.ptr_to_raw(ptr);
    let hdr = unsafe { *(raw as *const CellHeader) };
    let already_hdr = hdr.is_frozen_cell() && hdr.has_immutable_proto();
    unsafe {
        (*(raw as *mut CellHeader)).meta |= FLAG_FROZEN | FLAG_IMMUTABLE_PROTO;
    }
    match hdr.kind() {
        Some(CellKind::Object) => {
            if already_hdr
                && vm.shapes.is_frozen(hdr.extra)
                && vm.shapes.is_immutable_proto(hdr.extra)
            {
                return;
            }
            let new_shape = vm.shapes.freeze_intrinsic_shape(hdr.extra);
            unsafe {
                (*(vm.heap.ptr_to_raw(ptr) as *mut ObjectCell)).header.extra = new_shape;
            }
            let keys = vm.shapes.own_keys_in_order(new_shape);
            for (_, desc) in keys {
                let v = read_own_slot(vm, ptr, desc.slot);
                if (desc.attrs & PROP_ACCESSOR) != 0 {
                    let (g, s) = crate::descriptor::read_accessor_pair(vm, v);
                    for a in [g, s] {
                        if a.is_object()
                            && let Some(c) = a.as_ptr()
                            && c != vm.roots.intrinsics.global_obj
                        {
                            freeze_intrinsic(vm, c);
                        }
                    }
                    continue;
                }
                if v.is_object()
                    && let Some(child) = v.as_ptr()
                    && child != vm.roots.intrinsics.global_obj
                {
                    let ch = unsafe { *(vm.heap.ptr_to_raw(child) as *const CellHeader) };
                    if matches!(
                        ch.kind(),
                        Some(
                            CellKind::NativeFn
                                | CellKind::Closure
                                | CellKind::Object
                                | CellKind::Array
                        )
                    ) {
                        freeze_intrinsic(vm, child);
                    }
                }
            }
        }
        Some(CellKind::NativeFn) => {
            let props = unsafe { (*(vm.heap.ptr_to_raw(ptr) as *const NativeFnCell)).props };
            if !props.is_null() {
                freeze_intrinsic(vm, props);
            }
        }
        Some(CellKind::Closure) => {
            let props = unsafe { (*(vm.heap.ptr_to_raw(ptr) as *const ClosureCell)).props };
            if !props.is_null() {
                freeze_intrinsic(vm, props);
            }
        }
        Some(CellKind::Array) => {
            let props = unsafe { (*(vm.heap.ptr_to_raw(ptr) as *const ArrayCell)).props };
            if !props.is_null() {
                freeze_intrinsic(vm, props);
            }
        }
        _ => {}
    }
}

/// Read an own slot by slot index (handles inline and overflow storage).
#[inline]
pub fn read_own_slot(vm: &Vm, obj_ptr: HeapPtr32, slot: u16) -> Value {
    let base = vm.heap.cage_base();
    let raw = unsafe { base.add(obj_ptr.raw() as usize) };
    let obj = unsafe { &*(raw as *const ObjectCell) };
    let inline_cap = obj.header.aux();
    let sv = if slot < inline_cap {
        unsafe {
            *(raw.add(core::mem::size_of::<ObjectCell>()) as *const SmallValue).add(slot as usize)
        }
    } else {
        if obj.overflow.is_null() {
            return Value::UNDEFINED;
        }
        let ov_idx = (slot - inline_cap) as usize;
        let ov_raw = unsafe { base.add(obj.overflow.raw() as usize) };
        let ov = unsafe { &*(ov_raw as *const SmallValueArrayCell) };
        if ov_idx >= ov.len as usize {
            return Value::UNDEFINED;
        }
        unsafe {
            *(ov_raw.add(core::mem::size_of::<SmallValueArrayCell>()) as *const SmallValue)
                .add(ov_idx)
        }
    };
    if sv == SmallValue::EMPTY {
        Value::UNDEFINED
    } else {
        vm.unpack_small_value(sv)
    }
}

/// Write an own slot by slot index, growing overflow array if needed.
pub fn write_own_slot(
    vm: &mut Vm,
    obj_ptr: HeapPtr32,
    slot: u16,
    val: Value,
) -> Result<(), OutOfMemory> {
    let mut scope = vm.root_scope();
    let h_obj = scope.root(Value::from_object(obj_ptr));
    let h_val = scope.root(val);

    let sv = scope.vm().pack_small_value(val)?;
    let obj_live = scope.get_ptr(h_obj);
    let inline_cap = unsafe {
        (*(scope.vm_ref().heap.ptr_to_raw(obj_live) as *const ObjectCell))
            .header
            .aux()
    };

    if slot < inline_cap {
        let vm = scope.vm();
        unsafe {
            let slots = object_inline_slots_mut(vm.heap.cage_base(), obj_live);
            slots[slot as usize] = sv;
        }
        vm.heap.write_barrier_sv(obj_live, sv);
        return Ok(());
    }

    let ov_idx = (slot - inline_cap) as usize;
    let cur_ov =
        unsafe { (*(scope.vm_ref().heap.ptr_to_raw(obj_live) as *const ObjectCell)).overflow };
    let cur_cap = if cur_ov.is_null() {
        0
    } else {
        unsafe {
            (*(scope.vm_ref().heap.ptr_to_raw(cur_ov) as *const SmallValueArrayCell))
                .header
                .extra as usize
        }
    };

    if ov_idx >= cur_cap {
        let new_cap = (ov_idx + 1).next_power_of_two().max(4) as u32;
        let new_ov = scope.vm().alloc_gc(sv_array_size(new_cap))?;
        let obj_live = scope.get_ptr(h_obj);
        let vm = scope.vm();
        let old_ov = unsafe { (*(vm.heap.ptr_to_raw(obj_live) as *const ObjectCell)).overflow };
        unsafe {
            let dst_raw = vm.heap.ptr_to_raw(new_ov);
            let dst_hdr = dst_raw as *mut SmallValueArrayCell;
            (*dst_hdr).header = CellHeader::new(CellKind::SmallValueArray, 0, 0, new_cap);
            (*dst_hdr).len = (ov_idx + 1) as u32;
            (*dst_hdr).pad = 0;
            let dst_elems = core::slice::from_raw_parts_mut(
                dst_raw.add(core::mem::size_of::<SmallValueArrayCell>()) as *mut SmallValue,
                new_cap as usize,
            );
            dst_elems.fill(SmallValue::EMPTY);
            if !old_ov.is_null() {
                let src_raw = vm.heap.ptr_to_raw(old_ov);
                let old_len = (*(src_raw as *const SmallValueArrayCell)).len as usize;
                let src_elems = core::slice::from_raw_parts(
                    src_raw.add(core::mem::size_of::<SmallValueArrayCell>()) as *const SmallValue,
                    old_len,
                );
                dst_elems[..old_len].copy_from_slice(src_elems);
                if old_len > (ov_idx + 1) {
                    (*dst_hdr).len = old_len as u32;
                }
            }
            let obj_cell = vm.heap.ptr_to_raw(obj_live) as *mut ObjectCell;
            (*obj_cell).overflow = new_ov;
        }
        vm.heap.write_barrier_ptr(obj_live, new_ov);
    }

    let val_live = scope.get(h_val);
    let sv_live = scope.vm().pack_small_value(val_live)?;
    let obj_live = scope.get_ptr(h_obj);
    let vm = scope.vm();
    let ov_ptr = unsafe { (*(vm.heap.ptr_to_raw(obj_live) as *const ObjectCell)).overflow };
    unsafe {
        let ov_raw = vm.heap.ptr_to_raw(ov_ptr);
        let ov = &mut *(ov_raw as *mut SmallValueArrayCell);
        if (ov_idx as u32) >= ov.len {
            ov.len = (ov_idx + 1) as u32;
        }
        let elems = core::slice::from_raw_parts_mut(
            ov_raw.add(core::mem::size_of::<SmallValueArrayCell>()) as *mut SmallValue,
            ov.header.extra as usize,
        );
        elems[ov_idx] = sv_live;
    }
    vm.heap.write_barrier_sv(ov_ptr, sv_live);
    Ok(())
}

/// Ensure a `NativeFnCell` or `ClosureCell` has an auxiliary `ObjectCell` for custom properties (like `.prototype`).
pub fn ensure_aux_props(vm: &mut Vm, fn_ptr: HeapPtr32) -> Result<HeapPtr32, OutOfMemory> {
    let hdr = unsafe { *(vm.heap.ptr_to_raw(fn_ptr) as *const CellHeader) };
    let existing = match hdr.kind() {
        Some(CellKind::NativeFn) => unsafe {
            (*(vm.heap.ptr_to_raw(fn_ptr) as *const NativeFnCell)).props
        },
        Some(CellKind::Closure) => unsafe {
            (*(vm.heap.ptr_to_raw(fn_ptr) as *const ClosureCell)).props
        },
        Some(CellKind::Array) => unsafe {
            (*(vm.heap.ptr_to_raw(fn_ptr) as *const ArrayCell)).props
        },
        _ => return Ok(HeapPtr32::NULL),
    };
    if !existing.is_null() {
        return Ok(existing);
    }
    if hdr.is_frozen_cell() {
        return Ok(HeapPtr32::NULL);
    }
    let mut scope = vm.root_scope();
    let h_fn = scope.root(Value::from_object(fn_ptr));
    let props = alloc_object_with_proto(scope.vm(), HeapPtr32::NULL, 4)?;
    let fn_live = scope.get_ptr(h_fn);
    let vm = scope.vm();
    unsafe {
        let raw = vm.heap.ptr_to_raw(fn_live);
        match hdr.kind() {
            Some(CellKind::NativeFn) => (*(raw as *mut NativeFnCell)).props = props,
            Some(CellKind::Closure) => (*(raw as *mut ClosureCell)).props = props,
            Some(CellKind::Array) => (*(raw as *mut ArrayCell)).props = props,
            _ => {}
        }
    }
    vm.heap.write_barrier_ptr(fn_live, props);
    Ok(props)
}

/// Unchecked own-property define/set used during intrinsic bootstrap.
pub fn put_own_prop_unchecked(
    vm: &mut Vm,
    target: HeapPtr32,
    atom: u32,
    val: Value,
) -> Result<(), OutOfMemory> {
    vm.sync_atom_aux_bytes()?;
    let hdr = unsafe { *(vm.heap.ptr_to_raw(target) as *const CellHeader) };
    let obj_ptr = match hdr.kind() {
        Some(CellKind::Object) => target,
        Some(CellKind::NativeFn | CellKind::Closure | CellKind::Array) => {
            let mut scope = vm.root_scope();
            let h_val = scope.root(val);
            let p = ensure_aux_props(scope.vm(), target)?;
            let v_live = scope.get(h_val);
            return put_own_prop_unchecked(scope.vm(), p, atom, v_live);
        }
        _ => return Ok(()),
    };

    let shape_id = unsafe {
        (*(vm.heap.ptr_to_raw(obj_ptr) as *const ObjectCell))
            .header
            .extra
    };
    let is_proto = vm.shapes.is_proto(shape_id);
    if let Some(desc) = vm.shapes.lookup(shape_id, atom) {
        return write_own_slot(vm, obj_ptr, desc.slot, val);
    }
    if vm.shapes.is_dict(shape_id) {
        let slot = vm.shapes.get(shape_id).prop_count;
        let sh = vm.shapes.get_mut(shape_id);
        sh.prop_count += 1;
        if let Some(ref mut map) = sh.prop_map {
            map.insert(
                atom,
                crate::shape::PropDesc {
                    slot,
                    attrs: PROP_DEFAULT,
                },
            );
        }
        write_own_slot(vm, obj_ptr, slot, val)?;
        if is_proto {
            vm.shapes.bump_proto_epoch();
            vm.sync_epoch_and_caches();
        }
        return Ok(());
    }
    if let Some((new_shape, slot)) = vm.shapes.transition_add(shape_id, atom, PROP_DEFAULT) {
        let mut scope = vm.root_scope();
        let h_obj = scope.root(Value::from_object(obj_ptr));
        write_own_slot(scope.vm(), obj_ptr, slot, val)?;
        let obj_live = scope.get_ptr(h_obj);
        let vm = scope.vm();
        unsafe {
            (*(vm.heap.ptr_to_raw(obj_live) as *mut ObjectCell))
                .header
                .extra = new_shape;
        }
        if is_proto {
            vm.shapes.bump_proto_epoch();
            vm.sync_epoch_and_caches();
        }
        Ok(())
    } else {
        // Transition to dictionary shape (> 64 properties)
        let keys = vm.shapes.own_keys_in_order(shape_id);
        let flags = vm.shapes.get(shape_id).flags;
        let dict_id = vm.shapes.new_dict_shape(flags);
        let mut next_slot = 0u16;
        {
            let sh = vm.shapes.get_mut(dict_id);
            let map = sh.prop_map.as_mut().unwrap();
            for (k, d) in keys {
                if d.slot >= next_slot {
                    next_slot = d.slot + 1;
                }
                map.insert(k, d);
            }
            map.insert(
                atom,
                crate::shape::PropDesc {
                    slot: next_slot,
                    attrs: PROP_DEFAULT,
                },
            );
            sh.prop_count = next_slot + 1;
        }
        let mut scope = vm.root_scope();
        let h_obj = scope.root(Value::from_object(obj_ptr));
        write_own_slot(scope.vm(), obj_ptr, next_slot, val)?;
        let obj_live = scope.get_ptr(h_obj);
        let vm = scope.vm();
        unsafe {
            (*(vm.heap.ptr_to_raw(obj_live) as *mut ObjectCell))
                .header
                .extra = dict_id;
        }
        if is_proto {
            vm.shapes.bump_proto_epoch();
            vm.sync_epoch_and_caches();
        }
        Ok(())
    }
}

/// Resolve the prototype `HeapPtr32` of any JS `Value` (primitives box to their intrinsic prototypes).
#[inline]
pub fn prototype_of(vm: &Vm, val: Value) -> HeapPtr32 {
    if val.is_string() {
        return vm.roots.intrinsics.string_proto;
    }
    if val.is_number() {
        return vm.roots.intrinsics.number_proto;
    }
    if val.is_bool() {
        return vm.roots.intrinsics.boolean_proto;
    }
    if val.is_bigint() {
        return vm.roots.intrinsics.bigint_proto;
    }
    if val.is_symbol() {
        return vm.roots.intrinsics.symbol_proto;
    }
    if !val.is_object() {
        return HeapPtr32::NULL;
    }
    let ptr = val.as_ptr().unwrap();
    let raw = vm.heap.ptr_to_raw(ptr);
    let hdr = unsafe { *(raw as *const CellHeader) };
    match hdr.kind() {
        Some(CellKind::Object) => unsafe { (*(raw as *const ObjectCell)).proto },
        Some(CellKind::Array) => unsafe { (*(raw as *const ArrayCell)).proto },
        Some(CellKind::Closure) => {
            let p = unsafe { (*(raw as *const ClosureCell)).proto };
            if p == vm.roots.intrinsics.function_proto {
                crate::es2024_extra::closure_default_proto(vm, ptr)
            } else {
                p
            }
        }
        Some(CellKind::NativeFn) => unsafe { (*(raw as *const NativeFnCell)).proto },
        Some(CellKind::ArrayBuffer) => vm.roots.intrinsics.array_buffer_proto,
        Some(CellKind::TypedArray) => unsafe { (*(raw as *const ibex_heap::TypedArrayCell)).proto },
        Some(CellKind::RegExp) => unsafe { (*(raw as *const ibex_heap::RegExpCell)).proto },
        Some(CellKind::Promise) => unsafe { (*(raw as *const ibex_heap::PromiseCell)).proto },
        Some(CellKind::Map | CellKind::Set | CellKind::WeakMap | CellKind::WeakSet) => unsafe {
            (*(raw as *const ibex_heap::CollectionCell)).proto
        },
        Some(CellKind::WeakRef) => unsafe { (*(raw as *const ibex_heap::WeakRefCell)).proto },
        Some(CellKind::Proxy) => {
            let t = unsafe { (*(raw as *const ibex_heap::ProxyCell)).target };
            if t.is_null() {
                HeapPtr32::NULL
            } else {
                prototype_of(vm, Value::from_object(t))
            }
        }
        _ => HeapPtr32::NULL,
    }
}

/// Set prototype of an object (`Object.setPrototypeOf`), rejecting cycles and respecting
/// `immutable_prototype` / `frozen` / non-extensible invariants.
pub fn set_prototype_of(
    vm: &mut Vm,
    obj_ptr: HeapPtr32,
    new_proto: HeapPtr32,
) -> Result<(), Value> {
    let cur_proto = prototype_of(vm, Value::from_object(obj_ptr));
    if cur_proto == new_proto {
        return Ok(());
    }
    let hdr = unsafe { *(vm.heap.ptr_to_raw(obj_ptr) as *const CellHeader) };
    if hdr.is_frozen_cell() || hdr.has_immutable_proto() {
        return Err(vm.make_type_error("Cannot set prototype of frozen or immutable object"));
    }
    if hdr.kind() == Some(CellKind::Object) && vm.shapes.is_non_extensible(hdr.extra) {
        return Err(
            vm.make_type_error("Cannot set prototype of non-extensible or immutable object")
        );
    }
    // Reject direct and indirect prototype cycles!
    let mut walk = new_proto;
    while !walk.is_null() {
        if walk == obj_ptr {
            return Err(vm.make_type_error("Cyclic __proto__ value"));
        }
        walk = prototype_of(vm, Value::from_object(walk));
    }
    match hdr.kind() {
        Some(CellKind::Object) => {
            let old_shape = hdr.extra;
            unsafe {
                (*(vm.heap.ptr_to_raw(obj_ptr) as *mut ObjectCell)).proto = new_proto;
            }
            vm.heap.write_barrier_ptr(obj_ptr, new_proto);
            if !new_proto.is_null() {
                mark_as_prototype_chain(vm, new_proto);
            }
            let new_root = root_shape_for_proto(vm, new_proto);
            let new_shape = vm.shapes.reroot_shape(old_shape, new_root);
            unsafe {
                (*(vm.heap.ptr_to_raw(obj_ptr) as *mut ObjectCell))
                    .header
                    .extra = new_shape;
            }
            vm.shapes.bump_proto_epoch();
            vm.sync_epoch_and_caches();
        }
        Some(CellKind::Closure | CellKind::Array | CellKind::NativeFn) => {
            unsafe {
                let raw = vm.heap.ptr_to_raw(obj_ptr);
                match hdr.kind() {
                    Some(CellKind::Closure) => (*(raw as *mut ClosureCell)).proto = new_proto,
                    Some(CellKind::Array) => (*(raw as *mut ArrayCell)).proto = new_proto,
                    _ => (*(raw as *mut NativeFnCell)).proto = new_proto,
                }
            }
            vm.heap.write_barrier_ptr(obj_ptr, new_proto);
            if !new_proto.is_null() {
                mark_as_prototype_chain(vm, new_proto);
            }
            vm.shapes.bump_proto_epoch();
            vm.sync_epoch_and_caches();
        }
        _ => {}
    }
    Ok(())
}

/// Lookup property `atom` on `receiver`, propagating any getter/Proxy exception cleanly.
pub fn get_prop_result(
    vm: &mut Vm,
    receiver: Value,
    atom: u32,
    pic: Option<&mut Pic4>,
) -> Result<Value, Value> {
    if receiver.is_string() {
        if atom == vm.wk.length {
            let hdr =
                unsafe { *(vm.heap.ptr_to_raw(receiver.as_ptr().unwrap()) as *const CellHeader) };
            return Ok(Value::from_f64(hdr.extra as f64));
        }
        let sp = vm.roots.intrinsics.string_proto;
        return lookup_proto_chain(vm, receiver, sp, atom, pic, crate::abi::SYNTH_SHAPE_STRING);
    }
    if receiver.is_number() {
        return lookup_proto_chain(
            vm,
            receiver,
            vm.roots.intrinsics.number_proto,
            atom,
            None,
            0,
        );
    }
    if receiver.is_bool() {
        return lookup_proto_chain(
            vm,
            receiver,
            vm.roots.intrinsics.boolean_proto,
            atom,
            None,
            0,
        );
    }
    if receiver.is_bigint() {
        return lookup_proto_chain(
            vm,
            receiver,
            vm.roots.intrinsics.bigint_proto,
            atom,
            None,
            0,
        );
    }
    if let Some(sym) = receiver.as_symbol() {
        if vm.roots.atoms.get_str(atom) == "description" {
            return Ok(match vm.symbols.description(sym).map(|s| s.to_string()) {
                Some(d) => vm
                    .alloc_str(&d)
                    .map(Value::from_string)
                    .unwrap_or(Value::UNDEFINED),
                None => Value::UNDEFINED,
            });
        }
        return lookup_proto_chain(
            vm,
            receiver,
            vm.roots.intrinsics.symbol_proto,
            atom,
            None,
            0,
        );
    }
    if !receiver.is_object() {
        return Ok(Value::UNDEFINED);
    }

    let ptr = receiver.as_ptr().unwrap();
    let raw = vm.heap.ptr_to_raw(ptr);
    let hdr = unsafe { *(raw as *const CellHeader) };
    match hdr.kind() {
        Some(CellKind::Object) => {
            let shape_id = hdr.extra;
            if let Some(desc) = vm.shapes.lookup(shape_id, atom) {
                if (desc.attrs & PROP_ACCESSOR) != 0 {
                    let slot_val = read_own_slot(vm, ptr, desc.slot);
                    return crate::descriptor::invoke_getter(vm, receiver, slot_val);
                }
                let inline_cap = hdr.aux();
                if atom != vm.wk.proto_key
                    && let Some(p) = pic
                {
                    let kind = if desc.slot < inline_cap {
                        PIC_OWN_INLINE
                    } else {
                        PIC_OWN_OVERFLOW
                    };
                    let slot = if desc.slot < inline_cap {
                        desc.slot as u32
                    } else {
                        (desc.slot - inline_cap) as u32
                    };
                    insert_pic(
                        p,
                        PicEntry {
                            shape_id,
                            aux_u32: if kind == PIC_OWN_OVERFLOW {
                                inline_cap as u32
                            } else {
                                0
                            },
                            slot,
                            kind_epoch: PicEntry::pack_kind_epoch(kind, 0),
                        },
                    );
                }
                return Ok(read_own_slot(vm, ptr, desc.slot));
            }
            let proto = unsafe { (*(raw as *const ObjectCell)).proto };
            lookup_proto_chain(vm, receiver, proto, atom, pic, shape_id)
        }
        Some(CellKind::Array) => {
            if atom == vm.wk.length {
                return Ok(Value::from_f64(hdr.extra as f64));
            }
            if let Some(idx) =
                crate::descriptor::parse_array_index_str(vm.roots.atoms.get_str(atom))
                && array_has(vm, ptr, idx as usize)
            {
                return Ok(array_get(vm, ptr, idx as usize));
            }
            let (arr_props, arr_proto) = unsafe {
                let a = &*(raw as *const ArrayCell);
                (a.props, a.proto)
            };
            if !arr_props.is_null() {
                let ps = unsafe {
                    (*(vm.heap.ptr_to_raw(arr_props) as *const ObjectCell))
                        .header
                        .extra
                };
                if let Some(desc) = vm.shapes.lookup(ps, atom) {
                    return crate::descriptor::read_own_prop_value(vm, receiver, arr_props, desc);
                }
            }
            let synth = if arr_props.is_null() && arr_proto == vm.roots.intrinsics.array_proto {
                crate::abi::SYNTH_SHAPE_ARRAY
            } else {
                0
            };
            lookup_proto_chain(
                vm,
                receiver,
                arr_proto,
                atom,
                if synth != 0 { pic } else { None },
                synth,
            )
        }
        Some(CellKind::TypedArray) => {
            let ta = unsafe { &*(raw as *const ibex_heap::TypedArrayCell) };
            let detached = crate::typed_array::is_typed_array_detached(vm, ta);
            if atom == vm.wk.length {
                return Ok(Value::from_f64(if detached {
                    0.0
                } else {
                    hdr.extra as f64
                }));
            }
            if atom == vm.wk.byte_length {
                return Ok(Value::from_f64(if detached {
                    0.0
                } else {
                    ta.byte_len as f64
                }));
            }
            if atom == vm.wk.byte_offset {
                return Ok(Value::from_f64(if detached {
                    0.0
                } else {
                    ta.byte_offset as f64
                }));
            }
            if atom == vm.wk.buffer {
                return Ok(Value::from_object(ta.buffer));
            }
            if let Some(res) = crate::es2024_extra::ta_aux_get(vm, ptr, atom) {
                return res;
            }
            let proto =
                unsafe { (*(vm.heap.ptr_to_raw(ptr) as *const ibex_heap::TypedArrayCell)).proto };
            lookup_proto_chain(vm, receiver, proto, atom, None, 0)
        }
        Some(CellKind::ArrayBuffer) => {
            if atom == vm.wk.byte_length {
                return Ok(Value::from_f64(hdr.extra as f64));
            }
            lookup_proto_chain(
                vm,
                receiver,
                vm.roots.intrinsics.array_buffer_proto,
                atom,
                None,
                0,
            )
        }
        Some(CellKind::Closure) => {
            let (cl_props, cl_proto) = unsafe {
                let cl = &*(raw as *const ClosureCell);
                (cl.props, cl.proto)
            };
            if !cl_props.is_null() {
                let ps = unsafe {
                    (*(vm.heap.ptr_to_raw(cl_props) as *const ObjectCell))
                        .header
                        .extra
                };
                if let Some(desc) = vm.shapes.lookup(ps, atom) {
                    return crate::descriptor::read_own_prop_value(vm, receiver, cl_props, desc);
                }
            }
            if atom == vm.wk.prototype && !hdr.is_frozen_cell() {
                return crate::descriptor::ensure_closure_prototype(vm, receiver);
            }
            if let Some(v) = crate::descriptor::fn_implicit_prop(vm, ptr, CellKind::Closure, atom) {
                return Ok(v);
            }
            lookup_proto_chain(vm, receiver, cl_proto, atom, None, 0)
        }
        Some(CellKind::NativeFn) => {
            let (nf_props, nf_proto) = unsafe {
                let nf = &*(raw as *const NativeFnCell);
                (nf.props, nf.proto)
            };
            if !nf_props.is_null() {
                let ps = unsafe {
                    (*(vm.heap.ptr_to_raw(nf_props) as *const ObjectCell))
                        .header
                        .extra
                };
                if let Some(desc) = vm.shapes.lookup(ps, atom) {
                    return crate::descriptor::read_own_prop_value(vm, receiver, nf_props, desc);
                }
            }
            if let Some(v) = crate::descriptor::fn_implicit_prop(vm, ptr, CellKind::NativeFn, atom)
            {
                return Ok(v);
            }
            lookup_proto_chain(vm, receiver, nf_proto, atom, None, 0)
        }
        Some(CellKind::RegExp) => {
            if let Some(v) = crate::regexp_js::get_regexp_prop(vm, ptr, atom) {
                return Ok(v);
            }
            let (proto, props) = unsafe {
                let r = &*(vm.heap.ptr_to_raw(ptr) as *const ibex_heap::RegExpCell);
                (r.proto, r.props)
            };
            let synth = if props.is_null() && proto == vm.roots.intrinsics.regexp_proto {
                crate::abi::SYNTH_SHAPE_REGEXP
            } else {
                0
            };
            lookup_proto_chain(
                vm,
                receiver,
                proto,
                atom,
                if synth != 0 { pic } else { None },
                synth,
            )
        }
        Some(CellKind::Promise) => {
            let proto = unsafe { (*(raw as *const ibex_heap::PromiseCell)).proto };
            lookup_proto_chain(vm, receiver, proto, atom, None, 0)
        }
        Some(CellKind::Map | CellKind::Set) => {
            if vm.roots.atoms.get_str(atom) == "size" {
                return Ok(Value::from_f64(
                    crate::collections::collection_size(vm, ptr) as f64,
                ));
            }
            let (proto, props) = unsafe {
                let c = &*(raw as *const ibex_heap::CollectionCell);
                (c.proto, c.props)
            };
            let synth = match (props.is_null(), hdr.kind()) {
                (true, Some(CellKind::Map)) if proto == vm.roots.intrinsics.map_proto => {
                    crate::abi::SYNTH_SHAPE_MAP
                }
                (true, Some(CellKind::Set)) if proto == vm.roots.intrinsics.set_proto => {
                    crate::abi::SYNTH_SHAPE_SET
                }
                _ => 0,
            };
            lookup_proto_chain(
                vm,
                receiver,
                proto,
                atom,
                if synth != 0 { pic } else { None },
                synth,
            )
        }
        Some(CellKind::WeakMap | CellKind::WeakSet) => {
            let proto = unsafe { (*(raw as *const ibex_heap::CollectionCell)).proto };
            lookup_proto_chain(vm, receiver, proto, atom, None, 0)
        }
        Some(CellKind::WeakRef) => {
            let proto = unsafe { (*(raw as *const ibex_heap::WeakRefCell)).proto };
            lookup_proto_chain(vm, receiver, proto, atom, None, 0)
        }
        Some(CellKind::Proxy) => crate::collections::proxy_get(vm, ptr, atom, receiver),
        _ => Ok(Value::UNDEFINED),
    }
}

/// Lookup property `atom` on `receiver`, optionally populating a 4-entry `Pic4`.
pub fn get_prop_with_ic(vm: &mut Vm, receiver: Value, atom: u32, pic: Option<&mut Pic4>) -> Value {
    match get_prop_result(vm, receiver, atom, pic) {
        Ok(v) => v,
        Err(e) => {
            vm.state.exception = e;
            vm.state.status = crate::abi::DISPATCH_THROW;
            Value::UNDEFINED
        }
    }
}

#[inline]
pub fn get_prop_by_atom(vm: &mut Vm, receiver: Value, atom: u32) -> Value {
    get_prop_with_ic(vm, receiver, atom, None)
}

fn lookup_proto_chain(
    vm: &mut Vm,
    receiver: Value,
    mut cur: HeapPtr32,
    atom: u32,
    pic: Option<&mut Pic4>,
    receiver_shape: u32,
) -> Result<Value, Value> {
    let mut all_objects = true;
    while !cur.is_null() {
        let raw = vm.heap.ptr_to_raw(cur);
        let hdr = unsafe { *(raw as *const CellHeader) };
        if hdr.kind() == Some(CellKind::Object) {
            let sh = hdr.extra;
            if let Some(desc) = vm.shapes.lookup(sh, atom) {
                if (desc.attrs & PROP_ACCESSOR) != 0 {
                    let slot_val = read_own_slot(vm, cur, desc.slot);
                    return crate::descriptor::invoke_getter(vm, receiver, slot_val);
                }
                if atom != vm.wk.proto_key
                    && all_objects
                    && let Some(p) = pic
                    && receiver_shape != 0
                    && desc.slot < hdr.aux()
                {
                    insert_pic(
                        p,
                        PicEntry {
                            shape_id: receiver_shape,
                            aux_u32: cur.raw(),
                            slot: desc.slot as u32,
                            kind_epoch: PicEntry::pack_kind_epoch(
                                PIC_PROTO_INLINE,
                                vm.shapes.proto_epoch,
                            ),
                        },
                    );
                }
                return Ok(read_own_slot(vm, cur, desc.slot));
            }
            if atom == vm.wk.proto_key && cur == vm.roots.intrinsics.object_proto {
                let p = prototype_of(vm, receiver);
                return Ok(if p.is_null() {
                    Value::NULL
                } else {
                    Value::from_object(p)
                });
            }
            cur = unsafe { (*(raw as *const ObjectCell)).proto };
        } else if hdr.kind() == Some(CellKind::Closure) {
            all_objects = false;
            let (cl_props, cl_proto) = unsafe {
                let cl = &*(raw as *const ClosureCell);
                (cl.props, cl.proto)
            };
            if !cl_props.is_null() {
                let ps = unsafe {
                    (*(vm.heap.ptr_to_raw(cl_props) as *const ObjectCell))
                        .header
                        .extra
                };
                if let Some(desc) = vm.shapes.lookup(ps, atom) {
                    return crate::descriptor::read_own_prop_value(vm, receiver, cl_props, desc);
                }
            }
            cur = cl_proto;
        } else if hdr.kind() == Some(CellKind::NativeFn) {
            all_objects = false;
            let (nf_props, nf_proto) = unsafe {
                let nf = &*(raw as *const NativeFnCell);
                (nf.props, nf.proto)
            };
            if !nf_props.is_null() {
                let ps = unsafe {
                    (*(vm.heap.ptr_to_raw(nf_props) as *const ObjectCell))
                        .header
                        .extra
                };
                if let Some(desc) = vm.shapes.lookup(ps, atom) {
                    return crate::descriptor::read_own_prop_value(vm, receiver, nf_props, desc);
                }
            }
            cur = nf_proto;
        } else if hdr.kind() == Some(CellKind::Array) {
            all_objects = false;
            let (arr_props, arr_proto) = unsafe {
                let arr = &*(raw as *const ArrayCell);
                (arr.props, arr.proto)
            };
            if !arr_props.is_null() {
                let ps = unsafe {
                    (*(vm.heap.ptr_to_raw(arr_props) as *const ObjectCell))
                        .header
                        .extra
                };
                if let Some(desc) = vm.shapes.lookup(ps, atom) {
                    return crate::descriptor::read_own_prop_value(vm, receiver, arr_props, desc);
                }
            }
            cur = arr_proto;
        } else if hdr.kind() == Some(CellKind::Proxy) {
            return crate::collections::proxy_get(vm, cur, atom, receiver);
        } else {
            all_objects = false;
            break;
        }
    }
    if atom != vm.wk.proto_key
        && all_objects
        && let Some(p) = pic
        && receiver_shape != 0
    {
        insert_pic(
            p,
            PicEntry {
                shape_id: receiver_shape,
                aux_u32: 0,
                slot: 0,
                kind_epoch: PicEntry::pack_kind_epoch(PIC_ABSENT, vm.shapes.proto_epoch),
            },
        );
    }
    Ok(Value::UNDEFINED)
}

#[path = "object_ops.rs"]
mod object_ops;
pub use object_ops::*;
