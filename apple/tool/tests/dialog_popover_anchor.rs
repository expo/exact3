#![cfg(target_os = "macos")]

//! Automated iOS Simulator regression tests for Apple DialogHost popover anchoring (`Dialogs.swift`).
//! Compiles production `apple/swift/Dialogs.swift` for `iphonesimulator` and verifies on a real
//! simulator that:
//! 1. `.alert` (`kind == 0`) does NOT attach `popoverPresentationController.sourceView`/`sourceRect`
//!    (preventing iOS 27 regular-width / iPad / Duo collapse into a 13pt off-screen popover strip).
//! 2. `.actionSheet` (`kind == 2`) and `.popover` (`kind == 3`) anchor to the invoker button's
//!    bounds when present, and fall back to a centered `1x1` rect with `permittedArrowDirections = []`
//!    when no invoker view is available (never `host.bounds`).
//! 3. Paired W1 negative control seeds restoring `sourceRect = host.bounds` MUST fail.

#[path = "navigation/applier_helpers.rs"]
mod applier_helpers;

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
    let mut fallback: Option<String> = None;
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
            if fallback.is_none() && (name.contains("iPhone") || name.contains("iPad")) {
                fallback = Some(udid.to_owned());
            }
        }
    }
    let udid = fallback?;
    let boot = Command::new("xcrun")
        .args(["simctl", "boot", &udid])
        .output()
        .ok()?;
    let already_booted = String::from_utf8_lossy(&boot.stderr)
        .contains("Unable to boot device in current state: Booted");
    if !boot.status.success() && !already_booted {
        return None;
    }
    let ready = Command::new("xcrun")
        .args(["simctl", "bootstatus", &udid, "-b"])
        .output()
        .ok()?;
    if !ready.status.success() {
        if !already_booted {
            let _ = Command::new("xcrun")
                .args(["simctl", "shutdown", &udid])
                .output();
        }
        return None;
    }
    Some(SimulatorLease {
        udid,
        booted_by_us: !already_booted,
        _guard: guard,
    })
}

fn compile_swift(files: &[&Path], out_bin: &Path) {
    let sdk = String::from_utf8(
        Command::new("xcrun")
            .args(["--sdk", "iphonesimulator", "--show-sdk-path"])
            .output()
            .expect("xcrun sdk")
            .stdout,
    )
    .unwrap()
    .trim()
    .to_owned();
    let triple = if cfg!(target_arch = "aarch64") {
        "arm64-apple-ios16.0-simulator"
    } else {
        "x86_64-apple-ios16.0-simulator"
    };
    let mut args = vec![
        "swiftc".to_owned(),
        "-parse-as-library".to_owned(),
        "-sdk".to_owned(),
        sdk,
        "-target".to_owned(),
        triple.to_owned(),
        "-swift-version".to_owned(),
        "5".to_owned(),
    ];
    for file in ["FieldCommands.swift", "ShareRequest.swift", "Share.swift"] {
        args.push(
            repo_root()
                .join("apple/swift")
                .join(file)
                .display()
                .to_string(),
        );
    }
    for f in files {
        args.push(f.to_str().unwrap().to_owned());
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

const ALERT_ANCHOR_HARNESS: &str = r##"
import Foundation
import UIKit

enum SceneTable: UInt32 { case dialog = 1, dialogpart = 2, invocation = 3 }
enum SceneKind: UInt32 { case box = 1, text = 2, button = 3, field = 4 }
enum SceneFlag { static let disabled: UInt32 = 1 << 0 }
enum SceneNativeEvent: UInt32 { case activate = 1, close = 2, requestclose = 3 }
struct ExactSceneHeader { var session: UInt64 = 1; var revision: UInt64 = 1; var generation: UInt64 = 1 }
struct ExactSceneTarget { var revision: UInt64 = 1; var node: UInt32 = 1; var generation: UInt32 = 1 }
struct NativeTarget { var target: ExactSceneTarget }
struct ExactSceneNode {
  var node: UInt32 = 0; var generation: UInt32 = 1; var kind: UInt32 = 1; var flags: UInt32 = 0
  var width: Float = 200; var height: Float = 160
}
struct ExactSceneDialog { var node: UInt32 = 0; var kind: UInt32 = 0; var commanded: UInt32 = 1; var closedby: UInt32 = 1 }
struct ExactSceneDialogPart { var node: UInt32 = 0; var owner: UInt32 = 0; var part: UInt32 = 0; var style: UInt32 = 0 }
struct ExactSceneInvocation { var target: UInt32 = 0; var command: UInt32 = 0 }
struct ExactSceneNativeDecision { var request: UInt64 = 0; var node: UInt32 = 0; var generation: UInt32 = 0; var allowed: UInt32 = 0 }
final class SceneContent: UIView { weak var host: SessionView? }

func exact_snapshot_side_text(_ r: UnsafeRawPointer?, _ t: UInt32, _ k: UInt64, _ n: UnsafeMutablePointer<Int>?) -> UnsafePointer<UInt8>? {
  n?.pointee = 0
  return nil
}
func exact_session_native_decision(_ s: UnsafeMutableRawPointer?, _ o: UnsafeMutablePointer<ExactSceneNativeDecision>?) -> Bool { false }
func stringBytes(_ read: (UnsafeMutablePointer<Int>) -> UnsafePointer<UInt8>?) -> String { "Options" }

final class Snapshot {
  let raw = UnsafeMutableRawPointer.allocate(byteCount: 1, alignment: 1)
  deinit { raw.deallocate() }
  var header = ExactSceneHeader()
  var all: [UInt32] = []
  var dialogs: [UInt32: ExactSceneDialog] = [:]
  var parts: [UInt32: ExactSceneDialogPart] = [:]
  func subtree(_ roots: [UInt32]) -> [UInt32] { [] }
  func parent(_ id: UInt32) -> Int64 { -1 }
  func node(_ id: UInt32) -> ExactSceneNode? { ExactSceneNode(node: id, generation: 1) }
  func name(_ id: UInt32) -> String { "Action" }
  func text(_ id: UInt32) -> String { "Body" }
  func inert(_ id: UInt32) -> Bool { false }
  func nativeTarget(_ id: UInt32) -> NativeTarget? {
    NativeTarget(target: ExactSceneTarget(revision: 1, node: id, generation: 1))
  }
  func row<T>(_ id: UInt32, _ table: SceneTable) -> T? {
    switch table {
    case .dialog: return dialogs[id] as? T
    case .dialogpart: return parts[id] as? T
    case .invocation: return nil
    }
  }
}

struct ExactSceneAcknowledgement { var revision: UInt64 }
typealias Receive = @convention(c) (UnsafeMutableRawPointer?, UInt32, UInt32) -> Void
func takeFieldCommands(_ owner: UnsafeMutableRawPointer, _ context: UnsafeMutableRawPointer, _ send: Receive) -> UInt32 {
  send(context, 10, 77)
  send(context, 12, 0x5c71)
  send(context, 14, 78)
  send(context, 15, 1)
  return 1
}
func acknowledgeFieldCommands(_ owner: UnsafeMutableRawPointer, _ ack: inout ExactSceneAcknowledgement,
    _ context: UnsafeMutableRawPointer, _ send: Receive) -> UInt32 {
  guard ack.revision == 2 else {return 0}
  return takeFieldCommands(owner, context, send)
}

final class SharePicture: UIView {
  var captures = 0
  override func drawHierarchy(in rect: CGRect, afterScreenUpdates: Bool) -> Bool {
    captures += 1
    return super.drawHierarchy(in: rect, afterScreenUpdates: afterScreenUpdates)
  }
}

final class ShareOwner: UIViewController {
  var shares = [UIActivityViewController]()
  override func present(_ vc: UIViewController, animated: Bool, completion: (() -> Void)? = nil) {
    guard let sheet = vc as? UIActivityViewController else {fatalError("unexpected presentation")}
    shares.append(sheet)
  }
}

final class SessionView: UIView {
  var button: (UIViewController, UIBarButtonItem)?
  func sharingBarItem(_ id: UInt32, in window: UIWindow) -> (UIViewController, UIBarButtonItem)? { id == 77 ? button : nil }
  var session: UnsafeMutableRawPointer? = nil
  var snapshot: Snapshot?
  var views: [UInt32: UIView] = [:]
  var departingLayers = Set<CALayer>()
  lazy var dialogues = DialogHost(self)
  func worked(_ name: String, _ id: UInt32) {}
  func refuse(_ msg: String) {}
  @discardableResult func nativeInput(
    _ t: NativeTarget, _ k: SceneNativeEvent, request: UInt64 = 0, value: String = "",
    reportError: Bool = true
  ) -> Bool { true }
}

extension DialogHost {
  func allowsRetiredAlertHandler() -> Bool { false }
  func auditDialogDetached(_ host: SessionView) {}
  func auditDialogInnerCover(_ content: SceneContent) {}
  func auditDialogFocus(_ phase: String, _ labels: [String]) {}
}

@main
@MainActor
struct DialogPopoverAnchorMain {
  static func check(_ cond: Bool, _ msg: String) {
    if !cond {
      fputs("FAIL: \(msg)\n", stderr)
      exit(2)
    }
  }

  static func main() {
    let window = UIWindow(frame: CGRect(x: 0, y: 0, width: 951, height: 669))
    let rootVC = UIViewController()
    let host = SessionView(frame: window.bounds)
    rootVC.view = host
    window.rootViewController = rootVC
    window.isHidden = false

    let invokerBtn = UIButton(frame: CGRect(x: 800, y: 60, width: 44, height: 44))
    host.addSubview(invokerBtn)
    host.views[99] = invokerBtn

    let scroller = UIScrollView(frame: CGRect(x: 0, y: 0, width: 200, height: 200))
    scroller.clipsToBounds = true
    let offscreenBtn = UIButton(frame: CGRect(x: 0, y: 500, width: 44, height: 44))
    scroller.addSubview(offscreenBtn)
    host.addSubview(scroller)
    host.views[98] = offscreenBtn

    let snap = Snapshot()
    snap.all = [1, 2, 3, 4, 5]
    snap.dialogs[1] = ExactSceneDialog(node: 1, kind: 0, commanded: 1, closedby: 1) // .alert
    snap.dialogs[2] = ExactSceneDialog(node: 2, kind: 2, commanded: 1, closedby: 1) // .actionSheet
    snap.dialogs[3] = ExactSceneDialog(node: 3, kind: 3, commanded: 1, closedby: 1) // .popover (visible invoker)
    snap.dialogs[4] = ExactSceneDialog(node: 4, kind: 1, commanded: 1, closedby: 1) // .pageSheet
    snap.dialogs[5] = ExactSceneDialog(node: 5, kind: 3, commanded: 1, closedby: 1) // .popover (off-screen invoker)
    host.snapshot = snap
    do {
      let child = ShareOwner()
      rootVC.addChild(child)
      child.view.frame = CGRect(x: 120, y: 36, width: 410, height: 320)
      host.addSubview(child.view)
      child.didMove(toParent: rootVC)
      let control = UIButton(frame: CGRect(x: 48, y: 32, width: 44, height: 44))
      let hero = SharePicture(frame: CGRect(x: 10, y: 96, width: 150, height: 64))
      hero.backgroundColor = .red
      child.view.addSubview(control)
      child.view.addSubview(hero)
      host.views[77] = control
      host.views[78] = hero
      let owner = UnsafeMutableRawPointer(bitPattern: 1)!
      host.session = owner
      check(!host.applyFieldCommands(owner, nil), "sharing cannot replace explicit focus")
      check(child.shares.count == 1, "present from the invoking child")
      let request = AppleShareDecoder.Request(origin: 77)
      let presentation = UIViewController()
      presentation.modalPresentationStyle = .popover
      let anchor = presentation.popoverPresentationController!
      request.anchor(anchor, in: child.view, source: control, button: nil)
      check(anchor.sourceItem === control, "track the child control as its safe area moves")
      let clipped = UIView(frame: CGRect(x: 0, y: 0, width: 80, height: 30))
      clipped.clipsToBounds = true
      child.view.addSubview(clipped)
      clipped.addSubview(control)
      let fallback = UIViewController()
      fallback.modalPresentationStyle = .popover
      let centered = fallback.popoverPresentationController!
      let withoutPicture = AppleShareDecoder.Request(origin: 77, text: "Text")
      check(withoutPicture.activity(in: host)?.0 === child, "center in the invoking controller")
      request.anchor(centered, in: child.view, source: nil, button: nil)
      check(centered.sourceView === child.view && centered.sourceRect.size == CGSize(width:1,height:1)
        && centered.permittedArrowDirections.isEmpty, "offscreen control cannot anchor a share")
      let visible = UIView(frame: CGRect(x: 620, y: 220, width: 84, height: 60))
      host.addSubview(visible)
      host.views[79] = visible
      let choice = AppleShareDecoder.Request(origin: 77, pictures: [79])
      check(choice.activity(in: host)?.0 === rootVC, "clipped control yields to the visible picture")
      let old = child.view.frame
      child.view.frame.origin.y = window.bounds.maxY + 40
      let pair = AppleShareDecoder.Request(pictures: [78, 79])
      visible.isHidden = true
      let before = hero.captures
      check(pair.activity(in: host) == nil && before > 0 && hero.captures == before,
        "validate the whole request before capturing any picture")
      visible.isHidden = false
      check(pair.activity(in: host)?.0 === rootVC, "clipped child yields to a later visible picture")
      child.view.frame = old
      host.views[79] = nil
      visible.removeFromSuperview()
      let button = UIBarButtonItem()
      host.button = (child, button)
      host.views[77] = nil
      host.applyFieldCommands(owner, ExactSceneAcknowledgement(revision: 2))
      check(child.shares.count == 2, "accepted revision presents once")
      request.anchor(anchor, in: child.view, source: nil, button: button)
      check(anchor.sourceItem === button, "use projected bar button")
      hero.isHidden = true
      host.applyFieldCommands(owner, nil)
      check(child.shares.count == 2, "hidden picture refuses the entire request")
      hero.isHidden = false
      host.applyFieldCommands(owner, ExactSceneAcknowledgement(revision: 3))
      check(child.shares.count == 2, "no partial request or stale delivery")
      host.views[77] = nil
      host.views[78] = nil
      host.session = nil
      host.button = nil
      child.willMove(toParent: nil)
      child.view.removeFromSuperview()
      child.removeFromParent()
    }

    let dialogs = DialogHost(host)
    let centerFallback = CGRect(x: host.bounds.midX, y: host.bounds.midY, width: 1, height: 1)
    func dismissAll() {
      rootVC.dismiss(animated: false)
      RunLoop.main.run(until: Date(timeIntervalSinceNow: 0.05))
    }

    // 1. Alert (kind == 0): must NEVER set popoverPresentationController.sourceView or sourceRect,
    //    either in make(1) or in show(1, invoker: 99). Also explicitly verify regular-width
    //    (popoverPresentationStyle) behavior where UIKit instantiates a popoverPresentationController.
    guard let alertVC = dialogs.make(1) as? UIAlertController else {
      check(false, "expected UIAlertController for kind 0")
      return
    }
    check(alertVC.preferredStyle == UIAlertController.Style.alert, "kind 0 must create .alert")
    check(
      alertVC.popoverPresentationController?.sourceView == nil,
      "kind 0 (.alert) must not set popoverPresentationController.sourceView"
    )
    check(
      alertVC.popoverPresentationController?.sourceRect ?? .zero == .zero,
      "kind 0 (.alert) must not set popoverPresentationController.sourceRect"
    )

    // 2. ActionSheet (kind == 2) without invoker: centered 1x1 rect + permittedArrowDirections = [].
    guard let sheetVC = dialogs.make(2) as? UIAlertController else {
      check(false, "expected UIAlertController for kind 2")
      return
    }
    check(sheetVC.preferredStyle == UIAlertController.Style.actionSheet, "kind 2 must create .actionSheet")
    guard let sheetPop = sheetVC.popoverPresentationController else {
      check(false, "actionSheet must have popoverPresentationController")
      return
    }
    check(sheetPop.sourceView === host, "actionSheet fallback must anchor to host")
    check(
      sheetPop.sourceRect == centerFallback,
      "actionSheet fallback must use centered 1x1 rect, got \(sheetPop.sourceRect)"
    )
    check(
      sheetPop.permittedArrowDirections.isEmpty,
      "actionSheet centered fallback must clear permittedArrowDirections"
    )

    // 3. Popover (kind == 3) without invoker: centered 1x1 rect, NOT host.bounds.
    guard let popVC = dialogs.make(3), let pop = popVC.popoverPresentationController else {
      check(false, "kind 3 must have popoverPresentationController")
      return
    }
    check(pop.sourceView === host, "popover fallback must anchor to host")
    check(
      pop.sourceRect == centerFallback,
      "popover fallback must use centered 1x1 rect, got \(pop.sourceRect)"
    )
    check(
      pop.permittedArrowDirections.isEmpty,
      "popover centered fallback must clear permittedArrowDirections"
    )

    // 4. PageSheet (kind == 1) must not configure popoverPresentationController sourceView.
    guard let pageVC = dialogs.make(4) else {
      check(false, "expected UIViewController for kind 1")
      return
    }
    check(
      pageVC.popoverPresentationController?.sourceView == nil,
      "kind 1 (.pageSheet) must not set popoverPresentationController.sourceView"
    )

    // 5. Showing popover (kind == 3) with visible invoker 99 converts invoker rect to container.
    dialogs.refresh(replaced: [])
    dialogs.show(3, invoker: 99)
    guard let shownPop = dialogs.controllers[3]?.popoverPresentationController else {
      check(false, "presented popover must have popoverPresentationController")
      return
    }
    check(
      shownPop.sourceView === host && shownPop.sourceRect == invokerBtn.frame,
      "invoker-triggered popover must anchor in host coordinates \(invokerBtn.frame); got \(shownPop.sourceRect)"
    )
    check(
      shownPop.permittedArrowDirections == UIPopoverArrowDirection.any,
      "invoker-anchored popover must allow standard arrow directions"
    )
    dismissAll()

    // 6. Scrolled-off-screen invoker 98 falls back to centered 1x1 rect (never off-screen).
    let offHost = SessionView(frame: window.bounds)
    let offRoot = UIViewController()
    offRoot.view = offHost
    window.rootViewController = offRoot
    let offScroller = UIScrollView(frame: CGRect(x: 0, y: 0, width: 200, height: 200))
    offScroller.clipsToBounds = true
    let offChild = UIButton(frame: CGRect(x: 0, y: 500, width: 44, height: 44))
    offScroller.addSubview(offChild)
    offHost.addSubview(offScroller)
    offHost.views[98] = offChild
    offHost.snapshot = snap
    let offDialogs = DialogHost(offHost)
    offDialogs.refresh(replaced: [])
    offDialogs.show(5, invoker: 98)
    guard let offPop = offDialogs.controllers[5]?.popoverPresentationController else {
      check(false, "off-screen popover must have popoverPresentationController")
      return
    }
    check(
      offPop.sourceRect == centerFallback && offPop.permittedArrowDirections.isEmpty,
      "off-screen scrolled invoker must fall back to centered 1x1; got \(offPop.sourceRect)"
    )

    // 7. Showing actionSheet (kind == 2) with invoker 99 anchors recreated UIAlertController to invoker.
    let sheetHost = SessionView(frame: window.bounds)
    let sheetRoot = UIViewController()
    sheetRoot.view = sheetHost
    window.rootViewController = sheetRoot
    let sheetInvoker = UIButton(frame: CGRect(x: 800, y: 60, width: 44, height: 44))
    sheetHost.addSubview(sheetInvoker)
    sheetHost.views[99] = sheetInvoker
    sheetHost.snapshot = snap
    let sheetDialogs = DialogHost(sheetHost)
    sheetDialogs.refresh(replaced: [])
    sheetDialogs.show(2, invoker: 99)
    guard let shownSheetPop = sheetDialogs.controllers[2]?.popoverPresentationController else {
      check(false, "presented actionSheet must have popoverPresentationController")
      return
    }
    check(
      shownSheetPop.sourceView === sheetHost && shownSheetPop.sourceRect == sheetInvoker.frame,
      "invoker-triggered actionSheet must anchor to invoker frame \(sheetInvoker.frame); got \(shownSheetPop.sourceRect)"
    )

    // 8. Showing alert (kind == 0) with invoker 99 still leaves popover sourceView nil.
    let alertHost = SessionView(frame: window.bounds)
    let alertRoot = UIViewController()
    alertRoot.view = alertHost
    window.rootViewController = alertRoot
    let alertInvoker = UIButton(frame: CGRect(x: 800, y: 60, width: 44, height: 44))
    alertHost.addSubview(alertInvoker)
    alertHost.views[99] = alertInvoker
    alertHost.snapshot = snap
    let alertDialogs = DialogHost(alertHost)
    alertDialogs.refresh(replaced: [])
    alertDialogs.show(1, invoker: 99)
    check(
      alertDialogs.controllers[1]?.popoverPresentationController?.sourceView == nil,
      "show(.alert, invoker:) must never set popoverPresentationController.sourceView"
    )

    _ = window
    print("DIALOG_POPOVER_ANCHOR_PASSED")
    exit(0)
  }
}
"##;

#[test]
fn dialog_alert_skips_popover_and_action_sheet_uses_safe_anchor_with_w1_seed() {
    let applier_src = fs::read_to_string(repo_root().join("apple/swift/Applier.swift")).unwrap();
    let dialogs_src = fs::read_to_string(repo_root().join("apple/swift/Dialogs.swift")).unwrap();
    let tmp = tempfile::tempdir().unwrap();
    let anim_path = tmp.path().join("AnimHelpers.swift");
    let dialogs_path = tmp.path().join("Dialogs.swift");
    let harness_path = tmp.path().join("Harness.swift");
    let bin = tmp.path().join("dialog_anchor");

    fs::write(
        &anim_path,
        applier_helpers::extract_applier_animation_helpers(&applier_src),
    )
    .unwrap();
    fs::write(&dialogs_path, &dialogs_src).unwrap();
    fs::write(&harness_path, ALERT_ANCHOR_HARNESS).unwrap();
    compile_swift(&[&anim_path, &dialogs_path, &harness_path], &bin);

    // Verify Dialogs.swift never attaches popoverPresentationController to `.alert` (`r.kind == 0`),
    // and never passes `host.bounds` as a popover `sourceRect`.
    assert!(
        dialogs_src.contains("if r.kind == 2 {"),
        "Dialogs.swift must restrict UIAlertController popover anchoring to actionSheet (kind == 2)"
    );
    assert!(
        !dialogs_src.contains(".sourceRect = host.bounds"),
        "Dialogs.swift must never anchor popovers to full host.bounds"
    );

    // W1 seed: restoring `sourceRect = container.bounds` in fallback MUST fail the actionSheet check.
    let sheet_seed_src = dialogs_src.replacen(
        "popover.sourceRect = CGRect(\n      x: container.bounds.midX, y: container.bounds.midY, width: 1, height: 1)",
        "popover.sourceRect = container.bounds",
        1,
    );
    assert_ne!(
        sheet_seed_src, dialogs_src,
        "W1 fallback rect seed must exist in Dialogs.swift"
    );
    let sheet_seed_path = tmp.path().join("DialogsSheetSeed.swift");
    let sheet_seed_bin = tmp.path().join("dialog_anchor_sheet_seed");
    fs::write(&sheet_seed_path, &sheet_seed_src).unwrap();
    compile_swift(
        &[&anim_path, &sheet_seed_path, &harness_path],
        &sheet_seed_bin,
    );

    // W1 seed 2: bypassing scrolled-off-screen invoker clipping MUST fail the off-screen check.
    let clip_seed_src = dialogs_src.replacen(
        "if view.clipsToBounds || view is UIScrollView {",
        "if false {",
        1,
    );
    assert_ne!(
        clip_seed_src, dialogs_src,
        "W1 ancestor clip seed must exist in Dialogs.swift"
    );
    let clip_seed_path = tmp.path().join("DialogsClipSeed.swift");
    let clip_seed_bin = tmp.path().join("dialog_anchor_clip_seed");
    fs::write(&clip_seed_path, &clip_seed_src).unwrap();
    compile_swift(
        &[&anim_path, &clip_seed_path, &harness_path],
        &clip_seed_bin,
    );

    let Some(sim) = acquire_simulator() else {
        eprintln!("no simulator runtime; verified compilation only");
        return;
    };
    let run = |path: &Path| {
        Command::new("xcrun")
            .args(["simctl", "spawn", &sim.udid, path.to_str().unwrap()])
            .output()
            .expect("simctl spawn")
    };
    let res = run(&bin);
    let stdout = String::from_utf8_lossy(&res.stdout);
    let stderr = String::from_utf8_lossy(&res.stderr);
    assert!(
        res.status.success() && stdout.contains("DIALOG_POPOVER_ANCHOR_PASSED"),
        "dialog popover anchor test failed:\nstdout:\n{stdout}\nstderr:\n{stderr}"
    );

    let sheet_seed_res = run(&sheet_seed_bin);
    assert!(
        !sheet_seed_res.status.success(),
        "W1 fallback seed setting sourceRect=container.bounds MUST fail"
    );
    assert!(
        String::from_utf8_lossy(&sheet_seed_res.stderr)
            .contains("actionSheet fallback must use centered 1x1 rect"),
        "unexpected sheet seed stderr: {}",
        String::from_utf8_lossy(&sheet_seed_res.stderr)
    );

    let clip_seed_res = run(&clip_seed_bin);
    assert!(
        !clip_seed_res.status.success(),
        "W1 ancestor clip seed anchoring scrolled-off-screen invoker MUST fail"
    );
    assert!(
        String::from_utf8_lossy(&clip_seed_res.stderr)
            .contains("off-screen scrolled invoker must fall back"),
        "unexpected clip seed stderr: {}",
        String::from_utf8_lossy(&clip_seed_res.stderr)
    );
}
