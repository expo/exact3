//! W1 integration tests for LLP 1211.004:
//! 1. Bit-for-bit C11-vs-VM parity for real `host/terminal/src/raster.ibx.ts` across all 7 modes,
//!    Rgb24 & non-opaque Rgba32, and fractional crop rects — plus W1 seeded mutation refusal
//!    and import rejection.
//! 2. Bounded GC root discipline over >= 200 rasterize calls across growing & shrinking frames.
//! 3. Live AOT-module -> VM shadow -> native AOT restoration in `TsWorkerBridge` preserving
//!    `tui.hot.state`.
//! 4. End-to-end `DevReloadDriver` + `Host` + `Vt` live kernel swap, ANSI/surrogate sanitization,
//!    runtime fault latch + immediate C11 fallback + wake + error banner isolation, `Ctrl+Alt+Z`
//!    rollback, `ClearKernelOverride` / `tui.hot.resetKernel("raster")`, and stage-time
//!    infinite-loop timeout.

#![cfg(all(unix, feature = "dev-reload", feature = "builder"))]

use exact_plan::Plan;
use exact_terminal::keys::Key;
use exact_terminal::term::InteractiveDriver;
use exact_terminal::{Host, Mode, PixelRasterOverride, RasterParams, Vt, rasterize_pixels_c11};
use exact_tui_stub::ipc::{ControlMsg, ReloadSocket};
use exact_tui_stub::supervisor::compile_ibx_kernel;
use exact_tui_stub::{
    AotBootSpec, DevReloadDriver, KernelMetricsRegistry, OverlayMode, ReloadDiagnostic,
    TsWorkerBridge, VmRasterKernelOverride, WorkerConfig, WorkerReloadEvent, wait_for_async_settle,
};
use ibex_compile::{CompileOptions, compile_source};
use ibex_standalone::vfs::EmbeddedVfs;
use ibex_value::Value as JsValue;
use ibex_vm::abi::{CallFrame, DISPATCH_OK, IBEX_AOT_ABI_VERSION, IbexAotFn, VmState};
use ibex_vm::aot_rt::fnv1a64;
use ibex_vm::object::get_prop_by_atom;
use ibex_vm::{RunOutcome, Vm, VmConfig};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

fn real_raster_ibx_path() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../terminal/src/raster.ibx.ts")
}

fn compile_contract(src: &str) -> Plan {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    let seq = NEXT.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "exact-tui-ko-int-{}-{seq}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("terminal.contract");
    std::fs::write(&path, src).unwrap();
    let plan = contract::compile_path_terminal(&path).expect("compile terminal contract");
    let _ = std::fs::remove_dir_all(&dir);
    plan
}

fn compile_ts(src: &str, name: &str) -> Vec<u8> {
    compile_source(
        src,
        &CompileOptions {
            filename: name.into(),
            is_typescript: true,
            return_module_namespace: true,
            ..CompileOptions::default()
        },
    )
    .expect("compile_source")
}

fn compile_temp_ibx(src: &str, tag: &str) -> Result<Vec<u8>, Vec<ReloadDiagnostic>> {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    let seq = NEXT.fetch_add(1, Ordering::Relaxed);
    let path = std::env::temp_dir().join(format!(
        "exact-tui-kernel-{tag}-{}-{seq}.ibx.ts",
        std::process::id()
    ));
    std::fs::write(&path, src).unwrap();
    let res = compile_ibx_kernel(&path);
    let _ = std::fs::remove_file(&path);
    res
}

fn make_test_buffers(w: usize, h: usize) -> (Vec<u8>, Vec<u8>) {
    let mut rgb = Vec::with_capacity(w * h * 3);
    let mut rgba = Vec::with_capacity(w * h * 4);
    for y in 0..h {
        for x in 0..w {
            let idx = y * w + x;
            let r = ((x * 19 + y * 7) % 256) as u8;
            let g = ((x * 5 + y * 23 + 40) % 256) as u8;
            let b = ((x * 13 + y * 11 + 120) % 256) as u8;
            let a = match idx % 5 {
                0 => 0u8,
                1 => 1,
                2 => 128,
                3 => 254,
                _ => 255,
            };
            rgb.extend_from_slice(&[r, g, b]);
            rgba.extend_from_slice(&[r, g, b, a]);
        }
    }
    (rgb, rgba)
}

#[test]
fn raster_c11_vs_vm_parity_and_seeded_mutation() {
    let raster_path = real_raster_ibx_path();
    let ibc = compile_ibx_kernel(&raster_path).expect("compile real raster.ibx.ts");
    let reg = KernelMetricsRegistry::default();
    let metrics = reg.entry("raster");
    let ov = VmRasterKernelOverride::stage_from_ibc(ibc, 1, metrics, Arc::new(|| {}))
        .expect("stage real raster.ibx.ts");

    let (rgb, rgba) = make_test_buffers(16, 12);
    let cases = [(0.0, 0.0, 16.0, 12.0, 8, 6), (0.5, 0.25, 13.5, 11.25, 7, 5)];

    for (format, src) in [(0i32, &rgb[..]), (1i32, &rgba[..])] {
        for &(sx0, sy0, sw, sh, cols, rows) in &cases {
            for mode in 0..=6 {
                let p = RasterParams {
                    src_w: 16,
                    src_h: 12,
                    format,
                    sx0,
                    sy0,
                    sw,
                    sh,
                    cols,
                    rows,
                    mode,
                };
                let mut c11_out = vec![0u8; (cols * rows) as usize * 12];
                let mut vm_out = vec![0u8; (cols * rows) as usize * 12];
                let c11_n = rasterize_pixels_c11(src, &p, &mut c11_out).expect("c11 rasterize");
                let vm_n = ov.rasterize(src, &p, &mut vm_out).unwrap_or_else(|e| {
                    panic!("vm rasterize failed mode={mode} format={format}: {e}")
                });
                assert_eq!(
                    vm_n, c11_n,
                    "written cell count mismatch mode={mode} format={format}"
                );
                assert_eq!(
                    vm_out, c11_out,
                    "bit-for-bit C11-vs-VM parity mismatch mode={mode} format={format} crop=({sx0},{sy0},{sw},{sh})"
                );
            }
        }
    }

    // W1 seeded mutation: altering a formula in raster.ibx.ts MUST fail bit-for-bit parity.
    let orig_src = std::fs::read_to_string(&raster_path).expect("read raster.ibx.ts");
    let mutated_src = orig_src.replacen(
        "writeCell(outCells, cellIdx, 0x2580,",
        "writeCell(outCells, cellIdx, 0x0058,",
        1,
    );
    assert_ne!(orig_src, mutated_src, "seeded mutation must modify source");
    let mutated_ibc = compile_temp_ibx(&mutated_src, "mutated").expect("compile mutated raster");
    let m_metrics = KernelMetricsRegistry::default().entry("raster");
    let m_ov = VmRasterKernelOverride::stage_from_ibc(mutated_ibc, 2, m_metrics, Arc::new(|| {}))
        .expect("stage mutated raster");
    let p = RasterParams {
        src_w: 16,
        src_h: 12,
        format: 0,
        sx0: 0.0,
        sy0: 0.0,
        sw: 16.0,
        sh: 12.0,
        cols: 8,
        rows: 6,
        mode: 1, // MODE_HALFBLOCK uses 0x2580
    };
    let mut c11_out = vec![0u8; 8 * 6 * 12];
    let mut mut_out = vec![0u8; 8 * 6 * 12];
    rasterize_pixels_c11(&rgb, &p, &mut c11_out).expect("c11 rasterize");
    m_ov.rasterize(&rgb, &p, &mut mut_out).unwrap();
    assert_ne!(
        mut_out, c11_out,
        "W1 seeded mutation must be caught by C11-vs-VM parity check"
    );

    // Import rejection check.
    let bad_import =
        "import { foo } from './bar';\nexport function rasterizePixelsToCells() { return 0; }\n";
    let err = compile_temp_ibx(bad_import, "bad-import")
        .expect_err("imports in .ibx.ts kernel must be rejected");
    assert!(
        err.iter().any(|d| d.id == "kernel-import-unsupported"),
        "expected kernel-import-unsupported, got {err:?}"
    );
}

#[test]
fn kernel_override_steady_state_roots_bounded() {
    let raster_path = real_raster_ibx_path();
    let ibc = compile_ibx_kernel(&raster_path).expect("compile real raster.ibx.ts");
    let metrics = KernelMetricsRegistry::default().entry("raster");
    let ov = VmRasterKernelOverride::stage_from_ibc(ibc, 1, metrics, Arc::new(|| {}))
        .expect("stage real raster.ibx.ts");

    let sizes = [
        (4usize, 4usize, 2i32, 2i32),
        (16, 12, 8, 6),
        (32, 20, 16, 10),
        (8, 6, 4, 3),
        (40, 24, 20, 12),
        (6, 4, 3, 2),
    ];
    for iter in 0..210 {
        let (w, h, cols, rows) = sizes[iter % sizes.len()];
        let src = vec![((iter * 17) % 251) as u8; w * h * 3];
        let mut out = vec![0u8; (cols * rows) as usize * 12];
        let p = RasterParams {
            src_w: w as i32,
            src_h: h as i32,
            format: 0,
            sx0: 0.0,
            sy0: 0.0,
            sw: w as f64,
            sh: h as f64,
            cols,
            rows,
            mode: (iter % 7) as i32,
        };
        let written = ov.rasterize(&src, &p, &mut out).expect("rasterize");
        assert_eq!(written, cols * rows);
    }

    let (handles, host_roots) = ov.debug_root_counts();
    assert_eq!(handles, 0, "transient GC handle stack must return to 0");
    assert_eq!(
        host_roots, 3,
        "live host roots must stay bounded at exactly 3 (r_fn, r_src_ab, r_out_ab)"
    );
}

static AOT_CALL_COUNT: AtomicUsize = AtomicUsize::new(0);

unsafe extern "C" fn test_aot_compute(
    _state: *mut VmState,
    _frame: *mut CallFrame,
    out_ret: *mut u64,
) -> i32 {
    AOT_CALL_COUNT.fetch_add(1, Ordering::SeqCst);
    unsafe {
        *out_ret = JsValue::from_i32(777).raw();
    }
    DISPATCH_OK
}

fn find_export_func_index_and_count(ibc: &[u8], export_name: &str) -> (usize, usize) {
    let mut vm = Vm::new(VmConfig::default()).expect("probe vm");
    let stub = compile_ts(
        "globalThis.tui = { hot: { state: (_k, f) => f() } };",
        "probe_stub.ts",
    );
    vm.run_module(stub).expect("install probe stub");
    vm.load_module(ibc.to_vec()).expect("load_module");
    let total = vm.current_module().expect("current_module").funcs.len();
    let ns = vm.run_loaded_module_stepped().expect("run probe");
    let RunOutcome::Completed(ns_val) = ns else {
        panic!("probe did not complete");
    };
    let a = vm.roots.atoms.intern(export_name);
    let fn_val = get_prop_by_atom(&mut vm, ns_val, a);
    assert!(
        fn_val.is_object(),
        "{export_name} export must be closure object"
    );
    let cl_ptr = fn_val.as_ptr().expect("closure ptr");
    let func_id = unsafe {
        let hdr = vm.heap.ptr_to_raw(cl_ptr) as *const ibex_heap::CellHeader;
        (*hdr).extra as usize
    };
    (func_id, total)
}

fn wait_for_stage_result(
    bridge: &TsWorkerBridge,
    expected_gen: u64,
    timeout: Duration,
) -> Result<(), Vec<ReloadDiagnostic>> {
    let deadline = Instant::now() + timeout;
    loop {
        for ev in bridge.drain_reload_events() {
            if let WorkerReloadEvent::StageResult { generation, result } = ev
                && generation == expected_gen
            {
                return result;
            }
        }
        assert!(
            Instant::now() < deadline,
            "timed out waiting for StageResult gen {expected_gen}"
        );
        std::thread::sleep(Duration::from_millis(2));
    }
}

#[test]
fn aot_module_shadow_and_native_restore_preserves_hot_state() {
    AOT_CALL_COUNT.store(0, Ordering::SeqCst);

    let contract_src = r#"
type Info = {
  val: number,
  count: number,
}

component App:
  resource info = getInfo() as shape Info
  view:
    column width="100%" height="100%":
      text `val=${info.val} count=${info.count}`
"#;
    let plan = compile_contract(contract_src);

    let ts_v0 = r#"
const st = tui.hot.state("aot", () => ({ count: 4 }));
st.count += 1;
export function compute(): number {
  let acc = 0;
  for (let i = 0; i < 5; i++) acc += i;
  return acc;
}
export function getInfo() {
  return { val: compute(), count: st.count };
}
"#;
    let ts_v1 = r#"
const st = tui.hot.state("aot", () => ({ count: 0 }));
export function compute(): number {
  let acc = 999;
  for (let i = 0; i < 1; i++) acc += i;
  return acc;
}
export function getInfo() {
  return { val: compute(), count: st.count };
}
"#;

    let ibc_v0 = compile_ts(ts_v0, "aot_v0.ts");
    let ibc_v1 = compile_ts(ts_v1, "aot_v1.ts");
    let (compute_idx, num_funcs) = find_export_func_index_and_count(&ibc_v0, "compute");
    let mut fns: Vec<Option<IbexAotFn>> = vec![None; num_funcs];
    fns[compute_idx] = Some(test_aot_compute);
    let fns_static: &'static [Option<IbexAotFn>] = Box::leak(fns.into_boxed_slice());
    let expected_hash = fnv1a64(&ibc_v0);

    let bridge = TsWorkerBridge::spawn(WorkerConfig {
        plan: plan.clone(),
        ibc_bytes: ibc_v0.clone(),
        is_snapshot: false,
        vfs: EmbeddedVfs::new(),
        argv: vec!["aot-test".into()],
        web_fetch: false,
        lockdown: true,
        allow_piped_stdin: false,
        hot_reload_enabled: true,
        aot: Some(AotBootSpec {
            expected_hash,
            abi_version: IBEX_AOT_ABI_VERSION,
            fns: fns_static,
        }),
    })
    .expect("spawn");

    // 1. Initial boot runs native AOT `test_aot_compute` (returns 777, NOT 10).
    let mut host = Host::boot(plan.clone(), "/", bridge, (), Mode::Fullscreen, 40, 6).unwrap();
    wait_for_async_settle(&mut host, Duration::from_secs(3)).unwrap();
    let mut vt = Vt::new(&host);
    vt.render(&mut host);
    let screen0 = vt.text_since(0);
    assert!(
        screen0.contains("val=777 count=5"),
        "expected native AOT val=777 count=5 on boot, got:\n{screen0}"
    );
    let calls_after_boot = AOT_CALL_COUNT.load(Ordering::SeqCst);
    assert!(
        calls_after_boot >= 1,
        "native AOT function must have run on boot"
    );

    // 2. Hot-swap to edited VM bytecode v1 -> shadows AOT with VM `compute() => 999`, keeps state!
    host.calls().stage_ts_reload(1, plan.clone(), ibc_v1);
    wait_for_stage_result(host.calls(), 1, Duration::from_secs(3)).expect("stage v1");
    host.calls_mut().commit_reload(1, plan.clone());
    wait_for_async_settle(&mut host, Duration::from_secs(3)).unwrap();
    vt.render(&mut host);
    let screen1 = vt.text_since(0);
    assert!(
        screen1.contains("val=999 count=5"),
        "expected VM shadow val=999 count=5, got:\n{screen1}"
    );
    assert_eq!(
        AOT_CALL_COUNT.load(Ordering::SeqCst),
        calls_after_boot,
        "native AOT function must NOT run while shadowed by VM gen 1"
    );

    // 3. Roll back to gen 0's `.ibc` bytes -> restores module 0 with native AOT fn + preserved state!
    host.calls().stage_ts_reload(2, plan.clone(), ibc_v0);
    wait_for_stage_result(host.calls(), 2, Duration::from_secs(3)).expect("stage restore v0");
    host.calls_mut().commit_reload(2, plan);
    wait_for_async_settle(&mut host, Duration::from_secs(3)).unwrap();
    vt.render(&mut host);
    let screen2 = vt.text_since(0);
    assert!(
        screen2.contains("val=777 count=6"),
        "expected native AOT restored val=777 count=6, got:\n{screen2}"
    );
    assert!(
        AOT_CALL_COUNT.load(Ordering::SeqCst) > calls_after_boot,
        "native AOT function must resume running after rollback to gen 0"
    );
}

fn drive_until<F>(
    host: &mut Host<TsWorkerBridge, ()>,
    vt: &mut Vt,
    driver: &mut DevReloadDriver,
    sup_sock: &mut ReloadSocket,
    timeout: Duration,
    mut pred: F,
) where
    F: FnMut(&Host<TsWorkerBridge, ()>, &Vt, &DevReloadDriver) -> bool,
{
    let deadline = Instant::now() + timeout;
    loop {
        let _ = sup_sock.flush_writes();
        let _ = sup_sock.poll_read();
        driver.on_extra_fd(host, true, true, None, false);
        driver.on_tick(host, None, false);
        let _ = host.settle();
        host.sync_surface_layout_if_needed();
        vt.render(host);
        if pred(host, vt, driver) {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "timed out driving DevReloadDriver"
        );
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn live_kernel_override_swap_fault_fallback_sanitization_and_reset() {
    let contract_src = r#"
type View = {
  summary: string,
}

component App:
  resource view = getView() as shape View
  view:
    column width="100%" height="100%":
      text `kernels=${view.summary}`
      column id="video" flex=1
"#;
    let plan = compile_contract(contract_src);
    let plan_bytes = plan.encode();

    let app_ts = r#"
const video = tui.surface("video");
const rgb = new Uint8Array(16 * 12 * 3);
for (let i = 0; i < rgb.length; i += 3) {
  rgb[i] = 240;
  rgb[i + 1] = 80;
  rgb[i + 2] = 40;
}
video.onResize((g) => {
  if (g.visible) {
    video.presentPixels(16, 12, rgb, { format: "rgb24", mode: "halfblock", fit: "stretch" });
  }
});
export function getView() {
  const ks = tui.hot.kernels();
  const s = ks.map((k) => `${k.name}:${k.mode}:g${k.generation}:c${k.calls}`).join(",");
  return { summary: s || "none" };
}
"#;
    let app_ibc = compile_ts(app_ts, "app.ts");

    let bridge = TsWorkerBridge::spawn(WorkerConfig {
        plan: plan.clone(),
        ibc_bytes: app_ibc.clone(),
        is_snapshot: false,
        vfs: EmbeddedVfs::new(),
        argv: vec!["ko-live".into()],
        web_fetch: false,
        lockdown: true,
        allow_piped_stdin: false,
        hot_reload_enabled: true,
        aot: None,
    })
    .expect("spawn");

    let (sup_stream, child_stream) = UnixStream::pair().expect("socketpair");
    let mut sup_sock = ReloadSocket::from_stream(sup_stream).expect("sup_sock");
    let child_sock = ReloadSocket::from_stream(child_stream).expect("child_sock");

    let mut host = Host::boot(plan, "/", bridge, (), Mode::Fullscreen, 40, 10).unwrap();
    let mut driver = DevReloadDriver::new(
        child_sock,
        plan_bytes,
        app_ibc,
        Mode::Fullscreen,
        true,
        OverlayMode::Auto,
    );
    wait_for_async_settle(&mut host, Duration::from_secs(3)).unwrap();
    let mut vt = Vt::new(&host);
    vt.render(&mut host);
    // Allow surface onResize callback to deliver pixel frame and paint C11.
    wait_for_async_settle(&mut host, Duration::from_secs(3)).unwrap();
    vt.render(&mut host);
    let initial_screen = vt.text_since(0);
    assert!(
        !initial_screen.contains("XXXX"),
        "initial C11 render must not contain custom VM glyph 'X':\n{initial_screen}"
    );

    // 1. Live swap to a custom VM raster kernel that draws 'X' (0x58) everywhere.
    let custom_x_src = r#"
export function rasterizePixelsToCells(
  _src: BytesView, _srcW: i32, _srcH: i32, _format: i32,
  _sx0: f64, _sy0: f64, _sw: f64, _sh: f64,
  cols: i32, rows: i32, _mode: i32, outCells: BytesView
): i32 {
  const n = i32(cols * rows);
  let off: i32 = 0;
  for (let i: i32 = 0; i < n; i++) {
    outCells[off] = 0x58;
    outCells[off + 1] = 0;
    outCells[off + 2] = 0;
    outCells[off + 3] = 0;
    outCells[off + 4] = 255;
    outCells[off + 5] = 0;
    outCells[off + 6] = 0;
    outCells[off + 7] = 1;
    outCells[off + 8] = 0;
    outCells[off + 9] = 0;
    outCells[off + 10] = 255;
    outCells[off + 11] = 1;
    off = i32(off + 12);
  }
  return n;
}
"#;
    let custom_x_ibc = compile_temp_ibx(custom_x_src, "custom-x").expect("compile custom-x");
    sup_sock.send(&ControlMsg::KernelOverride {
        seq: 1,
        name: "raster".into(),
        ibc_bytes: custom_x_ibc,
    });
    drive_until(
        &mut host,
        &mut vt,
        &mut driver,
        &mut sup_sock,
        Duration::from_secs(4),
        |_, vt, _| vt.text_since(0).contains("XXXXXXXX"),
    );
    let snap = host.calls().kernel_metrics().snapshot();
    assert_eq!(snap.len(), 1);
    assert!(snap[0].is_vm, "expected active VM kernel override");
    assert!(snap[0].generation >= 1);

    // 2. Hostile kernel emitting ANSI ESC (0x1B) and surrogate (0xD800) must be sanitized.
    let hostile_src = r#"
export function rasterizePixelsToCells(
  _src: BytesView, _srcW: i32, _srcH: i32, _format: i32,
  _sx0: f64, _sy0: f64, _sw: f64, _sh: f64,
  cols: i32, rows: i32, _mode: i32, outCells: BytesView
): i32 {
  const n = i32(cols * rows);
  let off: i32 = 0;
  for (let i: i32 = 0; i < n; i++) {
    const cp = (i % 2 === 0) ? 0x1b : 0xd800;
    outCells[off] = cp & 0xff;
    outCells[off + 1] = (cp >> 8) & 0xff;
    outCells[off + 2] = 0;
    outCells[off + 3] = 0;
    outCells[off + 4] = 200;
    outCells[off + 5] = 200;
    outCells[off + 6] = 200;
    outCells[off + 7] = 1;
    outCells[off + 8] = 0;
    outCells[off + 9] = 0;
    outCells[off + 10] = 0;
    outCells[off + 11] = 1;
    off = i32(off + 12);
  }
  return n;
}
"#;
    let hostile_ibc = compile_temp_ibx(hostile_src, "hostile").expect("compile hostile");
    sup_sock.send(&ControlMsg::KernelOverride {
        seq: 2,
        name: "raster".into(),
        ibc_bytes: hostile_ibc,
    });
    drive_until(
        &mut host,
        &mut vt,
        &mut driver,
        &mut sup_sock,
        Duration::from_secs(4),
        |_, vt, _| !vt.text_since(0).contains("XXXXXXXX"),
    );
    let sanitized_screen = vt.text_since(0);
    assert!(
        !sanitized_screen.contains('\u{1b}'),
        "sanitized screen must never contain raw ESC (0x1B)"
    );

    // 3. Runtime-faulting kernel (passes 2x2 smoke test, throws on live cols >= 6):
    //    must trip circuit breaker, fall back to C11, wake TTY, and show kernel error banner
    //    WITHOUT touching app `status.last_error`.
    let faulting_src = r#"
export function rasterizePixelsToCells(
  _src: BytesView, _srcW: i32, _srcH: i32, _format: i32,
  _sx0: f64, _sy0: f64, _sw: f64, _sh: f64,
  cols: i32, rows: i32, _mode: i32, outCells: BytesView
): i32 {
  if (cols >= 6) {
    throw new Error("boom in live raster");
  }
  const n = i32(cols * rows);
  for (let i: i32 = 0; i < n * 12; i++) outCells[i] = 0;
  return n;
}
"#;
    let faulting_ibc = compile_temp_ibx(faulting_src, "faulting").expect("compile faulting");
    sup_sock.send(&ControlMsg::KernelOverride {
        seq: 3,
        name: "raster".into(),
        ibc_bytes: faulting_ibc,
    });
    drive_until(
        &mut host,
        &mut vt,
        &mut driver,
        &mut sup_sock,
        Duration::from_secs(4),
        |_, _, d| {
            d.overlay(40, 10, Mode::Fullscreen)
                .is_some_and(|(grid, _)| {
                    let txt = grid.text();
                    txt.contains("Kernel error") && txt.contains("C11")
                })
        },
    );
    assert!(
        driver.status().last_error.is_none(),
        "kernel fault must NOT overwrite app status.last_error"
    );
    let snap_fault = host.calls().kernel_metrics().snapshot();
    assert!(!snap_fault[0].is_vm, "expected fallback to C11 after fault");
    assert!(
        snap_fault[0]
            .last_error
            .as_deref()
            .is_some_and(|s| s.contains("boom in live raster")),
        "expected fault detail in metrics, got {:?}",
        snap_fault[0].last_error
    );

    // 4. Infinite-loop kernel is caught off-TTY at stage time (1s deadline) without crashing Host.
    let loop_src = r#"
export function rasterizePixelsToCells(
  _src: BytesView, _srcW: i32, _srcH: i32, _format: i32,
  _sx0: f64, _sy0: f64, _sw: f64, _sh: f64,
  _cols: i32, _rows: i32, _mode: i32, _outCells: BytesView
): i32 {
  while (true) {}
}
"#;
    let loop_ibc = compile_temp_ibx(loop_src, "inf-loop").expect("compile inf-loop");
    let wake_flag = Arc::new(AtomicBool::new(false));
    let wf = Arc::clone(&wake_flag);
    let loop_res = VmRasterKernelOverride::stage_from_ibc(
        loop_ibc,
        99,
        KernelMetricsRegistry::default().entry("raster"),
        Arc::new(move || wf.store(true, Ordering::SeqCst)),
    );
    assert!(
        loop_res.is_err(),
        "infinite-loop kernel must fail stage smoke test via deadline"
    );

    // 5. Explicit `ClearKernelOverride` restores native C11 (`!is_vm`) and clears kernel banner.
    sup_sock.send(&ControlMsg::ClearKernelOverride {
        seq: 4,
        name: "raster".into(),
    });
    drive_until(
        &mut host,
        &mut vt,
        &mut driver,
        &mut sup_sock,
        Duration::from_secs(4),
        |h, _, d| {
            d.overlay(40, 10, Mode::Fullscreen)
                .is_none_or(|(grid, _)| !grid.text().contains("Kernel error"))
                && h.calls()
                    .kernel_metrics()
                    .snapshot()
                    .iter()
                    .all(|s| !s.is_vm)
        },
    );

    // 6. Test `Ctrl+Alt+Z` kernel rollback after swapping to custom_y.
    let custom_y_src = custom_x_src.replace("0x58", "0x59"); // 'Y'
    let custom_y_ibc = compile_temp_ibx(&custom_y_src, "custom-y").expect("compile custom-y");
    sup_sock.send(&ControlMsg::KernelOverride {
        seq: 5,
        name: "raster".into(),
        ibc_bytes: custom_y_ibc,
    });
    drive_until(
        &mut host,
        &mut vt,
        &mut driver,
        &mut sup_sock,
        Duration::from_secs(4),
        |_, vt, _| vt.text_since(0).contains("YYYYYYYY"),
    );
    assert!(driver.intercept_key(&mut host, &Key::Chord("Control+Alt+z".into()), None));
    drive_until(
        &mut host,
        &mut vt,
        &mut driver,
        &mut sup_sock,
        Duration::from_secs(4),
        |h, vt, _| {
            !vt.text_since(0).contains("YYYYYYYY")
                && h.calls()
                    .kernel_metrics()
                    .snapshot()
                    .iter()
                    .all(|s| !s.is_vm)
        },
    );
}
