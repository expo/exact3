#![cfg(target_os = "macos")]

//! Automated iOS Simulator regression tests for Wave 2 Apple host fixes (`LLP 1245`):
//! compiles the real production Swift files for `iphonesimulator` and runs them on a real
//! iOS Simulator via `xcrun simctl spawn`, each paired with a W1 negative control seed:
//! 1. `NativeAppearance.swift`: `cssCanTraverse` and `cssCanReceive` safely return `false`
//!    when a view's node was removed from the snapshot instead of force-unwrapping `s.node(id)!`.
//! 2. `Observation.swift` + `Accessibility.swift`: `rect(_:)` sanitizes `NaN`/`Infinity` so
//!    `JSONSerialization` never raises `NSInvalidArgumentException`, and `statusProjection`
//!    calls `shouldAnnounceLiveText` to debounce rapid streaming live-region updates.
//! 3. `TextMeasurement.swift` + `TextMeasureTypography.swift` + `Typography.swift`:
//!    `MeasurementFont` preserves `family`, `stretch`, `optical`, `ligatures`, `variations`,
//!    and `features`, resolving matching fonts while preserving the tabular-nums ASCII fast path.
//! 4. `Style.swift`: `SceneScroll` and `SceneBox` apply rounded corner clipping when
//!    `border-radius` + clipping (`overflow: hidden`/`scroll`) are present, and clear corner
//!    clipping when paint/radius is removed.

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
    // Prefer newest iOS runtime first so booted simulators match the installed SDK.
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

// ---------------------------------------------------------------------------
// 1. NativeAppearance.swift: nil snapshot node during hitTest must not trap
// ---------------------------------------------------------------------------

const NATIVE_APPEARANCE_HARNESS: &str = r#"
import Foundation
import UIKit

enum SceneTable { case effect }
enum SceneFlag { static let disabled: UInt32 = 1 << 0 }
struct ExactSceneEffect { var opacity: Float = 1; var interactive: UInt32 = 1; var disabled_styled: UInt32 = 0 }
struct ExactSceneNode { var flags: UInt32 = 0 }

final class Snapshot {
  var nodes: [UInt32: ExactSceneNode] = [:]
  var effects: [UInt32: ExactSceneEffect] = [:]
  var inertNodes: Set<UInt32> = []
  func node(_ id: UInt32) -> ExactSceneNode? { nodes[id] }
  func inert(_ id: UInt32) -> Bool { inertNodes.contains(id) }
  func row<T>(_ id: UInt32, _ table: SceneTable) -> T? {
    effects[id] as? T
  }
}

final class SceneBox: UIView { weak var host: SessionView? }
final class SceneScroll: UIScrollView { weak var host: SessionView? }

final class SessionView: UIView {
  var snapshot: Snapshot? = Snapshot()
  var views: [UInt32: UIView] = [:]
  var layers: [UInt32: CALayer] = [:]
  func isNonInteractiveTextView(_ view: UIView) -> Bool { view is UILabel }
}

@main
@MainActor
struct NativeAppearanceMain {
  static func check(_ cond: Bool, _ msg: String) {
    if !cond {
      fputs("FAIL: \(msg)\n", stderr)
      exit(2)
    }
  }

  static func main() {
    let host = SessionView(frame: CGRect(x: 0, y: 0, width: 200, height: 200))
    let s = host.snapshot!

    // Present node 1: interactive enabled box with pointer-events: none wrapper node 2.
    s.nodes[1] = ExactSceneNode(flags: 0)
    s.effects[1] = ExactSceneEffect(opacity: 1, interactive: 1, disabled_styled: 0)
    let box1 = SceneBox(frame: CGRect(x: 0, y: 0, width: 100, height: 100))
    box1.host = host
    box1.tag = 1
    host.views[1] = box1
    host.addSubview(box1)
    check(cssCanTraverse(box1) == true, "present interactive node must traverse")
    check(cssCanReceive(box1) == true, "present interactive node must receive")

    // Departing/stale view: still referenced in views[id], but node was removed from snapshot!
    s.nodes[2] = nil
    s.effects[2] = ExactSceneEffect(opacity: 1, interactive: 0, disabled_styled: 0)
    let departingTraverse = SceneBox(frame: CGRect(x: 0, y: 0, width: 100, height: 100))
    departingTraverse.host = host
    departingTraverse.tag = 2
    departingTraverse.isUserInteractionEnabled = false
    host.views[2] = departingTraverse
    host.addSubview(departingTraverse)

    let traverseResult = cssCanTraverse(departingTraverse)
    check(traverseResult == false, "removed node must return false from cssCanTraverse instead of crashing")

    s.nodes[3] = nil
    s.effects[3] = ExactSceneEffect(opacity: 1, interactive: 1, disabled_styled: 0)
    let departingReceive = SceneBox(frame: CGRect(x: 0, y: 0, width: 100, height: 100))
    departingReceive.host = host
    departingReceive.tag = 3
    host.views[3] = departingReceive
    host.addSubview(departingReceive)

    let receiveResult = cssCanReceive(departingReceive)
    check(receiveResult == false, "removed node must return false from cssCanReceive instead of crashing")

    print("NATIVE_APPEARANCE_SAFE_NODE_PASSED")
    exit(0)
  }
}
"#;

#[test]
fn native_appearance_hittest_handles_removed_snapshot_node_without_crash() {
    let src = fs::read_to_string(repo_root().join("apple/swift/NativeAppearance.swift")).unwrap();
    let tmp = tempfile::tempdir().unwrap();
    let na_path = tmp.path().join("NativeAppearance.swift");
    let harness_path = tmp.path().join("Harness.swift");
    let bin = tmp.path().join("na_fix");
    fs::write(&na_path, &src).unwrap();
    fs::write(&harness_path, NATIVE_APPEARANCE_HARNESS).unwrap();
    compile_swift(&[&na_path, &harness_path], &[], &bin);

    // W1 negative control: restoring force-unwrap in cssCanTraverse must trap/fail.
    let seeded_traverse = src.replacen(
        "  guard let node = s.node(id) else { return false }\n  let effect: ExactSceneEffect? = s.row(id, .effect)\n  return effect?.interactive == 0 && !s.inert(id) && node.flags & SceneFlag.disabled == 0",
        "  let effect: ExactSceneEffect? = s.row(id, .effect)\n  return effect?.interactive == 0 && !s.inert(id) && s.node(id)!.flags & SceneFlag.disabled == 0",
        1,
    );
    assert_ne!(
        seeded_traverse, src,
        "W1 cssCanTraverse anchor must exist in NativeAppearance.swift"
    );
    let seeded_t_path = tmp.path().join("NativeAppearanceSeedT.swift");
    let seeded_t_bin = tmp.path().join("na_seed_traverse");
    fs::write(&seeded_t_path, &seeded_traverse).unwrap();
    compile_swift(&[&seeded_t_path, &harness_path], &[], &seeded_t_bin);

    // W1 negative control: restoring force-unwrap in cssCanReceive must trap/fail.
    let seeded_receive = src.replacen(
        "  guard let node = s.node(id) else { return false }\n  let effect: ExactSceneEffect? = s.row(id, .effect)\n  return effect?.interactive != 0 && !s.inert(id) && node.flags & SceneFlag.disabled == 0",
        "  let effect: ExactSceneEffect? = s.row(id, .effect)\n  return effect?.interactive != 0 && !s.inert(id) && s.node(id)!.flags & SceneFlag.disabled == 0",
        1,
    );
    assert_ne!(
        seeded_receive, src,
        "W1 cssCanReceive anchor must exist in NativeAppearance.swift"
    );
    let seeded_r_path = tmp.path().join("NativeAppearanceSeedR.swift");
    let seeded_r_bin = tmp.path().join("na_seed_receive");
    fs::write(&seeded_r_path, &seeded_receive).unwrap();
    compile_swift(&[&seeded_r_path, &harness_path], &[], &seeded_r_bin);

    let Some(sim) = acquire_simulator() else {
        eprintln!("no simulator runtime; verified compilation only");
        return;
    };
    let res = run_on_sim(&sim, &bin);
    let stdout = String::from_utf8_lossy(&res.stdout);
    let stderr = String::from_utf8_lossy(&res.stderr);
    assert!(
        res.status.success() && stdout.contains("NATIVE_APPEARANCE_SAFE_NODE_PASSED"),
        "NativeAppearance nil-node hitTest failed:\nstatus={:?}\nstdout:\n{stdout}\nstderr:\n{stderr}",
        res.status
    );
    let res_t = run_on_sim(&sim, &seeded_t_bin);
    assert!(
        !res_t.status.success(),
        "W1 seeded cssCanTraverse force-unwrap MUST crash/fail"
    );
    let res_r = run_on_sim(&sim, &seeded_r_bin);
    assert!(
        !res_r.status.success(),
        "W1 seeded cssCanReceive force-unwrap MUST crash/fail"
    );
}

// ---------------------------------------------------------------------------
// 2. Observation.swift non-finite rect JSON guard + Accessibility.swift
//    live-region debounce wiring (shouldAnnounceLiveText) & safe frame guard
// ---------------------------------------------------------------------------

const ACCESS_OBS_HARNESS: &str = r#"
import Foundation
import UIKit

enum SceneTable: UInt32 { case authored = 1, covered = 2 }
enum SceneKind: UInt32 { case box = 1, text = 2, progress = 3 }
enum SceneFlag {
  static let disabled: UInt32 = 1 << 0
  static let layoutRtl: UInt32 = 1 << 1
  static let authoredInert: UInt32 = 1 << 2
}
enum SceneState {
  static let hidden: UInt32 = 1 << 0
  static let valued: UInt32 = 1 << 1
}
struct RoleAccess {
  var element: Bool = true
  var container: UIAccessibilityContainerType = .none
  var traits: UIAccessibilityTraits = []
  var modal: Bool = false
  var named: Bool = false
  var percent: Bool = false
}
enum SceneRole: UInt32 {
  case none = 0, text = 1, status = 2, button = 3
  var control: Bool { self == .button }
  var traits: UIAccessibilityTraits { self == .button ? .button : .staticText }
  var access: RoleAccess? { nil }
}
func stateTraits(_ state: UInt32) -> UIAccessibilityTraits { [] }
func argument(_ name: String) -> String? { nil }

struct ExactSceneNode { var node: UInt32; var generation: UInt32; var kind: UInt32 = 2; var flags: UInt32 = 0 }
struct ExactSceneAuthored { var node: UInt32; var role: UInt32; var state: UInt32 = 0; var value: UInt32 = 0 }
struct ExactSceneText { var node: UInt32 }
struct ExactSceneRemoval { var key: UInt64; var table: UInt32 }

final class Revision {
  var nodes: [ExactSceneNode] = []
  var roles: [ExactSceneAuthored] = []
  var texts: [ExactSceneText] = []
  var removals: [ExactSceneRemoval] = []
}

final class Snapshot {
  var nodes: [UInt32: ExactSceneNode] = [:]
  var roles: [UInt32: SceneRole] = [:]
  var authoredRows: [UInt32: ExactSceneAuthored] = [:]
  var texts: [UInt32: String] = [:]
  var parents: [UInt32: Int64] = [:]
  var childrenMap: [UInt32: [UInt32]] = [:]
  var all: [UInt32] = []
  var order: [UInt32] = []
  var hasModal = false
  func node(_ id: UInt32) -> ExactSceneNode? { nodes[id] }
  func role(_ id: UInt32) -> SceneRole { roles[id] ?? .none }
  func text(_ id: UInt32) -> String { texts[id] ?? "" }
  func name(_ id: UInt32) -> String { texts[id] ?? "" }
  func parent(_ id: UInt32) -> Int64 { parents[id] ?? -1 }
  func children(_ id: UInt32) -> [UInt32] { childrenMap[id] ?? [] }
  func inert(_ id: UInt32) -> Bool { false }
  func subtree(_ roots: [UInt32]) -> [UInt32] { roots }
  func place(_ id: UInt32) -> Int? { all.firstIndex(of: id) }
  func row<T>(_ id: UInt32, _ table: SceneTable) -> T? {
    if table == .authored { return authoredRows[id] as? T }
    return nil
  }
}

final class SessionView: UIView {
  var snapshot: Snapshot? = Snapshot()
  var views: [UInt32: UIView] = [:]
  var accessObjects: [UInt32: (UInt32, UIAccessibilityElement)] = [:]
  var presentedStates: [UInt32: UInt32] = [:]
  var liveRegionCadence: [UInt32: (TimeInterval, String)] = [:]
  var containerAccess = Set<ObjectIdentifier>()
  var openModal: UInt32?
  var announcements: [[String: Any]] = []
  var placements: [UInt32: CGRect] = [:]
  var postedStatuses: [String] = []

  func placement(_ id: UInt32) -> (UIView, CGRect)? {
    placements[id].map { (self, $0) }
  }
  func observeStatusProjection(_ observation: String) {}
  func observeStatusArgument(
    _ observation: String?, _ text: String, _ attributes: [NSAttributedString.Key: Any]
  ) -> NSAttributedString {
    postedStatuses.append(text)
    return NSAttributedString(string: text, attributes: attributes)
  }
}

@main
@MainActor
struct AccessObsMain {
  static func check(_ cond: Bool, _ msg: String) {
    if !cond {
      fputs("FAIL: \(msg)\n", stderr)
      exit(2)
    }
  }

  static func main() {
    // 1. Non-finite CGRect values MUST produce valid JSON without NSInvalidArgumentException.
    let nanRect = CGRect(x: CGFloat.nan, y: 12, width: CGFloat.infinity, height: 42)
    let encoded = rect(nanRect)
    check(encoded.allSatisfy(\.isFinite), "rect(nanRect) must produce only finite doubles; got \(encoded)")
    let infHeightRect = CGRect(x: 10, y: 20, width: 30, height: CGFloat.infinity)
    let infEncoded = rect(infHeightRect)
    check(infEncoded == [10.0, 20.0, 30.0, 0.0], "rect() must preserve finite components and sanitize Infinity; got \(infEncoded)")
    let nullEncoded = rect(.null)
    check(nullEncoded == [0.0, 0.0, 0.0, 0.0], "rect(.null) must sanitize to zeros; got \(nullEncoded)")
    let payload: [String: Any] = ["frame": encoded, "infFrame": infEncoded, "nullFrame": nullEncoded]
    check(JSONSerialization.isValidJSONObject(payload), "sanitized rect payload must be valid JSON")
    do {
      let bytes = try JSONSerialization.data(withJSONObject: payload, options: [.sortedKeys])
      check(!bytes.isEmpty, "serialized JSON bytes must be non-empty")
    } catch {
      check(false, "JSONSerialization threw unexpectedly: \(error)")
    }

    // 2. accessObject() must sanitize non-finite placement frames so AX never gets NaN bounds.
    let host = SessionView(frame: CGRect(x: 0, y: 0, width: 320, height: 640))
    let s = host.snapshot!
    s.nodes[10] = ExactSceneNode(node: 10, generation: 1)
    s.roles[10] = .status
    s.texts[10] = "Token 1"
    s.all = [10]
    host.placements[10] = CGRect(x: CGFloat.nan, y: 10, width: 100, height: CGFloat.infinity)
    guard let axElem = host.accessObject(10) else {
      check(false, "accessObject(10) must return element")
      return
    }
    check(
      axElem.accessibilityFrameInContainerSpace == .zero,
      "accessObject must sanitize non-finite frame to .zero; got \(axElem.accessibilityFrameInContainerSpace)"
    )

    // 3. statusProjection must wire shouldAnnounceLiveText to debounce rapid mid-sentence tokens
    //    while announcing initial mount, sentence boundaries, and post-350ms settle.
    s.nodes[1] = ExactSceneNode(node: 1, generation: 1)
    s.roles[1] = .status
    s.texts[1] = ""
    s.all = [1]

    func applyToken(_ text: String, generation: UInt32 = 1) {
      let rev = Revision()
      rev.nodes = [ExactSceneNode(node: 1, generation: generation)]
      rev.texts = [ExactSceneText(node: 1)]
      let post = host.statusProjection(s, rev, moved: [], entries: [], inert: [])
      s.nodes[1] = ExactSceneNode(node: 1, generation: generation)
      s.texts[1] = text
      post([])
    }

    // Initial non-empty token announces immediately (first appearance).
    applyToken("Hel")
    check(host.postedStatuses == ["Hel"], "first status appearance must announce; got \(host.postedStatuses)")

    // Rapid streaming tokens (< 350ms, no sentence boundary) MUST be debounced!
    applyToken("Hello")
    applyToken("Hello wor")
    applyToken("Hello world")
    check(
      host.postedStatuses == ["Hel"],
      "rapid mid-sentence tokens must be debounced by shouldAnnounceLiveText; got \(host.postedStatuses)"
    )

    // Sentence boundary ('.', '!', '?', '\n') announces immediately even within 350ms!
    applyToken("Hello world.")
    check(
      host.postedStatuses == ["Hel", "Hello world."],
      "sentence boundary must flush announcement immediately; got \(host.postedStatuses)"
    )

    // Generation bump / re-mount with same text re-announces (not stuck in stale debounce state).
    applyToken("Hello world.", generation: 2)
    check(
      host.postedStatuses == ["Hel", "Hello world.", "Hello world."],
      "remounted status with new generation must re-announce; got \(host.postedStatuses)"
    )

    print("OBSERVATION_AND_LIVE_REGION_PASSED")
    exit(0)
  }
}
"#;

#[test]
fn nonfinite_rect_json_guard_and_live_region_debounce_pass_with_w1_seeds() {
    let obs_src = fs::read_to_string(repo_root().join("apple/swift/Observation.swift")).unwrap();
    let acc_src = fs::read_to_string(repo_root().join("apple/swift/Accessibility.swift")).unwrap();
    let tmp = tempfile::tempdir().unwrap();
    let obs_path = tmp.path().join("Observation.swift");
    let acc_path = tmp.path().join("Accessibility.swift");
    let harness_path = tmp.path().join("Harness.swift");
    let bin = tmp.path().join("access_obs_fix");

    fs::write(&obs_path, &obs_src).unwrap();
    fs::write(&acc_path, &acc_src).unwrap();
    fs::write(&harness_path, ACCESS_OBS_HARNESS).unwrap();
    let defines = [
        "ACCESSIBILITY",
        "STATUS_ANNOUNCEMENTS",
        "STATUS_OBSERVATION",
    ];
    compile_swift(&[&obs_path, &acc_path, &harness_path], &defines, &bin);

    // W1 seed 1: raw Double.init in Observation.swift must fail non-finite rect test.
    let seeded_obs = obs_src.replacen(
        "  guard !r.isNull else { return [0.0, 0.0, 0.0, 0.0] }\n  return [r.minX, r.minY, r.width, r.height].map { $0.isFinite ? Double($0) : 0.0 }",
        "  [r.minX, r.minY, r.width, r.height].map(Double.init)",
        1,
    );
    assert_ne!(
        seeded_obs, obs_src,
        "W1 rect() anchor must exist in Observation.swift"
    );
    let seeded_obs_path = tmp.path().join("ObservationSeed.swift");
    let seeded_obs_bin = tmp.path().join("access_obs_seed_rect");
    fs::write(&seeded_obs_path, &seeded_obs).unwrap();
    compile_swift(
        &[&seeded_obs_path, &acc_path, &harness_path],
        &defines,
        &seeded_obs_bin,
    );

    // W1 seed 2: bypassing shouldAnnounceLiveText in Accessibility.swift must fail debounce test.
    let seeded_acc = acc_src.replacen(
        "self.shouldAnnounceLiveText(",
        "true || self.shouldAnnounceLiveText(",
        1,
    );
    assert_ne!(
        seeded_acc, acc_src,
        "W1 shouldAnnounceLiveText call site anchor must exist in Accessibility.swift"
    );
    let seeded_acc_path = tmp.path().join("AccessibilitySeed.swift");
    let seeded_acc_bin = tmp.path().join("access_obs_seed_live");
    fs::write(&seeded_acc_path, &seeded_acc).unwrap();
    compile_swift(
        &[&obs_path, &seeded_acc_path, &harness_path],
        &defines,
        &seeded_acc_bin,
    );

    let Some(sim) = acquire_simulator() else {
        eprintln!("no simulator runtime; verified compilation only");
        return;
    };
    let res = run_on_sim(&sim, &bin);
    let stdout = String::from_utf8_lossy(&res.stdout);
    let stderr = String::from_utf8_lossy(&res.stderr);
    assert!(
        res.status.success() && stdout.contains("OBSERVATION_AND_LIVE_REGION_PASSED"),
        "Observation + Accessibility test failed:\nstdout:\n{stdout}\nstderr:\n{stderr}"
    );

    let res_obs = run_on_sim(&sim, &seeded_obs_bin);
    assert!(
        !res_obs.status.success(),
        "W1 seeded Observation.swift without finite guard MUST fail"
    );
    let res_acc = run_on_sim(&sim, &seeded_acc_bin);
    assert!(
        !res_acc.status.success(),
        "W1 seeded Accessibility.swift bypassing shouldAnnounceLiveText MUST fail"
    );
    assert!(
        String::from_utf8_lossy(&res_acc.stderr)
            .contains("rapid mid-sentence tokens must be debounced"),
        "unexpected live-region seed stderr: {}",
        String::from_utf8_lossy(&res_acc.stderr)
    );
}

// ---------------------------------------------------------------------------
// 3. TextMeasurement.swift: stretch, optical, family, ligatures, variations, features
// ---------------------------------------------------------------------------

const TEXT_MEASURE_HARNESS: &str = r#"
import CoreText
import Foundation
import UIKit

struct ExactSceneMetrics: Equatable {
  var width: Float = 0
  var height: Float = 0
  var baseline: Float = 0
}
struct ExactSceneResolvedStyle {
  var size: Float = 17
  var weight: UInt32 = 400
  var slant: UInt32 = 0
  var stretch: Float = 100
  var optical: UInt32 = 0
  var family: UInt32 = 0
  var line_height_set: UInt32 = 0
  var line_height: Float = 0
  var spacing: Float = 0
  var numeric: UInt32 = 0
  var ligatures: UInt32 = 0
  var bold: UInt32 = 0
  var variations_offset: UInt32 = 0
  var variations_count: UInt32 = 0
  var features_offset: UInt32 = 0
  var features_count: UInt32 = 0
}
struct ExactSceneMeasureRun {
  var style: ExactSceneResolvedStyle = ExactSceneResolvedStyle()
  var text_offset: UInt32 = 0
  var text_count: UInt32 = 0
}
struct ExactSceneMeasureParagraph {
  var strut: ExactSceneResolvedStyle = ExactSceneResolvedStyle()
  var markup: UInt32 = 0
  var direction: UInt32 = 0
  var alignment: UInt32 = 0
  var clamp: UInt32 = 0
  var overflow: UInt32 = 0
  var wrap: UInt32 = 0
  var whitespace: UInt32 = 0
  var wrap_style: UInt32 = 0
  var indent: Float = 0
  var hyphens: UInt32 = 0
  var trim: UInt32 = 0
  var edge: UInt32 = 0
}
enum SceneKernelDirection: UInt32 { case ltr = 0, rtl = 1 }
enum SceneKernelFontStyle: UInt32 { case normal = 0, italic = 1 }
enum SceneKernelFontVariantNumeric: UInt32 { case normal = 0, tabularnums = 1 }
enum SceneKernelWhiteSpace: UInt32 { case normal = 0, prewrap = 1, nowrap = 2, preline = 3, pre = 4 }
enum SceneKernelTextOverflow: UInt32 { case clip = 0, ellipsis = 1 }
func textAlignment(_ raw: UInt32) -> NSTextAlignment { .natural }
func textDecoration(_ raw: UInt32) -> [NSAttributedString.Key: Any] { [:] }
func clampBaseline(_ baseline: CGFloat, height: Float) -> Float {
  let b = Float(baseline)
  guard b.isFinite, height.isFinite, height > 0 else { return 0 }
  return min(max(0, b), height)
}
enum SceneTable { case textstyle }
final class Snapshot {
  func row<T>(_ id: UInt32, _ table: SceneTable) -> T? { nil }
  func text(_ id: UInt32) -> String { "" }
}
final class SessionView: UIView {
  var snapshot: Snapshot? = Snapshot()
  var views: [UInt32: UIView] = [:]
  var typographyCache: AnyObject?
  func platformFont(_ id: UInt32) -> UIFont { .systemFont(ofSize: 17) }
}
struct ExactSceneTextStyle {
  var weight: UInt32 = 0; var slant: UInt32 = 0; var numeric: UInt32 = 0
  var alignment: UInt32 = 0; var line_height_set: UInt32 = 0; var line_height: Float = 0
  var whitespace: UInt32 = 0; var clamp: UInt32 = 0; var overflow: UInt32 = 0
  var spacing: Float = 0; var direction: UInt32 = 0; var decoration: UInt32 = 0
}

@main
@MainActor
struct TextMeasureMain {
  static func check(_ cond: Bool, _ msg: String) {
    if !cond {
      fputs("FAIL: \(msg)\n", stderr)
      exit(2)
    }
  }

  static func measureOne(
    _ text: String, _ configure: (inout ExactSceneResolvedStyle, inout [UInt8]) -> Void
  ) -> ExactSceneMetrics {
    var arena = Array(text.utf8)
    var style = ExactSceneResolvedStyle()
    style.size = 24
    style.weight = 400
    configure(&style, &arena)
    var run = ExactSceneMeasureRun(style: style, text_offset: 0, text_count: UInt32(text.utf8.count))
    var p = ExactSceneMeasureParagraph()
    p.strut = style
    var out = ExactSceneMetrics()
    arena.withUnsafeBufferPointer { buf in
      measureStyledText(&run, 1, &p, buf.baseAddress, buf.count, .infinity, &out)
    }
    return out
  }

  static func main() {
    let sample = "iiiii WWW 0123456789"
    // 1. Monospace family (family = 5/6) MUST measure wider than proportional system-ui (family = 0)
    //    for narrow characters like "iiiiiiiii"!
    let narrowText = "iiiiiiiiiiii"
    let propMetrics = measureOne(narrowText) { s, _ in s.family = 0 }
    let monoMetrics = measureOne(narrowText) { s, _ in s.family = 5 }
    check(
      monoMetrics.width > propMetrics.width + 20,
      "monospace family=5 must measure significantly wider than system-ui for 'i's: mono=\(monoMetrics.width) prop=\(propMetrics.width)"
    )

    // 2. Serif family (family = 4) resolves a distinct font descriptor from default sans-serif.
    var serifStyle = ExactSceneResolvedStyle()
    serifStyle.size = 24
    serifStyle.weight = 400
    serifStyle.family = 4
    let emptyBytes: [UInt8] = [0]
    let serifFont = emptyBytes.withUnsafeBufferPointer { MeasurementFont(serifStyle, $0).resolve() }
    var sansStyle = serifStyle
    sansStyle.family = 0
    let sansFont = emptyBytes.withUnsafeBufferPointer { MeasurementFont(sansStyle, $0).resolve() }
    check(
      serifFont.fontName != sansFont.fontName,
      "serif family=4 must resolve a different face from sans-serif: serif=\(serifFont.fontName) sans=\(sansFont.fontName)"
    )

    // 3. font-stretch (50% condensed vs 150% expanded) MUST change measured width on SF Pro!
    let normalStretch = measureOne(sample) { s, _ in s.stretch = 100 }
    let condensed = measureOne(sample) { s, _ in s.stretch = 50 }
    let expanded = measureOne(sample) { s, _ in s.stretch = 150 }
    check(
      condensed.width < normalStretch.width && expanded.width > normalStretch.width,
      "font-stretch must affect measured width: condensed=\(condensed.width) normal=\(normalStretch.width) expanded=\(expanded.width)"
    )

    // 4. font-variation-settings ("wdth" 60 vs "wdth" 140) MUST change measured width.
    let varNarrow = measureOne(sample) { s, arena in
      let v = Array("\"wdth\" 60".utf8)
      s.variations_offset = UInt32(arena.count)
      s.variations_count = UInt32(v.count)
      arena.append(contentsOf: v)
    }
    let varWide = measureOne(sample) { s, arena in
      let v = Array("\"wdth\" 140".utf8)
      s.variations_offset = UInt32(arena.count)
      s.variations_count = UInt32(v.count)
      arena.append(contentsOf: v)
    }
    check(
      varWide.width > varNarrow.width + 10,
      "font-variation-settings wdth must affect measured width: narrow=\(varNarrow.width) wide=\(varWide.width)"
    )

    // 5. font-feature-settings ("tnum" 1 vs "pnum" 1) and ligatures resolve distinct CTFont feature attributes.
    let featBytes = Array("\"tnum\" 1".utf8)
    var featStyle = ExactSceneResolvedStyle()
    featStyle.size = 24
    featStyle.weight = 400
    featStyle.ligatures = 2 // no-common-ligatures
    featStyle.features_offset = 0
    featStyle.features_count = UInt32(featBytes.count)
    let featFont = featBytes.withUnsafeBufferPointer { MeasurementFont(featStyle, $0).resolve() }
    let ctFeatures = CTFontDescriptorCopyAttribute(
      CTFontCopyFontDescriptor(featFont as CTFont), kCTFontFeatureSettingsAttribute
    ) as? [[CFString: Any]] ?? []
    check(
      !ctFeatures.isEmpty,
      "ligatures + font-feature-settings must be attached to resolved CTFont descriptor"
    )

    // 5b. font-optical-sizing: none (optical = 1) disables optical size variation on SF Pro.
    var optStyle = ExactSceneResolvedStyle()
    optStyle.size = 24
    optStyle.weight = 400
    optStyle.optical = 1
    let optFont = emptyBytes.withUnsafeBufferPointer { MeasurementFont(optStyle, $0).resolve() }
    let optAttr = CTFontDescriptorCopyAttribute(
      CTFontCopyFontDescriptor(optFont as CTFont), kCTFontOpticalSizeAttribute
    ) as? String
    check(
      optAttr == "none",
      "optical=1 must set kCTFontOpticalSizeAttribute to \"none\"; got \(String(describing: optAttr))"
    )

    // 6. Plain system tabular-nums ASCII fast path still matches NSString exact width!
    let digits = "$1,234.56"
    let tabMetrics = measureOne(digits) { s, _ in s.numeric = 1 }
    let refFont = typographyFont(UIFont.systemFont(ofSize: 24, weight: .regular), 0, 1)
    let refWidth = Float(ceil((digits as NSString).size(withAttributes: [.font: refFont]).width))
    check(
      tabMetrics.width == refWidth,
      "plain tabular-nums ASCII fast path must match NSString width: got=\(tabMetrics.width) ref=\(refWidth)"
    )

    print("TEXT_MEASUREMENT_FULL_TYPOGRAPHY_PASSED")
    exit(0)
  }
}
"#;

#[test]
fn text_measurement_resolves_family_stretch_optical_variations_and_features() {
    let tm_src = fs::read_to_string(repo_root().join("apple/swift/TextMeasurement.swift")).unwrap();
    let tmt_src =
        fs::read_to_string(repo_root().join("apple/swift/TextMeasureTypography.swift")).unwrap();
    let typo_src = fs::read_to_string(repo_root().join("apple/swift/Typography.swift")).unwrap();
    let ts_src = fs::read_to_string(repo_root().join("apple/swift/TextStyle.swift")).unwrap();
    let tmp = tempfile::tempdir().unwrap();
    let tm_path = tmp.path().join("TextMeasurement.swift");
    let tmt_path = tmp.path().join("TextMeasureTypography.swift");
    let typo_path = tmp.path().join("Typography.swift");
    let ts_path = tmp.path().join("TextStyle.swift");
    let harness_path = tmp.path().join("Harness.swift");
    let bin = tmp.path().join("text_measure_fix");

    fs::write(&tm_path, &tm_src).unwrap();
    fs::write(&tmt_path, &tmt_src).unwrap();
    fs::write(&typo_path, &typo_src).unwrap();
    fs::write(&ts_path, &ts_src).unwrap();
    fs::write(&harness_path, TEXT_MEASURE_HARNESS).unwrap();
    let defines = ["TYPOGRAPHY"];
    compile_swift(
        &[&tm_path, &tmt_path, &typo_path, &ts_path, &harness_path],
        &defines,
        &bin,
    );

    // W1 seed: dropping applyMeasurementTypography + family resolution must fail!
    let seeded_tm = tm_src
        .replacen("switch family {", "switch UInt32(0) {", 1)
        .replacen(
            "guard !key.usesPlainSystemFont else { return base }",
            "guard false else { return base }",
            1,
        );
    assert_ne!(
        seeded_tm, tm_src,
        "W1 TextMeasurement seed anchor must exist"
    );
    let seeded_tm_path = tmp.path().join("TextMeasurementSeed.swift");
    let seeded_bin = tmp.path().join("text_measure_seed");
    fs::write(&seeded_tm_path, &seeded_tm).unwrap();
    compile_swift(
        &[
            &seeded_tm_path,
            &tmt_path,
            &typo_path,
            &ts_path,
            &harness_path,
        ],
        &defines,
        &seeded_bin,
    );

    let Some(sim) = acquire_simulator() else {
        eprintln!("no simulator runtime; verified compilation only");
        return;
    };
    let res = run_on_sim(&sim, &bin);
    let stdout = String::from_utf8_lossy(&res.stdout);
    let stderr = String::from_utf8_lossy(&res.stderr);
    assert!(
        res.status.success() && stdout.contains("TEXT_MEASUREMENT_FULL_TYPOGRAPHY_PASSED"),
        "TextMeasurement test failed:\nstdout:\n{stdout}\nstderr:\n{stderr}"
    );
    let seeded_res = run_on_sim(&sim, &seeded_bin);
    assert!(
        !seeded_res.status.success(),
        "W1 seeded TextMeasurement dropping family/stretch/variations MUST fail"
    );

    // Also verify TextMeasurement.swift compiles cleanly against TextMeasureLabel.swift
    // (the non-TYPOGRAPHY build configuration used by apps without typography rows).
    let tml_src =
        fs::read_to_string(repo_root().join("apple/swift/TextMeasureLabel.swift")).unwrap();
    let tml_path = tmp.path().join("TextMeasureLabel.swift");
    let label_harness_path = tmp.path().join("LabelHarness.swift");
    let label_bin = tmp.path().join("text_measure_label_check");
    fs::write(&tml_path, &tml_src).unwrap();
    fs::write(
        &label_harness_path,
        r#"
import CoreText
import UIKit
struct ExactSceneMetrics { var width: Float = 0; var height: Float = 0; var baseline: Float = 0 }
struct ExactSceneResolvedStyle {
  var size: Float = 17; var weight: UInt32 = 400; var slant: UInt32 = 0
  var stretch: Float = 100; var optical: UInt32 = 0; var family: UInt32 = 0
  var line_height_set: UInt32 = 0; var line_height: Float = 0; var spacing: Float = 0
  var numeric: UInt32 = 0; var ligatures: UInt32 = 0; var bold: UInt32 = 0
  var variations_offset: UInt32 = 0; var variations_count: UInt32 = 0
  var features_offset: UInt32 = 0; var features_count: UInt32 = 0
}
struct ExactSceneMeasureRun { var style = ExactSceneResolvedStyle(); var text_offset: UInt32 = 0; var text_count: UInt32 = 0 }
struct ExactSceneMeasureParagraph {
  var strut = ExactSceneResolvedStyle(); var markup: UInt32 = 0; var direction: UInt32 = 0
  var alignment: UInt32 = 0; var clamp: UInt32 = 0; var overflow: UInt32 = 0; var wrap: UInt32 = 0
  var whitespace: UInt32 = 0; var wrap_style: UInt32 = 0; var indent: Float = 0
  var hyphens: UInt32 = 0; var trim: UInt32 = 0; var edge: UInt32 = 0
}
enum SceneKernelDirection: UInt32 { case ltr = 0, rtl = 1 }
enum SceneKernelFontStyle: UInt32 { case normal = 0, italic = 1 }
enum SceneTable { case textstyle }
struct ExactSceneTextStyle { var weight: UInt32 = 0; var alignment: UInt32 = 0 }
final class Snapshot {
  func row<T>(_ id: UInt32, _ table: SceneTable) -> T? { nil }
  func text(_ id: UInt32) -> String { "" }
}
final class SessionView: UIView {
  var snapshot: Snapshot? = Snapshot()
  func platformFont(_ id: UInt32) -> UIFont { .systemFont(ofSize: 17) }
}
func textAlignment(_ raw: UInt32) -> NSTextAlignment { .natural }
func clampBaseline(_ baseline: CGFloat, height: Float) -> Float { Float(baseline) }
func measureSingleLineCoreText(_ raw: UnsafeBufferPointer<UInt8>, _ font: UIFont, _ width: Float) -> ExactSceneMetrics? { nil }
@main struct LabelMain { static func main() {} }
"#,
    )
    .unwrap();
    compile_swift(
        &[&tm_path, &tml_path, &ts_path, &label_harness_path],
        &[],
        &label_bin,
    );
}

// ---------------------------------------------------------------------------
// 4. Style.swift: rounded corner clipping on SceneScroll and SceneBox
// ---------------------------------------------------------------------------

const STYLE_CORNER_CLIP_HARNESS: &str = r#"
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
  var clips: [UInt32: ExactSceneClipRect] = [:]
  var paints: [UInt32: ExactScenePaint] = [:]
  func node(_ id: UInt32) -> ExactSceneNode? { nodes[id] }
  func row<T>(_ id: UInt32, _ table: SceneTable) -> T? {
    switch table {
    case .cliprect: return clips[id] as? T
    case .paint: return paints[id] as? T
    default: return nil
    }
  }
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
  func placement(_ id: UInt32) -> (UIView, CGRect)? {
    snapshot?.node(id).map { (self, $0.frame) }
  }
  func takePooledLayer() -> CALayer? { nil }
  func poolRemovedLayer(_ layer: CALayer) { layer.removeFromSuperlayer() }
  func frameLayer(_ layer: CALayer, _ rect: CGRect) { layer.frame = rect }
  func placeLayer(_ layer: CALayer, below: CALayer, in parent: CALayer) {
    parent.insertSublayer(layer, below: below)
  }
}

@main
@MainActor
struct StyleCornerClipMain {
  static func check(_ cond: Bool, _ msg: String) {
    if !cond {
      fputs("FAIL: \(msg)\n", stderr)
      exit(2)
    }
  }

  static func main() {
    let host = SessionView(frame: CGRect(x: 0, y: 0, width: 300, height: 300))
    let s = host.snapshot!

    // 1. SceneScroll with uniform border-radius=20 and full-bounds ClipRect (no border):
    //    uses native cornerRadius=20 + clipsToBounds=true (zero CAShapeLayer mask overhead).
    let scroll = SceneScroll(frame: CGRect(x: 0, y: 0, width: 120, height: 80))
    scroll.host = host
    scroll.tag = 1
    host.views[1] = scroll
    host.addSubview(scroll)
    s.nodes[1] = ExactSceneNode(node: 1, flags: 0, frame: scroll.frame)
    s.clips[1] = ExactSceneClipRect(x: 0, y: 0, width: 120, height: 80)
    var uniformPaint = ExactScenePaint()
    uniformPaint.background_light = 0x153f6aff
    uniformPaint.background_dark = 0x153f6aff
    uniformPaint.top_left_x = 20; uniformPaint.top_left_y = 20
    uniformPaint.top_right_x = 20; uniformPaint.top_right_y = 20
    uniformPaint.bottom_right_x = 20; uniformPaint.bottom_right_y = 20
    uniformPaint.bottom_left_x = 20; uniformPaint.bottom_left_y = 20
    s.paints[1] = uniformPaint
    host.style(1)

    check(scroll.clipsToBounds == true, "rounded SceneScroll must have clipsToBounds=true")
    check(
      scroll.layer.cornerRadius == 20,
      "uniform rounded SceneScroll must apply cornerRadius=20; got \(scroll.layer.cornerRadius)"
    )
    check(scroll.layer.mask == nil, "uniform rounded SceneScroll should use native cornerRadius without CAShapeLayer mask")

    // Removing paint clears cornerRadius back to 0 cleanly!
    s.paints[1] = nil
    host.style(1)
    check(scroll.layer.cornerRadius == 0, "removing paint must clear SceneScroll cornerRadius; got \(scroll.layer.cornerRadius)")

    // 2. SceneScroll with unequal per-corner radii (elliptical 24x12 + 0 on other corners):
    //    applies rounded CAShapeLayer mask whose path excludes the clipped outer corner (1, 1)!
    var elliptical = ExactScenePaint()
    elliptical.background_light = 0x153f6aff
    elliptical.background_dark = 0x153f6aff
    elliptical.top_left_x = 24; elliptical.top_left_y = 16
    s.paints[1] = elliptical
    host.style(1)
    guard let scrollMask = scroll.layer.mask as? CAShapeLayer, let scrollPath = scrollMask.path else {
      check(false, "elliptical rounded SceneScroll must install a CAShapeLayer clip mask")
      return
    }
    check(
      !scrollPath.contains(CGPoint(x: 1, y: 1)),
      "elliptical rounded SceneScroll mask must exclude top-left outer corner (1,1)"
    )
    check(
      scrollPath.contains(CGPoint(x: 60, y: 40)),
      "elliptical rounded SceneScroll mask must include interior center (60,40)"
    )
    check(
      scrollPath.boundingBoxOfPath == CGRect(x: 0, y: 0, width: 120, height: 80),
      "rounded mask boundingBoxOfPath must still match ClipRect for SceneChecks; got \(scrollPath.boundingBoxOfPath)"
    )

    // 3. SceneBox with ClipRect and border-radius=20:
    //    applies rounded CAShapeLayer mask excluding outer corner (1, 1) and rejecting hitTest at corner!
    let box = SceneBox(frame: CGRect(x: 0, y: 100, width: 120, height: 80))
    box.host = host
    box.tag = 2
    host.views[2] = box
    host.addSubview(box)
    let childBtn = SceneControl(frame: CGRect(x: 0, y: 0, width: 120, height: 80))
    childBtn.tag = 3
    box.addSubview(childBtn)
    s.nodes[2] = ExactSceneNode(node: 2, flags: 0, frame: box.frame)
    s.clips[2] = ExactSceneClipRect(x: 0, y: 0, width: 120, height: 80)
    s.paints[2] = uniformPaint
    host.style(2)

    guard let boxMask = box.layer.mask as? CAShapeLayer, let boxPath = boxMask.path else {
      check(false, "rounded clipped SceneBox must install a CAShapeLayer clip mask")
      return
    }
    check(
      !boxPath.contains(CGPoint(x: 1, y: 1)),
      "rounded SceneBox clip mask must exclude clipped corner (1,1)"
    )
    check(
      boxPath.contains(CGPoint(x: 60, y: 40)),
      "rounded SceneBox clip mask must include interior (60,40)"
    )
    check(
      box.hitTest(CGPoint(x: 1, y: 1), with: nil) == nil,
      "hitTest inside clipped rounded corner of SceneBox must return nil"
    )
    check(
      box.hitTest(CGPoint(x: 60, y: 40), with: nil) === childBtn,
      "hitTest inside rounded SceneBox interior must hit child control"
    )

    // 4. Plain SceneScroll with ClipRect and NO border-radius keeps zero masks & zero cornerRadius!
    let plainScroll = SceneScroll(frame: CGRect(x: 150, y: 0, width: 100, height: 48))
    plainScroll.host = host
    plainScroll.tag = 4
    host.views[4] = plainScroll
    host.addSubview(plainScroll)
    s.nodes[4] = ExactSceneNode(node: 4, flags: 0, frame: plainScroll.frame)
    s.clips[4] = ExactSceneClipRect(x: 0, y: 0, width: 100, height: 48)
    host.style(4)
    check(
      plainScroll.clipsToBounds && plainScroll.layer.mask == nil && plainScroll.layer.cornerRadius == 0,
      "unrounded SceneScroll must pay zero masks and zero cornerRadius"
    )

    print("STYLE_ROUNDED_CORNER_CLIP_PASSED")
    exit(0)
  }
}
"#;

#[test]
fn style_rounded_corner_clipping_on_scene_scroll_and_box_with_w1_seed() {
    let style_src = fs::read_to_string(repo_root().join("apple/swift/Style.swift")).unwrap();
    let tmp = tempfile::tempdir().unwrap();
    let style_path = tmp.path().join("Style.swift");
    let harness_path = tmp.path().join("Harness.swift");
    let bin = tmp.path().join("style_corner_clip");

    fs::write(&style_path, &style_src).unwrap();
    fs::write(&harness_path, STYLE_CORNER_CLIP_HARNESS).unwrap();
    compile_swift(&[&style_path, &harness_path], &["BOX_PAINT"], &bin);

    // W1 seed: disabling rounded corner clipping in clip() and clipBoxCorners() must fail!
    let seeded_style = style_src
        .replacen(
            "let rounded = painted.map { hasCornerRadii($0) } ?? false",
            "let rounded = false",
            1,
        )
        .replacen("clipBoxCorners(id, layer)", "let _ = layer", 1);
    assert_ne!(
        seeded_style, style_src,
        "W1 Style rounded clip anchor must exist"
    );
    let seeded_path = tmp.path().join("StyleSeed.swift");
    let seeded_bin = tmp.path().join("style_corner_clip_seed");
    fs::write(&seeded_path, &seeded_style).unwrap();
    compile_swift(&[&seeded_path, &harness_path], &["BOX_PAINT"], &seeded_bin);

    let Some(sim) = acquire_simulator() else {
        eprintln!("no simulator runtime; verified compilation only");
        return;
    };
    let res = run_on_sim(&sim, &bin);
    let stdout = String::from_utf8_lossy(&res.stdout);
    let stderr = String::from_utf8_lossy(&res.stderr);
    assert!(
        res.status.success() && stdout.contains("STYLE_ROUNDED_CORNER_CLIP_PASSED"),
        "Style rounded corner clip failed:\nstdout:\n{stdout}\nstderr:\n{stderr}"
    );
    let seeded_res = run_on_sim(&sim, &seeded_bin);
    assert!(
        !seeded_res.status.success(),
        "W1 seeded Style.swift omitting rounded corner clipping MUST fail"
    );
}

const CHROME_BAR_ITEMS_HARNESS: &str = r##"
import Foundation
import UIKit

enum SceneTable: UInt32 {
  case chrome = 1
  case chromeitem = 2
  case covered = 3
}

struct ExactSceneEntry {
  var visit: UInt64
  var node: UInt32
  var outlet: UInt32
  var column: UInt32
}

struct ExactSceneChrome {
  var node: UInt32
  var bar: UInt32
  var mode: UInt32
  var large: UInt32
  var scroll: UInt32
  var header: UInt32
}

struct ExactSceneChromeItem {
  var node: UInt32
  var route: UInt32
  var header: UInt32
  var ordinal: UInt32
  var flags: UInt32
}

struct ExactSceneCovered {
  var node: UInt32
  var whole: UInt32
}

struct ExactSceneNode {
  var node: UInt32
  var generation: UInt32
}

final class FakeSideStore {
  var texts: [UInt64: String] = [:]
}

func stringBytes(_ read: (UnsafeMutablePointer<Int>) -> UnsafePointer<UInt8>?) -> String {
  var count = 0
  guard let ptr = read(&count), count > 0 else { return "" }
  return String(decoding: UnsafeBufferPointer(start: ptr, count: count), as: UTF8.self)
}

func exact_snapshot_side_text(
  _ raw: UnsafeMutableRawPointer?,
  _ table: UInt32,
  _ key: UInt64,
  _ len: UnsafeMutablePointer<Int>
) -> UnsafePointer<UInt8>? {
  guard let raw else {
    len.pointee = 0
    return nil
  }
  let store = Unmanaged<FakeSideStore>.fromOpaque(raw).takeUnretainedValue()
  let composite = (UInt64(table) << 32) | key
  let s = store.texts[composite] ?? ""
  let bytes = Array(s.utf8)
  len.pointee = bytes.count
  let buf = UnsafeMutablePointer<UInt8>.allocate(capacity: max(1, bytes.count))
  if !bytes.isEmpty { buf.initialize(from: bytes, count: bytes.count) }
  return UnsafePointer(buf)
}

final class Snapshot {
  let store = FakeSideStore()
  var raw: UnsafeMutableRawPointer? { Unmanaged.passUnretained(store).toOpaque() }
  var kids: [UInt32: [UInt32]] = [:]
  var entries: [ExactSceneEntry] = []
  var all: [UInt32] { Array(kids.keys) + kids.values.flatMap { $0 } + Array(chromes.keys) }
  var chromes: [UInt32: ExactSceneChrome] = [:]
  var chromeItems: [UInt32: ExactSceneChromeItem] = [:]
  var covered: [UInt32: ExactSceneCovered] = [:]
  var blockedTargets: Set<UInt32> = []

  func children(_ id: UInt32) -> [UInt32] { kids[id] ?? [] }
  func node(_ id: UInt32) -> ExactSceneNode? { ExactSceneNode(node: id, generation: 7) }
  func acceptsTarget(_ id: UInt32, generation: UInt32) -> Bool { !blockedTargets.contains(id) }
  func row<T>(_ id: UInt32, _ table: SceneTable) -> T? {
    switch table {
    case .chrome: return chromes[id] as? T
    case .chromeitem: return chromeItems[id] as? T
    case .covered: return covered[id] as? T
    }
  }
}

final class FakeModals {
  var navigation: [UInt32: UINavigationController] = [:]
}

final class SessionView: UIView {
  var snapshot: Snapshot?
  var viewportOutlet: UInt32? = 1
  var navigation: [UInt32: UINavigationController] = [:]
  var controllers: [UInt64: UIViewController] = [:]
  var views: [UInt32: UIView] = [:]
  let modals = FakeModals()
  var entriesByOutlet: [UInt32: [ExactSceneEntry]] = [:]
  var pressed: [(UInt32, UInt32)] = []

  func entryGroups() -> [UInt32: [ExactSceneEntry]] { entriesByOutlet }
  func modalEntryGroups() -> [(group: UInt32, outlet: UInt32, presentation: Int, entries: [ExactSceneEntry])] { [] }
  func splitColumnNav(_ outlet: UInt32, _ col: UInt32) -> UINavigationController? { nil }
  func allowZeroScrollSeed() -> Bool { false }
  func worked(_ name: String, _ id: UInt32) {}
  func dispatchPress(_ node: UInt32, generation: UInt32, snapshot: Snapshot) {
    pressed.append((node, generation))
  }
}

@main
@MainActor
struct ChromeBarItemsMain {
  static func check(_ cond: Bool, _ msg: String) {
    if !cond {
      fputs("FAIL: \(msg)\n", stderr)
      exit(2)
    }
  }

  static func main() {
    let session = SessionView(frame: CGRect(x: 0, y: 0, width: 390, height: 844))
    let snap = Snapshot()
    session.snapshot = snap

    let rootVC = UIViewController()
    let detailVC = UIViewController()
    let nav = UINavigationController(rootViewController: rootVC)
    nav.setViewControllers([rootVC, detailVC], animated: false)
    session.navigation[1] = nav
    session.controllers[1] = rootVC
    session.controllers[2] = detailVC
    session.entriesByOutlet[1] = [
      ExactSceneEntry(visit: 1, node: 10, outlet: 1, column: 0),
      ExactSceneEntry(visit: 2, node: 20, outlet: 1, column: 0),
    ]

    snap.entries = session.entriesByOutlet[1]!
    // Detail route (node 20) has header (node 21) -> [leading 22, trailing 23 ("Restore"), trailing 24 (gear)]
    let headerView = UIView()
    session.views[21] = headerView
    snap.kids[21] = [22, 23, 24]
    snap.chromes[20] = ExactSceneChrome(node: 20, bar: 0, mode: 0, large: 0, scroll: 0, header: 21)
    snap.covered[21] = ExactSceneCovered(node: 21, whole: 1)
    snap.store.texts[(UInt64(SceneTable.chrome.rawValue) << 32) | 20] = "Detail"
    snap.chromeItems[22] = ExactSceneChromeItem(node: 22, route: 20, header: 21, ordinal: 0, flags: 0)
    snap.store.texts[(UInt64(SceneTable.chromeitem.rawValue) << 32) | 22] = "4:Edit0:4:Edit"
    snap.chromeItems[23] = ExactSceneChromeItem(node: 23, route: 20, header: 21, ordinal: 0, flags: 1)
    snap.store.texts[(UInt64(SceneTable.chromeitem.rawValue) << 32) | 23] = "7:Restore0:0:"
    snap.chromeItems[24] = ExactSceneChromeItem(node: 24, route: 20, header: 21, ordinal: 1, flags: 1)
    snap.store.texts[(UInt64(SceneTable.chromeitem.rawValue) << 32) | 24] = "0:9:gearshape8:Settings"

    session.applyNavigationChrome(changed: true, coverage: [21])
    check(headerView.isHidden, "authored header view must be hidden when covered by native bar")
    check(detailVC.title == "Detail", "native title must match header heading")

    // Leading item supplements Back button.
    check(detailVC.navigationItem.leftItemsSupplementBackButton, "leading items must supplement Back button")
    let leftItems = detailVC.navigationItem.leftBarButtonItems ?? []
    check(leftItems.count == 1 && leftItems[0].title == "Edit", "expected 1 leading item 'Edit', got \(leftItems.count)")

    // Trailing items preserve left-to-right visual order via UIKit rightBarButtonItems reversal:
    // index 0 is rightmost (Settings gear), index 1 is to its left (Restore).
    let rightItems = detailVC.navigationItem.rightBarButtonItems ?? []
    check(rightItems.count == 2, "expected 2 rightBarButtonItems, got \(rightItems.count)")
    check(rightItems[0].accessibilityLabel == "Settings", "rightmost item must be Settings, got \(String(describing: rightItems[0].accessibilityLabel))")
    check(rightItems[0].image != nil, "SF Symbol trailing button must carry UIImage")
    check(rightItems[1].title == "Restore", "second-from-right item must be Restore, got \(String(describing: rightItems[1].title))")

    // Re-applying with unchanged spec keeps exact UIBarButtonItem instances (P1).
    session.applyNavigationChrome(changed: true, coverage: [])
    check(
      detailVC.navigationItem.rightBarButtonItems?[1] === rightItems[1],
      "unchanged ChromeItem must reuse UIBarButtonItem instance"
    )

    // Test identifier updates propagate live onto projected UIBarButtonItems after apply.
    session.updateChromeBarItemTestIdentifier(23, "restore-btn")
    check(
      rightItems[1].accessibilityIdentifier == "restore-btn",
      "updateChromeBarItemTestIdentifier must update projected UIBarButtonItem"
    )

    // Triggering the UIAction on Restore dispatches press on node 23 (gen 7).
    rightItems[1].primaryAction?.performWithSender(nil, target: nil)
    check(
      session.pressed.count == 1 && session.pressed[0].0 == 23 && session.pressed[0].1 == 7,
      "tapping Restore UIBarButtonItem must dispatch press on node 23; got \(session.pressed)"
    )

    // Ineligible (e.g. inert) target is refused before dispatchPress.
    snap.blockedTargets.insert(23)
    rightItems[1].primaryAction?.performWithSender(nil, target: nil)
    check(
      session.pressed.count == 1,
      "ineligible target must NOT dispatch press"
    )

    // Scoped itemRoutes update updates only the affected route's buttons without changed=true.
    snap.store.texts[(UInt64(SceneTable.chromeitem.rawValue) << 32) | 23] = "9:Restoring0:0:"
    session.applyNavigationChrome(changed: false, coverage: [], itemRoutes: [20])
    check(
      detailVC.navigationItem.rightBarButtonItems?[1].title == "Restoring",
      "scoped itemRoutes update must update Restore title to Restoring"
    )

    // A passive readout shares the bar with actions and keeps the mounted view
    let spinner = UIActivityIndicatorView(style: .medium)
    spinner.startAnimating()
    session.views[25] = spinner
    snap.kids[21]?.append(25)
    snap.chromeItems[25] = ExactSceneChromeItem(node: 25, route: 20, header: 21, ordinal: 2, flags: 5)
    snap.store.texts[(UInt64(SceneTable.chromeitem.rawValue) << 32) | 25] = "0:0:7:Loading"
    session.applyNavigationChrome(changed: false, coverage: [], itemRoutes: [20])
    let readout = detailVC.navigationItem.rightBarButtonItems?.first
    check(readout?.customView === spinner && spinner.isAnimating, "expected the mounted indicator")
    check(readout?.primaryAction == nil && readout?.accessibilityLabel == "Loading", "passive status must keep its name")
    if #available(iOS 26, *) { check(readout?.hidesSharedBackground == true, "passive status has no glass") }
    snap.chromeItems.removeValue(forKey: 25)
    session.applyNavigationChrome(changed: false, coverage: [], itemRoutes: [20])
    check(detailVC.navigationItem.rightBarButtonItems?.count == 2, "removing status must preserve the actions")

    // When bar is hidden (bar == 2), bar button items are cleared and header becomes visible.
    snap.chromes[20] = ExactSceneChrome(node: 20, bar: 2, mode: 1, large: 0, scroll: 0, header: 0)
    snap.covered.removeValue(forKey: 21)
    session.applyNavigationChrome(changed: true, coverage: [21])
    check(!headerView.isHidden, "header view must unhide when Covered row is removed")
    check(detailVC.navigationItem.rightBarButtonItems == nil, "hidden bar must clear rightBarButtonItems")
    check(detailVC.navigationItem.leftBarButtonItems == nil, "hidden bar must clear leftBarButtonItems")

    print("CHROME_BAR_ITEMS_PASSED")
    exit(0)
  }
}
"##;

#[test]
fn chrome_projects_header_bar_buttons_and_refuses_drop_seed() {
    let chrome_src = fs::read_to_string(repo_root().join("apple/swift/Chrome.swift")).unwrap();
    let tmp = tempfile::tempdir().unwrap();
    let chrome_path = tmp.path().join("Chrome.swift");
    let harness_path = tmp.path().join("Harness.swift");
    let bin = tmp.path().join("chrome_bar_items");

    fs::write(&chrome_path, &chrome_src).unwrap();
    fs::write(&harness_path, CHROME_BAR_ITEMS_HARNESS).unwrap();
    compile_swift(&[&chrome_path, &harness_path], &[], &bin);

    let seeded_chrome = chrome_src.replacen(
        "applyChromeBarItems(c, routeNode: entry.node, chrome: r, in: s)",
        "let _ = (c, entry.node, r, s)",
        2,
    );
    assert_ne!(
        seeded_chrome, chrome_src,
        "W1 Chrome bar items seed anchor must exist"
    );
    let seeded_path = tmp.path().join("ChromeSeed.swift");
    let seeded_bin = tmp.path().join("chrome_bar_items_seed");
    fs::write(&seeded_path, &seeded_chrome).unwrap();
    compile_swift(&[&seeded_path, &harness_path], &[], &seeded_bin);

    let Some(sim) = acquire_simulator() else {
        eprintln!("no simulator runtime; verified compilation only");
        return;
    };
    let res = run_on_sim(&sim, &bin);
    let stdout = String::from_utf8_lossy(&res.stdout);
    let stderr = String::from_utf8_lossy(&res.stderr);
    assert!(
        res.status.success() && stdout.contains("CHROME_BAR_ITEMS_PASSED"),
        "Chrome bar items test failed:\nstdout:\n{stdout}\nstderr:\n{stderr}"
    );
    let seeded_res = run_on_sim(&sim, &seeded_bin);
    assert!(
        !seeded_res.status.success(),
        "W1 seeded Chrome.swift omitting applyChromeBarItems MUST fail"
    );
    let seeded_err = String::from_utf8_lossy(&seeded_res.stderr);
    assert!(
        seeded_err.contains("leading items must supplement Back button")
            || seeded_err.contains("expected 1 leading item"),
        "unexpected Chrome bar items seed stderr: {seeded_err}"
    );
}
