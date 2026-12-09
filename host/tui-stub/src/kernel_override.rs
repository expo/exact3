//! Sandboxed `ibex-vm` runtime override for compiled-in AOT `.ibx.ts` host kernels
//! (`LLP 1211.004` D2).
//!
//! Compiled strictly behind `#[cfg(feature = "dev-reload")]`; zero code linked into
//! shipping `IBEXBIN1` binaries (P9, LLP 1172.010 E9).

use crate::reload::{KernelMetricsEntry, ReloadDiagnostic};
use exact_terminal::{CELL_STRIDE, PixelRasterOverride, RasterParams};
use ibex_heap::{ArrayBufferCell, EPT_KIND_BUFFER, TypedArrayCell, TypedArrayKind};
use ibex_value::Value as JsValue;
use ibex_vm::abi::DISPATCH_OK;
use ibex_vm::host::{HostEnv, HostRoot};
use ibex_vm::object::{get_prop_by_atom, put_own_prop_unchecked};
use ibex_vm::stack_trace::make_error_with_proto;
use ibex_vm::typed_array::{alloc_array_buffer, alloc_typed_array_view, is_typed_array_detached};
use ibex_vm::{
    RunOutcome, Vm, VmConfig, VmError, alloc_external_native_fn, register_named_external_native,
};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

const KERNEL_HEAP_BYTES: usize = 32 * 1024 * 1024;
const STAGE_DEADLINE: Duration = Duration::from_secs(1);
const CALL_DEADLINE: Duration = Duration::from_millis(120);
const SLOW_FRAME_US: u64 = 80_000;
const SLOW_STREAK_LIMIT: u32 = 5;

const OP_I32: u16 = 1;
const OP_U32: u16 = 2;
const OP_I53: u16 = 3;
const OP_F64: u16 = 4;
const OP_F32: u16 = 5;
const OP_I8: u16 = 6;
const OP_U8: u16 = 7;
const OP_I16: u16 = 8;
const OP_U16: u16 = 9;
const OP_I32_WRAP: u16 = 10;
const OP_U32_WRAP: u16 = 11;
const OP_IDIV: u16 = 12;
const OP_IMOD: u16 = 13;
const OP_UDIV: u16 = 14;
const OP_UMOD: u16 = 15;
const OP_IDIV53: u16 = 16;
const OP_IMOD53: u16 = 17;
const OP_CHECKED_DIV: u16 = 18;
const OP_CHECKED_MOD: u16 = 19;
const OP_CLAMP: u16 = 20;
const OP_F64_TOTAL_CMP: u16 = 21;

fn range_err(vm: &mut Vm, msg: &str) -> JsValue {
    let proto = vm.roots.intrinsics.range_error_proto;
    make_error_with_proto(vm, proto, "RangeError", msg)
}

#[inline]
fn arg_f64(vm: &mut Vm, args: &[JsValue], idx: usize, name: &str) -> Result<f64, JsValue> {
    let v = args.get(idx).copied().unwrap_or(JsValue::UNDEFINED);
    v.as_f64()
        .ok_or_else(|| range_err(vm, &format!("{name}: expected number")))
}

#[inline]
fn checked_i32(vm: &mut Vm, x: f64, name: &str) -> Result<i32, JsValue> {
    if !x.is_finite() {
        return Err(range_err(vm, &format!("{name}: non-finite number")));
    }
    let t = x.trunc();
    if t < f64::from(i32::MIN) || t > f64::from(i32::MAX) {
        return Err(range_err(vm, &format!("{name}: i32 out of range ({x})")));
    }
    Ok(t as i32)
}

#[inline]
fn checked_u32(vm: &mut Vm, x: f64, name: &str) -> Result<u32, JsValue> {
    if !x.is_finite() {
        return Err(range_err(vm, &format!("{name}: non-finite number")));
    }
    let t = x.trunc();
    if t < 0.0 || t > f64::from(u32::MAX) {
        return Err(range_err(vm, &format!("{name}: u32 out of range ({x})")));
    }
    Ok(t as u32)
}

#[inline]
fn checked_i53(vm: &mut Vm, x: f64, name: &str) -> Result<i64, JsValue> {
    const MAX_I53: f64 = 9_007_199_254_740_991.0;
    if !x.is_finite() {
        return Err(range_err(vm, &format!("{name}: non-finite number")));
    }
    let t = x.trunc();
    if !(-MAX_I53..=MAX_I53).contains(&t) {
        return Err(range_err(vm, &format!("{name}: i53 out of range ({x})")));
    }
    Ok(t as i64)
}

fn arg_i32(vm: &mut Vm, args: &[JsValue], idx: usize, name: &str) -> Result<i32, JsValue> {
    let x = arg_f64(vm, args, idx, name)?;
    checked_i32(vm, x, name)
}

fn arg_u32(vm: &mut Vm, args: &[JsValue], idx: usize, name: &str) -> Result<u32, JsValue> {
    let x = arg_f64(vm, args, idx, name)?;
    checked_u32(vm, x, name)
}

fn arg_i53(vm: &mut Vm, args: &[JsValue], idx: usize, name: &str) -> Result<i64, JsValue> {
    let x = arg_f64(vm, args, idx, name)?;
    checked_i53(vm, x, name)
}

/// Fast native checked `.ibx.ts` numeric intrinsics matching C11 `ibex3c` trap semantics.
fn dispatch_ibx_prelude(
    vm: &mut Vm,
    _this: JsValue,
    args: &[JsValue],
    op: u16,
) -> Result<JsValue, JsValue> {
    match op {
        OP_I32 => Ok(JsValue::from_f64(f64::from(arg_i32(vm, args, 0, "i32")?))),
        OP_U32 => Ok(JsValue::from_f64(f64::from(arg_u32(vm, args, 0, "u32")?))),
        OP_I53 => Ok(JsValue::from_f64(arg_i53(vm, args, 0, "i53")? as f64)),
        OP_F64 => {
            let x = arg_f64(vm, args, 0, "f64")?;
            Ok(JsValue::from_f64(x))
        }
        OP_F32 => {
            let x = arg_f64(vm, args, 0, "f32")?;
            Ok(JsValue::from_f64(f64::from(x as f32)))
        }
        OP_I8 => {
            let v = arg_i32(vm, args, 0, "i8")?;
            if !(i32::from(i8::MIN)..=i32::from(i8::MAX)).contains(&v) {
                return Err(range_err(vm, "i8: out of range"));
            }
            Ok(JsValue::from_f64(f64::from(v)))
        }
        OP_U8 => {
            let v = arg_u32(vm, args, 0, "u8")?;
            if v > u32::from(u8::MAX) {
                return Err(range_err(vm, "u8: out of range"));
            }
            Ok(JsValue::from_f64(f64::from(v)))
        }
        OP_I16 => {
            let v = arg_i32(vm, args, 0, "i16")?;
            if !(i32::from(i16::MIN)..=i32::from(i16::MAX)).contains(&v) {
                return Err(range_err(vm, "i16: out of range"));
            }
            Ok(JsValue::from_f64(f64::from(v)))
        }
        OP_U16 => {
            let v = arg_u32(vm, args, 0, "u16")?;
            if v > u32::from(u16::MAX) {
                return Err(range_err(vm, "u16: out of range"));
            }
            Ok(JsValue::from_f64(f64::from(v)))
        }
        OP_I32_WRAP => {
            let x = arg_f64(vm, args, 0, "i32Wrap")?;
            let w = if x.is_finite() {
                (x.trunc() as i64) as i32
            } else {
                0
            };
            Ok(JsValue::from_f64(f64::from(w)))
        }
        OP_U32_WRAP => {
            let x = arg_f64(vm, args, 0, "u32Wrap")?;
            let w = if x.is_finite() {
                (x.trunc() as i64) as u32
            } else {
                0
            };
            Ok(JsValue::from_f64(f64::from(w)))
        }
        OP_IDIV => {
            let a = arg_i32(vm, args, 0, "idiv")?;
            let b = arg_i32(vm, args, 1, "idiv")?;
            if b == 0 || (a == i32::MIN && b == -1) {
                return Err(range_err(vm, "idiv: division by zero or i32 overflow"));
            }
            Ok(JsValue::from_f64(f64::from(a / b)))
        }
        OP_IMOD => {
            let a = arg_i32(vm, args, 0, "imod")?;
            let b = arg_i32(vm, args, 1, "imod")?;
            if b == 0 || (a == i32::MIN && b == -1) {
                return Err(range_err(vm, "imod: division by zero or i32 overflow"));
            }
            Ok(JsValue::from_f64(f64::from(a % b)))
        }
        OP_UDIV => {
            let a = arg_u32(vm, args, 0, "udiv")?;
            let b = arg_u32(vm, args, 1, "udiv")?;
            if b == 0 {
                return Err(range_err(vm, "udiv: division by zero"));
            }
            Ok(JsValue::from_f64(f64::from(a / b)))
        }
        OP_UMOD => {
            let a = arg_u32(vm, args, 0, "umod")?;
            let b = arg_u32(vm, args, 1, "umod")?;
            if b == 0 {
                return Err(range_err(vm, "umod: division by zero"));
            }
            Ok(JsValue::from_f64(f64::from(a % b)))
        }
        OP_IDIV53 => {
            let a = arg_i53(vm, args, 0, "idiv53")?;
            let b = arg_i53(vm, args, 1, "idiv53")?;
            if b == 0 {
                return Err(range_err(vm, "idiv53: division by zero"));
            }
            Ok(JsValue::from_f64((a / b) as f64))
        }
        OP_IMOD53 => {
            let a = arg_i53(vm, args, 0, "imod53")?;
            let b = arg_i53(vm, args, 1, "imod53")?;
            if b == 0 {
                return Err(range_err(vm, "imod53: division by zero"));
            }
            Ok(JsValue::from_f64((a % b) as f64))
        }
        OP_CHECKED_DIV => {
            let a = arg_f64(vm, args, 0, "checkedDiv")?;
            let b = arg_f64(vm, args, 1, "checkedDiv")?;
            if b == 0.0 {
                return Err(range_err(vm, "checkedDiv: division by zero"));
            }
            Ok(JsValue::from_f64(a / b))
        }
        OP_CHECKED_MOD => {
            let a = arg_f64(vm, args, 0, "checkedMod")?;
            let b = arg_f64(vm, args, 1, "checkedMod")?;
            if b == 0.0 {
                return Err(range_err(vm, "checkedMod: division by zero"));
            }
            Ok(JsValue::from_f64(a % b))
        }
        OP_CLAMP => {
            let x = arg_f64(vm, args, 0, "clamp")?;
            let lo = arg_f64(vm, args, 1, "clamp")?;
            let hi = arg_f64(vm, args, 2, "clamp")?;
            Ok(JsValue::from_f64(if x < lo {
                lo
            } else if x > hi {
                hi
            } else {
                x
            }))
        }
        OP_F64_TOTAL_CMP => {
            let a = arg_f64(vm, args, 0, "f64TotalCmp")?;
            let b = arg_f64(vm, args, 1, "f64TotalCmp")?;
            let ord = match a.total_cmp(&b) {
                std::cmp::Ordering::Less => -1.0,
                std::cmp::Ordering::Equal => 0.0,
                std::cmp::Ordering::Greater => 1.0,
            };
            Ok(JsValue::from_f64(ord))
        }
        _ => Ok(JsValue::UNDEFINED),
    }
}

fn install_ibx_prelude(vm: &mut Vm) -> Result<(), String> {
    let mod_id =
        register_named_external_native(vm, "exact-tui-stub/ibx-prelude", dispatch_ibx_prelude);
    let g = vm.roots.intrinsics.global_obj;
    for (name, op) in [
        ("i32", OP_I32),
        ("u32", OP_U32),
        ("i53", OP_I53),
        ("f64", OP_F64),
        ("f32", OP_F32),
        ("i8", OP_I8),
        ("u8", OP_U8),
        ("i16", OP_I16),
        ("u16", OP_U16),
        ("i32Wrap", OP_I32_WRAP),
        ("u32Wrap", OP_U32_WRAP),
        ("idiv", OP_IDIV),
        ("imod", OP_IMOD),
        ("udiv", OP_UDIV),
        ("umod", OP_UMOD),
        ("idiv53", OP_IDIV53),
        ("imod53", OP_IMOD53),
        ("checkedDiv", OP_CHECKED_DIV),
        ("checkedMod", OP_CHECKED_MOD),
        ("clamp", OP_CLAMP),
        ("f64TotalCmp", OP_F64_TOTAL_CMP),
    ] {
        let f = alloc_external_native_fn(vm, name, mod_id, op)
            .map_err(|_| format!("OOM allocating .ibx.ts intrinsic `{name}`"))?;
        let atom = vm.roots.atoms.intern(name);
        put_own_prop_unchecked(vm, g, atom, JsValue::from_object(f))
            .map_err(|_| format!("OOM registering .ibx.ts intrinsic `{name}`"))?;
    }
    Ok(())
}

struct KernelVmState {
    vm: Vm,
    r_fn: HostRoot,
    r_src_ab: Option<(HostRoot, usize)>,
    r_out_ab: Option<(HostRoot, usize)>,
}

impl KernelVmState {
    fn ensure_ab(
        vm: &mut Vm,
        slot: &mut Option<(HostRoot, usize)>,
        needed: usize,
        tag: u32,
    ) -> Result<ibex_value::HeapPtr32, String> {
        let cap_needed = needed.max(64);
        let reusable = if let Some((root, cap)) = slot.as_ref() {
            if *cap >= cap_needed
                && let Some(val) = vm.read_host_root(root)
                && let Some(ptr) = val.as_ptr()
            {
                let ab = unsafe { &*(vm.heap.ptr_to_raw(ptr) as *const ArrayBufferCell) };
                vm.heap.ept.is_live(ab.ept_handle, EPT_KIND_BUFFER)
            } else {
                false
            }
        } else {
            false
        };
        if reusable {
            let root = &slot.as_ref().unwrap().0;
            return vm
                .read_host_root(root)
                .and_then(|v| v.as_ptr())
                .ok_or_else(|| "pinned ArrayBuffer disappeared".to_string());
        }
        if let Some((old_root, _)) = slot.take() {
            if let Some(old_val) = vm.read_host_root(&old_root) {
                let _ = vm.detach_array_buffer(old_val);
            }
            vm.unpin_host_root(old_root);
        }
        let alloc_cap = cap_needed.next_power_of_two().max(256);
        let ab_ptr = alloc_array_buffer(vm, alloc_cap)
            .map_err(|_| format!("OOM allocating {alloc_cap}-byte kernel scratch buffer"))?;
        let root = vm.pin_host_root(JsValue::from_object(ab_ptr), tag);
        *slot = Some((root, alloc_cap));
        Ok(ab_ptr)
    }

    fn call_raster(
        &mut self,
        src: &[u8],
        params: &RasterParams,
        out: &mut [u8],
        deadline: Duration,
    ) -> Result<i32, String> {
        let expected_cells = (params.cols as usize)
            .checked_mul(params.rows as usize)
            .ok_or_else(|| "raster cell count overflow".to_string())?;
        let expected_bytes = expected_cells
            .checked_mul(CELL_STRIDE)
            .ok_or_else(|| "raster output byte length overflow".to_string())?;
        if out.len() < expected_bytes {
            return Err("raster output slice shorter than cols * rows * 12".into());
        }

        // 1. Ensure pinned backing ArrayBuffers & copy-in src / zero out.
        let src_ab = Self::ensure_ab(&mut self.vm, &mut self.r_src_ab, src.len(), 1)?;
        {
            let ept_h = unsafe {
                (*(self.vm.heap.ptr_to_raw(src_ab) as *const ArrayBufferCell)).ept_handle
            };
            let dst = unsafe {
                self.vm
                    .heap
                    .ept
                    .resolve_subslice_mut(ept_h, EPT_KIND_BUFFER, 0, src.len())
            }
            .ok_or_else(|| "src ArrayBuffer detached before call".to_string())?;
            dst.copy_from_slice(src);
        }

        let out_ab = Self::ensure_ab(&mut self.vm, &mut self.r_out_ab, expected_bytes, 2)?;
        {
            let ept_h = unsafe {
                (*(self.vm.heap.ptr_to_raw(out_ab) as *const ArrayBufferCell)).ept_handle
            };
            let dst = unsafe {
                self.vm
                    .heap
                    .ept
                    .resolve_subslice_mut(ept_h, EPT_KIND_BUFFER, 0, expected_bytes)
            }
            .ok_or_else(|| "out ArrayBuffer detached before call".to_string())?;
            dst.fill(0);
        }

        // 2. Create exact-length Uint8Array views over the pinned ArrayBuffers (zero external alloc)
        //    and root them across the call.
        let src_ab_live = self
            .vm
            .read_host_root(&self.r_src_ab.as_ref().unwrap().0)
            .and_then(|v| v.as_ptr())
            .ok_or_else(|| "src ArrayBuffer root missing".to_string())?;
        let src_ta = alloc_typed_array_view(
            &mut self.vm,
            TypedArrayKind::Uint8,
            src_ab_live,
            0,
            src.len(),
        )
        .map_err(|_| "OOM allocating src Uint8Array view".to_string())?;
        let r_src_view = self.vm.push_root(JsValue::from_object(src_ta));

        let out_ab_live = self
            .vm
            .read_host_root(&self.r_out_ab.as_ref().unwrap().0)
            .and_then(|v| v.as_ptr())
            .ok_or_else(|| {
                self.vm.pop_roots(r_src_view);
                "out ArrayBuffer root missing".to_string()
            })?;
        let out_ta = match alloc_typed_array_view(
            &mut self.vm,
            TypedArrayKind::Uint8,
            out_ab_live,
            0,
            expected_bytes,
        ) {
            Ok(p) => p,
            Err(_) => {
                self.vm.pop_roots(r_src_view);
                return Err("OOM allocating out Uint8Array view".into());
            }
        };
        let r_out_view = self.vm.push_root(JsValue::from_object(out_ta));

        let fn_val = match self.vm.read_host_root(&self.r_fn) {
            Some(v) => v,
            None => {
                self.vm.pop_roots(r_src_view);
                return Err("kernel function root missing".into());
            }
        };

        let args = [
            self.vm.root_at(r_src_view),
            JsValue::from_f64(f64::from(params.src_w)),
            JsValue::from_f64(f64::from(params.src_h)),
            JsValue::from_f64(f64::from(params.format)),
            JsValue::from_f64(params.sx0),
            JsValue::from_f64(params.sy0),
            JsValue::from_f64(params.sw),
            JsValue::from_f64(params.sh),
            JsValue::from_f64(f64::from(params.cols)),
            JsValue::from_f64(f64::from(params.rows)),
            JsValue::from_f64(f64::from(params.mode)),
            self.vm.root_at(r_out_view),
        ];

        // 3. Execute under wall-clock deadline via `call_value_stepped`.
        self.vm.set_deadline(Some(Instant::now() + deadline));
        let call_res = self
            .vm
            .call_value_stepped(fn_val, JsValue::UNDEFINED, &args);
        let timed_out = self.vm.timed_out();
        self.vm.set_deadline(None);
        self.vm.state.status = DISPATCH_OK;
        self.vm.clear_pending_microtasks();

        let ret_val = match call_res {
            Ok(RunOutcome::Completed(v)) => v,
            Ok(RunOutcome::OutOfFuel) => {
                self.vm.abandon_paused_turn(None);
                self.vm.pop_roots(r_src_view);
                return Err(format!(
                    "kernel exceeded {}ms deadline",
                    deadline.as_millis()
                ));
            }
            Err(VmError::BudgetExceeded) => {
                self.vm.pop_roots(r_src_view);
                return Err(if timed_out {
                    format!("kernel exceeded {}ms deadline", deadline.as_millis())
                } else {
                    "kernel fuel budget exceeded".into()
                });
            }
            Err(VmError::Thrown(_)) => {
                let msg = self.vm.inspect_pending_exception().format_with_stack();
                self.vm.roots.pending_exception = JsValue::UNDEFINED;
                self.vm.pop_roots(r_src_view);
                return Err(format!("kernel threw: {msg}"));
            }
            Err(other) => {
                self.vm.roots.pending_exception = JsValue::UNDEFINED;
                self.vm.pop_roots(r_src_view);
                return Err(format!("kernel VM error: {other}"));
            }
        };

        // 4. Validate return value & copy outCells bytes before popping roots.
        let written = match ret_val.as_f64() {
            Some(n) if n.is_finite() && n.fract() == 0.0 => n as i64,
            other => {
                self.vm.pop_roots(r_src_view);
                return Err(format!(
                    "kernel returned invalid cell count: {other:?} (expected {expected_cells})"
                ));
            }
        };
        if written != expected_cells as i64 {
            self.vm.pop_roots(r_src_view);
            return Err(format!(
                "kernel returned {written} cells, expected {expected_cells}"
            ));
        }

        let out_view_ptr = self.vm.root_at(r_out_view).as_ptr().unwrap();
        let copy_res = {
            let ta = unsafe { &*(self.vm.heap.ptr_to_raw(out_view_ptr) as *const TypedArrayCell) };
            if is_typed_array_detached(&self.vm, ta) {
                Err("kernel detached outCells buffer".to_string())
            } else {
                let (h, off, len) = (ta.ept_handle, ta.byte_offset as usize, ta.byte_len as usize);
                if len < expected_bytes {
                    Err("outCells view length shrank".to_string())
                } else if let Some(slice) = unsafe {
                    self.vm
                        .heap
                        .ept
                        .resolve_subslice(h, EPT_KIND_BUFFER, off, expected_bytes)
                } {
                    out[..expected_bytes].copy_from_slice(slice);
                    Ok(written as i32)
                } else {
                    Err("outCells buffer detached".to_string())
                }
            }
        };
        self.vm.pop_roots(r_src_view);
        copy_res
    }
}

enum KernelActorCmd {
    Raster {
        src: Vec<u8>,
        params: RasterParams,
        out_len: usize,
        deadline: Duration,
        reply: mpsc::SyncSender<Result<(i32, Vec<u8>), String>>,
    },
    RootCounts {
        reply: mpsc::SyncSender<(usize, usize)>,
    },
}

fn init_kernel_vm(ibc_bytes: Vec<u8>) -> Result<KernelVmState, ReloadDiagnostic> {
    let mut vm = Vm::new(VmConfig {
        lockdown: true,
        host_env: HostEnv::sandboxed(0),
        max_heap_bytes: KERNEL_HEAP_BYTES,
        fuel_budget: u64::MAX,
        ..VmConfig::default()
    })
    .map_err(|e| ReloadDiagnostic::simple("kernel-vm-init", format!("{e}")))?;

    install_ibx_prelude(&mut vm).map_err(|e| ReloadDiagnostic::simple("kernel-prelude", e))?;

    vm.set_deadline(Some(Instant::now() + STAGE_DEADLINE));
    let run_res = vm.run_module(ibc_bytes);
    let timed_out = vm.timed_out();
    vm.set_deadline(None);
    vm.state.status = DISPATCH_OK;
    vm.clear_pending_microtasks();

    let ns = match run_res {
        Ok(v) => v,
        Err(VmError::Thrown(_)) => {
            let msg = vm.inspect_pending_exception().format_with_stack();
            vm.roots.pending_exception = JsValue::UNDEFINED;
            return Err(ReloadDiagnostic::simple("kernel-init", msg));
        }
        Err(VmError::BudgetExceeded) => {
            return Err(ReloadDiagnostic::simple(
                "kernel-stage-timeout",
                if timed_out {
                    "kernel module init exceeded 1s deadline"
                } else {
                    "kernel module init exceeded fuel budget"
                },
            ));
        }
        Err(other) => {
            return Err(ReloadDiagnostic::simple("kernel-init", format!("{other}")));
        }
    };

    let a_fn = vm.roots.atoms.intern("rasterizePixelsToCells");
    let fn_val = get_prop_by_atom(&mut vm, ns, a_fn);
    if !fn_val.is_object() {
        return Err(ReloadDiagnostic::simple(
            "kernel-missing-export",
            "kernel module does not export function `rasterizePixelsToCells`",
        ));
    }
    let r_fn = vm.pin_host_root(fn_val, 0);

    let mut state = KernelVmState {
        vm,
        r_fn,
        r_src_ab: None,
        r_out_ab: None,
    };

    // 4×4 multi-mode smoke test across all 7 modes and both Rgb24 / non-opaque Rgba32.
    let rgb = [
        255u8, 10, 20, 40, 220, 80, 15, 90, 240, 200, 180, 30, 10, 20, 30, 240, 230, 220, 128, 64,
        192, 5, 250, 100, 90, 45, 180, 210, 120, 60, 30, 170, 210, 255, 255, 0, 0, 255, 255, 100,
        100, 100, 50, 200, 150, 220, 40, 160,
    ];
    let rgba: Vec<u8> = (0..16)
        .flat_map(|i| {
            let a = match i % 5 {
                0 => 0u8,
                1 => 1,
                2 => 128,
                3 => 254,
                _ => 255,
            };
            [(i * 15) as u8, (255 - i * 12) as u8, (i * 9 + 40) as u8, a]
        })
        .collect();
    let mut out = vec![0u8; 2 * 2 * CELL_STRIDE];
    for (format, src) in [(0i32, &rgb[..]), (1i32, &rgba[..])] {
        for mode in 0..=6 {
            let p = RasterParams {
                src_w: 4,
                src_h: 4,
                format,
                sx0: 0.0,
                sy0: 0.0,
                sw: 4.0,
                sh: 4.0,
                cols: 2,
                rows: 2,
                mode,
            };
            state
                .call_raster(src, &p, &mut out, STAGE_DEADLINE)
                .map_err(|e| {
                    ReloadDiagnostic::simple(
                        "kernel-smoke-failed",
                        format!("mode={mode} format={format}: {e}"),
                    )
                })?;
        }
    }
    Ok(state)
}

/// Live `ibex-vm` override for `host/terminal/src/raster.ibx.ts` (`LLP 1211.004` D2).
///
/// Runs a fresh sandboxed `Vm` on a dedicated single-owner actor thread (zero `unsafe`),
/// latches `tripped` on first fault for 1-instruction fallback to native C11, and wakes the
/// TTY loop immediately on fault.
pub struct VmRasterKernelOverride {
    generation: u64,
    tripped: AtomicBool,
    fault_pending: AtomicBool,
    slow_streak: AtomicU32,
    metrics: Arc<KernelMetricsEntry>,
    wake: Arc<dyn Fn() + Send + Sync>,
    tx: Mutex<Option<mpsc::SyncSender<KernelActorCmd>>>,
    join: Mutex<Option<JoinHandle<()>>>,
}

impl Drop for VmRasterKernelOverride {
    fn drop(&mut self) {
        if let Ok(mut tx) = self.tx.lock() {
            tx.take();
        }
        if let Ok(mut join) = self.join.lock()
            && let Some(h) = join.take()
        {
            let _ = h.join();
        }
    }
}

impl VmRasterKernelOverride {
    /// Stage, validate, and 4×4 7-mode smoke-test a compiled `.ibc` raster kernel completely
    /// off the TTY thread (zero mutation to any live `Host` on error, P13).
    pub fn stage_from_ibc(
        ibc_bytes: Vec<u8>,
        generation: u64,
        metrics: Arc<KernelMetricsEntry>,
        wake: Arc<dyn Fn() + Send + Sync>,
    ) -> Result<Arc<Self>, ReloadDiagnostic> {
        let (init_tx, init_rx) = mpsc::sync_channel::<Result<(), ReloadDiagnostic>>(1);
        let (cmd_tx, cmd_rx) = mpsc::sync_channel::<KernelActorCmd>(1);
        let join = std::thread::Builder::new()
            .name(format!("exact-kernel-raster-g{generation}"))
            .spawn(move || {
                let mut state = match init_kernel_vm(ibc_bytes) {
                    Ok(s) => {
                        let _ = init_tx.send(Ok(()));
                        s
                    }
                    Err(diag) => {
                        let _ = init_tx.send(Err(diag));
                        return;
                    }
                };
                while let Ok(cmd) = cmd_rx.recv() {
                    match cmd {
                        KernelActorCmd::Raster {
                            src,
                            params,
                            out_len,
                            deadline,
                            reply,
                        } => {
                            let mut out = vec![0u8; out_len];
                            let res = state
                                .call_raster(&src, &params, &mut out, deadline)
                                .map(|written| (written, out));
                            let _ = reply.send(res);
                        }
                        KernelActorCmd::RootCounts { reply } => {
                            let counts = (
                                state.vm.roots.handles.len(),
                                state.vm.live_host_root_count(),
                            );
                            let _ = reply.send(counts);
                        }
                    }
                }
            })
            .map_err(|e| ReloadDiagnostic::simple("kernel-thread", format!("{e}")))?;

        match init_rx.recv() {
            Ok(Ok(())) => Ok(Arc::new(Self {
                generation,
                tripped: AtomicBool::new(false),
                fault_pending: AtomicBool::new(false),
                slow_streak: AtomicU32::new(0),
                metrics,
                wake,
                tx: Mutex::new(Some(cmd_tx)),
                join: Mutex::new(Some(join)),
            })),
            Ok(Err(diag)) => {
                let _ = join.join();
                Err(diag)
            }
            Err(_) => {
                let _ = join.join();
                Err(ReloadDiagnostic::simple(
                    "kernel-thread-exit",
                    "kernel staging thread exited unexpectedly",
                ))
            }
        }
    }

    pub fn generation(&self) -> u64 {
        self.generation
    }

    pub fn is_tripped(&self) -> bool {
        self.tripped.load(Ordering::Acquire)
    }

    pub fn has_pending_fault(&self) -> bool {
        self.fault_pending.load(Ordering::Acquire)
    }

    /// Consume any pending fault diagnostic recorded during `paint()` so `DevReloadDriver`
    /// can display it in the host error banner.
    pub fn take_pending_fault(&self) -> Option<ReloadDiagnostic> {
        if self.fault_pending.swap(false, Ordering::AcqRel) {
            let msg = self
                .metrics
                .last_error()
                .unwrap_or_else(|| "kernel override faulted — fell back to C11".to_string());
            Some(ReloadDiagnostic::simple("kernel-runtime-fault", msg))
        } else {
            None
        }
    }

    /// Expose `(handles_len, live_host_roots)` for W1 bounded-root verification tests.
    pub fn debug_root_counts(&self) -> (usize, usize) {
        let (reply_tx, reply_rx) = mpsc::sync_channel(1);
        let sent = self
            .tx
            .lock()
            .ok()
            .and_then(|g| {
                g.as_ref()
                    .map(|tx| tx.send(KernelActorCmd::RootCounts { reply: reply_tx }))
            })
            .is_some_and(|r| r.is_ok());
        if sent {
            reply_rx.recv().unwrap_or((0, 0))
        } else {
            (0, 0)
        }
    }

    fn trip(&self, msg: String) {
        if !self.tripped.swap(true, Ordering::AcqRel) {
            self.metrics.set_fault(msg);
            self.fault_pending.store(true, Ordering::Release);
            (self.wake)();
        }
    }
}

impl PixelRasterOverride for VmRasterKernelOverride {
    fn rasterize(&self, src: &[u8], params: &RasterParams, out: &mut [u8]) -> Result<i32, String> {
        // 1-instruction atomic fast path straight to native C11 once circuit breaker trips.
        if self.tripped.load(Ordering::Acquire) {
            return Err("kernel circuit breaker tripped".into());
        }
        let t0 = Instant::now();
        let (reply_tx, reply_rx) = mpsc::sync_channel(1);
        let send_res = {
            let guard = self.tx.lock().unwrap();
            match guard.as_ref() {
                Some(tx) => tx
                    .send(KernelActorCmd::Raster {
                        src: src.to_vec(),
                        params: *params,
                        out_len: out.len(),
                        deadline: CALL_DEADLINE,
                        reply: reply_tx,
                    })
                    .map_err(|_| "kernel actor channel closed".to_string()),
                None => Err("kernel actor shut down".to_string()),
            }
        };
        let res = match send_res {
            Ok(()) => match reply_rx.recv() {
                Ok(Ok((written, bytes))) => {
                    if bytes.len() == out.len() {
                        out.copy_from_slice(&bytes);
                        Ok(written)
                    } else {
                        Err("kernel actor output length mismatch".to_string())
                    }
                }
                Ok(Err(e)) => Err(e),
                Err(_) => Err("kernel actor exited during rasterize".to_string()),
            },
            Err(e) => Err(e),
        };
        let elapsed_us = t0.elapsed().as_micros().min(u128::from(u64::MAX)) as u64;
        self.metrics.record_call_us(elapsed_us);

        match res {
            Ok(written) => {
                if elapsed_us > SLOW_FRAME_US {
                    let streak = self.slow_streak.fetch_add(1, Ordering::AcqRel) + 1;
                    if streak >= SLOW_STREAK_LIMIT {
                        let msg = format!(
                            "raster kernel exceeded {}ms budget for {SLOW_STREAK_LIMIT} consecutive frames ({:.1}ms) — auto-disabled (C11 fallback)",
                            SLOW_FRAME_US / 1000,
                            elapsed_us as f64 / 1000.0
                        );
                        self.trip(msg.clone());
                        return Err(msg);
                    }
                } else {
                    self.slow_streak.store(0, Ordering::Release);
                }
                Ok(written)
            }
            Err(e) => {
                self.trip(e.clone());
                Err(e)
            }
        }
    }
}
