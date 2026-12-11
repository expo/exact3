#![cfg(feature = "ibex-carrier")]

use exact_apple_session::ibex_carrier::{
    exact_ibex_carrier_call, exact_ibex_carrier_create, exact_ibex_carrier_error,
    exact_ibex_carrier_free, exact_ibex_carrier_pump_session, AppleIbexCarrier,
};
use exact_engine_api::Reply;
use exact_js_api::EngineConfig;
use exact_js_ibex_compile::compile_module;
use exact_plan::Value;

const CONTRACT: &str = r#"
component AppleCarrierCheck
  state text = "hello"
  resource count = countChars(text) as shape number else empty()
  view
    text `Count: ${count}`
"#;

const MODULE: &str = r#"
export function countChars(text: string): number {
  if (text === "spin") {
    while (true) {}
  }
  return text.length * 2;
}
"#;

#[test]
fn apple_session_ibex_carrier_executes_precompiled_ibc_and_recovers_from_timeout() {
    let plan_bytes = contract::compile(CONTRACT)
        .expect("compile contract")
        .encode();
    let ibc = compile_module("app.ts", MODULE).expect("compile .ibc");

    // 1. Rust session-owned API + Pair C template bursts + timeout containment recovery.
    let cfg = EngineConfig {
        runaway_timeout_ms: 40,
        ..EngineConfig::default()
    };
    let mut carrier =
        AppleIbexCarrier::open(&plan_bytes, ibc.bytes.clone(), cfg).expect("open apple carrier");
    let args = Value::list(vec![Value::str("exact")]).to_bytes();
    match carrier.call("countChars", &args) {
        Reply::Called(Ok(bytes)) => {
            assert_eq!(Value::from_bytes(&bytes).unwrap(), Value::Number(10.0));
        }
        other => panic!("unexpected reply: {other:?}"),
    }

    let spin_args = Value::list(vec![Value::str("spin")]).to_bytes();
    match carrier.call("countChars", &spin_args) {
        Reply::Called(Err(failure)) => {
            assert!(
                failure.message.contains("time") || failure.message.contains("timeout"),
                "expected timeout fault, got: {}",
                failure.message
            );
        }
        other => panic!("expected timeout refusal, got {other:?}"),
    }

    // Subsequent call automatically replaces the retired runtime and succeeds.
    match carrier.call("countChars", &args) {
        Reply::Called(Ok(bytes)) => {
            assert_eq!(Value::from_bytes(&bytes).unwrap(), Value::Number(10.0));
        }
        other => panic!("expected post-timeout recovery, got {other:?}"),
    }

    // 2. C-ABI entrypoints used by Swift/Obj-C hosts.
    unsafe {
        let handle = exact_ibex_carrier_create(
            plan_bytes.as_ptr(),
            plan_bytes.len(),
            ibc.bytes.as_ptr(),
            ibc.bytes.len(),
        );
        assert!(!handle.is_null());
        let src = b"countChars";
        let mut out_ptr: *const u8 = std::ptr::null();
        let mut out_len: usize = 0;
        let ok = exact_ibex_carrier_call(
            handle,
            src.as_ptr(),
            src.len(),
            args.as_ptr(),
            args.len(),
            &mut out_ptr,
            &mut out_len,
        );
        assert!(ok, "expected C-ABI ibex call to succeed");
        let reply_bytes = std::slice::from_raw_parts(out_ptr, out_len);
        assert_eq!(Value::from_bytes(reply_bytes).unwrap(), Value::Number(10.0));

        let bad_src = b"missingExport";
        let ok_bad = exact_ibex_carrier_call(
            handle,
            bad_src.as_ptr(),
            bad_src.len(),
            args.as_ptr(),
            args.len(),
            &mut out_ptr,
            &mut out_len,
        );
        assert!(!ok_bad);
        let mut err_len = 0;
        let err_ptr = exact_ibex_carrier_error(handle, &mut err_len);
        let err_msg = std::str::from_utf8(std::slice::from_raw_parts(err_ptr, err_len)).unwrap();
        assert!(
            err_msg.contains("missingExport"),
            "unexpected error: {err_msg}"
        );
        assert!(!exact_ibex_carrier_pump_session(
            std::ptr::null_mut(),
            handle
        ));
        exact_ibex_carrier_free(handle);
    }
}

#[test]
fn ibex_carrier_pumps_session_app_calls_end_to_end() {
    use exact_apple_session::{core_engine, Session, DEFAULT_VIEWPORT};
    use exact_engine_api::Platform;
    use exact_scene::Metrics;

    struct Fixed;
    impl Platform for Fixed {
        fn measure(&self, text: &str, size: f32, _: f32) -> Metrics {
            Metrics {
                width: (text.chars().count() as f32) * size * 0.6,
                height: size * 1.2,
                baseline: size,
            }
        }
    }

    let plan_bytes = contract::compile(CONTRACT)
        .expect("compile contract")
        .encode();
    let ibc = compile_module("app.ts", MODULE).expect("compile .ibc");
    let engine = core_engine(&plan_bytes, 1, Box::new(Fixed), DEFAULT_VIEWPORT).unwrap();
    let mut session = Session::prepared::<true>(engine).unwrap();
    let mut carrier =
        AppleIbexCarrier::open(&plan_bytes, ibc.bytes, EngineConfig::default()).unwrap();

    let delivered = unsafe {
        exact_ibex_carrier_pump_session(
            (&mut session as *mut Session).cast(),
            (&mut carrier as *mut AppleIbexCarrier).cast(),
        )
    };
    assert!(delivered, "expected initial app-source call to be pumped");
    assert!(
        !unsafe {
            exact_ibex_carrier_pump_session(
                (&mut session as *mut Session).cast(),
                (&mut carrier as *mut AppleIbexCarrier).cast(),
            )
        },
        "second pump with no new calls must be idle"
    );
    let rev = session.take().expect("revision after ibex call delivery");
    let mut snapshot = exact_scene::Snapshot::default();
    snapshot.apply(&rev).unwrap();
    assert!(
        snapshot
            .tables()
            .sides
            .texts
            .values()
            .any(|(_, t)| t == "Count: 10"),
        "expected delivered ibex answer in scene texts, got {:?}",
        snapshot.tables().sides.texts
    );
}

#[cfg(target_os = "macos")]
#[test]
fn swift_ibex_carrier_host_runs_real_app_ts_off_main_thread() {
    use std::ffi::{c_char, c_void, CString};
    use std::{fs, path::Path, process::Command};

    extern "C" {
        fn dlopen(path: *const c_char, mode: i32) -> *mut c_void;
        fn dlsym(handle: *mut c_void, name: *const c_char) -> *mut c_void;
        fn dlerror() -> *const c_char;
    }

    type SwiftVerify = unsafe extern "C" fn(
        *const u8,
        usize,
        *const u8,
        usize,
        *const u8,
        usize,
        *mut u8,
        usize,
    ) -> isize;

    let plan_bytes = contract::compile(
        "component Notes\n  state body = \"hi\"\n  resource out = formatNote(body) as shape string else empty()\n  view\n    text out\n",
    )
    .expect("compile notes contract")
    .encode();
    let ibc = compile_module(
        "app.ts",
        "let turns = 0;\nexport function formatNote(body: string): string { turns += 1; return `${turns}:${body.toUpperCase()}`; }\n",
    )
    .expect("compile notes app.ts");

    let dir = std::env::temp_dir().join(format!("exact-swift-ibex-{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    let header = dir.join("Links.h");
    fs::write(
        &header,
        "#include <stdbool.h>\n#include <stddef.h>\n#include <stdint.h>\n\
void *exact_ibex_carrier_create(const uint8_t *plan, size_t plan_len, const uint8_t *ibc, size_t ibc_len);\n\
bool exact_ibex_carrier_call(void *handle, const uint8_t *source, size_t source_len, const uint8_t *args, size_t args_len, const uint8_t **out_ptr, size_t *out_len);\n\
const uint8_t *exact_ibex_carrier_error(void *handle, size_t *out_len);\n\
void exact_ibex_carrier_free(void *handle);\n\
bool exact_ibex_carrier_pump_session(void *session, void *carrier);\n",
    )
    .unwrap();
    let harness = dir.join("Harness.swift");
    fs::write(
        &harness,
        "import Foundation\n\
@_cdecl(\"exact_swift_verify_ibex_carrier\")\n\
public func exactSwiftVerifyIbexCarrier(\n\
  _ planPtr: UnsafePointer<UInt8>, _ planLen: Int,\n\
  _ ibcPtr: UnsafePointer<UInt8>, _ ibcLen: Int,\n\
  _ argsPtr: UnsafePointer<UInt8>, _ argsLen: Int,\n\
  _ outPtr: UnsafeMutablePointer<UInt8>, _ outCap: Int\n\
) -> Int {\n\
  let host = IbexCarrierHost(\n\
    plan: Data(bytes: planPtr, count: planLen),\n\
    ibc: Data(bytes: ibcPtr, count: ibcLen))\n\
  let args = Data(bytes: argsPtr, count: argsLen)\n\
  guard let first = try? host.callSync(\"formatNote\", args: args),\n\
        let second = try? host.callSync(\"formatNote\", args: args),\n\
        first == second, first.count <= outCap\n\
  else { host.close(); return -1 }\n\
  do { _ = try host.callSync(\"missingExport\", args: args); host.close(); return -2 } catch {}\n\
  host.close()\n\
  do { _ = try host.callSync(\"formatNote\", args: args); return -3 } catch {}\n\
  first.copyBytes(to: outPtr, count: first.count)\n\
  return first.count\n\
}\n",
    )
    .unwrap();

    let manifest = Path::new(env!("CARGO_MANIFEST_DIR"));
    let swift_host = manifest.join("swift/IbexCarrier.swift");
    let cache = manifest.join("../target/swift-cache");
    let library = dir.join("ibex_host.dylib");
    let s = |p: &Path| p.display().to_string();
    let out = Command::new("xcrun")
        .args([
            "swiftc",
            "-emit-library",
            "-parse-as-library",
            "-module-name",
            "ExactIbexHostCheck",
            "-Xlinker",
            "-undefined",
            "-Xlinker",
            "dynamic_lookup",
        ])
        .args(["-import-objc-header", &s(&header)])
        .args(["-module-cache-path", &s(&cache), "-o", &s(&library)])
        .args([s(&swift_host), s(&harness)])
        .output()
        .expect("xcrun swiftc runs");
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );

    let args = Value::list(vec![Value::str("hello")]).to_bytes();
    let mut reply = vec![0u8; 256];
    let n = unsafe {
        let handle = dlopen(CString::new(s(&library)).unwrap().as_ptr(), 2);
        if handle.is_null() {
            let err = dlerror();
            let msg = if err.is_null() {
                "unknown dlopen error".to_owned()
            } else {
                std::ffi::CStr::from_ptr(err).to_string_lossy().into_owned()
            };
            panic!("Swift ibex dylib loads: {msg}");
        }
        let sym = dlsym(
            handle,
            CString::new("exact_swift_verify_ibex_carrier")
                .unwrap()
                .as_ptr(),
        );
        assert!(!sym.is_null(), "Swift ibex entrypoint resolves");
        let verify: SwiftVerify = std::mem::transmute(sym);
        verify(
            plan_bytes.as_ptr(),
            plan_bytes.len(),
            ibc.bytes.as_ptr(),
            ibc.bytes.len(),
            args.as_ptr(),
            args.len(),
            reply.as_mut_ptr(),
            reply.len(),
        )
    };
    let _ = fs::remove_dir_all(&dir);
    assert!(n > 0, "Swift IbexCarrierHost verification failed: {n}");
    assert_eq!(
        Value::from_bytes(&reply[..n as usize]).unwrap(),
        Value::str("1:HELLO")
    );
}
