//! Session-owned host capabilities wired into each `ibex3` call realm via static
//! `RealmTemplate` prelude `CapSlot`s (`console` and session-owned `crypto`; LLP 1208 D3).

use exact_data::crypto::{self, AgentStream, Sha};
use ibex_heap::{ArrayBufferCell, CellHeader, CellKind, TypedArrayCell};
use ibex_value::Value as JsValue;
use ibex_vm::cap_table::{CapCallback, CapSlot};
use ibex_vm::host::HostRng;
use ibex_vm::json_stringify::json_stringify;
use ibex_vm::object::{alloc_object_with_proto, get_prop_by_atom, put_own_prop_unchecked};
use ibex_vm::promise::{alloc_promise, settle_promise, PROMISE_FULFILLED};
use ibex_vm::string::heap_string_to_rust;
use ibex_vm::typed_array::alloc_array_buffer_from_box;
use ibex_vm::{Vm, VmError};
use std::cell::RefCell;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

const CONSOLE_BYTES_PER_CALL: usize = 64 * 1024;
const CONSOLE_TRUNCATED: &str = "[console truncated]";

/// Session-owned randomness stream (`AgentStream` when seeded, OS entropy otherwise; P12).
pub(crate) struct SessionCrypto {
    agent: Option<AgentStream>,
}

impl SessionCrypto {
    pub(crate) fn new(agent_seed: Option<u64>) -> Self {
        Self {
            agent: agent_seed.map(|seed| AgentStream::new(seed, "typescript")),
        }
    }

    pub(crate) fn fill(&mut self, out: &mut [u8]) -> Result<(), String> {
        if out.len() > crypto::MAX_RANDOM_BYTES {
            return Err(format!(
                "getRandomValues exceeds {} bytes",
                crypto::MAX_RANDOM_BYTES
            ));
        }
        if let Some(stream) = self.agent.as_mut() {
            stream.fill(out);
            return Ok(());
        }
        fill_os_random(out)
    }

    pub(crate) fn next_u64(&mut self) -> u64 {
        let mut buf = [0u8; 8];
        if self.fill(&mut buf).is_err() {
            return 0;
        }
        u64::from_le_bytes(buf)
    }
}

#[cfg(unix)]
fn fill_os_random(out: &mut [u8]) -> Result<(), String> {
    use std::io::Read;
    let mut f = std::fs::File::open("/dev/urandom").map_err(|e| e.to_string())?;
    f.read_exact(out).map_err(|e| e.to_string())
}

#[cfg(not(unix))]
fn fill_os_random(out: &mut [u8]) -> Result<(), String> {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(1, |d| d.as_nanos() as u64);
    AgentStream::new(now, "os").fill(out);
    Ok(())
}

/// Per-turn mutable host state attached to the static prelude `HostCap` slots and `HostEnv.rng`.
pub(crate) struct CallHostState {
    crypto: Arc<Mutex<SessionCrypto>>,
    entropy_draws: Arc<AtomicU64>,
    pub(crate) console_lines: Vec<String>,
    console_left: Option<usize>,
}

impl CallHostState {
    pub(crate) fn new(crypto: Arc<Mutex<SessionCrypto>>) -> Self {
        Self {
            crypto,
            entropy_draws: Arc::new(AtomicU64::new(0)),
            console_lines: Vec::new(),
            console_left: Some(CONSOLE_BYTES_PER_CALL - CONSOLE_TRUNCATED.len()),
        }
    }

    pub(crate) fn entropy_draws(&self) -> u64 {
        self.entropy_draws.load(Ordering::Relaxed)
    }

    pub(crate) fn turn_rng(&self) -> HostRng {
        let crypto = self.crypto.clone();
        let draws = self.entropy_draws.clone();
        let crypto_fill = self.crypto.clone();
        let draws_fill = self.entropy_draws.clone();
        HostRng::from_callbacks(
            move || {
                draws.fetch_add(1, Ordering::Relaxed);
                crypto.lock().unwrap().next_u64()
            },
            move |dest| {
                if !dest.is_empty() {
                    draws_fill.fetch_add(1, Ordering::Relaxed);
                    let _ = crypto_fill.lock().unwrap().fill(dest);
                }
            },
        )
    }

    fn record_console(&mut self, level: &str, msg: &str) {
        let Some(left) = self.console_left else {
            return;
        };
        let line_bytes = level
            .len()
            .max(3)
            .saturating_add(msg.len())
            .saturating_add(3);
        self.console_left = left.checked_sub(line_bytes);
        if self.console_left.is_none() {
            self.console_lines.push(CONSOLE_TRUNCATED.into());
            return;
        }
        self.console_lines.push(format!("[{level}] {msg}"));
    }
}

/// Probe `HostRng` used during `RealmTemplate` init capture: records any top-level
/// `Math.random()` / host RNG read without consuming session entropy so the module
/// falls back cleanly to fresh per-call evaluation.
pub(crate) fn make_init_probe_rng(used: Arc<AtomicBool>) -> HostRng {
    let used_fill = used.clone();
    HostRng::from_callbacks(
        move || {
            used.store(true, Ordering::Relaxed);
            0
        },
        move |dest| {
            used_fill.store(true, Ordering::Relaxed);
            dest.fill(0);
        },
    )
}

/// Seven fixed static prelude `HostCap` slots captured in every `RealmTemplate` and rebound
/// on every Pair C turn reset:
/// `[log, info, warn, error, getRandomValues, randomUUID, subtle.digest]`.
pub(crate) const PRELUDE_CAP_COUNT: usize = 7;

fn format_console_arg(vm: &mut Vm, val: JsValue) -> String {
    if val.is_string() {
        if let Some(p) = val.as_ptr() {
            return unsafe { heap_string_to_rust(vm.heap.cage_base(), p) };
        }
    }
    if val.is_null() {
        return "null".into();
    }
    if val.is_undefined() {
        return "undefined".into();
    }
    if val.is_object() {
        let saved = vm.push_root(val);
        let res = json_stringify(vm, val);
        let v_live = vm.root_at(saved);
        vm.pop_roots(saved);
        if let Ok(s) = res {
            if let Some(p) = s.as_ptr() {
                if s.is_string() {
                    return unsafe { heap_string_to_rust(vm.heap.cage_base(), p) };
                }
            }
        }
        return vm.format_value(v_live);
    }
    vm.format_value(val)
}

fn make_console_cb(state: Rc<RefCell<CallHostState>>, level: &'static str) -> CapCallback {
    Box::new(move |vm: &mut Vm, _slot: CapSlot, args: &[JsValue]| {
        let saved = vm.roots.handles.len();
        for &a in args {
            vm.push_root(a);
        }
        let mut msg = String::new();
        for i in 0..args.len() {
            if i > 0 {
                msg.push(' ');
            }
            let v = vm.root_at(saved + i);
            msg.push_str(&format_console_arg(vm, v));
        }
        vm.pop_roots(saved);
        state.borrow_mut().record_console(level, &msg);
        Ok(JsValue::UNDEFINED)
    })
}

fn make_get_random_values_cb(state: Rc<RefCell<CallHostState>>) -> CapCallback {
    Box::new(move |vm: &mut Vm, _slot: CapSlot, args: &[JsValue]| {
        let target = args.first().copied().unwrap_or(JsValue::UNDEFINED);
        let Some(ptr) = target.as_ptr() else {
            return Err(vm.make_type_error("crypto.getRandomValues requires a TypedArray"));
        };
        let raw = vm.heap.ptr_to_raw(ptr);
        let hdr = unsafe { *(raw as *const CellHeader) };
        if hdr.kind() != Some(CellKind::TypedArray) {
            return Err(vm.make_type_error("crypto.getRandomValues requires a TypedArray"));
        }
        let (byte_offset, byte_len, ab_ptr) = unsafe {
            let ta = &*(raw as *const TypedArrayCell);
            (ta.byte_offset as usize, ta.byte_len as usize, ta.buffer)
        };
        if ab_ptr.is_null() {
            return Err(vm.make_type_error("crypto.getRandomValues buffer is detached"));
        }
        let (data_ptr, ab_len) = unsafe {
            let ab = &*(vm.heap.ptr_to_raw(ab_ptr) as *const ArrayBufferCell);
            (ab.data_ptr, ab.header.extra as usize)
        };
        if data_ptr.is_null() || byte_offset.saturating_add(byte_len) > ab_len {
            return Err(vm.make_type_error("crypto.getRandomValues buffer is detached"));
        }
        let slice = if byte_len == 0 {
            &mut []
        } else {
            unsafe { std::slice::from_raw_parts_mut(data_ptr.add(byte_offset), byte_len) }
        };
        let st = state.borrow();
        if let Err(err) = st.crypto.lock().unwrap().fill(slice) {
            return Err(vm.make_range_error(&err));
        }
        if byte_len > 0 {
            st.entropy_draws.fetch_add(1, Ordering::Relaxed);
        }
        Ok(target)
    })
}

fn make_random_uuid_cb(state: Rc<RefCell<CallHostState>>) -> CapCallback {
    Box::new(move |vm: &mut Vm, _slot: CapSlot, _args: &[JsValue]| {
        let mut bytes = [0u8; 16];
        {
            let st = state.borrow();
            if let Err(err) = st.crypto.lock().unwrap().fill(&mut bytes) {
                return Err(vm.make_range_error(&err));
            }
            st.entropy_draws.fetch_add(1, Ordering::Relaxed);
        }
        let uuid = crypto::format_uuid(bytes);
        ibex_seam::intern_host_string(vm, &uuid).map_err(|_| vm.make_range_error("out of memory"))
    })
}

fn make_subtle_digest_cb() -> CapCallback {
    Box::new(move |vm: &mut Vm, _slot: CapSlot, args: &[JsValue]| {
        let alg_val = args.first().copied().unwrap_or(JsValue::UNDEFINED);
        let data_val = args.get(1).copied().unwrap_or(JsValue::UNDEFINED);
        let saved = vm.push_root(alg_val);
        vm.push_root(data_val);
        let alg_str = if alg_val.is_string() {
            unsafe { heap_string_to_rust(vm.heap.cage_base(), alg_val.as_ptr().unwrap()) }
        } else if alg_val.is_object() {
            let name_atom = vm.roots.atoms.intern("name");
            let v = get_prop_by_atom(vm, vm.root_at(saved), name_atom);
            if v.is_string() {
                unsafe { heap_string_to_rust(vm.heap.cage_base(), v.as_ptr().unwrap()) }
            } else {
                String::new()
            }
        } else {
            String::new()
        };
        let sha = match alg_str.to_ascii_uppercase().as_str() {
            "SHA-256" => Sha::Sha256,
            "SHA-384" => Sha::Sha384,
            "SHA-512" => Sha::Sha512,
            other => {
                vm.pop_roots(saved);
                return Err(vm.make_type_error(&format!("unsupported digest algorithm: {other}")));
            }
        };
        let data_live = vm.root_at(saved + 1);
        let Some(input) = ibex_seam::views::as_bytes(vm, data_live) else {
            vm.pop_roots(saved);
            return Err(vm.make_type_error("crypto.subtle.digest requires an ArrayBuffer or view"));
        };
        let digest = crypto::digest(sha, input).into_boxed_slice();
        vm.pop_roots(saved);

        let ab_ptr = alloc_array_buffer_from_box(vm, digest)
            .map_err(|_| vm.make_range_error("out of memory"))?;
        let r_ab = vm.push_root(JsValue::from_object(ab_ptr));
        let p_ptr = alloc_promise(vm).map_err(|_| {
            vm.pop_roots(r_ab);
            vm.make_range_error("out of memory")
        })?;
        let ab_live = vm.root_at(r_ab);
        vm.pop_roots(r_ab);
        let r_p = vm.push_root(JsValue::from_object(p_ptr));
        let _ = settle_promise(vm, p_ptr, PROMISE_FULFILLED, ab_live);
        let p_live = vm.root_at(r_p);
        vm.pop_roots(r_p);
        Ok(p_live)
    })
}

/// Build the 7 per-turn `(CapSlot, CapCallback)` pairs bound onto a template-reset `Vm`.
pub(crate) fn build_prelude_callbacks(
    state: Rc<RefCell<CallHostState>>,
    slots: &[CapSlot],
) -> Vec<(CapSlot, CapCallback)> {
    debug_assert_eq!(slots.len(), PRELUDE_CAP_COUNT);
    vec![
        (slots[0], make_console_cb(state.clone(), "log")),
        (slots[1], make_console_cb(state.clone(), "info")),
        (slots[2], make_console_cb(state.clone(), "warn")),
        (slots[3], make_console_cb(state.clone(), "error")),
        (slots[4], make_get_random_values_cb(state.clone())),
        (slots[5], make_random_uuid_cb(state)),
        (slots[6], make_subtle_digest_cb()),
    ]
}

/// Install `globalThis.console` and `globalThis.crypto` on `vm` backed by either:
/// - `state == None`: placeholder prelude `HostCap` slots (for `RealmTemplate` capture — any
///   invocation during top-level module init trips `prelude_cap_invoked` and disqualifies caching), or
/// - `state == Some(s)`: live per-turn `HostCap` callbacks (for fresh `.ibc` evaluation fallback).
pub(crate) fn install_prelude_globals(
    vm: &mut Vm,
    state: Option<Rc<RefCell<CallHostState>>>,
) -> Result<Vec<CapSlot>, VmError> {
    let names = [
        "log",
        "info",
        "warn",
        "error",
        "getRandomValues",
        "randomUUID",
        "digest",
    ];
    let saved = vm.roots.handles.len();
    let mut slots = Vec::with_capacity(PRELUDE_CAP_COUNT);

    if let Some(st) = state {
        let cbs: [CapCallback; PRELUDE_CAP_COUNT] = [
            make_console_cb(st.clone(), "log"),
            make_console_cb(st.clone(), "info"),
            make_console_cb(st.clone(), "warn"),
            make_console_cb(st.clone(), "error"),
            make_get_random_values_cb(st.clone()),
            make_random_uuid_cb(st),
            make_subtle_digest_cb(),
        ];
        for (name, cb) in names.iter().zip(cbs) {
            let (val, slot) = vm.mint_host_cap(name, cb)?;
            vm.push_root(val);
            slots.push(slot);
        }
    } else {
        for name in names {
            let (val, slot) = vm.mint_prelude_cap(name)?;
            vm.push_root(val);
            slots.push(slot);
        }
    }

    let obj_proto = vm.roots.intrinsics.object_proto;
    let console_ptr =
        alloc_object_with_proto(vm, obj_proto, 4).map_err(|_| VmError::OutOfMemory)?;
    let r_console = vm.push_root(JsValue::from_object(console_ptr));
    for (idx, method) in ["log", "info", "warn", "error"].iter().enumerate() {
        let atom = vm.roots.atoms.intern(method);
        let c_ptr = vm.root_at(r_console).as_ptr().unwrap();
        let fn_val = vm.root_at(saved + idx);
        put_own_prop_unchecked(vm, c_ptr, atom, fn_val).map_err(|_| VmError::OutOfMemory)?;
    }

    let subtle_ptr = alloc_object_with_proto(vm, vm.roots.intrinsics.object_proto, 2)
        .map_err(|_| VmError::OutOfMemory)?;
    let r_subtle = vm.push_root(JsValue::from_object(subtle_ptr));
    let digest_atom = vm.roots.atoms.intern("digest");
    let s_ptr = vm.root_at(r_subtle).as_ptr().unwrap();
    let digest_fn = vm.root_at(saved + 6);
    put_own_prop_unchecked(vm, s_ptr, digest_atom, digest_fn).map_err(|_| VmError::OutOfMemory)?;

    let crypto_ptr = alloc_object_with_proto(vm, vm.roots.intrinsics.object_proto, 4)
        .map_err(|_| VmError::OutOfMemory)?;
    let r_crypto = vm.push_root(JsValue::from_object(crypto_ptr));
    let grv_atom = vm.roots.atoms.intern("getRandomValues");
    let cr_ptr = vm.root_at(r_crypto).as_ptr().unwrap();
    put_own_prop_unchecked(vm, cr_ptr, grv_atom, vm.root_at(saved + 4))
        .map_err(|_| VmError::OutOfMemory)?;
    let uuid_atom = vm.roots.atoms.intern("randomUUID");
    let cr_ptr = vm.root_at(r_crypto).as_ptr().unwrap();
    put_own_prop_unchecked(vm, cr_ptr, uuid_atom, vm.root_at(saved + 5))
        .map_err(|_| VmError::OutOfMemory)?;
    let subtle_atom = vm.roots.atoms.intern("subtle");
    let cr_ptr = vm.root_at(r_crypto).as_ptr().unwrap();
    put_own_prop_unchecked(vm, cr_ptr, subtle_atom, vm.root_at(r_subtle))
        .map_err(|_| VmError::OutOfMemory)?;

    let console_val = vm.root_at(r_console);
    let crypto_val = vm.root_at(r_crypto);
    vm.set_global("console", console_val)?;
    vm.set_global("crypto", crypto_val)?;
    vm.pop_roots(saved);
    Ok(slots)
}
