//! JavaScript bindings for retained terminal surfaces (`LLP 1211.002` D4).
//!
//! Attaches `tui.capabilities()`, `tui.onCapabilitiesChange(cb)`, and `tui.surface(id)`
//! directly onto `globalThis.tui` on both fresh-module boot and `--snapshot` restore
//! without requiring any changes to `ibex-vm`, `ibex-cli`, or `ibex-standalone`.

use exact_terminal::{
    CellFrame, PixelFormat, PixelFrame, PresentAck, RasterMode, ScaleFit, SurfaceFrame,
    SurfaceGeometry, SurfaceStore, TerminalCapabilities,
};
use ibex_heap::{ArrayBufferCell, CellHeader, CellKind, ElementsKind, TypedArrayCell};
use ibex_value::{HeapPtr32, Value as JsValue};
use ibex_vm::array::{alloc_array, array_delete, array_get, array_len, array_push};
use ibex_vm::coerce::to_string_val;
use ibex_vm::object::{alloc_object_with_proto, get_prop_by_atom, put_own_prop_unchecked};
use ibex_vm::stack_trace::make_error_with_proto;
use ibex_vm::typed_array::is_typed_array_detached;
use ibex_vm::{Vm, alloc_external_native_fn, register_named_external_native};
use std::cell::RefCell;
use std::sync::Arc;

const OP_CAPABILITIES: u16 = 1;
const OP_ON_CAPS_CHANGE: u16 = 2;
const OP_SURFACE: u16 = 3;
const OP_GEOMETRY: u16 = 4;
const OP_PRESENT_PIXELS: u16 = 5;
const OP_PRESENT_CELLS: u16 = 6;
const OP_CLEAR: u16 = 7;
const OP_ON_RESIZE: u16 = 8;
const OP_ON_PRESENTED: u16 = 9;
const OP_UNSUBSCRIBE: u16 = 10;

struct SurfaceJsContext {
    store: Arc<SurfaceStore>,
    wake: Arc<dyn Fn() + Send + Sync>,
    r_listeners: usize,
    r_methods: usize,
    r_unsub_fn: usize,
    active_gen: u64,
    staging: bool,
    gen_entries: Vec<(u64, String, Option<String>, usize)>,
}

thread_local! {
    static SURFACE_CTX: RefCell<Option<SurfaceJsContext>> = const { RefCell::new(None) };
}

fn make_err(vm: &mut Vm, msg: &str) -> JsValue {
    let proto = vm.roots.intrinsics.error_proto;
    make_error_with_proto(vm, proto, "Error", msg)
}

fn alloc_str(vm: &mut Vm, s: &str) -> Result<JsValue, JsValue> {
    vm.alloc_str(s)
        .map(JsValue::from_string)
        .map_err(|_| make_err(vm, "out of memory allocating string"))
}

fn set_prop(vm: &mut Vm, obj_root: usize, key: &str, val: JsValue) -> Result<(), JsValue> {
    let r_val = vm.push_root(val);
    let atom = vm.roots.atoms.intern(key);
    let ptr = vm.root_at(obj_root).as_ptr().unwrap();
    let v = vm.root_at(r_val);
    let res = put_own_prop_unchecked(vm, ptr, atom, v)
        .map_err(|_| make_err(vm, "out of memory setting property"));
    vm.pop_roots(r_val);
    res
}

fn build_caps_obj(vm: &mut Vm, caps: TerminalCapabilities) -> Result<JsValue, JsValue> {
    let proto = vm.roots.intrinsics.object_proto;
    let obj = alloc_object_with_proto(vm, proto, 5)
        .map_err(|_| make_err(vm, "out of memory allocating capabilities"))?;
    let r_obj = vm.push_root(JsValue::from_object(obj));
    let colors = alloc_str(vm, caps.colors_name())?;
    set_prop(vm, r_obj, "colors", colors)?;
    let graphics = alloc_str(vm, caps.graphics.name())?;
    set_prop(vm, r_obj, "graphics", graphics)?;
    set_prop(
        vm,
        r_obj,
        "cellPxW",
        JsValue::from_f64(f64::from(caps.cell_px_w)),
    )?;
    set_prop(
        vm,
        r_obj,
        "cellPxH",
        JsValue::from_f64(f64::from(caps.cell_px_h)),
    )?;
    set_prop(vm, r_obj, "dark", JsValue::from_bool(caps.dark))?;
    let out = vm.root_at(r_obj);
    vm.pop_roots(r_obj);
    Ok(out)
}

fn build_geom_obj(vm: &mut Vm, geom: SurfaceGeometry) -> Result<JsValue, JsValue> {
    let proto = vm.roots.intrinsics.object_proto;
    let obj = alloc_object_with_proto(vm, proto, 5)
        .map_err(|_| make_err(vm, "out of memory allocating geometry"))?;
    let r_obj = vm.push_root(JsValue::from_object(obj));
    set_prop(vm, r_obj, "cols", JsValue::from_f64(geom.cols as f64))?;
    set_prop(vm, r_obj, "rows", JsValue::from_f64(geom.rows as f64))?;
    set_prop(vm, r_obj, "visible", JsValue::from_bool(geom.visible))?;
    set_prop(
        vm,
        r_obj,
        "mountGen",
        JsValue::from_f64(geom.mount_gen as f64),
    )?;
    let out = vm.root_at(r_obj);
    vm.pop_roots(r_obj);
    Ok(out)
}

fn build_ack_obj(vm: &mut Vm, ack: PresentAck) -> Result<JsValue, JsValue> {
    let proto = vm.roots.intrinsics.object_proto;
    let obj = alloc_object_with_proto(vm, proto, 5)
        .map_err(|_| make_err(vm, "out of memory allocating present ack"))?;
    let r_obj = vm.push_root(JsValue::from_object(obj));
    set_prop(
        vm,
        r_obj,
        "submittedGen",
        JsValue::from_f64(ack.submitted_gen as f64),
    )?;
    set_prop(
        vm,
        r_obj,
        "presentedGen",
        JsValue::from_f64(ack.presented_gen as f64),
    )?;
    set_prop(vm, r_obj, "dropped", JsValue::from_bool(ack.dropped))?;
    set_prop(
        vm,
        r_obj,
        "lastFlushMs",
        JsValue::from_f64(f64::from(ack.last_flush_ms)),
    )?;
    let out = vm.root_at(r_obj);
    vm.pop_roots(r_obj);
    Ok(out)
}

fn extract_arc_bytes(vm: &mut Vm, val: JsValue) -> Result<Arc<[u8]>, JsValue> {
    if val.is_object()
        && let Some(ptr) = val.as_ptr()
    {
        let kind = unsafe { (*(vm.heap.ptr_to_raw(ptr) as *const CellHeader)).kind() };
        match kind {
            Some(CellKind::TypedArray) => {
                let ta = unsafe { &*(vm.heap.ptr_to_raw(ptr) as *const TypedArrayCell) };
                if is_typed_array_detached(vm, ta) {
                    return Err(make_err(vm, "Detached TypedArray"));
                }
                let bytes = unsafe {
                    vm.heap.ept.resolve_subslice(
                        ta.ept_handle,
                        ibex_heap::EPT_KIND_BUFFER,
                        ta.byte_offset as usize,
                        ta.byte_len as usize,
                    )
                }
                .map(Arc::<[u8]>::from);
                return bytes.ok_or_else(|| make_err(vm, "Detached TypedArray"));
            }
            Some(CellKind::ArrayBuffer) => {
                let ab = unsafe { &*(vm.heap.ptr_to_raw(ptr) as *const ArrayBufferCell) };
                let bytes = unsafe {
                    vm.heap.ept.resolve_subslice(
                        ab.ept_handle,
                        ibex_heap::EPT_KIND_BUFFER,
                        0,
                        ab.header.extra as usize,
                    )
                }
                .map(Arc::<[u8]>::from);
                return bytes.ok_or_else(|| make_err(vm, "Detached ArrayBuffer"));
            }
            _ => {}
        }
    }
    Err(make_err(vm, "expected Uint8Array or ArrayBuffer"))
}

fn read_this_surface_id(vm: &mut Vm, this: JsValue) -> Result<String, JsValue> {
    if !this.is_object() {
        return Err(make_err(vm, "surface method called with invalid receiver"));
    }
    let atom = vm.roots.atoms.intern("__id");
    let id_val = get_prop_by_atom(vm, this, atom);
    to_string_val(vm, id_val)
}

fn opt_str_prop(vm: &mut Vm, obj: JsValue, key: &str) -> Result<Option<String>, JsValue> {
    if !obj.is_object() {
        return Ok(None);
    }
    let atom = vm.roots.atoms.intern(key);
    let val = get_prop_by_atom(vm, obj, atom);
    if val.is_undefined() || val.is_null() {
        return Ok(None);
    }
    to_string_val(vm, val).map(Some)
}

fn opt_u64_prop(vm: &mut Vm, obj: JsValue, key: &str) -> Option<u64> {
    if !obj.is_object() {
        return None;
    }
    let atom = vm.roots.atoms.intern(key);
    let val = get_prop_by_atom(vm, obj, atom);
    val.as_f64()
        .filter(|n| n.is_finite() && *n >= 0.0)
        .map(|n| n as u64)
}

fn get_or_create_listener_array(
    vm: &mut Vm,
    r_listeners: usize,
    bucket: &str,
    surface_id: Option<&str>,
) -> Result<HeapPtr32, JsValue> {
    let a_bucket = vm.roots.atoms.intern(bucket);
    let container = get_prop_by_atom(vm, vm.root_at(r_listeners), a_bucket);
    match surface_id {
        None => container
            .as_ptr()
            .ok_or_else(|| make_err(vm, "missing listener array")),
        Some(id) => {
            let a_id = vm.roots.atoms.intern(id);
            let existing = get_prop_by_atom(vm, container, a_id);
            if let Some(ptr) = existing.as_ptr() {
                return Ok(ptr);
            }
            let r_cont = vm.push_root(container);
            let arr = alloc_array(vm, 0, ElementsKind::PackedValues)
                .map_err(|_| make_err(vm, "OOM allocating listener list"))?;
            let r_arr = vm.push_root(JsValue::from_object(arr));
            let c_ptr = vm.root_at(r_cont).as_ptr().unwrap();
            let a_val = vm.root_at(r_arr);
            let a_id2 = vm.roots.atoms.intern(id);
            let res = put_own_prop_unchecked(vm, c_ptr, a_id2, a_val)
                .map_err(|_| make_err(vm, "OOM storing listener list"));
            let out = vm.root_at(r_arr).as_ptr().unwrap();
            vm.pop_roots(r_cont);
            res?;
            Ok(out)
        }
    }
}

fn bind_unsubscribe(
    vm: &mut Vm,
    r_unsub_fn: usize,
    bucket: &str,
    surface_id: Option<&str>,
    idx: usize,
) -> Result<JsValue, JsValue> {
    let a_bind = vm.roots.atoms.intern("bind");
    let unsub_val = vm.root_at(r_unsub_fn);
    let bind_fn = get_prop_by_atom(vm, unsub_val, a_bind);
    let r_bind = vm.push_root(bind_fn);
    let b_str = alloc_str(vm, bucket)?;
    let r_b = vm.push_root(b_str);
    let k_val = match surface_id {
        Some(s) => alloc_str(vm, s)?,
        None => JsValue::NULL,
    };
    let r_k = vm.push_root(k_val);
    let res = vm.call_value(
        vm.root_at(r_bind),
        vm.root_at(r_unsub_fn),
        &[
            JsValue::UNDEFINED,
            vm.root_at(r_b),
            vm.root_at(r_k),
            JsValue::from_f64(idx as f64),
        ],
    );
    vm.pop_roots(r_bind);
    res
}

fn dispatch_surface_native(
    vm: &mut Vm,
    this: JsValue,
    args: &[JsValue],
    op: u16,
) -> Result<JsValue, JsValue> {
    let (store, wake, r_listeners, r_methods, r_unsub_fn, staging) = SURFACE_CTX.with(|cell| {
        let borrow = cell.borrow();
        let ctx = borrow.as_ref().expect("SURFACE_CTX installed");
        (
            ctx.store.clone(),
            ctx.wake.clone(),
            ctx.r_listeners,
            ctx.r_methods,
            ctx.r_unsub_fn,
            ctx.staging,
        )
    });

    match op {
        OP_CAPABILITIES => build_caps_obj(vm, store.capabilities()),

        OP_ON_CAPS_CHANGE => {
            let cb = args.first().copied().unwrap_or(JsValue::UNDEFINED);
            if !cb.is_object() {
                return Err(make_err(vm, "onCapabilitiesChange requires a function"));
            }
            let r_cb = vm.push_root(cb);
            let arr = get_or_create_listener_array(vm, r_listeners, "caps", None)?;
            let idx = array_len(vm, arr);
            let cb_val = vm.root_at(r_cb);
            array_push(vm, arr, cb_val).map_err(|_| make_err(vm, "OOM pushing listener"))?;
            vm.pop_roots(r_cb);
            SURFACE_CTX.with(|cell| {
                if let Some(ctx) = cell.borrow_mut().as_mut() {
                    ctx.gen_entries
                        .push((ctx.active_gen, "caps".to_string(), None, idx));
                }
            });
            bind_unsubscribe(vm, r_unsub_fn, "caps", None, idx)
        }

        OP_SURFACE => {
            let id_arg = args.first().copied().unwrap_or(JsValue::UNDEFINED);
            let id = to_string_val(vm, id_arg)?;
            if id.is_empty() {
                return Err(make_err(
                    vm,
                    "tui.surface(id) requires a non-empty string id",
                ));
            }
            let _ = store.register(&id);
            wake();

            let proto = vm.roots.intrinsics.object_proto;
            let handle = alloc_object_with_proto(vm, proto, 7)
                .map_err(|_| make_err(vm, "OOM allocating surface handle"))?;
            let r_handle = vm.push_root(JsValue::from_object(handle));
            let id_str = alloc_str(vm, &id)?;
            set_prop(vm, r_handle, "__id", id_str)?;

            for name in [
                "geometry",
                "presentPixels",
                "presentCells",
                "clear",
                "onResize",
                "onFramePresented",
            ] {
                let a = vm.roots.atoms.intern(name);
                let f = get_prop_by_atom(vm, vm.root_at(r_methods), a);
                set_prop(vm, r_handle, name, f)?;
            }
            let out = vm.root_at(r_handle);
            vm.pop_roots(r_handle);
            Ok(out)
        }

        OP_GEOMETRY => {
            let id = read_this_surface_id(vm, this)?;
            build_geom_obj(vm, store.geometry(&id))
        }

        OP_PRESENT_PIXELS => {
            let id = read_this_surface_id(vm, this)?;
            let width = args.first().and_then(|v| v.as_f64()).unwrap_or(0.0) as u32;
            let height = args.get(1).and_then(|v| v.as_f64()).unwrap_or(0.0) as u32;
            let data_val = args.get(2).copied().unwrap_or(JsValue::UNDEFINED);
            let opts = args.get(3).copied().unwrap_or(JsValue::UNDEFINED);
            let r_opts = vm.push_root(opts);
            let data = match extract_arc_bytes(vm, data_val) {
                Ok(b) => b,
                Err(e) => {
                    vm.pop_roots(r_opts);
                    return Err(e);
                }
            };
            let opts_v = vm.root_at(r_opts);
            let fmt_str = opt_str_prop(vm, opts_v, "format")?;
            let mode_str = opt_str_prop(vm, opts_v, "mode")?;
            let fit_str = opt_str_prop(vm, opts_v, "fit")?;
            let mount_gen = opt_u64_prop(vm, opts_v, "mountGen");
            vm.pop_roots(r_opts);

            let format = match fmt_str.as_deref() {
                None => PixelFormat::Rgb24,
                Some(s) => PixelFormat::parse(s)
                    .ok_or_else(|| make_err(vm, &format!("invalid pixel format `{s}`")))?,
            };
            let mode = match mode_str.as_deref() {
                None => RasterMode::Sextant,
                Some(s) => RasterMode::parse(s)
                    .ok_or_else(|| make_err(vm, &format!("invalid raster mode `{s}`")))?,
            };
            let fit = match fit_str.as_deref() {
                None => ScaleFit::Contain,
                Some(s) => {
                    ScaleFit::parse(s).ok_or_else(|| make_err(vm, &format!("invalid fit `{s}`")))?
                }
            };
            let frame = PixelFrame::new(width, height, format, mode, fit, data)
                .map_err(|e| make_err(vm, &e))?;
            if staging {
                return build_ack_obj(
                    vm,
                    PresentAck {
                        submitted_gen: 0,
                        presented_gen: 0,
                        dropped: true,
                        last_flush_ms: 0,
                    },
                );
            }
            let gen_before = store.generation();
            let ack = store.present(&id, SurfaceFrame::Pixels(frame), mount_gen);
            if store.generation() != gen_before {
                wake();
            }
            build_ack_obj(vm, ack)
        }

        OP_PRESENT_CELLS => {
            let id = read_this_surface_id(vm, this)?;
            let cols = args
                .first()
                .and_then(|v| v.as_f64())
                .unwrap_or(0.0)
                .max(0.0) as usize;
            let rows = args.get(1).and_then(|v| v.as_f64()).unwrap_or(0.0).max(0.0) as usize;
            let data_val = args.get(2).copied().unwrap_or(JsValue::UNDEFINED);
            let opts = args.get(3).copied().unwrap_or(JsValue::UNDEFINED);
            let mount_gen = opt_u64_prop(vm, opts, "mountGen");
            let data = extract_arc_bytes(vm, data_val)?;
            let frame = CellFrame::new(cols, rows, data).map_err(|e| make_err(vm, &e))?;
            if staging {
                return build_ack_obj(
                    vm,
                    PresentAck {
                        submitted_gen: 0,
                        presented_gen: 0,
                        dropped: true,
                        last_flush_ms: 0,
                    },
                );
            }
            let gen_before = store.generation();
            let ack = store.present(&id, SurfaceFrame::Cells(frame), mount_gen);
            if store.generation() != gen_before {
                wake();
            }
            build_ack_obj(vm, ack)
        }

        OP_CLEAR => {
            let id = read_this_surface_id(vm, this)?;
            if staging {
                return Ok(JsValue::UNDEFINED);
            }
            let gen_before = store.generation();
            store.clear(&id);
            if store.generation() != gen_before {
                wake();
            }
            Ok(JsValue::UNDEFINED)
        }

        OP_ON_RESIZE | OP_ON_PRESENTED => {
            let id = read_this_surface_id(vm, this)?;
            let cb = args.first().copied().unwrap_or(JsValue::UNDEFINED);
            if !cb.is_object() {
                return Err(make_err(vm, "surface listener requires a function"));
            }
            let bucket = if op == OP_ON_RESIZE {
                "resize"
            } else {
                "presented"
            };
            let r_cb = vm.push_root(cb);
            let arr = get_or_create_listener_array(vm, r_listeners, bucket, Some(&id))?;
            let idx = array_len(vm, arr);
            let cb_val = vm.root_at(r_cb);
            array_push(vm, arr, cb_val).map_err(|_| make_err(vm, "OOM pushing listener"))?;
            vm.pop_roots(r_cb);
            SURFACE_CTX.with(|cell| {
                if let Some(ctx) = cell.borrow_mut().as_mut() {
                    ctx.gen_entries.push((
                        ctx.active_gen,
                        bucket.to_string(),
                        Some(id.clone()),
                        idx,
                    ));
                }
            });
            bind_unsubscribe(vm, r_unsub_fn, bucket, Some(&id), idx)
        }

        OP_UNSUBSCRIBE => {
            let bucket = to_string_val(vm, args.first().copied().unwrap_or(JsValue::UNDEFINED))?;
            let key_arg = args.get(1).copied().unwrap_or(JsValue::NULL);
            let idx = args.get(2).and_then(|v| v.as_f64()).unwrap_or(-1.0);
            if idx < 0.0 {
                return Ok(JsValue::UNDEFINED);
            }
            let key_opt = if key_arg.is_null() || key_arg.is_undefined() {
                None
            } else {
                Some(to_string_val(vm, key_arg)?)
            };
            if let Ok(arr) =
                get_or_create_listener_array(vm, r_listeners, &bucket, key_opt.as_deref())
            {
                let _ = array_delete(vm, arr, idx as usize);
            }
            Ok(JsValue::UNDEFINED)
        }

        _ => Ok(JsValue::UNDEFINED),
    }
}

/// Attach `tui.capabilities`, `tui.onCapabilitiesChange`, and `tui.surface` onto `globalThis.tui`.
/// Must be called on both fresh-module boot (before `run_module`) and `--snapshot` restore.
pub fn install_surface_tui_api(
    vm: &mut Vm,
    store: Arc<SurfaceStore>,
    wake: Arc<dyn Fn() + Send + Sync>,
) -> Result<(), String> {
    let mod_id =
        register_named_external_native(vm, "exact-tui-stub/surface", dispatch_surface_native);
    let obj_proto = vm.roots.intrinsics.object_proto;

    // 1. Rooted listener registry: `{ caps: [], resize: {}, presented: {} }`.
    let listeners = alloc_object_with_proto(vm, obj_proto, 4)
        .map_err(|_| "OOM allocating surface listeners".to_string())?;
    let r_listeners = vm.push_root(JsValue::from_object(listeners));
    let caps_arr = alloc_array(vm, 0, ElementsKind::PackedValues)
        .map_err(|_| "OOM allocating caps listener array".to_string())?;
    set_prop(vm, r_listeners, "caps", JsValue::from_object(caps_arr))
        .map_err(|_| "failed setting listeners.caps".to_string())?;
    let resize_map = alloc_object_with_proto(vm, obj_proto, 4)
        .map_err(|_| "OOM allocating resize listener map".to_string())?;
    set_prop(vm, r_listeners, "resize", JsValue::from_object(resize_map))
        .map_err(|_| "failed setting listeners.resize".to_string())?;
    let pres_map = alloc_object_with_proto(vm, obj_proto, 4)
        .map_err(|_| "OOM allocating presented listener map".to_string())?;
    set_prop(vm, r_listeners, "presented", JsValue::from_object(pres_map))
        .map_err(|_| "failed setting listeners.presented".to_string())?;

    // 2. Shared native method bag for surface handles.
    let methods = alloc_object_with_proto(vm, obj_proto, 6)
        .map_err(|_| "OOM allocating surface methods".to_string())?;
    let r_methods = vm.push_root(JsValue::from_object(methods));
    for (name, op) in [
        ("geometry", OP_GEOMETRY),
        ("presentPixels", OP_PRESENT_PIXELS),
        ("presentCells", OP_PRESENT_CELLS),
        ("clear", OP_CLEAR),
        ("onResize", OP_ON_RESIZE),
        ("onFramePresented", OP_ON_PRESENTED),
    ] {
        let f = alloc_external_native_fn(vm, name, mod_id, op)
            .map_err(|_| format!("OOM allocating surface.{name}"))?;
        set_prop(vm, r_methods, name, JsValue::from_object(f))
            .map_err(|_| format!("failed setting surface.{name}"))?;
    }

    let unsub = alloc_external_native_fn(vm, "__tuiUnsub", mod_id, OP_UNSUBSCRIBE)
        .map_err(|_| "OOM allocating __tuiUnsub".to_string())?;
    let r_unsub_fn = vm.push_root(JsValue::from_object(unsub));

    // 3. Attach top-level methods onto `globalThis.tui` (creating it if absent).
    let a_tui = vm.roots.atoms.intern("tui");
    let g = vm.roots.intrinsics.global_obj;
    let tui_val = get_prop_by_atom(vm, JsValue::from_object(g), a_tui);
    let r_tui = if tui_val.is_object() {
        vm.push_root(tui_val)
    } else {
        let obj = alloc_object_with_proto(vm, obj_proto, 4)
            .map_err(|_| "OOM allocating tui".to_string())?;
        let r = vm.push_root(JsValue::from_object(obj));
        let a_tui2 = vm.roots.atoms.intern("tui");
        let v = vm.root_at(r);
        put_own_prop_unchecked(vm, g, a_tui2, v)
            .map_err(|_| "OOM assigning globalThis.tui".to_string())?;
        r
    };

    for (name, op) in [
        ("capabilities", OP_CAPABILITIES),
        ("onCapabilitiesChange", OP_ON_CAPS_CHANGE),
        ("surface", OP_SURFACE),
    ] {
        let f = alloc_external_native_fn(vm, name, mod_id, op)
            .map_err(|_| format!("OOM allocating tui.{name}"))?;
        set_prop(vm, r_tui, name, JsValue::from_object(f))
            .map_err(|_| format!("failed setting tui.{name}"))?;
    }
    vm.pop_roots(r_tui);

    SURFACE_CTX.with(|cell| {
        *cell.borrow_mut() = Some(SurfaceJsContext {
            store,
            wake,
            r_listeners,
            r_methods,
            r_unsub_fn,
            active_gen: 0,
            staging: false,
            gen_entries: Vec::new(),
        });
    });
    Ok(())
}

/// Update generation tag and staging guard used when surface listeners or presents execute
/// during hot-reload staging/commit (`LLP 1211.003` D5).
pub fn set_surface_reload_state(active_gen: u64, staging: bool) {
    SURFACE_CTX.with(|cell| {
        if let Some(ctx) = cell.borrow_mut().as_mut() {
            ctx.active_gen = active_gen;
            ctx.staging = staging;
        }
    });
}

/// Remove every `onCapabilitiesChange`, `onResize`, and `onFramePresented` listener
/// registered under `target_gen` (`LLP 1211.003` D5).
pub fn dispose_surface_listeners_for_gen(vm: &mut Vm, target_gen: u64) {
    let Some((r_listeners, doomed)) = SURFACE_CTX.with(|cell| {
        let mut b = cell.borrow_mut();
        let ctx = b.as_mut()?;
        let mut doomed = Vec::new();
        ctx.gen_entries.retain(|entry| {
            if entry.0 == target_gen {
                doomed.push((entry.1.clone(), entry.2.clone(), entry.3));
                false
            } else {
                true
            }
        });
        Some((ctx.r_listeners, doomed))
    }) else {
        return;
    };
    for (bucket, key_opt, idx) in doomed {
        if let Ok(arr) = get_or_create_listener_array(vm, r_listeners, &bucket, key_opt.as_deref())
        {
            let _ = array_delete(vm, arr, idx);
        }
    }
}

pub fn clear_surface_tui_api() {
    SURFACE_CTX.with(|cell| {
        *cell.borrow_mut() = None;
    });
}

fn invoke_listener_array(
    vm: &mut Vm,
    arr_ptr: HeapPtr32,
    arg_root: usize,
    logs: &std::sync::Mutex<Vec<(bool, String)>>,
) {
    let r_arr = vm.push_root(JsValue::from_object(arr_ptr));
    let len = array_len(vm, vm.root_at(r_arr).as_ptr().unwrap());
    for i in 0..len {
        let cb = array_get(vm, vm.root_at(r_arr).as_ptr().unwrap(), i);
        if !cb.is_object() {
            continue;
        }
        let r_cb = vm.push_root(cb);
        let arg = vm.root_at(arg_root);
        if let Err(exc) = vm.call_value(vm.root_at(r_cb), JsValue::UNDEFINED, &[arg]) {
            let report = vm.inspect_thrown(exc);
            logs.lock().unwrap().push((
                true,
                format!("surface listener error:\n{}\n", report.format_with_stack()),
            ));
        }
        vm.pop_roots(r_cb);
    }
    vm.pop_roots(r_arr);
}

pub fn dispatch_capabilities_changed(
    vm: &mut Vm,
    caps: TerminalCapabilities,
    logs: &std::sync::Mutex<Vec<(bool, String)>>,
) {
    let Some(r_listeners) = SURFACE_CTX.with(|c| c.borrow().as_ref().map(|x| x.r_listeners)) else {
        return;
    };
    let Ok(caps_val) = build_caps_obj(vm, caps) else {
        return;
    };
    let r_arg = vm.push_root(caps_val);
    let a_caps = vm.roots.atoms.intern("caps");
    let arr = get_prop_by_atom(vm, vm.root_at(r_listeners), a_caps);
    if let Some(ptr) = arr.as_ptr() {
        invoke_listener_array(vm, ptr, r_arg, logs);
    }
    vm.pop_roots(r_arg);
}

pub fn dispatch_surfaces_changed(
    vm: &mut Vm,
    changed: &[(String, SurfaceGeometry)],
    logs: &std::sync::Mutex<Vec<(bool, String)>>,
) {
    let Some(r_listeners) = SURFACE_CTX.with(|c| c.borrow().as_ref().map(|x| x.r_listeners)) else {
        return;
    };
    for (id, geom) in changed {
        let a_resize = vm.roots.atoms.intern("resize");
        let map = get_prop_by_atom(vm, vm.root_at(r_listeners), a_resize);
        let a_id = vm.roots.atoms.intern(id);
        let arr = get_prop_by_atom(vm, map, a_id);
        if !arr.is_object() {
            continue;
        }
        let r_arr = vm.push_root(arr);
        let Ok(g_val) = build_geom_obj(vm, *geom) else {
            vm.pop_roots(r_arr);
            continue;
        };
        let r_arg = vm.push_root(g_val);
        if let Some(ptr) = vm.root_at(r_arr).as_ptr() {
            invoke_listener_array(vm, ptr, r_arg, logs);
        }
        vm.pop_roots(r_arr);
    }
}

pub fn dispatch_surfaces_presented(
    vm: &mut Vm,
    acks: &[(String, PresentAck)],
    logs: &std::sync::Mutex<Vec<(bool, String)>>,
) {
    let Some(r_listeners) = SURFACE_CTX.with(|c| c.borrow().as_ref().map(|x| x.r_listeners)) else {
        return;
    };
    for (id, ack) in acks {
        let a_pres = vm.roots.atoms.intern("presented");
        let map = get_prop_by_atom(vm, vm.root_at(r_listeners), a_pres);
        let a_id = vm.roots.atoms.intern(id);
        let arr = get_prop_by_atom(vm, map, a_id);
        if !arr.is_object() {
            continue;
        }
        let r_arr = vm.push_root(arr);
        let Ok(a_val) = build_ack_obj(vm, *ack) else {
            vm.pop_roots(r_arr);
            continue;
        };
        let r_arg = vm.push_root(a_val);
        if let Some(ptr) = vm.root_at(r_arr).as_ptr() {
            invoke_listener_array(vm, ptr, r_arg, logs);
        }
        vm.pop_roots(r_arr);
    }
}
