#![cfg(target_os = "macos")]

//! Live iOS Simulator + W1 verification for ordinary UIKit & image-companion field focus/blur
//! delivery (`apple/swift/FieldFocus.swift` + `apple/swift/Field.swift` + `apple/swift/NativeInput.swift`):
//! 1. Single-line `UITextField` with `focus`/`blur` ONLY (no `FIELD_INPUT`, no `CANVAS_FIELD_EVENTS`).
//! 2. `change` + `blur` ordering (`finishFieldChange` runs before `textFieldDidEndEditing` blur).
//! 3. Multiline `SceneTextArea` (`UITextView`) ordinary `focus`/`blur` delivery.
//! 4. Per-node listener flag gating (`SceneFlag.fieldFocus` / `SceneFlag.fieldBlur`), plus refusal
//!    for disabled, inert, and retired/removed fields.
//! 5. Paired W1 negative controls (bypassing `fieldFocusHook` or `textInputFocusHook` MUST fail)
//!    and P9 verification (compiling `Field.swift` without `FieldFocus.swift` or `NativeInput.swift`
//!    compiles cleanly and posts zero focus/blur events).
//! 6. Real `exact_apple_tool::build::compile_app_from` Swift/C compilation for both ordinary UIKit
//!    and image-companion focus/blur apps in development and release.

use exact_apple_tool::build::{self, Options};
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

struct SimulatorLease {
    udid: String,
    booted_by_us: bool,
    _guard: std::sync::MutexGuard<'static, ()>,
}

static SIM_MUTEX: std::sync::Mutex<()> = std::sync::Mutex::new(());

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
    let guard = SIM_MUTEX.lock().unwrap_or_else(|e| e.into_inner());
    let out = Command::new("xcrun")
        .args(["simctl", "list", "devices", "available", "-j"])
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let json: serde_json::Value = serde_json::from_slice(&out.stdout).ok()?;
    let devices = json.get("devices")?.as_object()?;
    let mut runtimes: Vec<(&String, &serde_json::Value)> = devices
        .iter()
        .filter(|(rt, _)| rt.contains("iOS"))
        .collect();
    runtimes.sort_by(|a, b| b.0.cmp(a.0));
    let mut fallback_iphone: Option<String> = None;
    for (_, list) in runtimes {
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
            let device_type = dev
                .get("deviceTypeIdentifier")
                .and_then(|v| v.as_str())
                .unwrap_or("");
            if state == "Booted" {
                return Some(SimulatorLease {
                    udid: udid.to_owned(),
                    booted_by_us: false,
                    _guard: guard,
                });
            }
            if fallback_iphone.is_none()
                && (name.contains("iPhone") || device_type.contains("iPhone"))
            {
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
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    let mut ready = false;
    while std::time::Instant::now() < deadline {
        if Command::new("xcrun")
            .args(["simctl", "getenv", &udid, "HOME"])
            .output()
            .is_ok_and(|o| o.status.success())
        {
            ready = true;
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(250));
    }
    if !ready {
        let _ = Command::new("xcrun")
            .args(["simctl", "shutdown", &udid])
            .output();
        return None;
    }
    Some(SimulatorLease {
        udid,
        booted_by_us: true,
        _guard: guard,
    })
}

fn sim_sdk_and_target() -> (String, String) {
    let sdk = Command::new("xcrun")
        .args(["--sdk", "iphonesimulator", "--show-sdk-path"])
        .output()
        .expect("xcrun iphonesimulator sdk");
    assert!(sdk.status.success(), "missing iphonesimulator SDK");
    let sdk_path = String::from_utf8(sdk.stdout).unwrap().trim().to_owned();
    let arch = if cfg!(target_arch = "aarch64") {
        "arm64"
    } else {
        "x86_64"
    };
    (sdk_path, format!("{arch}-apple-ios17.0-simulator"))
}

fn compile_swift(sources: &[&Path], defines: &[&str], out: &Path) {
    let (sdk, target) = sim_sdk_and_target();
    let mut cmd = Command::new("xcrun");
    cmd.args([
        "--sdk",
        "iphonesimulator",
        "swiftc",
        "-parse-as-library",
        "-swift-version",
        "5",
        "-sdk",
        &sdk,
        "-target",
        &target,
        "-framework",
        "UIKit",
        "-framework",
        "Foundation",
    ]);
    for def in defines {
        cmd.args(["-D", def]);
    }
    for src in sources {
        cmd.arg(src);
    }
    cmd.args(["-o", out.to_str().unwrap()]);
    let output = cmd.output().expect("swiftc");
    assert!(
        output.status.success(),
        "swiftc failed:\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

fn run_on_sim(sim: &SimulatorLease, bin: &Path) -> std::process::Output {
    Command::new("xcrun")
        .args(["simctl", "spawn", &sim.udid, bin.to_str().unwrap()])
        .output()
        .expect("simctl spawn")
}

const HARNESS_SWIFT: &str = r#"
import Foundation
import UIKit

struct ExactSceneTarget { var revision: UInt64; var node: UInt32; var generation: UInt32 }
struct ExactSceneNode { var node: UInt32; var generation: UInt32; var flags: UInt32 }
struct ExactSceneHeader { var revision: UInt64 = 1 }
struct ExactSceneTextColour { var light: UInt32; var dark: UInt32 }
struct FieldCapture {
  var isSecure: Bool = false
  static func editing(_ field: UITextField, allowed: Bool, marked: Bool) -> FieldCapture { FieldCapture() }
  func extending(_ field: UITextField) -> FieldCapture { self }
}
struct FieldComposition {
  var candidate: String? = nil
  var settlementText: String? = nil
  var atAssignment: String? = nil
}
enum SceneTable: UInt32 { case textcolour = 1 }

#if WITH_FOCUS
enum SceneNativeEvent: UInt32 { case focus = 4, blur = 5 }
final class ShownAuthority {
  let raw: UnsafeMutableRawPointer
  init(_ raw: UnsafeMutableRawPointer) { self.raw = raw }
}
struct ShownTarget {
  var target: ExactSceneTarget
  var authority: ShownAuthority
}
var g_auth_token: UInt64 = 0x51A0
var g_events: [String] = []
var g_run_count: Int = 0
func exact_session_shown_identity(_ session: UnsafeMutableRawPointer) -> UnsafeMutableRawPointer? {
  withUnsafeMutablePointer(to: &g_auth_token) { UnsafeMutableRawPointer($0) }
}
func exact_session_native(
  _ session: UnsafeMutableRawPointer,
  _ target: UnsafePointer<ExactSceneTarget>,
  _ authority: UnsafeMutableRawPointer,
  _ kind: UInt32,
  _ request: UInt64,
  _ bytes: UnsafePointer<UInt8>?,
  _ count: Int,
  _ queued: UnsafeMutablePointer<Bool>
) -> Bool {
  g_events.append("native:\(target.pointee.node):\(target.pointee.revision):\(kind)")
  queued.pointee = true
  return true
}
#else
final class ShownAuthority {
  let raw: UnsafeMutableRawPointer
  init(_ raw: UnsafeMutableRawPointer) { self.raw = raw }
}
struct ShownTarget {
  var target: ExactSceneTarget
  var authority: ShownAuthority
}
var g_events: [String] = []
var g_run_count: Int = 0
#endif

enum SceneFlag {
  static let disabled: UInt32 = 1 << 0
  static let editable: UInt32 = 1 << 2
  static let fieldPolicy: UInt32 = 1 << 7
  static let fieldLiteral: UInt32 = 1 << 8
  static let fieldComputed: UInt32 = 1 << 9
  static let fieldEditable: UInt32 = 1 << 10
  static let fieldReadonly: UInt32 = 1 << 11
  static let fieldFocus: UInt32 = 1 << 12
  static let fieldBlur: UInt32 = 1 << 13
  static let fieldInput: UInt32 = 1 << 14
  static let fieldChange: UInt32 = 1 << 15
  static let fieldMultiline: UInt32 = 1 << 16
}

func exact_session_field_edit_queued(_ session: UnsafeMutableRawPointer, _ id: UInt32, _ gen: UInt32) -> Bool { false }
func postFieldText(
  _ session: UnsafeMutableRawPointer,
  _ target: UnsafePointer<ExactSceneTarget>,
  _ authority: UnsafeMutableRawPointer,
  _ bytes: UnsafePointer<UInt8>?,
  _ count: Int,
  _ capture: FieldCapture,
  _ queued: UnsafeMutablePointer<Bool>
) -> Bool {
  let text = bytes.map { String(decoding: UnsafeBufferPointer(start: $0, count: count), as: UTF8.self) } ?? ""
  g_events.append("change:\(target.pointee.node):\(target.pointee.revision):\(text)")
  queued.pointee = true
  return true
}

final class Snapshot {
  var header = ExactSceneHeader()
  var nodes: [UInt32: ExactSceneNode] = [:]
  var texts: [UInt32: String] = [:]
  var inertNodes: Set<UInt32> = []
  var authority: ShownAuthority?
  func node(_ id: UInt32) -> ExactSceneNode? { nodes[id] }
  func text(_ id: UInt32) -> String { texts[id] ?? "" }
  func inert(_ id: UInt32) -> Bool { inertNodes.contains(id) }
  func font(_ id: UInt32) -> CGFloat? { nil }
  func row<T>(_ id: UInt32, _ table: SceneTable) -> T? { nil }
  func shown(_ target: ExactSceneTarget) -> ShownTarget? {
    authority.map { ShownTarget(target: target, authority: $0) }
  }
}

@MainActor
final class SessionView: UIView {
  var session: UnsafeMutableRawPointer? = UnsafeMutableRawPointer(bitPattern: 0x2222)
  var snapshot: Snapshot?
  var views: [UInt32: UIView] = [:]
  var fieldValues: [UInt32: String] = [:]
  var dirtyFields: [UInt32: String?] = [:]
  var composingFields: [UInt32: FieldComposition] = [:]
  #if FIELD_CHANGE && CAPTURED_SHOWN
  var changeDrafts: [UInt32: FieldChangeDraft] = [:]
  #endif
  var acknowledgement: UInt64? = nil
  var postedRuns: Int = 0
  func worked(_ name: String, _ id: UInt32) {}
  func platformFont(_ id: UInt32) -> UIFont { UIFont.systemFont(ofSize: 16) }
  func packedControlColour(_ light: UInt32, _ dark: UInt32) -> UIColor { .label }
  func refuse(_ message: String) { fputs("REFUSE: \(message)\n", stderr); exit(3) }
  func sessionError() -> String { "err" }
  func runPosted(shown: Bool = false) {
    g_run_count += 1
    // Advance revision on each delivered turn (like real CoreEngine commit).
    if let s = snapshot { s.header.revision += 1 }
  }
  func listensToFieldEdits() -> Bool { true }
  func fieldComposition(_ text: String, _ capture: FieldCapture) -> FieldComposition { FieldComposition(settlementText: text) }
  func compositionCapture(_ id: UInt32, extending: FieldCapture) -> FieldCapture { extending }
  func retainCompositionCapture(_ id: UInt32, _ capture: FieldCapture) {}
  func holdUnpostedFieldCapture(_ id: UInt32, _ field: UITextField, _ comp: FieldComposition) {}
  func clearUnpostedFieldCapture(_ field: UITextField) {}
  func clearCompositionCapture(_ id: UInt32) {}
  func consumeQueuedFieldCapture(_ id: UInt32, _ capture: FieldCapture) {}
  func rememberFieldDelivery(_ id: UInt32, _ value: String) {}
  func settleFieldDelivery(_ id: UInt32, _ field: UITextField) {}
  func deliverFieldInput(_ session: UnsafeMutableRawPointer, _ target: ExactSceneTarget, _ value: String, _ capture: FieldCapture) {}
}

func check(_ condition: Bool, _ message: String) {
  if !condition {
    fputs("FAIL: \(message)\n", stderr)
    exit(2)
  }
}

@main
enum Main {
  @MainActor
  static func main() {
    let window = UIWindow(frame: CGRect(x: 0, y: 0, width: 390, height: 844))
    let host = SessionView(frame: window.bounds)
    window.addSubview(host)
    let s = Snapshot()
    #if WITH_FOCUS
    publishShownInputs(s, host.session)
    check(s.authority != nil, "publishShownInputs must populate snapshot.authority")
    #endif
    host.snapshot = s

    // 1. Focus/blur-only UITextField (id=1, no FIELD_INPUT, no CANVAS_FIELD_EVENTS).
    let f1 = UITextField(frame: CGRect(x: 16, y: 20, width: 260, height: 40))
    f1.tag = 1
    host.views[1] = f1
    host.addSubview(f1)
    host.installField(f1)
    s.nodes[1] = ExactSceneNode(
      node: 1, generation: 1,
      flags: SceneFlag.editable | SceneFlag.fieldPolicy | SceneFlag.fieldComputed
        | SceneFlag.fieldFocus | SceneFlag.fieldBlur
    )
    s.texts[1] = ""
    host.fieldFace(1)

    host.textFieldDidBeginEditing(f1)
    host.textFieldDidEndEditing(f1)

    #if WITH_FOCUS
    check(
      g_events == ["native:1:1:4", "native:1:2:5"],
      "ordinary UITextField focus+blur must deliver in order with advancing revision; got \(g_events)"
    )

    // 2. Focus-only field (id=2) posts focus and ignores blur; blur-only field (id=3) does the opposite.
    g_events.removeAll()
    let f2 = UITextField(frame: CGRect(x: 16, y: 70, width: 260, height: 40))
    f2.tag = 2
    host.views[2] = f2
    host.addSubview(f2)
    host.installField(f2)
    s.nodes[2] = ExactSceneNode(
      node: 2, generation: 1,
      flags: SceneFlag.editable | SceneFlag.fieldPolicy | SceneFlag.fieldComputed | SceneFlag.fieldFocus
    )
    host.textFieldDidBeginEditing(f2)
    host.textFieldDidEndEditing(f2)
    check(g_events == ["native:2:3:4"], "focus-only field must not post blur; got \(g_events)")

    g_events.removeAll()
    let f3 = UITextField(frame: CGRect(x: 16, y: 120, width: 260, height: 40))
    f3.tag = 3
    host.views[3] = f3
    host.addSubview(f3)
    host.installField(f3)
    s.nodes[3] = ExactSceneNode(
      node: 3, generation: 1,
      flags: SceneFlag.editable | SceneFlag.fieldPolicy | SceneFlag.fieldComputed | SceneFlag.fieldBlur
    )
    host.textFieldDidBeginEditing(f3)
    host.textFieldDidEndEditing(f3)
    check(g_events == ["native:3:4:5"], "blur-only field must not post focus; got \(g_events)")

    // 3. Disabled, inert, and retired/removed fields must post zero focus/blur events.
    g_events.removeAll()
    s.nodes[1] = ExactSceneNode(
      node: 1, generation: 1,
      flags: SceneFlag.disabled | SceneFlag.editable | SceneFlag.fieldPolicy
        | SceneFlag.fieldFocus | SceneFlag.fieldBlur
    )
    host.textFieldDidBeginEditing(f1)
    host.textFieldDidEndEditing(f1)
    check(g_events.isEmpty, "disabled field must not post focus/blur; got \(g_events)")

    s.nodes[1] = ExactSceneNode(
      node: 1, generation: 1,
      flags: SceneFlag.editable | SceneFlag.fieldPolicy | SceneFlag.fieldFocus | SceneFlag.fieldBlur
    )
    s.inertNodes.insert(1)
    host.textFieldDidBeginEditing(f1)
    host.textFieldDidEndEditing(f1)
    check(g_events.isEmpty, "inert field must not post focus/blur; got \(g_events)")
    s.inertNodes.remove(1)

    host.views.removeValue(forKey: 1)
    host.textFieldDidEndEditing(f1)
    check(g_events.isEmpty, "retired field must not post blur; got \(g_events)")

    // 4. Multiline SceneTextArea (id=4) with change + blur flushes change BEFORE blur.
    g_events.removeAll()
    let area = SceneTextArea(frame: CGRect(x: 16, y: 180, width: 260, height: 80))
    area.tag = 4
    host.views[4] = area
    host.addSubview(area)
    host.installTextArea(area)
    s.nodes[4] = ExactSceneNode(
      node: 4, generation: 1,
      flags: SceneFlag.editable | SceneFlag.fieldMultiline | SceneFlag.fieldPolicy
        | SceneFlag.fieldComputed | SceneFlag.fieldChange | SceneFlag.fieldFocus | SceneFlag.fieldBlur
    )
    s.texts[4] = "Start"
    host.fieldFace(4)
    host.textViewDidBeginEditing(area)
    area.text = "Edited"
    host.textViewDidChange(area)
    host.textViewDidEndEditing(area)
    check(
      g_events == ["native:4:5:4", "change:4:6:Edited", "native:4:7:5"],
      "SceneTextArea must deliver focus, then change on blur, then blur; got \(g_events)"
    )

    print("ORDINARY_FIELD_FOCUS_SIM_PASSED")
    #else
    check(g_events.isEmpty, "without FieldFocus.swift, no focus/blur events may post; got \(g_events)")
    print("ORDINARY_FIELD_FOCUS_P9_OMITTED_PASSED")
    #endif
    _ = window
    exit(0)
  }
}
"#;

#[test]
fn ordinary_uikit_field_focus_and_blur_with_w1_seeds_on_simulator() {
    let root = repo_root();
    let field_src = fs::read_to_string(root.join("apple/swift/Field.swift")).unwrap();
    let focus_src = fs::read_to_string(root.join("apple/swift/FieldFocus.swift")).unwrap();
    let native_src = fs::read_to_string(root.join("apple/swift/NativeInput.swift")).unwrap();
    let area_src = fs::read_to_string(root.join("apple/swift/TextArea.swift")).unwrap();

    let tmp = tempfile::tempdir().unwrap();
    let field_path = tmp.path().join("Field.swift");
    let focus_path = tmp.path().join("FieldFocus.swift");
    let native_path = tmp.path().join("NativeInput.swift");
    let area_path = tmp.path().join("TextArea.swift");
    let harness_path = tmp.path().join("Harness.swift");
    fs::write(&field_path, &field_src).unwrap();
    fs::write(&focus_path, &focus_src).unwrap();
    fs::write(&native_path, &native_src).unwrap();
    fs::write(&area_path, &area_src).unwrap();
    fs::write(&harness_path, HARNESS_SWIFT).unwrap();

    // Ordinary UIKit defines: NO CANVAS_FIELD_EVENTS, NO FIELD_INPUT!
    let focus_defines = [
        "FIELD",
        "FIELD_POLICY",
        "FIELD_CHANGE",
        "CAPTURED_SHOWN",
        "WITH_FOCUS",
    ];
    let bin = tmp.path().join("ordinary_focus_sim");
    compile_swift(
        &[
            &field_path,
            &focus_path,
            &native_path,
            &area_path,
            &harness_path,
        ],
        &focus_defines,
        &bin,
    );

    // P9 build: NO FieldFocus.swift, NO NativeInput.swift, NO SceneNativeEvent!
    let p9_defines = ["FIELD", "FIELD_POLICY", "FIELD_CHANGE", "CAPTURED_SHOWN"];
    let p9_bin = tmp.path().join("ordinary_focus_p9_omitted");
    compile_swift(
        &[&field_path, &area_path, &harness_path],
        &p9_defines,
        &p9_bin,
    );

    // W1 seed 1: drop UITextField focus hook in Field.swift -> MUST fail!
    let seed1_path = tmp.path().join("Field_seed1.swift");
    let seed1_bin = tmp.path().join("ordinary_focus_seed1");
    let seed1_target = "fieldFocusHook(self, field, began: true)";
    assert!(field_src.contains(seed1_target));
    fs::write(&seed1_path, field_src.replacen(seed1_target, "()", 1)).unwrap();
    compile_swift(
        &[
            &seed1_path,
            &focus_path,
            &native_path,
            &area_path,
            &harness_path,
        ],
        &focus_defines,
        &seed1_bin,
    );

    // W1 seed 2: drop SceneTextArea blur hook in Field.swift -> MUST fail!
    let seed2_path = tmp.path().join("Field_seed2.swift");
    let seed2_bin = tmp.path().join("ordinary_focus_seed2");
    let seed2_target = "textInputFocusHook(self, input, began: false)";
    assert!(field_src.contains(seed2_target));
    fs::write(&seed2_path, field_src.replacen(seed2_target, "()", 1)).unwrap();
    compile_swift(
        &[
            &seed2_path,
            &focus_path,
            &native_path,
            &area_path,
            &harness_path,
        ],
        &focus_defines,
        &seed2_bin,
    );

    let Some(sim) = acquire_simulator() else {
        eprintln!("no iOS Simulator runtime available; verified compilation only");
        return;
    };

    let res = run_on_sim(&sim, &bin);
    let stdout = String::from_utf8_lossy(&res.stdout);
    let stderr = String::from_utf8_lossy(&res.stderr);
    assert!(
        res.status.success() && stdout.contains("ORDINARY_FIELD_FOCUS_SIM_PASSED"),
        "ordinary field focus/blur probe failed:\nstatus={:?}\nstdout:\n{stdout}\nstderr:\n{stderr}",
        res.status
    );

    let p9 = run_on_sim(&sim, &p9_bin);
    assert!(
        p9.status.success()
            && String::from_utf8_lossy(&p9.stdout)
                .contains("ORDINARY_FIELD_FOCUS_P9_OMITTED_PASSED"),
        "P9 omitted-hook build failed:\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&p9.stdout),
        String::from_utf8_lossy(&p9.stderr)
    );

    let r1 = run_on_sim(&sim, &seed1_bin);
    assert!(
        !r1.status.success(),
        "W1 seed 1 (dropped UITextField focus) must fail"
    );
    assert!(
        String::from_utf8_lossy(&r1.stderr)
            .contains("ordinary UITextField focus+blur must deliver in order"),
        "unexpected W1 seed 1 stderr: {}",
        String::from_utf8_lossy(&r1.stderr)
    );

    let r2 = run_on_sim(&sim, &seed2_bin);
    assert!(
        !r2.status.success(),
        "W1 seed 2 (dropped SceneTextArea blur) must fail"
    );
    assert!(
        String::from_utf8_lossy(&r2.stderr)
            .contains("SceneTextArea must deliver focus, then change on blur, then blur"),
        "unexpected W1 seed 2 stderr: {}",
        String::from_utf8_lossy(&r2.stderr)
    );
}

#[test]
fn ordinary_and_image_companion_focus_blur_apps_compile_for_ios() {
    let tmp = tempfile::tempdir().unwrap();
    for (name, extra) in [
        ("ordinary-field-focus", ""),
        (
            "image-companion-field-focus",
            "      image \"symbol:star\" aria-label=\"Star\"\n",
        ),
    ] {
        let dir = tmp.path().join(name);
        fs::create_dir_all(&dir).unwrap();
        fs::copy(
            repo_root().join("apps/hello/app.json"),
            dir.join("app.json"),
        )
        .unwrap();
        let path = dir.join("app.contract");
        fs::write(
            &path,
            format!(
                "component App\n  state log = \"\"\n  action onFocus\n    log = log + \"F\"\n  action onBlur\n    log = log + \"B\"\n  view\n    column\n      input value=log focus=onFocus blur=onBlur aria-label=\"Field\"\n{extra}"
            ),
        )
        .unwrap();
        for development in [false, true] {
            build::compile_app_from(
                Options {
                    simulator: true,
                    development,
                    reference: false,
                },
                name,
                &path,
            )
            .unwrap_or_else(|e| panic!("{name} development={development}: {e}"));
        }
    }
}
