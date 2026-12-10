#![cfg(target_os = "macos")]

//! Automated iOS Simulator regression tests for Wave 1 Apple host fixes (`LLP 1241`):
//! compiles the real production Swift files (`Style.swift`, `App.swift`, `Dialogs.swift`,
//! `Applier.swift`, `ModalPresent.swift`) for `iphonesimulator` and executes them on a real
//! iOS Simulator via `xcrun simctl spawn` to verify:
//! 1. `Style.swift` `sceneHit` respects `layer.zPosition` ordering (descending `zPosition`,
//!    reverse subview tie-breaking, zero-allocation fast path).
//! 2. `App.swift` `ScreenController.fitViewport` applies keyboard avoidance even when
//!    `viewport-fit="cover"` is true while keeping full-bleed geometry when keyboard is closed.
//! 3. `Dialogs.swift` updates open `UIAlertAction.isEnabled` in place when only `disabled`
//!    changes, still refuses structural action-list edits, and retries `DialogHost.show()` when
//!    the presenting controller is mid-transition.
//! 4. `Applier.swift` `SessionView.dispose()` clears held delegates/caches/collections cleanly.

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
            if state == "Booted" {
                return Some(SimulatorLease {
                    udid: udid.to_owned(),
                    booted_by_us: false,
                    _guard: guard,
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

const STYLE_HARNESS_SWIFT: &str = r#"
import Foundation
import UIKit

typealias SceneScrollBase = UIScrollView
func isSceneScrollSurface(_ view: UIView) -> Bool { view is SceneScroll }
func hasGestureBridge(_ view: UIView) -> Bool { false }

struct ExactScenePaintOrder { var node: UInt32 = 0; var rank: Int32 = 0 }
struct ExactSceneClipRect { var x: Float = 0; var y: Float = 0; var width: Float = 0; var height: Float = 0 }
struct ExactSceneSlop { var top: Float = 0; var left: Float = 0; var bottom: Float = 0; var right: Float = 0 }
struct ExactSceneTextColour { var light: UInt32 = 0; var dark: UInt32 = 0 }
struct ExactScenePaint {
  var background_light: UInt32 = 0; var background_dark: UInt32 = 0
  var top: Float = 0; var right: Float = 0; var bottom: Float = 0; var left: Float = 0
  var top_light: UInt32 = 0; var top_dark: UInt32 = 0
  var right_light: UInt32 = 0; var right_dark: UInt32 = 0
  var bottom_light: UInt32 = 0; var bottom_dark: UInt32 = 0
  var left_light: UInt32 = 0; var left_dark: UInt32 = 0
  var top_left_x: Float = 0; var top_left_y: Float = 0
  var top_right_x: Float = 0; var top_right_y: Float = 0
  var bottom_right_x: Float = 0; var bottom_right_y: Float = 0
  var bottom_left_x: Float = 0; var bottom_left_y: Float = 0
}
enum SceneTable { case paintorder, cliprect, slop, textcolour, paint }
enum SceneFlag {
  static let pressable: UInt32 = 1 << 0
  static let editable: UInt32 = 1 << 1
}
struct ExactSceneNode {
  var node: UInt32
  var flags: UInt32
  var frame: CGRect
}
final class Snapshot {
  var nodes: [UInt32: ExactSceneNode] = [:]
  func node(_ id: UInt32) -> ExactSceneNode? { nodes[id] }
  func row<T>(_ id: UInt32, _ table: SceneTable) -> T? { nil }
  func parent(_ id: UInt32) -> Int64 { -1 }
  func children(_ id: UInt32) -> [UInt32] { [] }
}
final class SessionView: UIView {
  var snapshot: Snapshot? = Snapshot()
  var views: [UInt32: UIView] = [:]
  var layers: [UInt32: CALayer] = [:]
  var paintCache: [ObjectIdentifier: (ExactScenePaint, CGSize, Int)] = [:]
  var inkCache: [UInt64: UIColor] = [:]
  var paintOrderNodes = Set<UInt32>()
  func placement(_ id: UInt32) -> (UIView, CGRect)? { nil }
  func takePooledLayer() -> CALayer? { nil }
  func poolRemovedLayer(_ layer: CALayer) {}
  func frameLayer(_ layer: CALayer, _ rect: CGRect) { layer.frame = rect }
  func placeLayer(_ layer: CALayer, below: CALayer, in parent: CALayer) {}
  override func hitTest(_ point: CGPoint, with event: UIEvent?) -> UIView? {
    sceneHit(self, point, event)
  }
}

@main
@MainActor
struct StyleHitTestMain {
  static func check(_ cond: Bool, _ msg: String) {
    if !cond {
      fputs("FAIL: \(msg)\n", stderr)
      exit(2)
    }
  }

  static func main() {
    let host = SessionView(frame: CGRect(x: 0, y: 0, width: 200, height: 200))

    // 1. Sibling with higher layer.zPosition added EARLIER in subviews must win hitTest.
    let elevated = SceneControl(frame: CGRect(x: 20, y: 20, width: 100, height: 100))
    elevated.tag = 1
    elevated.layer.zPosition = 10

    let lower = SceneControl(frame: CGRect(x: 20, y: 20, width: 100, height: 100))
    lower.tag = 2
    lower.layer.zPosition = 0

    host.addSubview(elevated)
    host.addSubview(lower)

    let hit1 = host.hitTest(CGPoint(x: 60, y: 60), with: nil)
    check(hit1 === elevated, "higher zPosition child must win hitTest; got tag=\(hit1?.tag ?? -1)")

    // 2. Negative zPosition behind default (0) loses even when added LATER.
    let negative = SceneControl(frame: CGRect(x: 20, y: 20, width: 100, height: 100))
    negative.tag = 3
    negative.layer.zPosition = -5
    host.addSubview(negative)
    elevated.layer.zPosition = 0
    let hit2 = host.hitTest(CGPoint(x: 60, y: 60), with: nil)
    check(hit2 === lower, "zPosition 0 must beat later sibling with zPosition -5; got tag=\(hit2?.tag ?? -1)")

    // 3. Equal zPosition preserves reverse subview order (later sibling wins).
    negative.layer.zPosition = 5
    elevated.layer.zPosition = 5
    let hit3 = host.hitTest(CGPoint(x: 60, y: 60), with: nil)
    check(hit3 === negative, "equal zPosition must prefer later subview; got tag=\(hit3?.tag ?? -1)")

    // 4. All zPosition == 0 fast path preserves reverse subview order.
    elevated.layer.zPosition = 0
    lower.layer.zPosition = 0
    negative.layer.zPosition = 0
    let hit4 = host.hitTest(CGPoint(x: 60, y: 60), with: nil)
    check(hit4 === negative, "all zero zPosition must prefer later subview; got tag=\(hit4?.tag ?? -1)")

    print("STYLE_ZPOSITION_HITTEST_PASSED")
    exit(0)
  }
}
"#;

#[test]
fn style_hittest_respects_layer_zposition_and_refuses_unsorted_seed() {
    let sdk = sim_sdk();
    let triple = sim_target();
    let style_src = fs::read_to_string(repo_root().join("apple/swift/Style.swift")).unwrap();

    let compile = |dir: &Path, src: &str, name: &str| -> PathBuf {
        let style_path = dir.join("Style.swift");
        let harness_path = dir.join("Harness.swift");
        let bin_path = dir.join(name);
        fs::write(&style_path, src).unwrap();
        fs::write(&harness_path, STYLE_HARNESS_SWIFT).unwrap();
        let out = Command::new("xcrun")
            .args([
                "swiftc",
                "-parse-as-library",
                "-sdk",
                &sdk,
                "-target",
                &triple,
                "-swift-version",
                "5",
                style_path.to_str().unwrap(),
                harness_path.to_str().unwrap(),
                "-o",
                bin_path.to_str().unwrap(),
            ])
            .output()
            .expect("compile style hitTest harness");
        assert!(
            out.status.success(),
            "swiftc failed:\n{}",
            String::from_utf8_lossy(&out.stderr)
        );
        bin_path
    };

    let tmp = tempfile::tempdir().unwrap();
    let bin = compile(tmp.path(), &style_src, "style_hit");
    let seeded_src = style_src.replacen(
        "if subviews.count > 1 && subviews.contains(where: { $0.layer.zPosition != 0 })",
        "if false",
        1,
    );
    assert_ne!(
        seeded_src, style_src,
        "W1 seed anchor must exist in Style.swift"
    );
    let seeded_bin = compile(tmp.path(), &seeded_src, "style_hit_seeded");

    let Some(sim) = acquire_simulator() else {
        eprintln!("no simulator runtime; verified compilation only");
        return;
    };
    let res = run_on_sim(&sim, &bin);
    let stdout = String::from_utf8_lossy(&res.stdout);
    let stderr = String::from_utf8_lossy(&res.stderr);
    assert!(
        res.status.success() && stdout.contains("STYLE_ZPOSITION_HITTEST_PASSED"),
        "style hitTest failed:\nstdout:\n{stdout}\nstderr:\n{stderr}"
    );
    let seeded_res = run_on_sim(&sim, &seeded_bin);
    assert!(
        !seeded_res.status.success(),
        "W1 seeded Style.swift ignoring zPosition MUST fail"
    );
    assert!(
        String::from_utf8_lossy(&seeded_res.stderr)
            .contains("higher zPosition child must win hitTest"),
        "unexpected seeded stderr: {}",
        String::from_utf8_lossy(&seeded_res.stderr)
    );
}

const VIEWPORT_KB_HARNESS_SWIFT: &str = r#"
import Foundation
import UIKit

typealias LaunchAppDelegate = UIResponder
typealias LaunchScreen = UIViewController
func prepareAppTransport(_ screen: ScreenController) {}
func installAppTransport(_ screen: ScreenController, _ view: SessionView) {}

final class FakeKeyboardGuide: UIKeyboardLayoutGuide {
  var overrideFrame: CGRect = .zero
  override var layoutFrame: CGRect { overrideFrame }
}

final class FakeSafeAreaGuide: UILayoutGuide {
  var overrideFrame: CGRect = .zero
  override var layoutFrame: CGRect { overrideFrame }
}

final class FakeRootView: UIView {
  let fakeKeyboard = FakeKeyboardGuide()
  let fakeSafeArea = FakeSafeAreaGuide()
  var overrideSafeAreaInsets = UIEdgeInsets(top: 59, left: 0, bottom: 34, right: 0)
  override var safeAreaInsets: UIEdgeInsets { overrideSafeAreaInsets }
  override var safeAreaLayoutGuide: UILayoutGuide {
    fakeSafeArea.overrideFrame = bounds.inset(by: overrideSafeAreaInsets)
    return fakeSafeArea
  }
  override var keyboardLayoutGuide: UIKeyboardLayoutGuide { fakeKeyboard }
}

final class SessionView: UIView {
  let identity: UInt64
  var viewportCover = true
  var lastResize: CGRect = .zero
  init(
    frame: CGRect, identity: UInt64, openAtCreation: Bool = true,
    exactApp: UnsafeMutableRawPointer? = nil, isPrimary: Bool = true, rooted: Bool = false
  ) {
    self.identity = identity
    super.init(frame: frame)
  }
  required init?(coder: NSCoder) { fatalError("unused") }
  func resize(_ frame: CGRect) -> Bool {
    lastResize = frame
    self.frame = frame
    return true
  }
  func open(_ location: String, launching: Bool = false) {}
  func dispose() {}
  func exportWindowRestorationActivity() -> NSUserActivity? { nil }
  func restoreWindowActivity(_ activity: NSUserActivity) -> Bool { false }
  func syncWindowAuthFence() {}
  func isWindowAtURL(_ url: String) -> Bool { false }
}

@main
@MainActor
struct ViewportKeyboardMain {
  static func check(_ cond: Bool, _ msg: String) {
    if !cond {
      fputs("FAIL: \(msg)\n", stderr)
      exit(2)
    }
  }

  static func main() {
    let controller = ScreenController()
    let root = FakeRootView(frame: CGRect(x: 0, y: 0, width: 390, height: 844))
    controller.view = root
    let window = UIWindow(frame: CGRect(x: 0, y: 0, width: 390, height: 844))
    window.rootViewController = controller
    window.isHidden = false
    window.layoutIfNeeded()

    let session = SessionView(frame: root.bounds, identity: 1)
    controller.sessions = [session]
    root.addSubview(session)

    // 1. Keyboard closed with realistic iOS 15+ home-indicator safe area (kb rests at bottom 34pt):
    //    cover=true MUST remain full-bleed (0,0,390,844) and NOT clip the bottom 34pt.
    root.fakeKeyboard.overrideFrame = CGRect(x: 0, y: 810, width: 390, height: 34)
    controller.fitViewport(session, cover: true)
    check(
      session.lastResize == CGRect(x: 0, y: 0, width: 390, height: 844),
      "cover=true with keyboard closed (resting on 34pt bottom safe area) must stay full-bleed; got \(session.lastResize)"
    )

    // 2. Keyboard open (height=336, minY=508): cover=true MUST shrink bottom edge to kb.minY
    //    while preserving top=0 (full-bleed top edge!).
    root.fakeKeyboard.overrideFrame = CGRect(x: 0, y: 508, width: 390, height: 336)
    controller.fitViewport(session, cover: true)
    check(
      session.lastResize == CGRect(x: 0, y: 0, width: 390, height: 508),
      "cover=true with keyboard open must adjust height to kb.minY (508); got \(session.lastResize)"
    )

    // 3. Keyboard closes again back onto the 34pt bottom safe area: cover=true restores full-bleed 844.
    root.fakeKeyboard.overrideFrame = CGRect(x: 0, y: 810, width: 390, height: 34)
    controller.fitViewport(session, cover: true)
    check(
      session.lastResize == CGRect(x: 0, y: 0, width: 390, height: 844),
      "cover=true after keyboard dismiss must restore full-bleed (844); got \(session.lastResize)"
    )

    // 4. cover=false with keyboard closed keeps safe-area layoutFrame (59..810, height 751).
    controller.fitViewport(session, cover: false)
    let safe = root.safeAreaLayoutGuide.layoutFrame
    check(
      session.lastResize == safe,
      "cover=false with keyboard closed must match safe area \(safe); got \(session.lastResize)"
    )

    // 5. cover=false with keyboard open adjusts safe-area layoutFrame bottom to kb.minY.
    root.fakeKeyboard.overrideFrame = CGRect(x: 0, y: 508, width: 390, height: 336)
    controller.fitViewport(session, cover: false)
    check(
      session.lastResize == CGRect(x: safe.minX, y: safe.minY, width: safe.width, height: 508 - safe.minY),
      "cover=false with keyboard open must adjust safe area height; got \(session.lastResize)"
    )

    // 6. Hardware keyboard shortcut bar (height=78 > 34pt safe area) shrinks cover=true cleanly.
    root.fakeKeyboard.overrideFrame = CGRect(x: 0, y: 766, width: 390, height: 78)
    controller.fitViewport(session, cover: true)
    check(
      session.lastResize == CGRect(x: 0, y: 0, width: 390, height: 766),
      "cover=true with shortcut bar above safe area must adjust height to 766; got \(session.lastResize)"
    )

    // 7. Non-notched device (safeAreaInsets.bottom == 0): closed height=0 stays full-bleed,
    //    open height=260 adjusts height to 584, non-finite frame stays full-bleed.
    root.overrideSafeAreaInsets = UIEdgeInsets(top: 20, left: 0, bottom: 0, right: 0)
    root.fakeKeyboard.overrideFrame = CGRect(x: 0, y: 844, width: 390, height: 0)
    controller.fitViewport(session, cover: true)
    check(
      session.lastResize == CGRect(x: 0, y: 0, width: 390, height: 844),
      "safeBottom==0 closed keyboard must stay full-bleed; got \(session.lastResize)"
    )
    root.fakeKeyboard.overrideFrame = CGRect(x: 0, y: 584, width: 390, height: 260)
    controller.fitViewport(session, cover: true)
    check(
      session.lastResize == CGRect(x: 0, y: 0, width: 390, height: 584),
      "safeBottom==0 open keyboard must adjust height to 584; got \(session.lastResize)"
    )
    root.fakeKeyboard.overrideFrame = CGRect(x: 0, y: CGFloat.nan, width: 390, height: CGFloat.nan)
    controller.fitViewport(session, cover: true)
    check(
      session.lastResize == CGRect(x: 0, y: 0, width: 390, height: 844),
      "non-finite keyboard frame must leave cover=true full-bleed; got \(session.lastResize)"
    )

    _ = window
    print("APP_VIEWPORT_COVER_KEYBOARD_PASSED")
    exit(0)
  }
}
"#;

#[test]
fn viewport_cover_applies_keyboard_avoidance_and_refuses_bypass_seed() {
    let sdk = sim_sdk();
    let triple = sim_target();
    let app_src = fs::read_to_string(repo_root().join("apple/swift/App.swift"))
        .unwrap()
        .replacen(
            "@main\nfinal class AppDelegate",
            "final class AppDelegate",
            1,
        );

    let compile = |dir: &Path, src: &str, name: &str| -> PathBuf {
        let app_path = dir.join("App.swift");
        let harness_path = dir.join("Harness.swift");
        let bin_path = dir.join(name);
        fs::write(&app_path, src).unwrap();
        fs::write(&harness_path, VIEWPORT_KB_HARNESS_SWIFT).unwrap();
        let out = Command::new("xcrun")
            .args([
                "swiftc",
                "-parse-as-library",
                "-sdk",
                &sdk,
                "-target",
                &triple,
                "-swift-version",
                "5",
                "-D",
                "VIEWPORT",
                "-D",
                "REFERENCE",
                app_path.to_str().unwrap(),
                harness_path.to_str().unwrap(),
                "-o",
                bin_path.to_str().unwrap(),
            ])
            .output()
            .expect("compile viewport keyboard harness");
        assert!(
            out.status.success(),
            "swiftc failed:\n{}",
            String::from_utf8_lossy(&out.stderr)
        );
        bin_path
    };

    let tmp = tempfile::tempdir().unwrap();
    let bin = compile(tmp.path(), &app_src, "viewport_kb");
    let seeded_src = app_src.replacen(
        "let area = keyboardAdjustedArea(raw)",
        "let area = cover ? raw : keyboardAdjustedArea(raw)",
        1,
    );
    assert_ne!(
        seeded_src, app_src,
        "W1 seed anchor must exist in App.swift"
    );
    let seeded_bin = compile(tmp.path(), &seeded_src, "viewport_kb_seeded");
    let safe_area_seed_src = app_src.replacen(
        "kb.height > safeBottom + 0.5, kb.minY < safeMaxY - 0.5",
        "kb.height > 0",
        1,
    );
    assert_ne!(
        safe_area_seed_src, app_src,
        "W1 safe-area threshold seed anchor must exist in App.swift"
    );
    let safe_area_seed_bin = compile(tmp.path(), &safe_area_seed_src, "viewport_kb_safe_seed");
    let Some(sim) = acquire_simulator() else {
        eprintln!("no simulator runtime; verified compilation only");
        return;
    };
    let res = run_on_sim(&sim, &bin);
    let stdout = String::from_utf8_lossy(&res.stdout);
    let stderr = String::from_utf8_lossy(&res.stderr);
    assert!(
        res.status.success() && stdout.contains("APP_VIEWPORT_COVER_KEYBOARD_PASSED"),
        "viewport cover keyboard failed:\nstdout:\n{stdout}\nstderr:\n{stderr}"
    );
    let seeded_res = run_on_sim(&sim, &seeded_bin);
    assert!(
        !seeded_res.status.success(),
        "W1 seeded App.swift bypassing keyboard adjustment for cover=true MUST fail"
    );
    assert!(
        String::from_utf8_lossy(&seeded_res.stderr)
            .contains("cover=true with keyboard open must adjust height"),
        "unexpected seeded stderr: {}",
        String::from_utf8_lossy(&seeded_res.stderr)
    );
    let safe_seed_res = run_on_sim(&sim, &safe_area_seed_bin);
    assert!(
        !safe_seed_res.status.success(),
        "W1 seeded App.swift clipping closed safe-area keyboardLayoutGuide MUST fail"
    );
    assert!(
        String::from_utf8_lossy(&safe_seed_res.stderr).contains("resting on 34pt bottom safe area"),
        "unexpected safe-area seeded stderr: {}",
        String::from_utf8_lossy(&safe_seed_res.stderr)
    );
}

const DIALOGS_HARNESS_SWIFT: &str = r#"
import Foundation
import UIKit

func argument(_ name: String) -> String? { nil }
func stringBytes(_ read: (UnsafeMutablePointer<Int>) -> UnsafePointer<UInt8>?) -> String {
  var count = 0
  return String(decoding: UnsafeBufferPointer(start: read(&count), count: count), as: UTF8.self)
}

enum SceneTable: UInt32 { case dialog = 1, dialogpart = 2, invocation = 3 }
enum SceneKind: UInt32 { case box = 1, text = 2, button = 3, field = 4 }
enum SceneFlag { static let disabled: UInt32 = 1 << 0 }
enum SceneNativeEvent: UInt32 { case activate = 1, close = 2, requestclose = 3 }
struct ExactSceneHeader { var session: UInt64 = 1; var revision: UInt64 = 1; var generation: UInt64 = 1 }
struct ExactSceneTarget { var revision: UInt64; var node: UInt32; var generation: UInt32 }
struct NativeTarget { var target: ExactSceneTarget }
struct ExactSceneNode {
  var node: UInt32; var generation: UInt32; var kind: UInt32; var flags: UInt32
  var width: Float; var height: Float
}
struct ExactSceneDialog {
  var node: UInt32; var kind: UInt32; var commanded: UInt32; var closedby: UInt32
}
struct ExactSceneDialogPart {
  var node: UInt32; var owner: UInt32; var part: UInt32; var style: UInt32
}
struct ExactSceneInvocation { var target: UInt32; var command: UInt32 }
struct ExactSceneNativeDecision {
  var request: UInt64 = 0; var node: UInt32 = 0; var generation: UInt32 = 0; var allowed: UInt32 = 0
}
func exact_snapshot_side_text(
  _ raw: UnsafeRawPointer?, _ table: UInt32, _ id: UInt64, _ count: UnsafeMutablePointer<Int>?
) -> UnsafePointer<UInt8>? {
  count?.pointee = 0
  return nil
}
func exact_session_native_decision(
  _ session: UnsafeMutableRawPointer?, _ out: UnsafeMutablePointer<ExactSceneNativeDecision>?
) -> Bool { false }

final class SceneContent: UIView { weak var host: SessionView? }

final class Snapshot {
  let raw = UnsafeMutableRawPointer.allocate(byteCount: 1, alignment: 1)
  deinit { raw.deallocate() }
  var header = ExactSceneHeader()
  var all: [UInt32] = [1, 2, 3, 4]
  var dialogs: [UInt32: ExactSceneDialog] = [:]
  var parts: [UInt32: ExactSceneDialogPart] = [:]
  var nodes: [UInt32: ExactSceneNode] = [:]
  var names: [UInt32: String] = [:]
  var texts: [UInt32: String] = [:]
  var inertNodes: Set<UInt32> = []
  func subtree(_ roots: [UInt32]) -> [UInt32] { all }
  func node(_ id: UInt32) -> ExactSceneNode? { nodes[id] }
  func name(_ id: UInt32) -> String { names[id] ?? "" }
  func text(_ id: UInt32) -> String { texts[id] ?? "" }
  func inert(_ id: UInt32) -> Bool { inertNodes.contains(id) }
  func nativeTarget(_ id: UInt32) -> NativeTarget? {
    nodes[id].map { NativeTarget(target: ExactSceneTarget(revision: header.revision, node: id, generation: $0.generation)) }
  }
  func row<T>(_ id: UInt32, _ table: SceneTable) -> T? {
    switch table {
    case .dialog: return dialogs[id] as? T
    case .dialogpart: return parts[id] as? T
    case .invocation: return nil
    }
  }
}

final class SessionView: UIView {
  var session: UnsafeMutableRawPointer? = UnsafeMutableRawPointer.allocate(byteCount: 1, alignment: 1)
  var snapshot: Snapshot? = Snapshot()
  var views: [UInt32: UIView] = [:]
  var refusals: [String] = []
  var events: [(UInt32, SceneNativeEvent)] = []
  lazy var dialogues = DialogHost(self)
  func worked(_ kind: String, _ id: UInt32) {}
  func refuse(_ msg: String) { refusals.append(msg) }
  @discardableResult func nativeInput(
    _ input: NativeTarget, _ kind: SceneNativeEvent, request: UInt64 = 0, value: String = "",
    reportError: Bool = true
  ) -> Bool {
    events.append((input.target.node, kind))
    return true
  }
}

extension DialogHost {
  func allowsRetiredAlertHandler() -> Bool { false }
  func auditDialogDetached(_ host: SessionView) {}
  func auditDialogInnerCover(_ content: SceneContent) {}
  func auditDialogFocus(_ phase: String, _ labels: [String]) {}
}

final class TransitioningOwner: UIViewController {
  var fakeMoving = false
  override var isBeingPresented: Bool { fakeMoving }
}

@main
@MainActor
struct DialogsMain {
  static func check(_ cond: Bool, _ msg: String) {
    if !cond {
      fputs("FAIL: \(msg)\n", stderr)
      exit(2)
    }
  }

  static func main() {
    let owner = TransitioningOwner()
    owner.view.backgroundColor = .systemBackground
    let window = UIWindow(frame: CGRect(x: 0, y: 0, width: 390, height: 844))
    window.rootViewController = owner
    window.isHidden = false
    window.layoutIfNeeded()

    let host = SessionView(frame: owner.view.bounds)
    owner.view.addSubview(host)
    let s = host.snapshot!
    // Alert dialog id=1 with message node=2 and two actions: Cancel (id=3) and Save (id=4, initially disabled).
    s.dialogs[1] = ExactSceneDialog(node: 1, kind: 0, commanded: 1, closedby: 1)
    s.nodes[1] = ExactSceneNode(node: 1, generation: 1, kind: SceneKind.box.rawValue, flags: 0, width: 300, height: 180)
    s.nodes[2] = ExactSceneNode(node: 2, generation: 1, kind: SceneKind.text.rawValue, flags: 0, width: 280, height: 20)
    s.parts[2] = ExactSceneDialogPart(node: 2, owner: 1, part: 2, style: 0)
    s.texts[2] = "Enter a name"
    s.nodes[3] = ExactSceneNode(node: 3, generation: 1, kind: SceneKind.button.rawValue, flags: 0, width: 80, height: 40)
    s.parts[3] = ExactSceneDialogPart(node: 3, owner: 1, part: 4, style: UInt32(UIAlertAction.Style.cancel.rawValue))
    s.names[3] = "Cancel"
    s.nodes[4] = ExactSceneNode(node: 4, generation: 1, kind: SceneKind.button.rawValue, flags: SceneFlag.disabled, width: 80, height: 40)
    s.parts[4] = ExactSceneDialogPart(node: 4, owner: 1, part: 4, style: UInt32(UIAlertAction.Style.default.rawValue))
    s.names[4] = "Save"

    host.dialogues.refresh(replaced: [])
    // 1. Mid-transition show() retry: owner reports isBeingPresented == true on first show().
    owner.fakeMoving = true
    host.dialogues.show(1)
    check(host.dialogues.controllers[1]?.presentingViewController == nil, "should not present while owner is mid-transition")
    // Transition ends -> scheduled retry presents dialog 1 automatically.
    owner.fakeMoving = false
    RunLoop.main.run(until: Date().addingTimeInterval(0.15))
    guard let alert = host.dialogues.controllers[1] as? UIAlertController,
      alert.presentingViewController != nil
    else {
      check(false, "DialogHost.show() retry did not present alert after transition ended")
      return
    }
    check(alert.actions.count == 2, "expected 2 alert actions")
    check(alert.actions[1].isEnabled == false, "Save action must start disabled")

    // 2. Dynamic toggle of disabled bit on open alert MUST update isEnabled in place without refusing!
    s.nodes[4]!.flags = 0
    host.dialogues.refresh(replaced: [])
    check(host.refusals.isEmpty, "toggling disabled on open alert MUST NOT refuse: \(host.refusals)")
    check(host.dialogues.controllers[1] === alert, "open alert controller must stay intact on disabled toggle")
    check(alert.actions[1].isEnabled == true, "Save action.isEnabled must update to true in place")

    // Toggle back to disabled -> updates to false in place without refusing.
    s.nodes[4]!.flags = SceneFlag.disabled
    host.dialogues.refresh(replaced: [])
    check(host.refusals.isEmpty, "re-disabling action on open alert MUST NOT refuse: \(host.refusals)")
    check(alert.actions[1].isEnabled == false, "Save action.isEnabled must update back to false")

    // 3. Structural change (renaming action title) on open alert MUST still refuse.
    s.names[4] = "Commit"
    host.dialogues.refresh(replaced: [])
    check(
      host.refusals.last?.contains("open alert action list changed") == true,
      "structural action title change on open alert MUST still refuse; got \(host.refusals)"
    )

    _ = window
    print("DIALOGS_DYNAMIC_DISABLED_AND_RETRY_PASSED")
    exit(0)
  }
}
"#;

#[test]
fn dialogs_update_disabled_in_place_and_retry_show_mid_transition() {
    let sdk = sim_sdk();
    let triple = sim_target();
    let dialogs_src = fs::read_to_string(repo_root().join("apple/swift/Dialogs.swift")).unwrap();

    let compile = |dir: &Path, src: &str, name: &str| -> PathBuf {
        let dialogs_path = dir.join("Dialogs.swift");
        let harness_path = dir.join("Harness.swift");
        let bin_path = dir.join(name);
        fs::write(&dialogs_path, src).unwrap();
        fs::write(&harness_path, DIALOGS_HARNESS_SWIFT).unwrap();
        let out = Command::new("xcrun")
            .args([
                "swiftc",
                "-parse-as-library",
                "-sdk",
                &sdk,
                "-target",
                &triple,
                "-swift-version",
                "5",
                "-D",
                "ALERTS",
                dialogs_path.to_str().unwrap(),
                harness_path.to_str().unwrap(),
                "-o",
                bin_path.to_str().unwrap(),
            ])
            .output()
            .expect("compile dialogs harness");
        assert!(
            out.status.success(),
            "swiftc failed:\n{}",
            String::from_utf8_lossy(&out.stderr)
        );
        bin_path
    };

    let tmp = tempfile::tempdir().unwrap();
    let bin = compile(tmp.path(), &dialogs_src, "dialogs_fix");
    // W1 seed 1: hashing disabled bit back into shape must fail on dynamic disabled toggle.
    let seeded_disabled = dialogs_src.replacen(
        "let structuralFlags = (s.node($0.node)?.flags ?? 0) & ~SceneFlag.disabled",
        "let structuralFlags = s.node($0.node)?.flags ?? 0",
        1,
    );
    assert_ne!(
        seeded_disabled, dialogs_src,
        "W1 disabled seed anchor must exist in Dialogs.swift"
    );
    let seeded_disabled_bin = compile(tmp.path(), &seeded_disabled, "dialogs_seeded_disabled");
    // W1 seed 2: removing ownerReady retry guard must fail mid-transition presentation check.
    let seeded_retry = dialogs_src.replacen(
        "let ownerReady =\n      owner.viewIfLoaded?.window != nil && !owner.isBeingPresented && !owner.isBeingDismissed\n      && owner.presentedViewController == nil",
        "let ownerReady = true",
        1,
    );
    assert_ne!(
        seeded_retry, dialogs_src,
        "W1 retry seed anchor must exist in Dialogs.swift"
    );
    let seeded_retry_bin = compile(tmp.path(), &seeded_retry, "dialogs_seeded_retry");

    let Some(sim) = acquire_simulator() else {
        eprintln!("no simulator runtime; verified compilation only");
        return;
    };
    let res = run_on_sim(&sim, &bin);
    let stdout = String::from_utf8_lossy(&res.stdout);
    let stderr = String::from_utf8_lossy(&res.stderr);
    assert!(
        res.status.success() && stdout.contains("DIALOGS_DYNAMIC_DISABLED_AND_RETRY_PASSED"),
        "dialogs test failed:\nstdout:\n{stdout}\nstderr:\n{stderr}"
    );
    let res_dis = run_on_sim(&sim, &seeded_disabled_bin);
    assert!(
        !res_dis.status.success(),
        "W1 seeded Dialogs.swift hashing disabled flag MUST fail"
    );
    assert!(
        String::from_utf8_lossy(&res_dis.stderr)
            .contains("toggling disabled on open alert MUST NOT refuse"),
        "unexpected disabled seed stderr: {}",
        String::from_utf8_lossy(&res_dis.stderr)
    );
    let res_retry = run_on_sim(&sim, &seeded_retry_bin);
    assert!(
        !res_retry.status.success(),
        "W1 seeded Dialogs.swift skipping ownerReady guard MUST fail"
    );
    assert!(
        String::from_utf8_lossy(&res_retry.stderr)
            .contains("should not present while owner is mid-transition"),
        "unexpected retry seed stderr: {}",
        String::from_utf8_lossy(&res_retry.stderr)
    );
}

const DISPOSE_HARNESS_SWIFT: &str = r#"
import Foundation
import UIKit

enum SceneTable: UInt32 { case dialog = 1, dialogpart = 2, invocation = 3 }
enum SceneKind: UInt32 { case box = 1, text = 2, button = 3, field = 4 }
enum SceneFlag { static let disabled: UInt32 = 1 << 0 }
enum SceneNativeEvent: UInt32 { case activate = 1, close = 2, requestclose = 3 }
struct ExactSceneHeader { var session: UInt64 = 1; var revision: UInt64 = 1; var generation: UInt64 = 1 }
struct ExactSceneEntry { var node: UInt32 = 0; var visit: UInt64 = 0; var outlet: UInt32 = 0 }
struct ExactSceneMetrics { var width: Float = 0; var height: Float = 0; var baseline: Float = 0 }
struct ExactSceneTarget { var revision: UInt64 = 1; var node: UInt32 = 1; var generation: UInt32 = 1 }
struct NativeTarget { var target: ExactSceneTarget }
struct ExactSceneNode {
  var node: UInt32 = 0; var generation: UInt32 = 1; var kind: UInt32 = 1; var flags: UInt32 = 0
  var width: Float = 0; var height: Float = 0
}
struct ExactSceneDialog { var node: UInt32 = 0; var kind: UInt32 = 0; var commanded: UInt32 = 1; var closedby: UInt32 = 1 }
struct ExactSceneDialogPart { var node: UInt32 = 0; var owner: UInt32 = 0; var part: UInt32 = 0; var style: UInt32 = 0 }
struct ExactSceneInvocation { var target: UInt32 = 0; var command: UInt32 = 0 }
struct ExactSceneNativeDecision { var request: UInt64 = 0; var node: UInt32 = 0; var generation: UInt32 = 0; var allowed: UInt32 = 0 }
final class SceneContent: UIView { weak var host: SessionView? }
final class Snapshot {
  let raw = UnsafeMutableRawPointer.allocate(byteCount: 1, alignment: 1)
  deinit { raw.deallocate() }
  var header = ExactSceneHeader()
  var all: [UInt32] = []
  func subtree(_ roots: [UInt32]) -> [UInt32] { [] }
  func parent(_ id: UInt32) -> Int64 { -1 }
  func node(_ id: UInt32) -> ExactSceneNode? { nil }
  func name(_ id: UInt32) -> String { "" }
  func text(_ id: UInt32) -> String { "" }
  func inert(_ id: UInt32) -> Bool { false }
  func nativeTarget(_ id: UInt32) -> NativeTarget? { nil }
  func row<T>(_ id: UInt32, _ table: SceneTable) -> T? { nil }
}
final class ScrollReports {
  var cancelled = false
  func cancel() { cancelled = true }
}
final class FieldComposition {}
func exact_session_free(_ p: UnsafeMutableRawPointer?) {}
func exact_session_error(_ p: UnsafeMutableRawPointer?, _ n: UnsafeMutablePointer<Int>?) -> UnsafePointer<UInt8>? { n?.pointee = 0; return nil }
func exact_session_resize(_ p: UnsafeMutableRawPointer?, _ w: Float, _ h: Float, _ f: Float) -> Bool { true }
func exact_session_open(_ p: UnsafeMutableRawPointer?, _ b: UnsafePointer<UInt8>?, _ n: Int) -> Bool { true }
func exact_snapshot_side_text(_ r: UnsafeRawPointer?, _ t: UInt32, _ k: UInt64, _ n: UnsafeMutablePointer<Int>?) -> UnsafePointer<UInt8>? { n?.pointee = 0; return nil }
func exact_session_native_decision(_ s: UnsafeMutableRawPointer?, _ o: UnsafeMutablePointer<ExactSceneNativeDecision>?) -> Bool { false }
func stringBytes(_ read: (UnsafeMutablePointer<Int>) -> UnsafePointer<UInt8>?) -> String { "" }
func createAppSession(_ b: UnsafePointer<UInt8>?, _ n: Int, _ id: UInt64, _ w: Float, _ h: Float, _ f: Float, _ open: Bool) -> UnsafeMutableRawPointer? { nil }
func createSessionInApp(_ a: UnsafeMutableRawPointer?, _ id: UInt64, _ p: Bool, _ r: Bool, _ w: Float, _ h: Float, _ f: Float, _ open: Bool) -> UnsafeMutableRawPointer? { nil }
func installAppInputs(_ p: UnsafeMutableRawPointer?) -> Bool { true }
func openAppSession(_ v: SessionView, _ s: UnsafeMutableRawPointer, _ location: String, launching: Bool) -> Bool { true }
func pumpAppTransport(_ v: SessionView) {}
func defersAppSession(_ t: SessionView.Type) -> Bool { true }

extension SessionView: UINavigationControllerDelegate {
  var viewportOutlet: UInt32? { nil }
  func fieldCompletionAcknowledged(_ accepted: Bool) {}
  func take() {}
  func presentDocumentTitle() {}
  func publishWindowActivity() {}
  func presentWaitingModals() {}
  func platformFont(_ id: UInt32) -> UIFont { .preferredFont(forTextStyle: .body) }
  func controlFace(_ id: UInt32) {}
  func refreshAppearance() {}
  func refreshImages() {}
  func layoutEntries() {}
  func rootAccessibility(_ content: () -> [Any]) -> [Any] { content() }
  func accessibleContent(_ root: UInt32?, forAutomation: Bool = false) -> [Any] { [] }
  func runTier2BenchIfNeeded(_ raw: UnsafeMutableRawPointer) {}
  func detachAllGestureBridges() {}
  func disposeSplitHost() {}
  func retireField(_ id: UInt32, _ field: UITextField) {
    fieldValues[id] = nil
    dirtyFields[id] = nil
    composingFields[id] = nil
  }
  func installField(_ field: UITextField) {}
  func fieldFace(_ id: UInt32) {}
  func updateHover(_ view: UIView, _ node: ExactSceneNode) {}
  func updateTestIdentifier(_ id: UInt32) {}
  func attachStack(_ nav: UINavigationController, to target: UIView, owner: UIViewController? = nil) {}
  @discardableResult func nativeInput(_ t: NativeTarget, _ k: SceneNativeEvent, request: UInt64 = 0, value: String = "", reportError: Bool = true) -> Bool { true }
}
extension DialogHost {
  func allowsRetiredAlertHandler() -> Bool { false }
  func auditDialogDetached(_ host: SessionView) {}
  func auditDialogInnerCover(_ content: SceneContent) {}
  func auditDialogFocus(_ phase: String, _ labels: [String]) {}
}

@main
@MainActor
struct DisposeMain {
  static func check(_ cond: Bool, _ msg: String) {
    if !cond {
      fputs("FAIL: \(msg)\n", stderr)
      exit(2)
    }
  }

  static func main() {
    let view = SessionView(frame: CGRect(x: 0, y: 0, width: 300, height: 300), identity: 1)
    let nav = UINavigationController()
    nav.delegate = view
    let field = UITextField()
    let delegateObj = NSObject()
    field.delegate = nil
    view.views[1] = field
    view.fieldValues[2] = "orphan"
    view.dirtyFields[2] = "orphan"
    view.composingFields[2] = FieldComposition()
    view.entryByNode[1] = ExactSceneEntry(node: 1, visit: 1, outlet: 1)
    view.orderIndex = [ObjectIdentifier(view): [ObjectIdentifier(field): 0]]
    view.orderKeeps = [ObjectIdentifier(view): [ObjectIdentifier(field)]]
    view.rowArchetypePool[1] = [UIView()]
    view.navigation[1] = nav
    view.routeDetents[1] = [.medium()]
    view.windowHost = delegateObj
    view.dialogues.controllers[9] = UIViewController()
    view.dialogues.handlers[9] = { _ in }
    view.dialogues.actionShapes[9] = ["a"]

    view.dispose()

    check(nav.delegate == nil, "dispose must clear nav.delegate")
    check(view.windowHost == nil, "dispose must clear windowHost")
    check(view.entryByNode.isEmpty, "dispose must clear entryByNode")
    check(view.orderIndex == nil && view.orderKeeps.isEmpty, "dispose must clear orderIndex/orderKeeps")
    check(view.rowArchetypePool.isEmpty, "dispose must clear rowArchetypePool")
    check(view.routeDetents.isEmpty, "dispose must clear routeDetents")
    check(view.fieldValues.isEmpty && view.dirtyFields.isEmpty && view.composingFields.isEmpty, "dispose must clear orphaned field maps")
    check(view.dialogues.controllers.isEmpty && view.dialogues.handlers.isEmpty && view.dialogues.actionShapes.isEmpty, "dispose must dispose DialogHost collections")

    print("SESSION_VIEW_DISPOSE_PASSED")
    exit(0)
  }
}
"#;

#[test]
fn session_view_dispose_clears_held_state_and_refuses_leak_seed() {
    let sdk = sim_sdk();
    let triple = sim_target();
    let applier_src = fs::read_to_string(repo_root().join("apple/swift/Applier.swift")).unwrap();
    let dialogs_src = fs::read_to_string(repo_root().join("apple/swift/Dialogs.swift")).unwrap();
    let modal_src = fs::read_to_string(repo_root().join("apple/swift/ModalPresent.swift")).unwrap();

    let compile = |dir: &Path, src: &str, name: &str| -> PathBuf {
        let applier_path = dir.join("Applier.swift");
        let dialogs_path = dir.join("Dialogs.swift");
        let modal_path = dir.join("ModalPresent.swift");
        let harness_path = dir.join("Harness.swift");
        let bin_path = dir.join(name);
        fs::write(&applier_path, src).unwrap();
        fs::write(&dialogs_path, &dialogs_src).unwrap();
        fs::write(&modal_path, &modal_src).unwrap();
        fs::write(&harness_path, DISPOSE_HARNESS_SWIFT).unwrap();
        let out = Command::new("xcrun")
            .args([
                "swiftc",
                "-parse-as-library",
                "-sdk",
                &sdk,
                "-target",
                &triple,
                "-swift-version",
                "5",
                "-D",
                "ALERTS",
                "-D",
                "NAVIGATION",
                "-D",
                "FIELD",
                "-D",
                "REPORTS",
                applier_path.to_str().unwrap(),
                dialogs_path.to_str().unwrap(),
                modal_path.to_str().unwrap(),
                harness_path.to_str().unwrap(),
                "-o",
                bin_path.to_str().unwrap(),
            ])
            .output()
            .expect("compile dispose harness");
        assert!(
            out.status.success(),
            "swiftc failed:\n{}",
            String::from_utf8_lossy(&out.stderr)
        );
        bin_path
    };

    let tmp = tempfile::tempdir().unwrap();
    let bin = compile(tmp.path(), &applier_src, "dispose_fix");
    let seeded_src = applier_src.replacen("dialogues.dispose()", "dialogues.resetRequests()", 1);
    assert_ne!(
        seeded_src, applier_src,
        "W1 dispose seed anchor must exist in Applier.swift"
    );
    let seeded_bin = compile(tmp.path(), &seeded_src, "dispose_seeded");

    let Some(sim) = acquire_simulator() else {
        eprintln!("no simulator runtime; verified compilation only");
        return;
    };
    let res = run_on_sim(&sim, &bin);
    let stdout = String::from_utf8_lossy(&res.stdout);
    let stderr = String::from_utf8_lossy(&res.stderr);
    assert!(
        res.status.success() && stdout.contains("SESSION_VIEW_DISPOSE_PASSED"),
        "dispose test failed:\nstdout:\n{stdout}\nstderr:\n{stderr}"
    );
    let seeded_res = run_on_sim(&sim, &seeded_bin);
    assert!(
        !seeded_res.status.success(),
        "W1 seeded Applier.swift skipping dialogues.dispose() MUST fail"
    );
    assert!(
        String::from_utf8_lossy(&seeded_res.stderr)
            .contains("dispose must dispose DialogHost collections"),
        "unexpected dispose seed stderr: {}",
        String::from_utf8_lossy(&seeded_res.stderr)
    );
}
