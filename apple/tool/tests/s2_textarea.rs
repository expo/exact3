#![cfg(target_os = "macos")]

//! Automated iOS Simulator + W1 verification for LLP 1245.000 Slice S2 (Multiline `textarea`):
//! compiles the real production `apple/swift/Field.swift` + `apple/swift/TextArea.swift`
//! for `iphonesimulator` and executes them on a real iOS Simulator via `xcrun simctl spawn`,
//! each paired with W1 negative controls:
//! 1. Shared `TextInputView` protocol conformance across `UITextField` and `SceneTextArea` (`UITextView`).
//! 2. Controlled value sync, newline preservation, placeholder visibility & tint colour, font/ink/alignment/direction styling.
//! 3. IME composition guard (`markedTextRange != nil`): engine value assignment during active composition
//!    postpones overwriting live marked text until composition ends, then settles cleanly.
//! 4. Readonly (`SceneFlag.fieldReadonly`) and disabled (`SceneFlag.disabled`) gating via `textView(_:shouldChangeTextIn:replacementText:)`
//!    and `textInputApplyEnabled`.
//! 5. Input, change-only (draft flushed on blur), and focus/blur native event posting + `resetRecycledInput` cleanup.
//! 6. Paired W1 negative controls:
//!    - Bypassing the `markedTextRange != nil` IME composition guard in `Field.swift` MUST fail the IME test.
//!    - Bypassing `isEditable` readonly gating in `TextArea.swift` MUST fail the readonly gate test.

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

fn sim_sdk() -> String {
    let out = Command::new("xcrun")
        .args(["--sdk", "iphonesimulator", "--show-sdk-path"])
        .output()
        .expect("xcrun --sdk iphonesimulator --show-sdk-path");
    assert!(out.status.success());
    String::from_utf8(out.stdout).unwrap().trim().to_owned()
}

fn sim_target() -> String {
    let arch = std::env::consts::ARCH;
    let swift_arch = if arch == "aarch64" { "arm64" } else { "x86_64" };
    format!("{swift_arch}-apple-ios16.0-simulator")
}

fn run_on_sim(sim: &SimulatorLease, bin: &Path) -> std::process::Output {
    Command::new("xcrun")
        .args(["simctl", "spawn", &sim.udid, bin.to_str().unwrap()])
        .output()
        .expect("simctl spawn")
}

fn compile_swift(files: &[&Path], defines: &[&str], out_bin: &Path) {
    let sdk = sim_sdk();
    let triple = sim_target();
    let mut args = vec![
        "swiftc".to_owned(),
        "-parse-as-library".to_owned(),
        "-sdk".to_owned(),
        sdk,
        "-target".to_owned(),
        triple,
        "-swift-version".to_owned(),
        "5".to_owned(),
    ];
    for def in defines {
        args.push("-D".to_owned());
        args.push((*def).to_owned());
    }
    for file in files {
        args.push(file.to_str().unwrap().to_owned());
    }
    args.push("-o".to_owned());
    args.push(out_bin.to_str().unwrap().to_owned());
    let out = Command::new("xcrun")
        .args(&args)
        .output()
        .expect("run swiftc");
    assert!(
        out.status.success(),
        "swiftc failed:\n{}",
        String::from_utf8_lossy(&out.stderr)
    );
}

const TEXTAREA_HARNESS_SWIFT: &str = r#"
import Foundation
import UIKit

enum SceneTable: UInt32 { case fieldhints = 1, textcolour = 2 }
enum SceneNativeEvent: UInt32 { case focus = 4, blur = 5 }
enum SceneFlag {
  static let pressable: UInt32 = 1 << 0
  static let editable: UInt32 = 1 << 1
  static let focusable: UInt32 = 1 << 2
  static let scrolls: UInt32 = 1 << 3
  static let disabled: UInt32 = 1 << 4
  static let fieldPolicy: UInt32 = 1 << 5
  static let fieldLiteral: UInt32 = 1 << 6
  static let fieldComputed: UInt32 = 1 << 7
  static let fieldEditable: UInt32 = 1 << 8
  static let fieldReadonly: UInt32 = 1 << 9
  static let fieldInput: UInt32 = 1 << 10
  static let fieldChange: UInt32 = 1 << 11
  static let fieldFocus: UInt32 = 1 << 12
  static let fieldBlur: UInt32 = 1 << 13
  static let fieldKey: UInt32 = 1 << 14
  static let nativeHover: UInt32 = 1 << 15
  static let fieldSubmit: UInt32 = 1 << 16
  static let authoredInert: UInt32 = 1 << 17
  static let layoutRtl: UInt32 = 1 << 18
  static let fieldMultiline: UInt32 = 1 << 19
}
struct ExactSceneHeader { var revision: UInt64 = 1; var generation: UInt32 = 1 }
struct ExactSceneTarget { var revision: UInt64; var node: UInt32; var generation: UInt32 }
struct ExactSceneNode { var node: UInt32; var generation: UInt32; var flags: UInt32 }
struct ExactSceneTextColour { var light: UInt32; var dark: UInt32 }
struct ExactSceneFieldHints {
  var capitalization: UInt32 = 1
  var keyboard: UInt32 = 0
  var returnkey: UInt32 = 0
  var content: UInt32 = 0
  var correction_off: UInt32 = 0
  var spelling_off: UInt32 = 0
  var secure: UInt32 = 0
  var coloured: UInt32 = 0
  var light: UInt32 = 0
  var dark: UInt32 = 0
  var pad_top: Float = 0
  var pad_right: Float = 0
  var pad_bottom: Float = 0
  var pad_left: Float = 0
}
var g_active_snapshot: Snapshot?
func exact_snapshot_side_text(
  _ raw: UnsafeMutableRawPointer, _ table: UInt32, _ id: UInt64, _ count: UnsafeMutablePointer<Int>
) -> UnsafePointer<UInt8>? {
  let text = g_active_snapshot?.placeholders[UInt32(id)] ?? ""
  let utf8 = Array(text.utf8)
  count.pointee = utf8.count
  guard !utf8.isEmpty else { return nil }
  let buf = UnsafeMutablePointer<UInt8>.allocate(capacity: utf8.count)
  buf.initialize(from: utf8, count: utf8.count)
  return UnsafePointer(buf)
}
func stringBytes(_ read: (UnsafeMutablePointer<Int>) -> UnsafePointer<UInt8>?) -> String {
  var count = 0
  guard let ptr = read(&count), count > 0 else { return "" }
  return String(decoding: UnsafeBufferPointer(start: ptr, count: count), as: UTF8.self)
}
func field_capitalization(_ v: UInt32) -> UITextAutocapitalizationType {
  v == 0 ? .none : .sentences
}
func field_keyboard(_ v: UInt32) -> UIKeyboardType { v == 5 ? .emailAddress : .default }
func field_returnkey(_ v: UInt32) -> UIReturnKeyType { v == 1 ? .done : .default }
func fieldContent(_ v: UInt32) -> UITextContentType? { nil }
final class ShownAuthority {
  let raw = OpaquePointer(bitPattern: 0x100)!
}
struct ShownTarget {
  let target: ExactSceneTarget
  let authority = ShownAuthority()
}
struct NativeTarget {
  let target: ExactSceneTarget
}
struct FieldCapture {
  var isSecure: Bool { false }
  static func editing(_ field: UITextField, allowed: Bool, marked: Bool) -> Self { Self() }
  func extending(_ field: UITextField) -> Self { self }
}
struct FieldComposition {
  var candidate: String?
  var atAssignment: String?
  var settlementText: String? { atAssignment ?? candidate }
}
func fieldComposition(_ text: String, _ capture: FieldCapture) -> FieldComposition {
  FieldComposition(candidate: text)
}
func exact_session_field_edit_queued(
  _ session: UnsafeMutableRawPointer, _ id: UInt32, _ generation: UInt32
) -> Bool { false }

var g_posted_texts: [(UInt32, String)] = []
var g_posted_focus: [(UInt32, SceneNativeEvent)] = []

func postFieldText(
  _ session: UnsafeMutableRawPointer, _ target: UnsafePointer<ExactSceneTarget>,
  _ identity: OpaquePointer, _ bytes: UnsafePointer<UInt8>?, _ count: Int,
  _ capture: FieldCapture, _ queued: UnsafeMutablePointer<Bool>
) -> Bool {
  let text = bytes.map { String(decoding: UnsafeBufferPointer(start: $0, count: count), as: UTF8.self) } ?? ""
  g_posted_texts.append((target.pointee.node, text))
  queued.pointee = true
  return true
}

final class Snapshot {
  let raw = UnsafeMutableRawPointer.allocate(byteCount: 1, alignment: 1)
  deinit { raw.deallocate() }
  var header = ExactSceneHeader()
  var nodes: [UInt32: ExactSceneNode] = [:]
  var texts: [UInt32: String] = [:]
  var fonts: [UInt32: Float] = [:]
  var colours: [UInt32: ExactSceneTextColour] = [:]
  var hints: [UInt32: ExactSceneFieldHints] = [:]
  var placeholders: [UInt32: String] = [:]
  var inertIds = Set<UInt32>()

  func node(_ id: UInt32) -> ExactSceneNode? { nodes[id] }
  func text(_ id: UInt32) -> String { texts[id] ?? "" }
  func font(_ id: UInt32) -> Float? { fonts[id] }
  func inert(_ id: UInt32) -> Bool { inertIds.contains(id) }
  func shown(_ target: ExactSceneTarget) -> ShownTarget? { ShownTarget(target: target) }
  func nativeTarget(_ id: UInt32) -> NativeTarget? {
    nodes[id].map { NativeTarget(target: ExactSceneTarget(revision: header.revision, node: id, generation: $0.generation)) }
  }
  func row<T>(_ id: UInt32, _ table: SceneTable) -> T? {
    switch table {
    case .fieldhints: return hints[id] as? T
    case .textcolour: return colours[id] as? T
    }
  }
}

final class SessionView: UIView {
  var session: UnsafeMutableRawPointer? = UnsafeMutableRawPointer.allocate(byteCount: 8, alignment: 8)
  var snapshot: Snapshot? = Snapshot()
  var views: [UInt32: UIView] = [:]
  var fieldValues: [UInt32: String] = [:]
  var dirtyFields: [UInt32: String?] = [:]
  var changeDrafts: [UInt32: FieldChangeDraft] = [:]
  var composingFields: [UInt32: FieldComposition] = [:]
  var postedRuns = 0
  var acknowledgement: CFRunLoopObserver?

  deinit { session?.deallocate() }
  func worked(_ kind: String, _ id: UInt32) {}
  func listensToFieldEdits() -> Bool { true }
  func refuse(_ msg: String) {}
  func sessionError() -> String { "err" }
  func runPosted(shown: Bool = false) {}
  func platformFont(_ id: UInt32) -> UIFont {
    UIFont.systemFont(ofSize: CGFloat(snapshot?.font(id) ?? 16))
  }
  func packedControlColour(_ light: UInt32, _ dark: UInt32) -> UIColor {
    UIColor(
      red: CGFloat(light >> 24 & 255) / 255,
      green: CGFloat(light >> 16 & 255) / 255,
      blue: CGFloat(light >> 8 & 255) / 255,
      alpha: CGFloat(light & 255) / 255
    )
  }
  func deliverFieldInput(
    _ session: UnsafeMutableRawPointer, _ target: ExactSceneTarget, _ delivered: String,
    _ capture: FieldCapture
  ) {
    guard let shown = snapshot?.shown(target) else { settleFields(); return }
    _ = deliverText(shown, delivered, capture: capture)
  }
  func nativeInput(_ target: NativeTarget, _ kind: SceneNativeEvent) {
    g_posted_focus.append((target.target.node, kind))
  }
  func compositionCapture(_ id: UInt32, extending capture: FieldCapture) -> FieldCapture { capture }
  func retainCompositionCapture(_ id: UInt32, _ capture: FieldCapture) {}
  func clearCompositionCapture(_ id: UInt32) {}
  func consumeQueuedFieldCapture(_ id: UInt32, _ capture: FieldCapture) {}
  func rememberFieldDelivery(_ id: UInt32, _ value: String) {}
  func settleFieldDelivery(_ id: UInt32, _ field: UITextField) {}
  func holdUnpostedFieldCapture(_ id: UInt32, _ field: UITextField, _ composition: FieldComposition) {}
  func unpostedFieldCapture(_ field: UITextField, matching value: String) -> FieldCapture? { nil }
  func clearUnpostedFieldCapture(_ field: UITextField) {}
  func applyTextInputHints(_ id: UInt32, _ input: TextInputView) -> Bool {
    guard let snapshot, let r = snapshot.hints[id] else { return false }
    let value = snapshot.placeholders[id] ?? ""
    let colour = r.coloured != 0 ? packedControlColour(r.light, r.dark) : nil
    input.textInputSetPlaceholder(value, colour: colour)
    return input.textInputApplyTraits(
      r.capitalization == 0 ? .none : .sentences,
      nil,
      r.keyboard == 5 ? .emailAddress : .default,
      r.returnkey == 1 ? .done : .default,
      nil,
      r.correction_off != 0 ? .no : .default,
      r.spelling_off != 0 ? .no : .default,
      r.secure != 0
    )
  }
  func textInputAlignmentFor(_ id: UInt32) -> NSTextAlignment? { .natural }
}

@main
@MainActor
struct TextAreaProbeMain {
  nonisolated static func check(_ cond: Bool, _ msg: String) {
    if !cond {
      fputs("FAIL: \(msg)\n", stderr)
      exit(2)
    }
  }

  static func main() {
    let window = UIWindow(frame: CGRect(x: 0, y: 0, width: 390, height: 844))
    let host = SessionView(frame: window.bounds)
    window.addSubview(host)
    window.isHidden = false
    window.layoutIfNeeded()
    let s = host.snapshot!
    g_active_snapshot = s

    // 1. Mount both SceneTextField (id=1) and SceneTextArea/UITextView (id=2) side by side.
    let single = SceneTextField(frame: CGRect(x: 16, y: 20, width: 280, height: 48))
    single.tag = 1
    host.views[1] = single
    host.addSubview(single)
    host.installField(single)
    s.nodes[1] = ExactSceneNode(
      node: 1, generation: 1,
      flags: SceneFlag.editable | SceneFlag.fieldPolicy | SceneFlag.fieldComputed | SceneFlag.fieldInput
    )
    s.hints[1] = ExactSceneFieldHints(
      pad_top: 14, pad_right: 14, pad_bottom: 14, pad_left: 14
    )
    s.placeholders[1] = "Search"
    s.texts[1] = "Single"
    host.fieldFace(1)
    check(single.text == "Single", "UITextField initial controlled sync failed")
    let bounds = CGRect(x: 0, y: 0, width: 280, height: 48)
    let expectedUniform = CGRect(x: 14, y: 14, width: 252, height: 20)
    check(
      single.textRect(forBounds: bounds) == expectedUniform,
      "SceneTextField textRect(forBounds:) must apply CSS padding=14; got \(single.textRect(forBounds: bounds))"
    )
    check(
      single.editingRect(forBounds: bounds) == expectedUniform,
      "SceneTextField editingRect(forBounds:) must apply CSS padding=14; got \(single.editingRect(forBounds: bounds))"
    )
    let phUniform = single.placeholderRect(forBounds: bounds)
    check(
      abs(phUniform.minX - expectedUniform.minX) < 0.01
        && abs(phUniform.width - expectedUniform.width) < 0.01
        && phUniform.minY >= expectedUniform.minY - 0.01
        && phUniform.maxY <= expectedUniform.maxY + 0.01,
      "SceneTextField placeholderRect(forBounds:) must align inside textRect without double-insetting; got \(phUniform) for textRect \(expectedUniform)"
    )
    // Asymmetric padding updates live on the same mounted SceneTextField.
    s.hints[1] = ExactSceneFieldHints(
      pad_top: 8, pad_right: 20, pad_bottom: 10, pad_left: 16
    )
    host.fieldFace(1)
    let expectedAsym = CGRect(x: 16, y: 8, width: 244, height: 30)
    let phAsym = single.placeholderRect(forBounds: bounds)
    check(
      single.textRect(forBounds: bounds) == expectedAsym
        && single.editingRect(forBounds: bounds) == expectedAsym
        && abs(phAsym.minX - expectedAsym.minX) < 0.01
        && abs(phAsym.width - expectedAsym.width) < 0.01
        && phAsym.minY >= expectedAsym.minY - 0.01
        && phAsym.maxY <= expectedAsym.maxY + 0.01,
      "SceneTextField asymmetric padding mismatch: text=\(single.textRect(forBounds: bounds)) edit=\(single.editingRect(forBounds: bounds)) ph=\(phAsym)"
    )
    // Tiny and zero bounds clamp cleanly without returning CGRect.null or negative extents.
    for tiny in [CGRect.zero, CGRect(x: 0, y: 0, width: 10, height: 6)] {
      let tr = single.textRect(forBounds: tiny)
      let er = single.editingRect(forBounds: tiny)
      check(
        !tr.isNull && tr.width >= 0 && tr.height >= 0 && !er.isNull && er.width >= 0 && er.height >= 0,
        "SceneTextField must clamp insets on tiny bounds \(tiny): tr=\(tr) er=\(er)"
      )
    }
    // Recycling resets textInsets back to .zero.
    host.resetRecycledInput(1, single)
    check(
      single.textInsets == .zero && single.textRect(forBounds: bounds) == bounds,
      "resetRecycledInput must clear SceneTextField.textInsets"
    )
    s.hints[1] = nil
    s.texts[1] = "Single"
    host.fieldFace(1)

    let area = SceneTextArea(frame: CGRect(x: 16, y: 80, width: 300, height: 120))
    area.tag = 2
    host.views[2] = area
    host.addSubview(area)
    host.installTextArea(area)
    s.nodes[2] = ExactSceneNode(
      node: 2, generation: 1,
      flags: SceneFlag.editable | SceneFlag.fieldMultiline | SceneFlag.fieldPolicy
        | SceneFlag.fieldComputed | SceneFlag.fieldInput | SceneFlag.fieldFocus | SceneFlag.fieldBlur
    )
    s.fonts[2] = 18
    s.colours[2] = ExactSceneTextColour(light: 0x112233FF, dark: 0x112233FF)
    s.hints[2] = ExactSceneFieldHints(capitalization: 1, keyboard: 0, returnkey: 0, coloured: 1, light: 0x8899AAFF, dark: 0x8899AAFF)
    s.placeholders[2] = "Write, then fold"
    s.texts[2] = ""
    host.fieldFace(2)
    area.layoutIfNeeded()
    check(area.font?.pointSize == 18, "textarea font size must sync to 18pt")

    // Placeholder is visible when text is empty, and hides once multiline text is synced.
    let placeholderLabel = area.subviews.compactMap { $0 as? UILabel }.first
    check(placeholderLabel != nil, "SceneTextArea must host placeholder UILabel")
    check(placeholderLabel?.isHidden == false, "placeholder must be visible when textarea text is empty")
    check(placeholderLabel?.text == "Write, then fold", "placeholder text mismatch")

    // 2. Controlled multiline value sync with embedded newlines hides placeholder.
    s.texts[2] = "Line 1\nLine 2"
    host.fieldFace(2)
    check(area.text == "Line 1\nLine 2", "textarea must preserve embedded newlines; got \(String(describing: area.text))")
    check(placeholderLabel?.isHidden == true, "placeholder must hide when textarea has text")

    // 3. Focus, multiline edit input delivery, and blur events.
    host.textViewDidBeginEditing(area)
    check(g_posted_focus.last?.0 == 2 && g_posted_focus.last?.1 == .focus, "textarea focus event must post")
    area.text = "Line 1\nLine 2\nLine 3"
    host.textViewDidChange(area)
    check(
      g_posted_texts.last?.0 == 2 && g_posted_texts.last?.1 == "Line 1\nLine 2\nLine 3",
      "textarea edit must post full multiline string; got \(g_posted_texts)"
    )
    host.textViewDidEndEditing(area)
    check(g_posted_focus.last?.0 == 2 && g_posted_focus.last?.1 == .blur, "textarea blur event must post")

    // 4. IME composition guard (`markedTextRange != nil`): engine echo/assignment during active
    //    IME composition MUST NOT overwrite the live marked text until composition finishes!
    s.texts[2] = "Line 1\nLine 2\nLine 3"
    let observer = NotificationCenter.default.addObserver(
      forName: NSTextStorage.didProcessEditingNotification, object: area.textStorage, queue: nil
    ) { _ in check(false, "echoing a multiline edit rewrote text storage") }
    host.fieldFace(2)
    NotificationCenter.default.removeObserver(observer)
    host.settleFields()
    area.becomeFirstResponder()
    area.setMarkedText("nihao", selectedRange: NSRange(location: 5, length: 0))
    check(area.markedTextRange != nil, "UITextView must have active markedTextRange for IME guard check")
    // Drain the edit turn produced by `setMarkedText` (mirrors engine answering the composition edit).
    host.settleFields()
    let markedSnapshot = area.text ?? ""
    s.texts[2] = "EngineOverwrite"
    host.fieldFace(2)
    host.settleFields()
    check(
      area.text == markedSnapshot,
      "IME markedTextRange != nil MUST block engine overwrite during composition; got \(String(describing: area.text))"
    )
    // Ending composition via unmarkText + selection change releases the postponed engine value.
    area.unmarkText()
    host.textViewDidChangeSelection(area)
    RunLoop.main.run(until: Date().addingTimeInterval(0.05))
    check(
      area.text == "EngineOverwrite",
      "after IME composition ends, postponed engine value must settle; got \(String(describing: area.text))"
    )

    // 5. Readonly & disabled gating (`isEditable`, `shouldChangeTextIn`).
    s.nodes[2] = ExactSceneNode(
      node: 2, generation: 1,
      flags: SceneFlag.editable | SceneFlag.fieldMultiline | SceneFlag.fieldPolicy
        | SceneFlag.fieldComputed | SceneFlag.fieldReadonly
    )
    area.textInputApplyEnabled(true, editable: true, readonly: true)
    check(area.isEditable == false, "readonly textarea must set UITextView.isEditable = false")
    check(
      host.textView(area, shouldChangeTextIn: NSRange(location: 0, length: 0), replacementText: "x") == false,
      "readonly textarea must refuse text changes in delegate"
    )
    area.textInputApplyEnabled(false, editable: true, readonly: false)
    check(area.isEditable == false && area.isUserInteractionEnabled == false, "disabled textarea must disable editing and interaction")

    // 6. Change-only textarea (id=3): edits stage draft without immediate post, then flush on blur.
    let changeArea = SceneTextArea(frame: CGRect(x: 16, y: 220, width: 300, height: 100))
    changeArea.tag = 3
    host.views[3] = changeArea
    host.addSubview(changeArea)
    host.installTextArea(changeArea)
    s.nodes[3] = ExactSceneNode(
      node: 3, generation: 1,
      flags: SceneFlag.editable | SceneFlag.fieldMultiline | SceneFlag.fieldPolicy
        | SceneFlag.fieldComputed | SceneFlag.fieldChange
    )
    s.texts[3] = "Initial"
    host.fieldFace(3)
    let countBefore = g_posted_texts.count
    host.textViewDidBeginEditing(changeArea)
    changeArea.text = "Initial\nEdited"
    host.textViewDidChange(changeArea)
    check(g_posted_texts.count == countBefore, "change-only textarea must defer post until blur")
    host.textViewDidEndEditing(changeArea)
    check(
      g_posted_texts.count == countBefore + 1 && g_posted_texts.last?.0 == 3
        && g_posted_texts.last?.1 == "Initial\nEdited",
      "change-only textarea must flush draft on blur; got \(g_posted_texts)"
    )

    // 7. Row recycling cleanup via shared resetRecycledInput clears SceneTextArea state.
    host.resetRecycledInput(3, changeArea)
    check(changeArea.text == "", "resetRecycledInput must clear SceneTextArea text")
    check(host.fieldValues[3] == nil && host.dirtyFields[3] == nil, "resetRecycledInput must clear session field maps")

    _ = window
    print("S2_TEXTAREA_SIM_PASSED")
    exit(0)
  }
}
"#;

#[test]
fn textarea_shared_protocol_ime_readonly_and_w1_seeds_on_simulator_1245_s2() {
    let root = repo_root();
    let field_src = fs::read_to_string(root.join("apple/swift/Field.swift")).unwrap();
    let area_src = fs::read_to_string(root.join("apple/swift/TextArea.swift")).unwrap();

    let tmp = tempfile::tempdir().unwrap();
    let field_path = tmp.path().join("Field.swift");
    let area_path = tmp.path().join("TextArea.swift");
    let harness_path = tmp.path().join("Harness.swift");
    let bin = tmp.path().join("s2_textarea_bin");

    fs::write(&field_path, &field_src).unwrap();
    fs::write(&area_path, &area_src).unwrap();
    fs::write(&harness_path, TEXTAREA_HARNESS_SWIFT).unwrap();

    let defines = [
        "FIELD",
        "FIELD_POLICY",
        "FIELD_INPUT",
        "FIELD_CHANGE",
        "NATIVE_HINTS",
        "CAPTURED_SHOWN",
        "CANVAS_FIELD_EVENTS",
    ];
    compile_swift(&[&field_path, &area_path, &harness_path], &defines, &bin);

    // W1 negative control 3: ignoring SceneTextField.textInsets in textRect(forBounds:)
    // MUST fail the CSS padding check on the iOS Simulator.
    let seeded_pad = field_src.replacen(
        "insetTextRect(super.textRect(forBounds: bounds))",
        "super.textRect(forBounds: bounds)",
        1,
    );
    assert_ne!(
        seeded_pad, field_src,
        "W1 SceneTextField textRect anchor must exist in Field.swift"
    );
    let seed_pad_path = tmp.path().join("FieldSeedPad.swift");
    let seed_pad_bin = tmp.path().join("s2_textarea_seed_pad");
    fs::write(&seed_pad_path, &seeded_pad).unwrap();
    compile_swift(
        &[&seed_pad_path, &area_path, &harness_path],
        &defines,
        &seed_pad_bin,
    );

    // W1 negative control 1: bypassing the `input.markedTextRange != nil` IME guard in Field.swift
    // MUST fail the active IME composition test.
    let seeded_ime = field_src.replacen("if input.markedTextRange != nil {", "if false {", 1);
    assert_ne!(
        seeded_ime, field_src,
        "W1 IME composition guard anchor must exist in Field.swift"
    );
    let seed_ime_path = tmp.path().join("FieldSeedIme.swift");
    let seed_ime_bin = tmp.path().join("s2_textarea_seed_ime");
    fs::write(&seed_ime_path, &seeded_ime).unwrap();
    compile_swift(
        &[&seed_ime_path, &area_path, &harness_path],
        &defines,
        &seed_ime_bin,
    );

    // W1 negative control 2: ignoring `readonly` in TextArea.swift `textInputApplyEnabled`
    // MUST fail the readonly `isEditable == false` check.
    let seeded_ro = area_src.replacen(
        "let canEdit = enabled && editable && !readonly",
        "let canEdit = enabled && editable",
        1,
    );
    assert_ne!(
        seeded_ro, area_src,
        "W1 readonly anchor must exist in TextArea.swift"
    );
    let seed_ro_path = tmp.path().join("TextAreaSeedRo.swift");
    let seed_ro_bin = tmp.path().join("s2_textarea_seed_ro");
    fs::write(&seed_ro_path, &seeded_ro).unwrap();
    compile_swift(
        &[&field_path, &seed_ro_path, &harness_path],
        &defines,
        &seed_ro_bin,
    );

    let Some(sim) = acquire_simulator() else {
        eprintln!("no iOS Simulator runtime available; verified compilation only");
        return;
    };

    let res = run_on_sim(&sim, &bin);
    let stdout = String::from_utf8_lossy(&res.stdout);
    let stderr = String::from_utf8_lossy(&res.stderr);
    assert!(
        res.status.success() && stdout.contains("S2_TEXTAREA_SIM_PASSED"),
        "S2 TextArea simulator probe failed:\nstatus={:?}\nstdout:\n{stdout}\nstderr:\n{stderr}",
        res.status
    );

    let res_ime = run_on_sim(&sim, &seed_ime_bin);
    assert!(
        !res_ime.status.success(),
        "W1 negative control 1 (bypassing IME markedTextRange guard) MUST fail"
    );
    let ime_err = String::from_utf8_lossy(&res_ime.stderr);
    assert!(
        ime_err.contains("IME markedTextRange != nil MUST block engine overwrite"),
        "unexpected W1 IME seed stderr: {ime_err}"
    );

    let res_ro = run_on_sim(&sim, &seed_ro_bin);
    assert!(
        !res_ro.status.success(),
        "W1 negative control 2 (ignoring readonly on UITextView.isEditable) MUST fail"
    );
    let ro_err = String::from_utf8_lossy(&res_ro.stderr);
    assert!(
        ro_err.contains("readonly textarea must set UITextView.isEditable = false"),
        "unexpected W1 readonly seed stderr: {ro_err}"
    );

    let res_pad = run_on_sim(&sim, &seed_pad_bin);
    assert!(
        !res_pad.status.success(),
        "W1 negative control 3 (ignoring SceneTextField.textInsets) MUST fail"
    );
    let pad_err = String::from_utf8_lossy(&res_pad.stderr);
    assert!(
        pad_err.contains("SceneTextField textRect(forBounds:) must apply CSS padding=14"),
        "unexpected W1 padding seed stderr: {pad_err}"
    );
}

#[test]
fn appearance_none_padded_input_selects_native_hints_without_placeholder() {
    let padded = contract::compile(
        r##"component App
  state q = ""
  action edit(v: string)
    q = v
  view
    input appearance="none" padding=14 background-color="#f1f5f9" value=q input=edit aria-label="Search"
"##,
    )
    .unwrap();
    assert!(exact_apple_tool::selection::native_hints(&padded));
    let classed = contract::compile(
        r##"style BoxField
  appearance="none"
  padding=14
component App
  state q = ""
  action edit(v: string)
    q = v
  view
    input class=BoxField value=q input=edit aria-label="Search"
"##,
    )
    .unwrap();
    assert!(exact_apple_tool::selection::native_hints(&classed));
    let auto_padded = contract::compile(
        r##"component App
  state q = ""
  action edit(v: string)
    q = v
  view
    input padding=14 value=q input=edit aria-label="Search"
"##,
    )
    .unwrap();
    assert!(!exact_apple_tool::selection::native_hints(&auto_padded));
    for app in ["hello", "notes"] {
        let plan =
            contract::compile_path(&repo_root().join(format!("apps/{app}/app.contract"))).unwrap();
        assert!(!exact_apple_tool::selection::native_hints(&plan), "{app}");
    }
}
