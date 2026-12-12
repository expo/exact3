#![cfg(target_os = "macos")]

//! Automated iOS Simulator regression test for opt-in software keyboard viewport resize:
//! compiles production `apple/swift/App.swift`, `apple/swift/KeyboardHost.swift`, and
//! `apple/swift/FoldHost.swift` for `iphonesimulator` and verifies that `KeyboardHost`
//! observes UIKit keyboard notifications (`keyboardWillChangeFrameNotification`,
//! `keyboardWillShowNotification`, `keyboardWillHideNotification`), handles the first-open
//! `keyboardLayoutGuide` race via `laidOutMinY`, resizes `SessionView` for both
//! `viewport-fit="cover"` and safe-area layouts, handles offset windows and wrapped views,
//! restores full height on dismiss even when `keyboardLayoutGuide.layoutFrame` lags, ignores
//! floating keyboards, avoids redundant relayout on duplicate notifications (`P1`), keeps
//! `FoldHost.sampleKeyboardHeight` aligned with `ScreenController` (`P11`), releases without
//! retain cycles, and leaves apps without `KeyboardHost.swift` at zero `KeyboardHost` symbols (`P9`).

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

const KEYBOARD_LINKS_SWIFT: &str = r#"
import UIKit

@MainActor @inline(__always) func prepareKeyboardHost(_ screen: ScreenController) {
  KeyboardHost.ensure(on: screen)
}
@MainActor @inline(__always) func recordKeyboardLayout(_ screen: ScreenController, _ base: CGRect, _ minY: CGFloat?) {
  KeyboardHost.recordLayout(on: screen, base: base, minY: minY)
}
@MainActor @inline(__always) func observedKeyboardOverlap(_ host: UIView) -> CGRect? {
  KeyboardHost.overlapRect(in: host)
}
"#;

const KEYBOARD_RESIZE_HARNESS_SWIFT: &str = r#"
import Foundation
import UIKit

typealias LaunchAppDelegate = UIResponder
typealias LaunchScreen = UIViewController
func observeLaunchForeground(_ screen: ScreenController) {}
func prepareAppTransport(_ screen: ScreenController) {}
func installAppTransport(_ screen: ScreenController, _ view: SessionView) {}

struct ExactSafeAreaInsets {
  var top: Float = 0; var right: Float = 0; var bottom: Float = 0; var left: Float = 0
}
struct ExactLayoutRegions {
  var present: Bool = false
  var edges: (
    (Float, Float, Float, Float),
    (Float, Float, Float, Float),
    (Float, Float, Float, Float),
    (Float, Float, Float, Float),
    (Float, Float, Float, Float)
  ) = ((0, 0, 0, 0), (0, 0, 0, 0), (0, 0, 0, 0), (0, 0, 0, 0), (0, 0, 0, 0))
}
struct ExactSegmentRect { var x: Float = 0; var y: Float = 0; var width: Float = 0; var height: Float = 0 }
struct ExactViewportFold {
  var posture: UInt8 = 0; var cols: UInt8 = 1; var rows: UInt8 = 1
  var separating: Bool = false; var segment_count: UInt8 = 0
  var hinge_x: Float = 0; var hinge_w: Float = 0; var hinge_y: Float = 0; var hinge_h: Float = 0
  var segments: (ExactSegmentRect, ExactSegmentRect, ExactSegmentRect, ExactSegmentRect) = (
    ExactSegmentRect(), ExactSegmentRect(), ExactSegmentRect(), ExactSegmentRect()
  )
}
struct ExactViewportSample {
  var width: Float; var height: Float; var font: Float
  var safe_area: ExactSafeAreaInsets; var regions: ExactLayoutRegions
  var keyboard_height: Float; var fold: ExactViewportFold
}
struct ExactColumnRect { var column: UInt32 = 0; var x_px: Float = 0; var width_px: Float = 0; var visible: Bool = false }
func exact_session_resize_placed(
  _ session: UnsafeMutableRawPointer?, _ sample: UnsafePointer<ExactViewportSample>?, _ gap: Float
) -> Int32 {
  guard let sample, gap >= 0 && gap <= sample.pointee.keyboard_height else { return -1 }
  return 1
}
func exact_session_column_rects(
  _ session: UnsafeMutableRawPointer?, _ out: UnsafeMutablePointer<ExactColumnRect>?, _ cap: Int
) -> Int { 0 }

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
  var resizeCount = 0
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
    resizeCount += 1
    lastResize = frame
    self.frame = frame
    return true
  }
  func scheduleViewportUpdate() {}
  func open(_ location: String, launching: Bool = false) {}
  func dispose() {}
  func exportWindowRestorationActivity() -> NSUserActivity? { nil }
  func restoreWindowActivity(_ activity: NSUserActivity) -> Bool { false }
  func syncWindowAuthFence() {}
  func isWindowAtURL(_ url: String) -> Bool { false }
}

@main
@MainActor
struct KeyboardResizeMain {
  static func check(_ cond: Bool, _ msg: String) {
    if !cond {
      fputs("FAIL: \(msg)\n", stderr)
      exit(2)
    }
  }

  static func postKeyboard(_ name: Notification.Name, screenRect: CGRect?) {
    var info: [AnyHashable: Any] = [:]
    if let screenRect {
      info[UIResponder.keyboardFrameEndUserInfoKey] = NSValue(cgRect: screenRect)
    }
    NotificationCenter.default.post(name: name, object: nil, userInfo: info)
  }

  static func main() {
    let controller = ScreenController()
    let root = FakeRootView(frame: CGRect(x: 0, y: 0, width: 390, height: 844))
    root.fakeKeyboard.overrideFrame = CGRect(x: 0, y: 810, width: 390, height: 34)
    controller.view = root

    let window = UIWindow(frame: CGRect(x: 0, y: 0, width: 390, height: 844))
    window.rootViewController = controller
    window.isHidden = false
    window.layoutIfNeeded()

    let session = SessionView(frame: root.bounds, identity: 1)
    session.viewportCover = true
    controller.sessions = [session]
    root.addSubview(session)
    root.setNeedsLayout()
    root.layoutIfNeeded()

    check(
      session.lastResize == CGRect(x: 0, y: 0, width: 390, height: 844),
      "initial cover=true frame must be full-bleed (390x844); got \(session.lastResize)"
    )
    check(
      FoldHost.sampleKeyboardHeight(of: session) == 0,
      "initial FoldHost keyboardHeight must be 0; got \(FoldHost.sampleKeyboardHeight(of: session))"
    )

    // 1. First-open race: UIKit updates keyboardLayoutGuide.layoutFrame to the open rect (508)
    //    WITHOUT triggering viewDidLayoutSubviews before the first keyboardWillChangeFrameNotification
    //    arrives. KeyboardHost must compare against laidOutMinY and still shrink SessionView to 508.
    let openRect = CGRect(x: 0, y: 508, width: 390, height: 336)
    root.fakeKeyboard.overrideFrame = openRect
    postKeyboard(UIResponder.keyboardWillChangeFrameNotification, screenRect: openRect)
    check(
      session.lastResize == CGRect(x: 0, y: 0, width: 390, height: 508),
      "first-open keyboardWillChangeFrameNotification must shrink cover=true SessionView to height 508 even when keyboardLayoutGuide already moved; got \(session.lastResize)"
    )
    check(
      FoldHost.sampleKeyboardHeight(of: session) == 336,
      "FoldHost.sampleKeyboardHeight must report 336 when keyboard opens; got \(FoldHost.sampleKeyboardHeight(of: session))"
    )

    // 1b. Independent controller where keyboardLayoutGuide stays closed at 34pt safe area while
    //     keyboardWillChangeFrameNotification delivers openRect: must still shrink to 508.
    do {
      let c2 = ScreenController()
      let r2 = FakeRootView(frame: CGRect(x: 0, y: 0, width: 390, height: 844))
      r2.fakeKeyboard.overrideFrame = CGRect(x: 0, y: 810, width: 390, height: 34)
      c2.view = r2
      let w2 = UIWindow(frame: CGRect(x: 0, y: 0, width: 390, height: 844))
      w2.rootViewController = c2
      w2.isHidden = false
      w2.layoutIfNeeded()
      let s2 = SessionView(frame: r2.bounds, identity: 2)
      s2.viewportCover = true
      c2.sessions = [s2]
      r2.addSubview(s2)
      r2.setNeedsLayout()
      r2.layoutIfNeeded()
      postKeyboard(UIResponder.keyboardWillChangeFrameNotification, screenRect: openRect)
      check(
        s2.lastResize == CGRect(x: 0, y: 0, width: 390, height: 508),
        "keyboardWillChangeFrameNotification must shrink cover=true SessionView to height 508; got \(s2.lastResize)"
      )
      w2.isHidden = true
      w2.rootViewController = nil
    }

    // 2. Duplicate notification with identical frame must not trigger redundant relayout (P1).
    let countAfterOpen = session.resizeCount
    postKeyboard(UIResponder.keyboardWillShowNotification, screenRect: openRect)
    check(
      session.resizeCount == countAfterOpen,
      "duplicate keyboard notification at same minY must not trigger extra resize (\(session.resizeCount) vs \(countAfterOpen))"
    )

    // 3. Keyboard height grows (e.g., emoji keyboard / predictive bar -> height 376, minY 468).
    let tallerRect = CGRect(x: 0, y: 468, width: 390, height: 376)
    postKeyboard(UIResponder.keyboardWillChangeFrameNotification, screenRect: tallerRect)
    check(
      session.lastResize == CGRect(x: 0, y: 0, width: 390, height: 468),
      "taller keyboard frame must shrink SessionView to height 468; got \(session.lastResize)"
    )
    check(
      FoldHost.sampleKeyboardHeight(of: session) == 376,
      "FoldHost.sampleKeyboardHeight must update to 376; got \(FoldHost.sampleKeyboardHeight(of: session))"
    )

    // 3b. Wrapped child view inside root still resolves ScreenController via responder chain.
    let wrapper = FakeRootView(frame: root.bounds)
    wrapper.overrideSafeAreaInsets = root.overrideSafeAreaInsets
    root.addSubview(wrapper)
    check(
      openKeyboardMinY(in: wrapper) == 468,
      "wrapped child view must resolve ScreenController keyboard minY (468); got \(String(describing: openKeyboardMinY(in: wrapper)))"
    )
    wrapper.removeFromSuperview()

    // 4. cover=false while keyboard is open keeps top safe area (59pt) and ends at keyboard minY (468).
    session.viewportCover = false
    controller.fitViewport(session, cover: false)
    check(
      session.lastResize == CGRect(x: 0, y: 59, width: 390, height: 409),
      "cover=false with open keyboard must fit between safe top (59) and kb minY (468); got \(session.lastResize)"
    )

    // 5. Keyboard hides via keyboardWillHideNotification while keyboardLayoutGuide still holds
    //    a stale open rect: ScreenController must restore safe-area height (751) and FoldHost
    //    must report 0 (never reading stale keyboardLayoutGuide).
    root.fakeKeyboard.overrideFrame = CGRect(x: 0, y: 468, width: 390, height: 376)
    postKeyboard(UIResponder.keyboardWillHideNotification, screenRect: nil)
    check(
      session.lastResize == CGRect(x: 0, y: 59, width: 390, height: 751),
      "keyboardWillHideNotification must restore cover=false safe area (751); got \(session.lastResize)"
    )
    check(
      FoldHost.sampleKeyboardHeight(of: session) == 0,
      "FoldHost.sampleKeyboardHeight must return 0 on hide even with stale keyboardLayoutGuide; got \(FoldHost.sampleKeyboardHeight(of: session))"
    )

    // 6. cover=true restores full-bleed 844 after offscreen keyboardWillChangeFrameNotification.
    session.viewportCover = true
    postKeyboard(
      UIResponder.keyboardWillChangeFrameNotification,
      screenRect: CGRect(x: 0, y: 508, width: 390, height: 336)
    )
    check(session.lastResize.height == 508, "re-open must shrink cover=true to 508")
    postKeyboard(
      UIResponder.keyboardWillChangeFrameNotification,
      screenRect: CGRect(x: 0, y: 844, width: 390, height: 336)
    )
    check(
      session.lastResize == CGRect(x: 0, y: 0, width: 390, height: 844),
      "offscreen keyboard frame must restore full-bleed 844; got \(session.lastResize)"
    )

    // 7. Floating keyboard not touching the bottom edge must not clip the viewport.
    postKeyboard(
      UIResponder.keyboardWillChangeFrameNotification,
      screenRect: CGRect(x: 35, y: 300, width: 320, height: 240)
    )
    check(
      session.lastResize == CGRect(x: 0, y: 0, width: 390, height: 844),
      "floating keyboard above bottom edge must leave viewport full-bleed; got \(session.lastResize)"
    )

    // 8. Offset window (Split View / Stage Manager): window sits at y=100..800, docked keyboard
    //    at y=700..1024 covers bottom 100pt -> SessionView shrinks from 700 to 600.
    do {
      let splitController = ScreenController()
      let splitRoot = FakeRootView(frame: CGRect(x: 0, y: 0, width: 500, height: 700))
      splitRoot.overrideSafeAreaInsets = .zero
      splitRoot.fakeKeyboard.overrideFrame = CGRect(x: 0, y: 700, width: 500, height: 0)
      splitController.view = splitRoot
      let splitWindow = UIWindow(frame: CGRect(x: 100, y: 100, width: 500, height: 700))
      splitWindow.rootViewController = splitController
      splitWindow.isHidden = false
      splitWindow.layoutIfNeeded()
      let splitSession = SessionView(frame: splitRoot.bounds, identity: 3)
      splitSession.viewportCover = true
      splitController.sessions = [splitSession]
      splitRoot.addSubview(splitSession)
      splitRoot.setNeedsLayout()
      splitRoot.layoutIfNeeded()

      let dockedScreenRect = splitWindow.screen.coordinateSpace.convert(
        CGRect(x: -100, y: 600, width: 1000, height: 324),
        from: splitRoot
      )
      postKeyboard(UIResponder.keyboardWillChangeFrameNotification, screenRect: dockedScreenRect)
      check(
        splitSession.lastResize == CGRect(x: 0, y: 0, width: 500, height: 600),
        "offset window must shrink by bottom overlap (600); got \(splitSession.lastResize)"
      )
      splitWindow.isHidden = true
      splitWindow.rootViewController = nil
    }

    // 9. Releasing a ScreenController deallocates both controller and associated KeyboardHost
    //    without retain cycles and removes keyboard observers cleanly.
    weak var weakController: ScreenController?
    autoreleasepool {
      let ephemeral = ScreenController()
      weakController = ephemeral
      let ephemeralRoot = FakeRootView(frame: CGRect(x: 0, y: 0, width: 390, height: 844))
      ephemeral.view = ephemeralRoot
      ephemeralRoot.setNeedsLayout()
      ephemeralRoot.layoutIfNeeded()
    }
    check(weakController == nil, "KeyboardHost must not create a retain cycle with ScreenController")
    postKeyboard(
      UIResponder.keyboardWillChangeFrameNotification,
      screenRect: CGRect(x: 0, y: 508, width: 390, height: 336)
    )
    postKeyboard(UIResponder.keyboardWillHideNotification, screenRect: nil)

    window.isHidden = true
    window.rootViewController = nil
    print("IOS_KEYBOARD_RESIZE_PASSED")
    exit(0)
  }
}
"#;

#[test]
fn ios_keyboard_notifications_resize_viewport_and_update_fold_host() {
    let sdk = sim_sdk();
    let triple = sim_target();
    let swift_dir = repo_root().join("apple/swift");
    let app_src = fs::read_to_string(swift_dir.join("App.swift"))
        .unwrap()
        .replacen(
            "@main\nfinal class AppDelegate",
            "final class AppDelegate",
            1,
        );
    let kb_src = fs::read_to_string(swift_dir.join("KeyboardHost.swift")).unwrap();
    let fold_src = fs::read_to_string(swift_dir.join("FoldHost.swift")).unwrap();

    let compile_full = |dir: &Path, kb: &str, name: &str| -> PathBuf {
        let app_path = dir.join("App.swift");
        let kb_path = dir.join("KeyboardHost.swift");
        let fold_path = dir.join("FoldHost.swift");
        let links_path = dir.join("Links.swift");
        let harness_path = dir.join("Harness.swift");
        let bin_path = dir.join(name);
        fs::write(&app_path, &app_src).unwrap();
        fs::write(&kb_path, kb).unwrap();
        fs::write(&fold_path, &fold_src).unwrap();
        fs::write(&links_path, KEYBOARD_LINKS_SWIFT).unwrap();
        fs::write(&harness_path, KEYBOARD_RESIZE_HARNESS_SWIFT).unwrap();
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
                kb_path.to_str().unwrap(),
                fold_path.to_str().unwrap(),
                links_path.to_str().unwrap(),
                harness_path.to_str().unwrap(),
                "-o",
                bin_path.to_str().unwrap(),
            ])
            .output()
            .expect("compile ios keyboard resize harness");
        assert!(
            out.status.success(),
            "swiftc failed:\n{}",
            String::from_utf8_lossy(&out.stderr)
        );
        bin_path
    };

    let tmp = tempfile::tempdir().unwrap();

    // P9: App.swift without KeyboardHost.swift (minimal hello/reference configuration) must
    // compile cleanly and emit zero KeyboardHost symbols.
    let no_kb_harness = KEYBOARD_RESIZE_HARNESS_SWIFT.replace(
        "controller.fitViewport(session, cover: false)",
        "session.viewportCover = false",
    );
    let no_kb_app = tmp.path().join("AppNoKb.swift");
    let no_kb_fold = tmp.path().join("FoldNoKb.swift");
    let no_kb_harness_path = tmp.path().join("HarnessNoKb.swift");
    let no_kb_bin = tmp.path().join("ios_keyboard_no_kb");
    fs::write(&no_kb_app, &app_src).unwrap();
    fs::write(&no_kb_fold, &fold_src).unwrap();
    fs::write(&no_kb_harness_path, &no_kb_harness).unwrap();
    let no_kb_out = Command::new("xcrun")
        .args([
            "swiftc",
            "-parse-as-library",
            "-Osize",
            "-whole-module-optimization",
            "-sdk",
            &sdk,
            "-target",
            &triple,
            "-swift-version",
            "5",
            "-D",
            "REFERENCE",
            no_kb_app.to_str().unwrap(),
            no_kb_fold.to_str().unwrap(),
            no_kb_harness_path.to_str().unwrap(),
            "-o",
            no_kb_bin.to_str().unwrap(),
        ])
        .output()
        .expect("compile non-KeyboardHost App.swift harness");
    assert!(
        no_kb_out.status.success(),
        "swiftc without KeyboardHost.swift failed:\n{}",
        String::from_utf8_lossy(&no_kb_out.stderr)
    );
    let nm_out = Command::new("xcrun")
        .args(["nm", no_kb_bin.to_str().unwrap()])
        .output()
        .expect("nm on non-KeyboardHost binary");
    assert!(nm_out.status.success());
    let nm_text = String::from_utf8_lossy(&nm_out.stdout);
    assert!(
        !nm_text.contains("KeyboardHost"),
        "P9: binary compiled without KeyboardHost.swift must contain zero KeyboardHost symbols"
    );

    let bin = compile_full(tmp.path(), &kb_src, "ios_keyboard_resize");

    // W1 negative control 1: dropping keyboard notification observer registration MUST fail.
    let no_observers_src = kb_src.replacen(
        "center.addObserver(\n      self, selector: selector, name: UIResponder.keyboardWillChangeFrameNotification, object: nil)",
        "let _ = (center, selector)",
        1,
    );
    assert_ne!(
        no_observers_src, kb_src,
        "W1 observer registration anchor must exist in KeyboardHost.swift"
    );
    let no_observers_bin = compile_full(tmp.path(), &no_observers_src, "ios_keyboard_no_observers");

    // W1 negative control 2: comparing against pre-notification openKeyboardMinY instead of
    // laidOutMinY MUST fail the first-open keyboardLayoutGuide race.
    let race_seed_src = kb_src.replacen(
        "    observedFrame = rect\n    guard let controller, controller.isViewLoaded else { return }\n    guard openKeyboardMinY(in: controller.view) != laidOutMinY else { return }",
        "    guard let controller, controller.isViewLoaded else { observedFrame = rect; return }\n    let prev = openKeyboardMinY(in: controller.view)\n    observedFrame = rect\n    guard openKeyboardMinY(in: controller.view) != prev else { return }",
        1,
    );
    assert_ne!(
        race_seed_src, kb_src,
        "W1 laidOutMinY race anchor must exist in KeyboardHost.swift"
    );
    let race_seed_bin = compile_full(tmp.path(), &race_seed_src, "ios_keyboard_race_seed");

    // W1 negative control 3: clearing observedFrame to nil on hide falls back to stale
    // keyboardLayoutGuide and MUST fail.
    let stale_hide_src = kb_src.replacen(
        "      rect = .zero",
        "      observedFrame = nil\n      if let controller, controller.isViewLoaded {\n        controller.view.setNeedsLayout()\n        if controller.view.window != nil { controller.view.layoutIfNeeded() }\n      }\n      return",
        1,
    );
    assert_ne!(
        stale_hide_src, kb_src,
        "W1 keyboard hide anchor must exist in KeyboardHost.swift"
    );
    let stale_hide_bin = compile_full(tmp.path(), &stale_hide_src, "ios_keyboard_stale_hide");

    let Some(sim) = acquire_simulator() else {
        eprintln!("no simulator runtime; verified compilation only");
        return;
    };
    let res = run_on_sim(&sim, &bin);
    let stdout = String::from_utf8_lossy(&res.stdout);
    let stderr = String::from_utf8_lossy(&res.stderr);
    assert!(
        res.status.success() && stdout.contains("IOS_KEYBOARD_RESIZE_PASSED"),
        "ios keyboard resize test failed:\nstdout:\n{stdout}\nstderr:\n{stderr}"
    );

    let no_obs_res = run_on_sim(&sim, &no_observers_bin);
    assert!(
        !no_obs_res.status.success(),
        "W1 seeded KeyboardHost.swift without keyboard observers MUST fail"
    );
    assert!(
        String::from_utf8_lossy(&no_obs_res.stderr)
            .contains("first-open keyboardWillChangeFrameNotification must shrink"),
        "unexpected no-observers stderr: {}",
        String::from_utf8_lossy(&no_obs_res.stderr)
    );

    let race_res = run_on_sim(&sim, &race_seed_bin);
    assert!(
        !race_res.status.success(),
        "W1 seeded KeyboardHost.swift ignoring laidOutMinY MUST fail the first-open race"
    );
    assert!(
        String::from_utf8_lossy(&race_res.stderr)
            .contains("first-open keyboardWillChangeFrameNotification must shrink"),
        "unexpected race seed stderr: {}",
        String::from_utf8_lossy(&race_res.stderr)
    );

    let stale_hide_res = run_on_sim(&sim, &stale_hide_bin);
    assert!(
        !stale_hide_res.status.success(),
        "W1 seeded KeyboardHost.swift falling back to stale keyboardLayoutGuide on hide MUST fail"
    );
    assert!(
        String::from_utf8_lossy(&stale_hide_res.stderr)
            .contains("keyboardWillHideNotification must restore"),
        "unexpected stale-hide stderr: {}",
        String::from_utf8_lossy(&stale_hide_res.stderr)
    );
}
