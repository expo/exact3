//! W1 headless `vt100` integration tests for Slice 2 of LLP 1211.003:
//! In-VM `ibex3` TypeScript hot swap, `tui.hot.{state, migrate, onCommit, dispose, status}`,
//! staging guard (`process.exit`, throw, missing export, staging timer cleanup),
//! in-flight async Promise survival, structural vs async failure classification, and
//! release shim isolation.

use exact_plan::Plan;
use exact_terminal::{CallHandler, Host, Mode, Vt};
use exact_tui_stub::{
    ReloadDiagnostic, ReloadPhase, ReloadResult, ReloadStatus, TsWorkerBridge, WorkerConfig,
    WorkerReloadEvent, wait_for_async_settle,
};
use ibex_compile::{CompileOptions, compile_source};
use ibex_standalone::vfs::EmbeddedVfs;
use std::time::{Duration, Instant};

fn compile_contract(src: &str) -> Plan {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    let seq = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "exact-tui-reload-int-{}-{seq}-{}",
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
            return_module_namespace: true,
            ..CompileOptions::default()
        },
    )
    .expect("compile_source")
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
fn in_vm_ts_hot_swap_preserves_state_runs_migrate_on_commit_and_disposes_prev_gen() {
    let contract_v1 = r#"
type ViewData = {
  banner: string,
  count: number,
  extra: string,
  disposed: number,
  committed: number,
}

component App:
  resource data = getData() as shape ViewData
  view:
    column width="100%" height="100%":
      text `banner=${data.banner} count=${data.count} extra=${data.extra} disp=${data.disposed} comm=${data.committed}`
"#;
    let plan_v1 = compile_contract(contract_v1);

    let ts_v1 = r#"
const st = tui.hot.state("app", () => ({
  count: 41,
  extra: "init",
  disposed: 0,
  committed: 0,
  ticks: 0,
}));
st.count += 1; // becomes 42 on boot
const timer = setInterval(() => { st.ticks += 1; }, 20);
tui.hot.dispose(() => {
  clearInterval(timer);
  st.disposed += 1;
});
tui.hot.onCommit(() => {
  st.committed += 1;
});
export function getData() {
  return {
    banner: "V1",
    count: st.count,
    extra: st.extra,
    disposed: st.disposed,
    committed: st.committed,
  };
}
"#;

    let bridge = TsWorkerBridge::spawn(WorkerConfig {
        plan: plan_v1.clone(),
        ibc_bytes: compile_ts(ts_v1, "v1.ts"),
        is_snapshot: false,
        vfs: EmbeddedVfs::new(),
        argv: vec!["reload-test".into()],
        web_fetch: false,
        lockdown: true,
        allow_piped_stdin: false,
        hot_reload_enabled: true,
        aot: None,
    })
    .expect("spawn");

    let mut host = Host::boot(plan_v1.clone(), "/", bridge, (), Mode::Fullscreen, 80, 6).unwrap();
    wait_for_async_settle(&mut host, Duration::from_secs(3)).unwrap();
    let mut vt = Vt::new(&host);
    vt.render(&mut host);
    let s1 = vt.text_since(0);
    assert!(
        s1.contains("banner=V1 count=42 extra=init disp=0 comm=1"),
        "v1 screen:\n{s1}"
    );

    // Stage & commit v2: migrates `extra`, runs `onCommit` only on commit, disposes gen 0!
    let ts_v2 = r#"
const st = tui.hot.state(
  "app",
  () => ({ count: 0, extra: "wrong", disposed: 0, committed: 0, ticks: 0 }),
  (prev) => { prev.extra = "migrated"; return prev; },
);
tui.hot.onCommit(() => {
  st.committed += 10;
});
tui.hot.dispose(() => {
  st.disposed += 100;
});
export function getData() {
  return {
    banner: "V2",
    count: st.count,
    extra: st.extra,
    disposed: st.disposed,
    committed: st.committed,
  };
}
"#;

    host.calls()
        .stage_ts_reload(1, plan_v1.clone(), compile_ts(ts_v2, "v2.ts"));
    wait_for_stage_result(host.calls(), 1, Duration::from_secs(3)).expect("stage v2 ok");
    host.calls_mut().commit_reload(1, plan_v1.clone());
    wait_for_async_settle(&mut host, Duration::from_secs(3)).unwrap();
    vt.render(&mut host);
    let s2 = vt.text_since(0);
    assert!(
        s2.contains("banner=V2 count=42 extra=migrated disp=1 comm=11"),
        "v2 screen:\n{s2}"
    );
}

#[test]
fn staging_guards_abort_throw_process_exit_and_missing_export_without_affecting_live_app() {
    let contract_src = r#"
type Info = {
  label: string,
}

component App:
  resource info = getInfo() as shape Info
  view:
    column width="100%" height="100%":
      text info.label
"#;
    let plan = compile_contract(contract_src);
    let ts_good = r#"
const st = tui.hot.state("s", () => ({ aborted: 0, leakedTicks: 0 }));
export function getInfo() {
  return { label: `LIVE_OK:leaked=${st.leakedTicks}` };
}
"#;

    let bridge = TsWorkerBridge::spawn(WorkerConfig {
        plan: plan.clone(),
        ibc_bytes: compile_ts(ts_good, "good.ts"),
        is_snapshot: false,
        vfs: EmbeddedVfs::new(),
        argv: vec!["guard-test".into()],
        web_fetch: false,
        lockdown: true,
        allow_piped_stdin: false,
        hot_reload_enabled: true,
        aot: None,
    })
    .unwrap();

    let mut host = Host::boot(plan.clone(), "/", bridge, (), Mode::Fullscreen, 60, 6).unwrap();
    wait_for_async_settle(&mut host, Duration::from_secs(3)).unwrap();

    // 1. Top-level throw after registering a staging timer: must fail & cancel staging timer!
    let ts_throw = r#"
const st = tui.hot.state("s", () => ({ aborted: 0, leakedTicks: 0 }));
setInterval(() => { st.leakedTicks += 1; }, 5);
throw new Error("boom in init");
export function getInfo() { return { label: "NEVER" }; }
"#;
    host.calls()
        .stage_ts_reload(1, plan.clone(), compile_ts(ts_throw, "throw.ts"));
    let err1 = wait_for_stage_result(host.calls(), 1, Duration::from_secs(3)).unwrap_err();
    assert!(err1[0].message.contains("boom in init"), "{err1:?}");

    // 2. process.exit(42) during staging: must be refused and NOT quit the live app!
    let ts_exit = r#"
process.exit(42);
export function getInfo() { return { label: "NEVER" }; }
"#;
    host.calls()
        .stage_ts_reload(2, plan.clone(), compile_ts(ts_exit, "exit.ts"));
    let err2 = wait_for_stage_result(host.calls(), 2, Duration::from_secs(3)).unwrap_err();
    assert_eq!(err2[0].id, "ts-staging-exit", "{err2:?}");
    assert!(
        !host.calls().should_quit(),
        "staging process.exit killed app!"
    );

    // 3. Missing required Contract export: must fail before commit!
    let ts_missing = r#"
export function wrongName() { return { label: "NOPE" }; }
"#;
    host.calls()
        .stage_ts_reload(3, plan.clone(), compile_ts(ts_missing, "missing.ts"));
    let err3 = wait_for_stage_result(host.calls(), 3, Duration::from_secs(3)).unwrap_err();
    assert_eq!(err3[0].id, "missing-export", "{err3:?}");

    // Give any leaked timer 40ms to fire (it shouldn't!) and verify live app is untouched.
    std::thread::sleep(Duration::from_millis(40));
    host.calls_mut().commit_reload(0, plan.clone());
    wait_for_async_settle(&mut host, Duration::from_secs(3)).unwrap();
    let screen = host.frame().grid.text();
    assert!(
        screen.contains("LIVE_OK:leaked=0"),
        "live app corrupted or timer leaked:\n{screen}"
    );
}

#[test]
fn structural_wire_encode_failure_is_separated_from_async_rejection_and_apply_promise_resolves() {
    let contract_src = r#"
type Metrics = {
  tokensPerSec: number,
}

component App:
  resource m = metrics() as shape Metrics
  view:
    column width="100%" height="100%":
      text `tps=${m.tokensPerSec}`
"#;
    let plan = compile_contract(contract_src);

    // 1. Ordinary async rejection: must NOT record a Structural failure!
    let ts_async_rej = r#"
const st = tui.hot.state("apply", () => ({ applyOk: false }));
export async function metrics() {
  throw new Error("transient 503");
}
globalThis.__triggerApply = () => tui.hot.apply().then((r) => { st.applyOk = r.ok && r.generation === 7; });
"#;
    let bridge = TsWorkerBridge::spawn(WorkerConfig {
        plan: plan.clone(),
        ibc_bytes: compile_ts(ts_async_rej, "async_rej.ts"),
        is_snapshot: false,
        vfs: EmbeddedVfs::new(),
        argv: vec!["prob-test".into()],
        web_fetch: false,
        lockdown: true,
        allow_piped_stdin: false,
        hot_reload_enabled: true,
        aot: None,
    })
    .unwrap();
    let mut host = Host::boot(plan.clone(), "/", bridge, (), Mode::Fullscreen, 50, 6).unwrap();
    wait_for_async_settle(&mut host, Duration::from_secs(3)).unwrap();
    assert!(
        host.calls().take_structural_failures().is_empty(),
        "ordinary async Promise rejection must not be classified as Structural"
    );

    // 2. Wire-encode mismatch (`tokensPerSec: undefined`): MUST record Structural failure naming field!
    let ts_bad_shape = r#"
export function metrics() {
  return { tokensPerSec: undefined };
}
"#;
    host.calls()
        .stage_ts_reload(1, plan.clone(), compile_ts(ts_bad_shape, "bad_shape.ts"));
    wait_for_stage_result(host.calls(), 1, Duration::from_secs(3)).unwrap();
    host.calls_mut().commit_reload(1, plan.clone());
    wait_for_async_settle(&mut host, Duration::from_secs(3)).unwrap();
    let struct_errs = host.calls().take_structural_failures();
    assert!(
        struct_errs
            .iter()
            .any(|d| d.id == "wire-encode" && d.message.contains(".tokensPerSec")),
        "expected wire-encode structural diagnostic with field path, got: {struct_errs:?}"
    );

    // 3. Verify tui.hot.apply() cross-swap Promise settlement + status updates!
    let ts_apply = r#"
const st = tui.hot.state("res", () => ({ done: "pending" }));
tui.hot.onCommit(() => {
  tui.hot.apply().then((r) => {
    st.done = `ok=${r.ok}:gen=${r.generation}:rb=${r.rolledBack}`;
    tui.invalidate("metrics");
  });
});
export function metrics() {
  return { tokensPerSec: st.done === "ok=true:gen=9:rb=false" ? 99 : 1 };
}
"#;
    host.calls()
        .stage_ts_reload(2, plan.clone(), compile_ts(ts_apply, "apply.ts"));
    wait_for_stage_result(host.calls(), 2, Duration::from_secs(3)).unwrap();
    host.calls_mut().commit_reload(2, plan.clone());

    let deadline = Instant::now() + Duration::from_secs(3);
    let mut got_req = None;
    while Instant::now() < deadline {
        for ev in host.calls().drain_reload_events() {
            if let WorkerReloadEvent::RequestReload { req_id } = ev {
                got_req = Some(req_id);
            }
        }
        if got_req.is_some() {
            break;
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    let req_id = got_req.expect("expected RequestReload event from tui.hot.apply()");
    host.calls().notify_reload_status(ReloadStatus {
        enabled: true,
        generation: 9,
        phase: ReloadPhase::Idle,
        ..ReloadStatus::default()
    });
    host.calls().settle_reload_request(
        req_id,
        ReloadResult {
            ok: true,
            generation: 9,
            rolled_back: false,
            duration_ms: 12,
            ..ReloadResult::default()
        },
    );
    wait_for_async_settle(&mut host, Duration::from_secs(3)).unwrap();
    assert!(
        host.frame().grid.text().contains("tps=99"),
        "apply() promise did not resolve into JS: {}",
        host.frame().grid.text()
    );
}

#[test]
fn release_isolation_inert_tui_hot_shim_when_disabled() {
    let contract_src = r#"
type Info = {
  text: string,
}

component App:
  resource info = getInfo() as shape Info
  view:
    column width="100%" height="100%":
      text info.text
"#;
    let plan = compile_contract(contract_src);
    let ts_src = r#"
const st = tui.hot.state("k", () => ({ v: 7, committed: false, rejected: "" }));
tui.hot.onCommit(() => { st.committed = true; });
tui.hot.apply().catch((e) => {
  st.rejected = String(e.message || e);
  tui.invalidate("getInfo");
});
export function getInfo() {
  return { text: `en=${tui.hot.enabled}:v=${st.v}:c=${st.committed}:rej=${st.rejected}` };
}
"#;
    let bridge = TsWorkerBridge::spawn(WorkerConfig {
        plan: plan.clone(),
        ibc_bytes: compile_ts(ts_src, "rel.ts"),
        is_snapshot: false,
        vfs: EmbeddedVfs::new(),
        argv: vec!["rel-test".into()],
        web_fetch: false,
        lockdown: true,
        allow_piped_stdin: false,
        hot_reload_enabled: false,
        aot: None,
    })
    .unwrap();
    let mut host = Host::boot(plan, "/", bridge, (), Mode::Fullscreen, 80, 6).unwrap();
    wait_for_async_settle(&mut host, Duration::from_secs(3)).unwrap();
    let txt = host.frame().grid.text();
    assert!(
        txt.contains("en=false:v=7:c=true:rej=hot reload disabled in release build"),
        "unexpected release shim output:\n{txt}"
    );
}

#[cfg(all(unix, feature = "dev-reload"))]
#[test]
fn dev_driver_socketpair_coordinated_reload_probation_auto_rollback_and_hotkeys() {
    use exact_terminal::keys::Key;
    use exact_terminal::term::InteractiveDriver;
    use exact_tui_stub::ipc::{ControlMsg, ReloadSocket};
    use exact_tui_stub::{DevReloadDriver, OverlayMode};
    use std::os::unix::net::UnixStream;

    let contract_v1 = r#"
type Info = {
  text: string,
}

component App:
  resource info = getInfo() as shape Info
  view:
    column width="100%" height="100%":
      text "V1_UI:"
      text info.text
"#;
    let contract_v2 = r#"
type Info = {
  text: string,
}

component App:
  resource info = getInfo() as shape Info
  view:
    column width="100%" height="100%":
      text "V2_UI:"
      text info.text
"#;
    let ts_v1 = r#"
const st = tui.hot.state("s", () => ({ n: 10 }));
export function getInfo() {
  return { text: `ts=v1:n=${st.n}` };
}
"#;
    let ts_v2 = r#"
const st = tui.hot.state("s", () => ({ n: 0 }), (prev: any) => ({ n: prev.n + 5 }));
export function getInfo() {
  return { text: `ts=v2:n=${st.n}` };
}
"#;
    let ts_broken_wire = r#"
export function getInfo() {
  return 42 as any;
}
"#;

    let plan_v1 = compile_contract(contract_v1);
    let plan_v1_bytes = plan_v1.encode();
    let plan_v2_bytes = compile_contract(contract_v2).encode();
    let ibc_v1 = compile_ts(ts_v1, "v1.ts");
    let ibc_v2 = compile_ts(ts_v2, "v2.ts");
    let ibc_broken = compile_ts(ts_broken_wire, "broken.ts");

    let (sup_stream, stub_stream) = UnixStream::pair().unwrap();
    let mut sup_sock = ReloadSocket::from_stream(sup_stream).unwrap();
    let stub_sock = ReloadSocket::from_stream(stub_stream).unwrap();

    let bridge = TsWorkerBridge::spawn(WorkerConfig {
        plan: plan_v1.clone(),
        ibc_bytes: ibc_v1.clone(),
        is_snapshot: false,
        vfs: EmbeddedVfs::new(),
        argv: vec!["driver-test".into()],
        web_fetch: false,
        lockdown: true,
        allow_piped_stdin: false,
        hot_reload_enabled: true,
        aot: None,
    })
    .unwrap();
    let mut host = Host::boot(plan_v1, "/", bridge, (), Mode::Fullscreen, 80, 8).unwrap();
    wait_for_async_settle(&mut host, Duration::from_secs(3)).unwrap();

    let mut driver = DevReloadDriver::new(
        stub_sock,
        plan_v1_bytes,
        ibc_v1,
        Mode::Fullscreen,
        true,
        OverlayMode::Auto,
    );

    // 1. Supervisor receives Hello.
    let mut got_hello = false;
    for _ in 0..40 {
        for msg in sup_sock.poll_read() {
            if matches!(msg, ControlMsg::Hello { .. }) {
                got_hello = true;
            }
        }
        if got_hello {
            break;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(got_hello, "expected ControlMsg::Hello over socketpair");

    let pump = |host: &mut Host<TsWorkerBridge, ()>,
                driver: &mut DevReloadDriver,
                sup_sock: &mut ReloadSocket,
                in_interaction: bool|
     -> Vec<ControlMsg> {
        let _ = sup_sock.flush_writes();
        driver.on_extra_fd(host, true, true, None, in_interaction);
        driver.on_tick(host, None, in_interaction);
        if host.calls().has_engine_work() {
            host.calls_mut().clear_wake();
            let _ = host.settle();
        }
        driver.on_tick(host, None, in_interaction);
        sup_sock.poll_read()
    };

    // 2. Send coordinated Contract v2 + TS v2 bundle while `in_interaction == true`,
    //    verifying it defers commit until interaction ends, then passes 500ms probation.
    sup_sock.send(&ControlMsg::ReloadBundle {
        seq: 1,
        required_profile: "crypto".into(),
        plan_bytes: Some(plan_v2_bytes),
        ibc_bytes: Some(ibc_v2),
    });
    for _ in 0..30 {
        let _ = pump(&mut host, &mut driver, &mut sup_sock, true);
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(
        host.frame().grid.text().contains("V1_UI:"),
        "reload committed while mid-interaction!\n{}",
        host.frame().grid.text()
    );

    // End interaction -> commits and finishes probation with ok=true ack.
    let mut ack1 = None;
    let deadline = Instant::now() + Duration::from_secs(3);
    while Instant::now() < deadline {
        for msg in pump(&mut host, &mut driver, &mut sup_sock, false) {
            if let ControlMsg::ReloadAck {
                seq: 1,
                ok,
                generation,
                rolled_back,
                ..
            } = msg
            {
                ack1 = Some((ok, generation, rolled_back));
            }
        }
        if ack1.is_some() {
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(ack1, Some((true, 1, false)));
    wait_for_async_settle(&mut host, Duration::from_secs(2)).unwrap();
    let txt = host.frame().grid.text();
    assert!(
        txt.contains("V2_UI:") && txt.contains("ts=v2:n=15"),
        "coordinated v2 reload did not apply:\n{txt}"
    );

    // 3. Send broken TS bundle (WireEncodeError during first settle) -> probation
    //    auto-rolls back to generation 1 and reports rolled_back=true.
    sup_sock.send(&ControlMsg::ReloadBundle {
        seq: 2,
        required_profile: "crypto".into(),
        plan_bytes: None,
        ibc_bytes: Some(ibc_broken),
    });
    let mut ack2 = None;
    let deadline = Instant::now() + Duration::from_secs(3);
    while Instant::now() < deadline {
        for msg in pump(&mut host, &mut driver, &mut sup_sock, false) {
            if let ControlMsg::ReloadAck {
                seq: 2,
                ok,
                generation,
                rolled_back,
                ..
            } = msg
            {
                ack2 = Some((ok, generation, rolled_back));
            }
        }
        if ack2.is_some() {
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(
        ack2,
        Some((false, 1, true)),
        "expected probation auto-rollback to gen 1"
    );
    wait_for_async_settle(&mut host, Duration::from_secs(2)).unwrap();
    let txt_after_auto = host.frame().grid.text();
    assert!(
        txt_after_auto.contains("V2_UI:") && txt_after_auto.contains("ts=v2:"),
        "auto-rollback did not restore gen 1:\n{txt_after_auto}"
    );
    assert!(
        driver.overlay(80, 8, Mode::Fullscreen).is_some(),
        "expected error overlay banner after probation auto-rollback"
    );

    // 4. Manual Ctrl+Alt+Z hotkey rolls back from gen 1 -> gen 0 (V1_UI + ts=v1).
    assert!(driver.intercept_key(&mut host, &Key::Chord("Control+Alt+z".into()), None));
    let deadline = Instant::now() + Duration::from_secs(3);
    while Instant::now() < deadline && driver.status().generation != 0 {
        let _ = pump(&mut host, &mut driver, &mut sup_sock, false);
        std::thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(driver.status().generation, 0);
    wait_for_async_settle(&mut host, Duration::from_secs(2)).unwrap();
    let txt_gen0 = host.frame().grid.text();
    assert!(
        txt_gen0.contains("V1_UI:") && txt_gen0.contains("ts=v1:"),
        "Ctrl+Alt+Z rollback did not restore gen 0:\n{txt_gen0}"
    );
}

#[cfg(all(unix, feature = "builder"))]
#[test]
fn supervisor_static_export_extraction_and_atomic_dts() {
    use exact_tui_stub::supervisor::{
        emit_dts_atomic, extract_ts_exports, missing_exports_for_plan,
    };

    let dir = std::env::temp_dir().join(format!("exact-tui-sup-test-{}", std::process::id()));
    let _ = std::fs::create_dir_all(&dir);
    let helper = dir.join("helper.ts");
    let entry = dir.join("app.ts");
    std::fs::write(&helper, "export function fromHelper() { return 1; }\n").unwrap();
    std::fs::write(
        &entry,
        r#"
export * from "./helper";
export function getInfo() { return { text: "hi" }; }
export const submit = () => ({ ok: true });
function localFn() {}
export { localFn as renamedExport };
export type IgnoredType = { x: number };
"#,
    )
    .unwrap();

    let exports = extract_ts_exports(&entry).expect("extract_ts_exports");
    assert!(exports.contains("getInfo"));
    assert!(exports.contains("submit"));
    assert!(exports.contains("renamedExport"));
    assert!(exports.contains("fromHelper"));
    assert!(!exports.contains("IgnoredType"));

    let plan = compile_contract(
        r#"
type Info = {
  text: string,
}

component App:
  resource info = getInfo() as shape Info
  resource extra = missingSource() as shape Info
  view:
    text info.text
"#,
    );
    let missing = missing_exports_for_plan(&plan, &exports);
    assert_eq!(missing, vec!["missingSource".to_string()]);

    let dts_path = dir.join("app.contract.d.ts");
    emit_dts_atomic(&plan, &dts_path).unwrap();
    let dts = std::fs::read_to_string(&dts_path).unwrap();
    assert!(dts.contains("interface HotReloadApi"));
    assert!(dts.contains("hot: HotReloadApi;"));
    assert!(dts.contains("setOverlay(mode: OverlayMode): void;"));
    let _ = std::fs::remove_dir_all(&dir);
}

#[cfg(all(unix, feature = "dev-reload"))]
#[test]
fn overlay_modes_auto_errors_only_and_off_work_via_tui_hot_set_overlay() {
    use exact_terminal::keys::Key;
    use exact_terminal::term::InteractiveDriver;
    use exact_tui_stub::ipc::{ControlMsg, ReloadSocket};
    use exact_tui_stub::{DevReloadDriver, OverlayMode};
    use std::os::unix::net::UnixStream;

    let contract_src = r#"
type Info = {
  text: string,
}

type Ack = {
  ok: bool,
}

component App:
  resource info = getInfo() as shape Info
  mutation cmd as shape Ack
  action onKey(k: string):
    if k == "1":
      send cmd = setMode("errors-only")
    if k == "2":
      send cmd = setMode("off")
    if k == "3":
      send cmd = setMode("auto")
  view:
    column width="100%" height="100%" keydown=onKey:
      text info.text
"#;
    let ts_src = r#"
export function getInfo() {
  return { text: `ov=${tui.hot.status().overlay}` };
}
export function setMode(m: string) {
  tui.hot.setOverlay(m as any);
  tui.invalidate("getInfo");
  return { ok: true };
}
"#;
    let plan = compile_contract(contract_src);
    let plan_bytes = plan.encode();
    let ibc = compile_ts(ts_src, "ov.ts");
    let (sup_stream, stub_stream) = UnixStream::pair().unwrap();
    let mut sup_sock = ReloadSocket::from_stream(sup_stream).unwrap();
    let stub_sock = ReloadSocket::from_stream(stub_stream).unwrap();

    let bridge = TsWorkerBridge::spawn(WorkerConfig {
        plan: plan.clone(),
        ibc_bytes: ibc.clone(),
        is_snapshot: false,
        vfs: EmbeddedVfs::new(),
        argv: vec!["ov-test".into()],
        web_fetch: false,
        lockdown: true,
        allow_piped_stdin: false,
        hot_reload_enabled: true,
        aot: None,
    })
    .unwrap();
    let mut host = Host::boot(plan, "/", bridge, (), Mode::Fullscreen, 80, 6).unwrap();
    wait_for_async_settle(&mut host, Duration::from_secs(3)).unwrap();
    let mut driver = DevReloadDriver::new(
        stub_sock,
        plan_bytes,
        ibc,
        Mode::Fullscreen,
        true,
        OverlayMode::Auto,
    );

    let pump = |host: &mut Host<TsWorkerBridge, ()>,
                driver: &mut DevReloadDriver,
                sup_sock: &mut ReloadSocket| {
        let _ = sup_sock.flush_writes();
        driver.on_extra_fd(host, true, true, None, false);
        driver.on_tick(host, None, false);
        if host.calls().has_engine_work() {
            host.calls_mut().clear_wake();
            let _ = host.settle();
        }
        driver.on_tick(host, None, false);
    };

    // Auto mode: Staged status renders a host overlay strip.
    sup_sock.send(&ControlMsg::Status {
        phase: ReloadPhase::Staged,
        pending_contract: true,
        pending_ts: false,
        diagnostics: Vec::new(),
    });
    for _ in 0..10 {
        pump(&mut host, &mut driver, &mut sup_sock);
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(driver.overlay(80, 6, Mode::Fullscreen).is_some());

    // Press "1" -> JS calls tui.hot.setOverlay("errors-only"): Staged strip disappears!
    let _ = host.handle_key(Key::Char('1'));
    for _ in 0..30 {
        pump(&mut host, &mut driver, &mut sup_sock);
        if driver.status().overlay == OverlayMode::ErrorsOnly {
            break;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(driver.status().overlay, OverlayMode::ErrorsOnly);
    assert!(
        driver.overlay(80, 6, Mode::Fullscreen).is_none(),
        "errors-only must suppress non-error staged strip"
    );

    // Send an error -> errors-only STILL renders the emergency error banner.
    sup_sock.send(&ControlMsg::Status {
        phase: ReloadPhase::Error,
        pending_contract: false,
        pending_ts: false,
        diagnostics: vec![ReloadDiagnostic::simple("syntax", "bad token")],
    });
    for _ in 0..10 {
        pump(&mut host, &mut driver, &mut sup_sock);
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(
        driver.overlay(80, 6, Mode::Fullscreen).is_some(),
        "errors-only must still render error banner"
    );

    // Press "2" -> JS calls tui.hot.setOverlay("off"): error banner suppressed too,
    // until user explicitly toggles Ctrl+Alt+D.
    let _ = host.handle_key(Key::Char('2'));
    for _ in 0..30 {
        pump(&mut host, &mut driver, &mut sup_sock);
        if driver.status().overlay == OverlayMode::Off {
            break;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(driver.status().overlay, OverlayMode::Off);
    assert!(
        driver.overlay(80, 6, Mode::Fullscreen).is_none(),
        "off mode must suppress automatic error overlay"
    );
    assert!(driver.intercept_key(&mut host, &Key::Chord("Control+Alt+d".into()), None));
    assert!(
        driver.overlay(80, 6, Mode::Fullscreen).is_some(),
        "Ctrl+Alt+D must still let user peek diagnostics in off mode"
    );
}

#[cfg(all(unix, feature = "dev-reload"))]
#[test]
fn overlapping_tui_hot_apply_calls_coalesce_and_resolve_all_promises() {
    use exact_terminal::keys::Key;
    use exact_terminal::term::InteractiveDriver;
    use exact_tui_stub::ipc::{ControlMsg, ReloadSocket};
    use exact_tui_stub::{DevReloadDriver, OverlayMode};
    use std::os::unix::net::UnixStream;

    let contract_src = r#"
type Info = {
  text: string,
}

type Ack = {
  ok: bool,
}

component App:
  resource info = getInfo() as shape Info
  mutation cmd as shape Ack
  action onKey(k: string):
    if k == "a":
      send cmd = fireTwoApplies()
  view:
    column width="100%" height="100%" keydown=onKey:
      text info.text
"#;
    let ts_src = r#"
const st = tui.hot.state("coalesce", () => ({ resolved: 0, gens: [] as number[] }));
export function getInfo() {
  return { text: `resolved=${st.resolved}:gens=${st.gens.join(",")}` };
}
export function fireTwoApplies() {
  tui.hot.apply().then((r) => {
    st.resolved += 1;
    st.gens.push(r.generation);
    tui.invalidate("getInfo");
  });
  tui.hot.apply().then((r) => {
    st.resolved += 1;
    st.gens.push(r.generation);
    tui.invalidate("getInfo");
  });
  return { ok: true };
}
"#;
    let plan = compile_contract(contract_src);
    let plan_bytes = plan.encode();
    let ibc = compile_ts(ts_src, "coalesce.ts");
    let (sup_stream, stub_stream) = UnixStream::pair().unwrap();
    let mut sup_sock = ReloadSocket::from_stream(sup_stream).unwrap();
    let stub_sock = ReloadSocket::from_stream(stub_stream).unwrap();

    let bridge = TsWorkerBridge::spawn(WorkerConfig {
        plan: plan.clone(),
        ibc_bytes: ibc.clone(),
        is_snapshot: false,
        vfs: EmbeddedVfs::new(),
        argv: vec!["coalesce-test".into()],
        web_fetch: false,
        lockdown: true,
        allow_piped_stdin: false,
        hot_reload_enabled: true,
        aot: None,
    })
    .unwrap();
    let mut host = Host::boot(plan, "/", bridge, (), Mode::Fullscreen, 80, 6).unwrap();
    wait_for_async_settle(&mut host, Duration::from_secs(3)).unwrap();
    let mut driver = DevReloadDriver::new(
        stub_sock,
        plan_bytes.clone(),
        ibc.clone(),
        Mode::Fullscreen,
        true,
        OverlayMode::Auto,
    );

    let _ = host.handle_key(Key::Char('a'));

    // Pump until supervisor sees RequestReload; assert duplicate apply() coalesced to 1 msg.
    let mut req_count = 0usize;
    let deadline = Instant::now() + Duration::from_secs(2);
    while Instant::now() < deadline {
        driver.on_tick(&mut host, None, false);
        if host.calls().has_engine_work() {
            host.calls_mut().clear_wake();
            let _ = host.settle();
        }
        for msg in sup_sock.poll_read() {
            if matches!(msg, ControlMsg::RequestReload { .. }) {
                req_count += 1;
            }
        }
        if req_count > 0 {
            // Give a brief moment to ensure no second RequestReload arrives.
            std::thread::sleep(Duration::from_millis(25));
            driver.on_tick(&mut host, None, false);
            for msg in sup_sock.poll_read() {
                if matches!(msg, ControlMsg::RequestReload { .. }) {
                    req_count += 1;
                }
            }
            break;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(
        req_count, 1,
        "overlapping apply() calls must coalesce to one RequestReload"
    );

    // Supervisor replies with Idle status (nothing pending) -> BOTH promises must settle!
    sup_sock.send(&ControlMsg::Status {
        phase: ReloadPhase::Idle,
        pending_contract: false,
        pending_ts: false,
        diagnostics: Vec::new(),
    });
    let deadline = Instant::now() + Duration::from_secs(2);
    while Instant::now() < deadline {
        let _ = sup_sock.flush_writes();
        driver.on_extra_fd(&mut host, true, true, None, false);
        driver.on_tick(&mut host, None, false);
        if host.calls().has_engine_work() {
            host.calls_mut().clear_wake();
            let _ = host.settle();
        }
        if host.frame().grid.text().contains("resolved=2:gens=0,0") {
            break;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(
        host.frame().grid.text().contains("resolved=2:gens=0,0"),
        "both overlapping apply() promises must resolve:\n{}",
        host.frame().grid.text()
    );
}

#[cfg(all(unix, feature = "builder"))]
#[test]
fn supervisor_digest_cache_avoids_rehash_and_tracks_parent_dir_imports() {
    use exact_tui_stub::supervisor::{DigestCache, collect_ts_import_files, scan_ts_digests};

    let root =
        std::env::temp_dir().join(format!("exact-tui-watch-cache-test-{}", std::process::id()));
    let app_dir = root.join("app");
    let shared_dir = root.join("shared");
    let _ = std::fs::create_dir_all(&app_dir);
    let _ = std::fs::create_dir_all(&shared_dir);

    let util = shared_dir.join("util.ts");
    let kernel = shared_dir.join("kernel.ibx.ts");
    let entry = app_dir.join("entry.ts");
    std::fs::write(&util, "export const VER = 1;\n").unwrap();
    std::fs::write(
        &kernel,
        "export function fastAdd(a: number, b: number) { return (a + b) | 0; }\n",
    )
    .unwrap();
    std::fs::write(
        &entry,
        "import { VER } from \"../shared/util\";\nimport { fastAdd } from \"../shared/kernel.ibx\";\nexport const x = fastAdd(VER, 1);\n",
    )
    .unwrap();

    let imports = collect_ts_import_files(&entry);
    let util_canon = std::fs::canonicalize(&util).unwrap();
    let kernel_canon = std::fs::canonicalize(&kernel).unwrap();
    assert!(
        imports.iter().any(|p| p == &util_canon),
        "expected ../shared/util.ts in collected imports: {imports:?}"
    );
    assert!(
        imports.iter().any(|p| p == &kernel_canon),
        "expected ../shared/kernel.ibx.ts in collected imports: {imports:?}"
    );

    let mut cache = DigestCache::default();
    let d1 = scan_ts_digests(&entry, &imports, &[], None, &mut cache);
    let hashes_after_first = cache.hashes_computed();
    assert!(hashes_after_first >= 2);

    // Second scan with no edits must perform ZERO additional SHA-256 reads/hashes.
    let d2 = scan_ts_digests(&entry, &imports, &[], None, &mut cache);
    assert_eq!(d1, d2);
    assert_eq!(
        cache.hashes_computed(),
        hashes_after_first,
        "idle scan must not re-hash unchanged files"
    );

    // Editing ../shared/util.ts (outside app_dir!) must be detected and change digests.
    std::fs::write(&util, "export const VER = 222;\n").unwrap();
    let d3 = scan_ts_digests(&entry, &imports, &[], None, &mut cache);
    assert_ne!(d2, d3, "edit to ../shared/util.ts must change TS digests");
    assert_eq!(cache.hashes_computed(), hashes_after_first + 1);

    let _ = std::fs::remove_dir_all(&root);
}
