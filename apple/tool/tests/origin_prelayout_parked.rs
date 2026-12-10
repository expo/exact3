#![cfg(target_os = "macos")]

//! Automated iOS Simulator lifecycle and W1 seeded-leak test for `LLP 1237.001` D1a:
//! compiles the real `apple/swift/OriginStartup.swift` verbatim for `iphonesimulator`
//! and exercises parked-ready arrival before positive layout, unpark mount without
//! double-pumping `exact_origin_pump` or resizing to `0x0`, mount-time resize-refusal
//! cleanup, and `sceneDidDisconnect` cleanup of a parked session.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .to_path_buf()
}

const HARNESS_SWIFT: &str = r#"
import Foundation
import UIKit

struct ExactOriginStatus: Equatable { let raw: Int32 }
let ExactOriginWaiting = ExactOriginStatus(raw: 0)
let ExactOriginReady = ExactOriginStatus(raw: 1)
let ExactOriginRefused = ExactOriginStatus(raw: 2)

struct ExactOriginRetry: Equatable { let raw: Int32 }
let ExactOriginNever = ExactOriginRetry(raw: 0)
let ExactOriginLater = ExactOriginRetry(raw: 1)
let ExactOriginBusy = ExactOriginRetry(raw: 2)

func measureStyledText() {}

@MainActor
final class StubState {
  var beginCalls = 0
  var pumpCalls = 0
  var dropCalls = 0
  var freeCalls: [UnsafeMutableRawPointer] = []
  var resizeCalls: [(UnsafeMutableRawPointer, Float, Float, Float)] = []
  var resizeShouldSucceed = true
  var openedURLs: [String] = []
  var witnesses: [String] = []
  var nextStatus: ExactOriginStatus = ExactOriginWaiting
  var nextSession: UnsafeMutableRawPointer?
  var savedSignal: ((UnsafeMutableRawPointer?, Int) -> Void)?
  var savedContext: UnsafeMutableRawPointer?
  var savedRelease: ((UnsafeMutableRawPointer?) -> Void)?
  var savedAttempt: Int = 0
  var disposedHosts = 0
  var sessionViewsCreated = 0

  func reset() {
    beginCalls = 0
    pumpCalls = 0
    dropCalls = 0
    freeCalls = []
    resizeCalls = []
    resizeShouldSucceed = true
    openedURLs = []
    witnesses = []
    nextStatus = ExactOriginWaiting
    nextSession = nil
    savedSignal = nil
    savedContext = nil
    savedRelease = nil
    savedAttempt = 0
    disposedHosts = 0
    sessionViewsCreated = 0
  }
}

@MainActor let stub = StubState()

@MainActor
final class SessionView: UIView {
  var session: UnsafeMutableRawPointer?
  var font: Float = 0
  let identity: UInt64
  init(frame: CGRect, identity: UInt64, openAtCreation: Bool) {
    self.identity = identity
    super.init(frame: frame)
    stub.sessionViewsCreated += 1
  }
  required init?(coder: NSCoder) { fatalError("unused") }
  func resize(_ area: CGRect) -> Bool {
    if let s = session {
      stub.resizeCalls.append((s, Float(area.width), Float(area.height), font))
    }
    return stub.resizeShouldSucceed
  }
  func open(_ url: String, launching: Bool) { stub.openedURLs.append(url) }
  func take() {}
  func sessionError() -> String { "resize refused by stub" }
  func dispose() {
    stub.disposedHosts += 1
    if let s = session {
      exact_session_free(s)
      session = nil
    }
  }
}

@MainActor
func originStartupWitness(_ vc: OriginStartup, _ event: String) {
  stub.witnesses.append(event)
}

@MainActor
func exact_origin_begin(
  _ plan: String, _ support: String, _ width: Float, _ height: Float,
  _ font: Float, _ measure: () -> Void, _ attempt: Int, _ context: UnsafeMutableRawPointer?,
  _ signal: @escaping (UnsafeMutableRawPointer?, Int) -> Void,
  _ release: @escaping (UnsafeMutableRawPointer?) -> Void
) -> OpaquePointer? {
  stub.beginCalls += 1
  stub.savedAttempt = attempt
  stub.savedContext = context
  stub.savedSignal = signal
  stub.savedRelease = release
  return OpaquePointer(bitPattern: 0x1000 + stub.beginCalls)
}

@MainActor
func exact_origin_pump(
  _ start: OpaquePointer, _ sessionOut: UnsafeMutablePointer<UnsafeMutableRawPointer?>
) -> ExactOriginStatus {
  stub.pumpCalls += 1
  if stub.nextStatus == ExactOriginReady {
    sessionOut.pointee = stub.nextSession
  }
  return stub.nextStatus
}

@MainActor
func exact_origin_deadline_ns(_ start: OpaquePointer) -> UInt64 { 60_000_000_000 }
@MainActor
func exact_origin_drop(_ start: OpaquePointer) {
  stub.dropCalls += 1
  if let rel = stub.savedRelease, let ctx = stub.savedContext {
    stub.savedRelease = nil
    stub.savedContext = nil
    rel(ctx)
  }
}
@MainActor
func exact_origin_retry(_ start: OpaquePointer) -> ExactOriginRetry { ExactOriginNever }
@MainActor
func exact_origin_message(_ start: OpaquePointer) -> UnsafePointer<CChar> {
  UnsafePointer(("refused" as NSString).utf8String!)
}
@MainActor
func exact_origin_session_pump(_ raw: UnsafeMutableRawPointer) {}
@MainActor
func exact_origin_view_resize(
  _ raw: UnsafeMutableRawPointer, _ w: Float, _ h: Float, _ font: Float
) -> Bool {
  stub.resizeCalls.append((raw, w, h, font))
  return stub.resizeShouldSucceed
}
@MainActor
func exact_session_free(_ raw: UnsafeMutableRawPointer) {
  stub.freeCalls.append(raw)
}

@MainActor
func check(_ condition: Bool, _ message: String) {
  if !condition {
    fputs("FAIL: \(message)\n", stderr)
    exit(2)
  }
}

@MainActor
func drainMainQueue() {
  RunLoop.main.run(until: Date().addingTimeInterval(0.05))
}

@MainActor
func makeHostWindow(for vc: OriginStartup, size: CGSize) -> UIWindow {
  let window = UIWindow(frame: CGRect(origin: .zero, size: size))
  window.rootViewController = vc
  window.isHidden = false
  window.layoutIfNeeded()
  return window
}

@MainActor
func setLayoutSize(_ window: UIWindow, _ vc: OriginStartup, _ size: CGSize) {
  window.frame = CGRect(origin: .zero, size: size)
  vc.view.frame = CGRect(origin: .zero, size: size)
  window.setNeedsLayout()
  window.layoutIfNeeded()
}

@MainActor
func runScenarioA_ParkThenMount() {
  stub.reset()
  let vc = OriginStartup()
  let rawSession = UnsafeMutableRawPointer(bitPattern: 0xDEAD_BEEF)!
  stub.nextStatus = ExactOriginWaiting
  stub.nextSession = rawSession

  // 1. Initial positive layout triggers begin() and gets Waiting.
  let window = makeHostWindow(for: vc, size: CGSize(width: 390, height: 844))
  check(
    stub.beginCalls == 1 && stub.pumpCalls == 1,
    "expected initial begin+pump, got begin=\(stub.beginCalls) pump=\(stub.pumpCalls) area=\(vc.view.safeAreaLayoutGuide.layoutFrame)"
  )
  check(vc.mounted == nil && stub.sessionViewsCreated == 0, "must not mount on Waiting")

  // 2. Layout collapses to 0x0 before Ready arrives -> hasPositiveLayout becomes false.
  setLayoutSize(window, vc, .zero)

  // 3. Background worker signals Ready while layout is 0x0 -> MUST park, NOT mount or resize 0x0!
  stub.nextStatus = ExactOriginReady
  stub.savedSignal?(stub.savedContext, stub.savedAttempt)
  drainMainQueue()

  check(stub.pumpCalls == 2, "expected pump on wake, got \(stub.pumpCalls)")
  check(stub.witnesses == ["ready"], "expected single ready witness, got \(stub.witnesses)")
  check(vc.mounted == nil, "MUST NOT mount while layout is 0x0")
  check(stub.sessionViewsCreated == 0, "MUST NOT create SessionView while parked")
  check(stub.resizeCalls.isEmpty, "MUST NOT resize to 0x0 while parked")
  check(stub.dropCalls == 1, "start handle must be dropped after parking")

  // 4. Layout becomes positive (375x812 != 390x844) -> MUST unpark without re-calling exact_origin_pump!
  setLayoutSize(window, vc, CGSize(width: 375, height: 812))

  check(stub.pumpCalls == 2, "MUST NOT double-pump exact_origin_pump on unpark; got \(stub.pumpCalls)")
  check(vc.mounted != nil && stub.sessionViewsCreated == 1, "expected mounted SessionView after positive layout")
  let expectedArea = vc.view.safeAreaLayoutGuide.layoutFrame
  check(stub.resizeCalls.count == 1, "expected single mount-time resize, got \(stub.resizeCalls.count)")
  check(
    stub.resizeCalls[0].1 == Float(expectedArea.width)
      && stub.resizeCalls[0].2 == Float(expectedArea.height),
    "expected safe-area resize \(expectedArea.size), got \(stub.resizeCalls[0])"
  )
  check(stub.openedURLs == ["exact3:///"], "expected launch open url, got \(stub.openedURLs)")
  check(stub.witnesses == ["ready", "mounted"], "expected single ready then mounted, got \(stub.witnesses)")
  check(stub.freeCalls.isEmpty, "mounted session must not be freed")
  _ = window
}

@MainActor
func runScenarioB_DisconnectWhileParkedFreesSession() {
  stub.reset()
  let vc = OriginStartup()
  let parkedPtr = UnsafeMutableRawPointer(bitPattern: 0xCAFE_BABE)!
  stub.nextStatus = ExactOriginWaiting
  stub.nextSession = parkedPtr

  let window = makeHostWindow(for: vc, size: CGSize(width: 390, height: 844))
  setLayoutSize(window, vc, .zero)

  stub.nextStatus = ExactOriginReady
  stub.savedSignal?(stub.savedContext, stub.savedAttempt)
  drainMainQueue()
  check(vc.mounted == nil && stub.freeCalls.isEmpty, "session must be parked before disconnect")

  // Disconnect while parked -> MUST free parkedPtr cleanly!
  let dummyScene = unsafeBitCast(NSObject(), to: UIScene.self)
  vc.sceneDidDisconnect(dummyScene)
  check(
    stub.freeCalls.count == 1 && stub.freeCalls[0] == parkedPtr,
    "disconnect while parked MUST call exact_session_free(parkedPtr) once, got \(stub.freeCalls)"
  )
  check(vc.mounted == nil, "mounted must stay nil after disconnect")
  _ = window
}

@MainActor
func runScenarioC_ResizeRefusalOnUnparkDisposesHost() {
  stub.reset()
  let vc = OriginStartup()
  let refusedPtr = UnsafeMutableRawPointer(bitPattern: 0xFEED_FACE)!
  stub.nextStatus = ExactOriginWaiting
  stub.nextSession = refusedPtr
  stub.resizeShouldSucceed = false

  let window = makeHostWindow(for: vc, size: CGSize(width: 390, height: 844))
  setLayoutSize(window, vc, .zero)

  stub.nextStatus = ExactOriginReady
  stub.savedSignal?(stub.savedContext, stub.savedAttempt)
  drainMainQueue()

  setLayoutSize(window, vc, CGSize(width: 375, height: 812))

  check(vc.mounted == nil, "refused resize must not leave mounted host")
  check(stub.disposedHosts == 1, "refused resize must dispose SessionView")
  check(stub.freeCalls.count == 1 && stub.freeCalls[0] == refusedPtr, "refused resize must free session")
  check(stub.witnesses.last == "refused", "expected refused witness, got \(stub.witnesses)")
  _ = window
}

@main
struct OriginPrelayoutTests {
  @MainActor
  static func main() {
    runScenarioA_ParkThenMount()
    runScenarioB_DisconnectWhileParkedFreesSession()
    runScenarioC_ResizeRefusalOnUnparkDisposesHost()
    print("ORIGIN_PRELAYOUT_PARKED_TESTS_PASSED")
  }
}
"#;

fn compile_simulator_binary(dir: &Path, origin_startup_source: &str) -> PathBuf {
    let origin_path = dir.join("OriginStartup.swift");
    let harness_path = dir.join("Harness.swift");
    let bin_path = dir.join("origin_prelayout_sim");
    fs::write(&origin_path, origin_startup_source).expect("write OriginStartup.swift");
    fs::write(&harness_path, HARNESS_SWIFT).expect("write Harness.swift");

    let sdk_out = Command::new("xcrun")
        .args(["--sdk", "iphonesimulator", "--show-sdk-path"])
        .output()
        .expect("xcrun --show-sdk-path");
    assert!(
        sdk_out.status.success(),
        "iphonesimulator SDK unavailable: {}",
        String::from_utf8_lossy(&sdk_out.stderr)
    );
    let sdk = String::from_utf8_lossy(&sdk_out.stdout).trim().to_owned();
    let arch = if cfg!(target_arch = "aarch64") {
        "arm64-apple-ios16.0-simulator"
    } else {
        "x86_64-apple-ios16.0-simulator"
    };
    let compile = Command::new("xcrun")
        .args([
            "--sdk",
            "iphonesimulator",
            "swiftc",
            "-O",
            "-parse-as-library",
            "-sdk",
            &sdk,
            "-target",
            arch,
            origin_path.to_str().unwrap(),
            harness_path.to_str().unwrap(),
            "-o",
            bin_path.to_str().unwrap(),
        ])
        .output()
        .expect("compile origin_prelayout_sim");
    assert!(
        compile.status.success(),
        "swiftc failed:\n{}",
        String::from_utf8_lossy(&compile.stderr)
    );
    bin_path
}

struct SimulatorLease {
    udid: String,
    booted_by_us: bool,
}

impl Drop for SimulatorLease {
    fn drop(&mut self) {
        if self.booted_by_us {
            let _ = Command::new("xcrun")
                .args(["simctl", "shutdown", &self.udid])
                .output();
        }
    }
}

fn acquire_simulator() -> Option<SimulatorLease> {
    let out = Command::new("xcrun")
        .args(["simctl", "list", "devices", "available", "-j"])
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let json: serde_json::Value = serde_json::from_slice(&out.stdout).ok()?;
    let devices = json.get("devices")?.as_object()?;
    let mut fallback_iphone: Option<String> = None;
    for (runtime, list) in devices {
        if !runtime.contains("iOS") {
            continue;
        }
        let Some(arr) = list.as_array() else {
            continue;
        };
        for dev in arr {
            if !dev
                .get("isAvailable")
                .and_then(|v| v.as_bool())
                .unwrap_or(false)
            {
                continue;
            }
            let Some(udid) = dev.get("udid").and_then(|v| v.as_str()) else {
                continue;
            };
            let state = dev.get("state").and_then(|v| v.as_str()).unwrap_or("");
            let name = dev.get("name").and_then(|v| v.as_str()).unwrap_or("");
            if state == "Booted" && name.contains("iPhone") {
                return Some(SimulatorLease {
                    udid: udid.to_owned(),
                    booted_by_us: false,
                });
            }
            if fallback_iphone.is_none() && name.contains("iPhone") {
                fallback_iphone = Some(udid.to_owned());
            }
        }
    }
    let udid = fallback_iphone?;
    let boot = Command::new("xcrun")
        .args(["simctl", "boot", &udid])
        .output()
        .ok()?;
    if !boot.status.success()
        && !String::from_utf8_lossy(&boot.stderr)
            .contains("Unable to boot device in current state: Booted")
    {
        return None;
    }
    let ready = Command::new("xcrun")
        .args(["simctl", "bootstatus", &udid, "-b"])
        .output()
        .ok()?;
    if !ready.status.success() {
        let _ = Command::new("xcrun")
            .args(["simctl", "shutdown", &udid])
            .output();
        return None;
    }
    Some(SimulatorLease {
        udid,
        booted_by_us: true,
    })
}

#[test]
fn origin_startup_parks_ready_session_before_layout_and_frees_on_disconnect() {
    let source = fs::read_to_string(repo_root().join("apple/swift/OriginStartup.swift"))
        .expect("read OriginStartup.swift");
    let tmp = tempfile::tempdir().expect("tempdir");
    let bin = compile_simulator_binary(tmp.path(), &source);

    let Some(sim) = acquire_simulator() else {
        eprintln!(
            "no available iPhone Simulator runtime; verified iphonesimulator compilation only"
        );
        return;
    };
    let run = Command::new("xcrun")
        .args(["simctl", "spawn", &sim.udid, bin.to_str().unwrap()])
        .output()
        .expect("simctl spawn origin_prelayout_sim");
    let stdout = String::from_utf8_lossy(&run.stdout);
    let stderr = String::from_utf8_lossy(&run.stderr);
    assert!(
        run.status.success(),
        "origin_prelayout_sim failed:\nstdout:\n{stdout}\nstderr:\n{stderr}"
    );
    assert!(
        stdout.contains("ORIGIN_PRELAYOUT_PARKED_TESTS_PASSED"),
        "missing pass sentinel:\n{stdout}"
    );
}

#[test]
fn seeded_parked_session_leak_on_disconnect_is_refused() {
    let source = fs::read_to_string(repo_root().join("apple/swift/OriginStartup.swift"))
        .expect("read OriginStartup.swift");
    let seeded = source.replacen("exact_session_free(pending)", "_ = pending", 1);
    assert_ne!(
        seeded, source,
        "seed must drop exact_session_free(pending) in sceneDidDisconnect"
    );
    let tmp = tempfile::tempdir().expect("tempdir");
    let bin = compile_simulator_binary(tmp.path(), &seeded);

    let Some(sim) = acquire_simulator() else {
        return;
    };
    let run = Command::new("xcrun")
        .args(["simctl", "spawn", &sim.udid, bin.to_str().unwrap()])
        .output()
        .expect("simctl spawn seeded origin_prelayout_sim");
    assert!(
        !run.status.success(),
        "seeded parked-session leak MUST fail the Simulator lifecycle harness"
    );
    let stderr = String::from_utf8_lossy(&run.stderr);
    assert!(
        stderr.contains("disconnect while parked MUST call exact_session_free"),
        "expected seeded disconnect-leak failure message, got stderr:\n{stderr}"
    );
}
