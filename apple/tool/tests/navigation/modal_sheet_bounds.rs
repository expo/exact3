#![cfg(target_os = "macos")]

//! Automated iOS Simulator regression test for modal `.pageSheet` container bounds propagation
//! (`apple/swift/Navigation.swift`, `apple/swift/ModalPresent.swift`, `apple/swift/App.swift`).
//!
//! Builds a probe `.app` bundle compiling production `Navigation.swift`, `ModalPresent.swift`,
//! and `SceneContent` inside a real `UIWindowScene` on an owned simulator and verifies:
//! 1. Presenting a `.pageSheet` modal triggers `exact_session_set_modal_bounds` with the actual
//!    presented sheet content bounds, followed by `take()`.
//! 2. Resizing the modal `SceneContent` (simulating a detent drag / container resize) reports
//!    the updated live bounds to `exact_session_set_modal_bounds` and triggers `take()`.
//! 3. Repeating layout at the same bounds is a P1 no-op (no duplicate FFI call).
//! 4. `.fullScreen` modals do NOT call `exact_session_set_modal_bounds`.
//! 5. Dismissing the modal clears `modals.reportedBounds` so re-presenting reports fresh bounds.
//! 6. Paired W1 negative controls (disabling `scheduleModalBoundsSync()` and disabling
//!    `sceneContentDidLayoutHook(host, self)` in `SceneContent.layoutSubviews`) MUST fail.

use std::fs;
use std::path::{Path, PathBuf};

use exact_apple_tool::simulator::Simulator;

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .to_path_buf()
}

const MODAL_BOUNDS_HARNESS: &str = r##"
import Foundation
import UIKit

enum ScenePresentation: UInt32 { case push = 0, sheet = 1, fullscreen = 2 }
enum SceneTable: UInt32 { case paintorder = 1 }

struct ExactSceneHeader { var whole: UInt32 = 0 }
struct ExactSceneEntry {
  var visit: UInt64 = 0
  var node: UInt32 = 0
  var outlet: UInt32 = 0
  var order: UInt32 = 0
  var presentation: UInt32 = 0
  var route: UInt32 = 0
  var modal_group: UInt32 = 0
  var column: UInt32 = 0
  var backGuarded: Bool { false }
  var stackOrder: UInt32 { order }
}

final class Snapshot {
  var header = ExactSceneHeader()
  var all: [UInt32] = []
  var entries: [ExactSceneEntry] = []
  func place(_ id: UInt32) -> Int? { all.firstIndex(of: id) }
}

final class BoundsRecorder {
  var calls: [(group: UInt32, width: Float, height: Float)] = []
  var returnStatus: Int32 = 1
}

func exact_session_set_modal_bounds(
  _ raw: UnsafeMutableRawPointer?, _ group: UInt32, _ width: Float, _ height: Float
) -> Int32 {
  guard let raw else { return -1 }
  let rec = Unmanaged<BoundsRecorder>.fromOpaque(raw).takeUnretainedValue()
  rec.calls.append((group, width, height))
  return rec.returnStatus
}
func exact_session_dismiss_modal(_ raw: UnsafeMutableRawPointer?, _ visit: UInt64, _ count: UInt32) -> Bool { true }
func exact_session_back(_ raw: UnsafeMutableRawPointer?) -> Bool { true }

@MainActor @inline(__always)
func sceneContentDidLayoutHook(_ view: SessionView, _ content: UIView) {
  if let c = content as? SceneContent { view.sceneContentDidLayout(c) }
}
@MainActor @inline(__always)
func scheduleModalBoundsSyncHook(_ view: SessionView) {
  view.scheduleModalBoundsSync()
}

final class SessionView: UIView {
  var session: UnsafeMutableRawPointer?
  var snapshot: Snapshot?
  var views: [UInt32: UIView] = [:]
  var navigation: [UInt32: UINavigationController] = [:]
  var departingLayers = Set<CALayer>()
  var pendingPops: [UInt32: UIViewController] = [:]
  func poolRemovedView(_ id: UInt32, _ view: UIView) -> Bool { false }
  var controllers: [UInt64: UIViewController] = [:]
  let modals = ModalChain()
  var routeDetents: [UInt32: [UISheetPresentationController.Detent]] = [:]
  var entryByNode: [UInt32: ExactSceneEntry] = [:]
  var installing = false
  var takeCount = 0
  var refused: String?

  func take() { takeCount += 1 }
  func runPosted() {}
  func sessionError() -> String { "err" }
  func refuse(_ msg: String) { refused = msg }
  func worked(_ name: String, _ id: UInt32) {}
  func placement(_ id: UInt32) -> (UIView, CGRect)? { nil }
  func mountOrder(_ ids: [UInt32]) -> [UInt32] { ids }
  func accessibleContent(_ root: UInt32?) -> [Any] { [] }
  func declaredRouteDetents(_ route: UInt32, visit: UInt64) -> [UISheetPresentationController.Detent]? {
    route == 2 ? [.large(), .medium()] : nil
  }
  func publishWindowActivity() {}
  func drainWindowIntents() {}
  func syncSplitColumns(
    _ outlet: UInt32, _ entries: [ExactSceneEntry],
    _ build: (ExactSceneEntry) -> UIViewController,
    _ makeNav: (UInt32) -> UINavigationController
  ) -> Bool { false }
  func splitColumnCount(_ outlet: UInt32) -> Int { 0 }
  func layoutSplitColumns(_ outlet: UInt32) {}
  func splitColumnNavs() -> [UINavigationController] { [] }
  func splitColumnOwner(_ nav: UINavigationController) -> (outlet: UInt32, column: UInt32)? { nil }
  func splitColumnNav(_ outlet: UInt32, _ column: UInt32) -> UINavigationController? { nil }
  func teardownSplitColumns(_ outlet: UInt32) {}
}

@main
final class ProbeAppDelegate: UIResponder, UIApplicationDelegate {
  func application(
    _ application: UIApplication,
    configurationForConnecting connectingSceneSession: UISceneSession,
    options: UIScene.ConnectionOptions
  ) -> UISceneConfiguration {
    let config = UISceneConfiguration(name: "Exact", sessionRole: connectingSceneSession.role)
    config.delegateClass = SceneDelegate.self
    return config
  }
}

@MainActor
final class SceneDelegate: UIResponder, UIWindowSceneDelegate {
  var window: UIWindow?

  func scene(
    _ scene: UIScene, willConnectTo session: UISceneSession,
    options connectionOptions: UIScene.ConnectionOptions
  ) {
    guard let ws = scene as? UIWindowScene else { return }
    let window = UIWindow(windowScene: ws)
    let rootVC = UIViewController()
    let recorder = BoundsRecorder()
    let host = SessionView(frame: window.bounds)
    host.session = Unmanaged.passUnretained(recorder).toOpaque()
    rootVC.view = host
    window.rootViewController = rootVC
    window.makeKeyAndVisible()
    self.window = window

    let onlyCase = CommandLine.arguments.first(where: { $0.hasPrefix("--only=") })?
      .replacingOccurrences(of: "--only=", with: "")
    let shouldRun: (String) -> Bool = { name in onlyCase == nil || onlyCase == name }

    DispatchQueue.main.asyncAfter(deadline: .now() + 0.15) {
      Task { @MainActor in
        await Self.runChecks(window: window, host: host, recorder: recorder, shouldRun: shouldRun)
      }
    }
  }

  static func writeReport(failures: [String]) {
    let dir = FileManager.default.urls(for: .documentDirectory, in: .userDomainMask)[0]
    let out = dir.appendingPathComponent("modal-sheet-bounds.json")
    let data = try! JSONSerialization.data(withJSONObject: ["failures": failures])
    try! data.write(to: out, options: .atomic)
  }

  static func runChecks(
    window: UIWindow, host: SessionView, recorder: BoundsRecorder,
    shouldRun: (String) -> Bool
  ) async {
    var failures: [String] = []
    func check(_ cond: Bool, _ msg: String) {
      if !cond { failures.append(msg) }
    }
    func waitUntil(timeoutMs: UInt64 = 2000, _ predicate: () -> Bool) async -> Bool {
      let deadline = Date(timeIntervalSinceNow: Double(timeoutMs) / 1000.0)
      while !predicate() && Date() < deadline {
        try? await Task.sleep(nanoseconds: 10_000_000)
      }
      return predicate()
    }
    func drainPendingMainTurns() async {
      for _ in 0..<3 {
        await withCheckedContinuation { cont in
          DispatchQueue.main.async { cont.resume() }
        }
      }
    }

    let home = ExactSceneEntry(
      visit: 1, node: 10, outlet: 100, order: 0,
      presentation: ScenePresentation.push.rawValue, route: 1, modal_group: 0, column: 0)
    let sheet = ExactSceneEntry(
      visit: 2, node: 20, outlet: 100, order: 1,
      presentation: ScenePresentation.sheet.rawValue, route: 2, modal_group: 2, column: 0)
    let full = ExactSceneEntry(
      visit: 3, node: 30, outlet: 100, order: 1,
      presentation: ScenePresentation.fullscreen.rawValue, route: 3, modal_group: 3, column: 0)

    if shouldRun("stack") {
      let snap = Snapshot()
      host.snapshot = snap
      let detail = ExactSceneEntry(visit: 4, node: 40, outlet: 100, order: 1, route: 4)
      func install(_ entries: [ExactSceneEntry]) {
        snap.entries = entries
        host.entryByNode = Dictionary(uniqueKeysWithValues: entries.map { ($0.node, $0) })
        do { try host.presentEntries() } catch { check(false, "stack update threw \(error)") }
      }
      install([home])
      if let nav = host.navigation[100] {
        check(nav.transitionCoordinator == nil, "initial installation must not push")
        UIView.performWithoutAnimation { install([home, detail]) }
        check(nav.transitionCoordinator?.isAnimated == true, "UIKit must animate a single push")
        _ = await waitUntil { nav.transitionCoordinator == nil }
        let outgoing = nav.topViewController!
        let label = UILabel()
        outgoing.view.addSubview(label)
        snap.entries = [home]
        host.retainDepartingLayers([detail.visit], replacing: [], with: snap)
        host.retireNavigationView(41, label)
        install([home])
        host.finishPops()
        host.departingLayers.removeAll()
        check(nav.transitionCoordinator?.isAnimated == true, "UIKit must animate a single pop")
        check(label.superview === outgoing.view, "outgoing contents must survive the pop")
        _ = await waitUntil { nav.transitionCoordinator == nil }
        check(nav.topViewController === host.controllers[home.visit], "pop must restore home")

        // A pull can leave a spinner partway through its opacity animation in the large title.
        let bar = nav.navigationBar
        let refresh = UIRefreshControl()
        let readout = UIView(frame: CGRect(x: 0, y: 0, width: 16, height: 16))
        readout.tag = 42
        host.views[42] = readout
        let scroll = UIScrollView(frame: readout.bounds)
        scroll.refreshControl = refresh
        let item = nav.topViewController!.navigationItem
        item.rightBarButtonItems = [UIBarButtonItem(customView: scroll), UIBarButtonItem(customView: readout)]
        nav.setNavigationBarHidden(false, animated: false)
        nav.view.layoutIfNeeded()
        let fade = CABasicAnimation(keyPath: "opacity")
        fade.fromValue = 0.25
        fade.toValue = 1
        fade.duration = 30
        for view in [refresh, readout] { view.layer.add(fade, forKey: "progress") }
        let live = await waitUntil { (refresh.layer.presentation()?.opacity ?? 1) < 1 }
        check(live, "expected the refresh animation to be visible")
        let settled = await waitUntil(timeoutMs: 500) { !host.barsMoving() }
        check(settled, "a control in the bar blocked publication after a pop")
        bar.layer.add(fade, forKey: "transition")
        let moving = await waitUntil { host.barsMoving() }
        check(moving, "a navigation bar transition must still delay acknowledgement")
        bar.layer.removeAnimation(forKey: "transition")
        item.rightBarButtonItems = nil
        host.views[42] = nil
      } else {
        check(false, "expected the home navigation controller")
      }
    }

    if shouldRun("present") || shouldRun("detent_layout") {
      let snap = Snapshot()
      snap.all = [100, 10, 20]
      snap.entries = [home, sheet]
      host.snapshot = snap
      host.entryByNode = [10: home, 20: sheet]
      do {
        try host.presentEntries()
      } catch {
        check(false, "presentEntries threw: \(error)")
      }
      _ = await waitUntil(timeoutMs: 1200) {
        host.modals.navigation[2]?.viewIfLoaded?.window != nil && !recorder.calls.isEmpty
      }
      await drainPendingMainTurns()

      if let nav = host.modals.navigation[2], let vc = host.controllers[2] {
        let sheetController = nav.sheetPresentationController
        check(sheetController?.detents.map(\.identifier) == [.medium, .large], "UIKit requires ascending detents")
        check(sheetController?.selectedDetentIdentifier == .large, "the first declared detent opens the sheet")
        check(!recorder.calls.isEmpty, "presenting .pageSheet must report modal container bounds")
        if let lastInitial = recorder.calls.last {
          let expectedInitial = vc.view.safeAreaLayoutGuide.layoutFrame.size
          check(
            lastInitial.group == 2
              && abs(CGFloat(lastInitial.width) - expectedInitial.width) < 0.5
              && abs(CGFloat(lastInitial.height) - expectedInitial.height) < 0.5,
            "reported sheet bounds \(lastInitial) must match entryContent \(expectedInitial)"
          )
        }
        check(host.takeCount > 0, "changed modal bounds must invoke take()")

        // P1: syncing again at identical bounds produces zero extra calls and schedules no pending sync.
        let countBeforeNoop = recorder.calls.count
        let takesBeforeNoop = host.takeCount
        host.syncModalContainerBounds()
        if let content = vc.view as? SceneContent { host.sceneContentDidLayout(content) }
        check(
          !host.modals.boundsUpdatePending,
          "unchanged SceneContent layout must not schedule an extra async sync"
        )
        check(
          recorder.calls.count == countBeforeNoop && host.takeCount == takesBeforeNoop,
          "unchanged modal bounds must not re-invoke exact_session_set_modal_bounds or take()"
        )

        if shouldRun("detent_layout") {
          let beforeResizeCalls = recorder.calls.count
          let beforeResizeTakes = host.takeCount
          nav.view.frame = CGRect(x: 40, y: 200, width: 320, height: 340)
          vc.view.frame = CGRect(x: 0, y: 0, width: 320, height: 340)
          vc.view.setNeedsLayout()
          vc.view.layoutIfNeeded()
          _ = await waitUntil(timeoutMs: 1000) { recorder.calls.count > beforeResizeCalls }
          await drainPendingMainTurns()

          check(
            recorder.calls.count > beforeResizeCalls,
            "SceneContent.layoutSubviews resize must propagate updated modal bounds"
          )
          if let resized = recorder.calls.last {
            let expectedResized = vc.view.safeAreaLayoutGuide.layoutFrame.size
            check(
              resized.group == 2
                && abs(CGFloat(resized.width) - expectedResized.width) < 0.5
                && abs(CGFloat(resized.height) - expectedResized.height) < 0.5,
              "resized sheet bounds \(resized) must match new entryContent \(expectedResized)"
            )
          }
          check(host.takeCount > beforeResizeTakes, "resized sheet bounds must invoke take()")
        }

        // Dismiss sheet and verify reportedBounds cleared.
        snap.entries = [home]
        host.entryByNode = [10: home]
        do {
          try host.presentEntries()
        } catch {
          check(false, "dismiss presentEntries threw: \(error)")
        }
        _ = await waitUntil(timeoutMs: 1000) { host.modals.navigation[2] == nil }
        await drainPendingMainTurns()
        check(host.modals.reportedBounds[2] == nil, "retiring modal must clear reportedBounds")
      } else {
        check(false, "expected presented sheet navigation controller")
      }
    }

    if shouldRun("fullscreen") {
      recorder.calls.removeAll()
      let snap = Snapshot()
      snap.all = [100, 10, 30]
      snap.entries = [home, full]
      host.snapshot = snap
      host.entryByNode = [10: home, 30: full]
      do {
        try host.presentEntries()
      } catch {
        check(false, "fullscreen presentEntries threw: \(error)")
      }
      let presented = await waitUntil(timeoutMs: 1500) {
        host.modals.navigation[3]?.viewIfLoaded?.window != nil
      }
      check(presented, ".fullScreen modal must enter window before checking zero bounds reports")
      await drainPendingMainTurns()
      check(
        recorder.calls.isEmpty,
        ".fullScreen modal must not report modal sheet bounds, got \(recorder.calls)"
      )
      snap.entries = [home]
      host.entryByNode = [10: home]
      try? host.presentEntries()
      _ = await waitUntil(timeoutMs: 1000) { host.modals.navigation[3] == nil }
      await drainPendingMainTurns()
    }

    _ = window
    writeReport(failures: failures)
  }
}
"##;

fn extract_scene_content(app_swift: &str) -> String {
    let start = app_swift
        .find("  final class SceneContent: UIView {")
        .expect("SceneContent in App.swift");
    let rest = &app_swift[start..];
    let end = rest
        .find("\n#endif")
        .expect("closing #endif for SceneContent");
    format!("import UIKit\n{}\n", &rest[..end])
}

fn build_probe_app(
    dir: &Path,
    tag: &str,
    files: &[&Path],
) -> exact_apple_tool::Result<exact_apple_tool::build::Product> {
    let bundle = dir.join(format!("ModalBoundsProbe-{tag}.app"));
    fs::create_dir_all(&bundle).map_err(|e| e.to_string())?;
    let id = format!("org.exact.modal-bounds-probe.{tag}");
    let plist = format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
<key>CFBundleExecutable</key><string>ModalBoundsProbe</string>
<key>CFBundleIdentifier</key><string>{id}</string>
<key>CFBundleName</key><string>ModalBoundsProbe</string>
<key>CFBundlePackageType</key><string>APPL</string>
<key>CFBundleShortVersionString</key><string>1.0</string>
<key>CFBundleVersion</key><string>1</string>
<key>MinimumOSVersion</key><string>17.0</string><key>UIDeviceFamily</key><array><integer>1</integer><integer>2</integer></array>
<key>UILaunchScreen</key><dict/>
<key>UIApplicationSceneManifest</key><dict>
  <key>UIApplicationSupportsMultipleScenes</key><false/>
  <key>UISceneConfigurations</key><dict>
    <key>UIWindowSceneSessionRoleApplication</key><array><dict>
      <key>UISceneConfigurationName</key><string>Exact</string>
      <key>UISceneClassName</key><string>UIWindowScene</string>
      <key>UISceneDelegateClassName</key><string>ModalBoundsProbe.SceneDelegate</string>
    </dict></array>
  </dict>
</dict>
</dict></plist>"#
    );
    fs::write(bundle.join("Info.plist"), plist).map_err(|e| e.to_string())?;
    let executable = bundle.join("ModalBoundsProbe");
    let sdk = exact_apple_tool::sdk_tool(
        "xcrun",
        &exact_apple_tool::strings(&["--sdk", "iphonesimulator", "--show-sdk-path"]),
    )?;
    let triple = if cfg!(target_arch = "aarch64") {
        "arm64-apple-ios17.0-simulator"
    } else {
        "x86_64-apple-ios17.0-simulator"
    };
    let mut args = exact_apple_tool::strings(&[
        "swiftc",
        "-parse-as-library",
        "-sdk",
        &sdk,
        "-target",
        triple,
        "-swift-version",
        "5",
        "-D",
        "NAVIGATION",
        "-module-name",
        "ModalBoundsProbe",
    ]);
    for f in files {
        args.push(f.display().to_string());
    }
    args.extend(["-o".into(), executable.display().to_string()]);
    exact_apple_tool::run_swift(&args, dir)?;
    exact_apple_tool::run(
        "/usr/bin/codesign",
        &exact_apple_tool::strings(&["--force", "--sign", "-", &bundle.display().to_string()]),
    )?;
    Ok(exact_apple_tool::build::Product {
        bundle,
        executable,
        identifier: id,
        executable_bytes: 0,
        bundle_bytes: 0,
        ledger: Default::default(),
    })
}

fn run_probe(
    device: &mut Simulator,
    product: &exact_apple_tool::build::Product,
    args: &[&str],
) -> exact_apple_tool::Result<Vec<String>> {
    device.install(product)?;
    let record = "modal-sheet-bounds.json";
    let _ = fs::remove_file(device.documents(product)?.join(record));
    let pid = device.start(product, args)?;
    let out = device.tree(product, record, pid);
    device.stop(pid)?;
    let failures = out?["failures"]
        .as_array()
        .ok_or("missing failures array")?
        .iter()
        .map(|v| v.as_str().unwrap_or_default().to_owned())
        .collect();
    Ok(failures)
}

#[test]
#[ignore = "creates and deletes its own simulator; verifies modal .pageSheet bounds sync and W1 seeds"]
fn modal_page_sheet_reports_container_bounds_across_presentation_and_detent_resize(
) -> exact_apple_tool::Result<()> {
    let swift_dir = repo_root().join("apple/swift");
    let nav_src = fs::read_to_string(swift_dir.join("Navigation.swift")).unwrap();
    let modal_src = fs::read_to_string(swift_dir.join("ModalPresent.swift")).unwrap();
    let app_src = fs::read_to_string(swift_dir.join("App.swift")).unwrap();
    let scene_content_src = extract_scene_content(&app_src);

    let tmp = tempfile::tempdir().unwrap();
    let nav_path = tmp.path().join("Navigation.swift");
    let modal_path = tmp.path().join("ModalPresent.swift");
    let content_path = tmp.path().join("SceneContent.swift");
    let harness_path = tmp.path().join("Harness.swift");

    fs::write(&nav_path, &nav_src).unwrap();
    fs::write(&modal_path, &modal_src).unwrap();
    fs::write(&content_path, &scene_content_src).unwrap();
    fs::write(&harness_path, MODAL_BOUNDS_HARNESS).unwrap();

    let control = build_probe_app(
        tmp.path(),
        "control",
        &[&nav_path, &modal_path, &content_path, &harness_path],
    )?;

    // W1 seed 1: disabling `scheduleModalBoundsSync()` body MUST fail presentation bounds check.
    let present_seed_src = nav_src.replacen(
        "  func scheduleModalBoundsSync() {\n",
        "  func scheduleModalBoundsSync() {\n    return\n",
        1,
    );
    assert_ne!(present_seed_src, nav_src);
    let present_seed_path = tmp.path().join("NavigationSeed.swift");
    fs::write(&present_seed_path, &present_seed_src).unwrap();
    let present_seed = build_probe_app(
        tmp.path(),
        "present-seed",
        &[
            &present_seed_path,
            &modal_path,
            &content_path,
            &harness_path,
        ],
    )?;

    // W1 seed 2: disabling `sceneContentDidLayoutHook(host, self)` in `SceneContent.layoutSubviews`
    // MUST fail live detent/container resize check.
    let layout_seed_src = scene_content_src.replace("sceneContentDidLayoutHook(host, self)", "()");
    assert_ne!(layout_seed_src, scene_content_src);
    let layout_seed_path = tmp.path().join("SceneContentSeed.swift");
    fs::write(&layout_seed_path, &layout_seed_src).unwrap();
    let layout_seed = build_probe_app(
        tmp.path(),
        "layout-seed",
        &[&nav_path, &modal_path, &layout_seed_path, &harness_path],
    )?;

    let mut device = Simulator::named(&format!("modal-sheet-bounds-{}", std::process::id()))?;
    let outcome = (|| -> exact_apple_tool::Result<()> {
        let failures = run_probe(&mut device, &control, &[])?;
        assert!(
            failures.is_empty(),
            "control modal sheet bounds probe failed: {failures:?}"
        );

        let present_failures = run_probe(&mut device, &present_seed, &["--only=present"])?;
        assert!(
            present_failures
                .iter()
                .any(|f| f.contains("presenting .pageSheet must report modal container bounds")),
            "W1 present seed must fail presentation bounds check, got: {present_failures:?}"
        );

        let layout_failures = run_probe(&mut device, &layout_seed, &["--only=detent_layout"])?;
        assert!(
            layout_failures.iter().any(|f| {
                f.contains("SceneContent.layoutSubviews resize must propagate updated modal bounds")
            }),
            "W1 layout seed must fail detent/container resize check, got: {layout_failures:?}"
        );
        Ok(())
    })();
    let deleted = device.delete();
    outcome?;
    deleted
}
