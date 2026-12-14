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

const NATIVE_APPEARANCE_HARNESS: &str = include_str!("appearance/NativeAppearanceProbe.swift");

#[test]
fn native_appearance_respects_header_search_and_removed_nodes() {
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
        "guard let node = s.node(id) else { return false }\n  let effect: ExactSceneEffect? = s.row(id, .effect)\n  guard effect?.interactive != 0",
        "let node = s.node(id)!\n  let effect: ExactSceneEffect? = s.row(id, .effect)\n  guard effect?.interactive != 0",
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

    let covered = src.replacen(
        "return s.acceptsTarget(id, generation: node.generation)",
        "return !s.inert(id)",
        1,
    );
    assert_ne!(covered, src);
    let covered_path = tmp.path().join("CoveredSeed.swift");
    let covered_bin = tmp.path().join("na_seed_cover");
    fs::write(&covered_path, covered).unwrap();
    compile_swift(&[&covered_path, &harness_path], &[], &covered_bin);

    let ungated = src.replacen("!nativeSearchField(view) && ", "", 1);
    assert_ne!(ungated, src);
    let search_path = tmp.path().join("SearchSeed.swift");
    let search_bin = tmp.path().join("na_seed_search");
    fs::write(&search_path, ungated).unwrap();
    compile_swift(&[&search_path, &harness_path], &[], &search_bin);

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
    let swallowed = run_on_sim(&sim, &covered_bin);
    assert!(!swallowed.status.success());
    assert!(String::from_utf8_lossy(&swallowed.stderr)
        .contains("header cover swallowed the search hit"));
    let missed = run_on_sim(&sim, &search_bin);
    assert!(!missed.status.success());
    assert!(String::from_utf8_lossy(&missed.stderr)
        .contains("header search lost interaction after an edit"));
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

const ACCESS_OBS_HARNESS: &str = include_str!("accessibility/LiveRegion.swift");

#[test]
fn nonfinite_rect_json_guard_and_live_region_debounce_pass_with_w1_seeds() {
    let obs_src = fs::read_to_string(repo_root().join("apple/swift/Observation.swift")).unwrap();
    let acc_src = fs::read_to_string(repo_root().join("apple/swift/Accessibility.swift")).unwrap();
    let tmp = tempfile::tempdir().unwrap();
    let obs_path = tmp.path().join("Observation.swift");
    let acc_path = tmp.path().join("Accessibility.swift");
    let harness_path = tmp.path().join("Harness.swift");
    let bin = tmp.path().join("access_obs_fix");
    let separator = repo_root().join("apple/swift/Separator.swift");

    fs::write(&obs_path, &obs_src).unwrap();
    fs::write(&acc_path, &acc_src).unwrap();
    fs::write(&harness_path, ACCESS_OBS_HARNESS).unwrap();
    let defines = [
        "ACCESSIBILITY",
        "STATUS_ANNOUNCEMENTS",
        "STATUS_OBSERVATION",
    ];
    compile_swift(
        &[&obs_path, &acc_path, &separator, &harness_path],
        &defines,
        &bin,
    );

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
        &[&seeded_obs_path, &acc_path, &separator, &harness_path],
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
        &[&obs_path, &seeded_acc_path, &separator, &harness_path],
        &defines,
        &seeded_acc_bin,
    );

    let ungrouped = acc_src.replace("return changed + alerts", "return changed");
    assert_ne!(ungrouped, acc_src);
    let ungrouped_path = tmp.path().join("Ungrouped.swift");
    let ungrouped_bin = tmp.path().join("ungrouped");
    fs::write(&ungrouped_path, ungrouped).unwrap();
    compile_swift(
        &[&obs_path, &ungrouped_path, &separator, &harness_path],
        &defines,
        &ungrouped_bin,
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

    let missing = run_on_sim(&sim, &ungrouped_bin);
    assert!(
        !missing.status.success()
            && String::from_utf8_lossy(&missing.stderr)
                .contains("alert lost or duplicated its message"),
        "expected a missing grouped alert, got {missing:?}"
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
enum SceneKernelHyphens: UInt32 { case none, manual, auto }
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
enum SceneKind: UInt32 { case box, text, button, field, select }
struct ExactSceneNode { var kind: UInt32 = 0 }
final class Snapshot {
  func parent(_ id: UInt32) -> Int32 { -1 }
  func parent(_ id: Int32) -> Int32 { -1 }
  func node(_ id: Int32) -> ExactSceneNode? { nil }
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
  var hyphens: UInt32 = 1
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
  static let stickyTopHeader: UInt32 = 1 << 30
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
    // The applier styles a box before assigning its first frame.
    let frame = box.frame
    box.frame = .zero
    host.style(2)
    box.frame = frame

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
  case paint = 4
}

struct ExactScenePaint {
  var background_light: UInt32 = 0x0000ffff
  var background_dark: UInt32 = 0xff0000ff
  var top_left_x: Float = 18
  var top_left_y: Float = 18
  var top_right_x: Float = 18
  var top_right_y: Float = 18
  var bottom_right_x: Float = 18
  var bottom_right_y: Float = 18
  var bottom_left_x: Float = 18
  var bottom_left_y: Float = 18
}

struct ExactSceneEntry {
  var visit: UInt64
  var node: UInt32
  var outlet: UInt32
  var column: UInt32
}

@MainActor func barMenu(_ host: SessionView, _ id: UInt32, _ item: UIBarButtonItem) -> UIMenu? { nil }

struct ExactSceneChrome {
  var node: UInt32
  var bar: UInt32
  var mode: UInt32
  var large: UInt32
  var scroll: UInt32
  var header: UInt32
  var back: UInt32 = 0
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

enum SceneKind: UInt32 { case button, field, box, image, text }

struct ExactSceneNode {
  var kind = SceneKind.button.rawValue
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
  var chromes: [UInt32: ExactSceneChrome] = [:]
  var chromeItems: [UInt32: ExactSceneChromeItem] = [:]
  var kinds: [UInt32: SceneKind] = [:]
  var paints: [UInt32: ExactScenePaint] = [:]
  var covered: [UInt32: ExactSceneCovered] = [:]
  var all: [UInt32] { Array(chromes.keys) + Array(covered.keys) + Array(chromeItems.keys) }
  var blockedTargets: Set<UInt32> = []

  func children(_ id: UInt32) -> [UInt32] { kids[id] ?? [] }
  func node(_ id: UInt32) -> ExactSceneNode? {
    ExactSceneNode(kind: (kinds[id] ?? .button).rawValue, node: id, generation: 7)
  }
  func parent(_ id: UInt32) -> Int64 {
    kids.first { $0.value.contains(id) }.map { Int64($0.key) } ?? -1
  }
  func acceptsTarget(_ id: UInt32, generation: UInt32) -> Bool { !blockedTargets.contains(id) }
  func row<T>(_ id: UInt32, _ table: SceneTable) -> T? {
    switch table {
    case .chrome: return chromes[id] as? T
    case .chromeitem: return chromeItems[id] as? T
    case .covered: return covered[id] as? T
    case .paint: return paints[id] as? T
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

  func packedColour(_ light: UInt32, _ dark: UInt32) -> UIColor {
    light == 0x0000ffff ? .blue : .red
  }
  func symbolImage(_ key: String, points: CGFloat) -> UIImage? {
    key.isEmpty ? nil : UIImage(systemName: key)
  }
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

    // Detail route (node 20) has header (node 21) -> [leading 22, trailing 23 ("Restore"), trailing 24 (gear)]
    let headerView = UIView()
    session.views[21] = headerView
    let child = UIView()
    session.setContainerElements(headerView, [child], forAutomation: false)
    func automationChildren() -> [Any] {
      fatalError("a build without test identifiers traversed automation children")
    }
    session.setAutomationElements(headerView, automationChildren())
    check((headerView.accessibilityElements?.first as? UIView) === child, "VoiceOver must keep its child")
    check(session.identifiedContainer(21, forAutomation: true, children: automationChildren) == nil,
          "a build without test identifiers must omit automation markers")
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

    // A covered header has no layout frames. Its filled box still supplies the
    // face of the native item, including the time before the image arrives.
    snap.kids[22] = [25]
    snap.kids[25] = [26]
    snap.kinds = [25: .box, 26: .image]
    snap.paints[25] = ExactScenePaint()
    let picture = UIImageView()
    picture.contentMode = .scaleAspectFill
    session.views[26] = picture
    snap.store.texts[(UInt64(SceneTable.chromeitem.rawValue) << 32) | 22] = "0:0:7:Profile"
    session.applyNavigationChrome(changed: false, coverage: [], itemRoutes: [20])
    let profile = detailVC.navigationItem.leftBarButtonItem!
    let placeholder = profile.image
    check(placeholder?.size == CGSize(width: 36, height: 36) && (profile.title ?? "").isEmpty,
      "a loading badge became a text button")
    check(profile.accessibilityLabel == "Profile" && placeholder?.renderingMode == .alwaysOriginal,
      "the projected badge lost its label or colours")
    let sibling = detailVC.navigationItem.rightBarButtonItem
    let source = UIGraphicsImageRenderer(size: CGSize(width: 72, height: 36)).image { ctx in
      UIColor.red.setFill()
      ctx.fill(CGRect(x: 0, y: 0, width: 72, height: 36))
      UIColor.green.setFill()
      ctx.fill(CGRect(x: 18, y: 0, width: 36, height: 36))
    }
    picture.image = source
    refreshChromeImage(session, 26, 6)
    check(profile.image === placeholder, "stale image generation reached a badge")
    refreshChromeImage(session, 26, 7)
    let photo = profile.image
    check(photo != nil && photo !== placeholder && detailVC.navigationItem.leftBarButtonItem === profile
      && detailVC.navigationItem.rightBarButtonItem === sibling, "a late photo missed or replaced its items")
    func pixel(_ image: UIImage?, _ x: Int, _ y: Int) -> [UInt8] {
      var bytes = [UInt8](repeating: 0, count: 4)
      guard let bitmap = image?.cgImage else { return bytes }
      bytes.withUnsafeMutableBytes { ptr in
        let c = CGContext(data: ptr.baseAddress, width: 1, height: 1, bitsPerComponent: 8, bytesPerRow: 4,
          space: CGColorSpaceCreateDeviceRGB(), bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue)!
        c.draw(bitmap, in: CGRect(x: -x, y: -y, width: 36, height: 36))
      }
      return bytes
    }
    check(pixel(photo, 0, 0)[3] == 0 && pixel(photo, 5, 18)[1] > 200, "photo lost its circle or cover crop")
    refreshChromeBadges(session, [26], [22, 25])
    check(profile.image === photo, "unchanged photo redrew")
    picture.image = nil
    refreshChromeBadges(session, [26], [22, 25])
    check(pixel(profile.image, 18, 18)[2] > 200, "source change kept old pixels")
    let initial = UILabel()
    initial.text = "A"
    initial.textColor = .white
    session.views[26] = initial
    snap.kinds[26] = .text
    refreshChromeBadges(session, [26], [22, 25])
    let first = profile.image?.pngData()
    initial.text = "B"
    refreshChromeBadges(session, [26], [22, 25])
    check(first != nil && first != profile.image?.pngData(), "updated badge initial did not draw")
    snap.paints.removeValue(forKey: 25)
    refreshChromeBadges(session, [25], [22])
    check(profile.image == nil && profile.title == "Profile", "removed badge retained a stale image")
    profile.primaryAction?.performWithSender(nil, target: nil)
    check(session.pressed.last?.0 == 22, "badge action lost its node")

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
    let badge_path = repo_root().join("apple/swift/ChromeBadge.swift");
    let identifiers = repo_root().join("apple/swift/NoTestIdentifiers.swift");
    compile_swift(
        &[&chrome_path, &badge_path, &identifiers, &harness_path],
        &[],
        &bin,
    );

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
    compile_swift(
        &[&seeded_path, &badge_path, &identifiers, &harness_path],
        &[],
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
    let badge_src = fs::read_to_string(badge_path).unwrap();
    for (from, to, failure) in [
        (
            "let face = BarFace(host, id)",
            "let face: BarFace = nil",
            "a loading badge became a text button",
        ),
        (
            "scene.node(id)?.generation == generation",
            "true",
            "stale image generation reached a badge",
        ),
        (
            "projectChromeBadge(host, button, item)",
            "_ = item",
            "a late photo missed or replaced its items",
        ),
        (
            "cornerRadius: radius).addClip()",
            "cornerRadius: 0).addClip()",
            "photo lost its circle or cover crop",
        ),
        (
            "case .scaleAspectFill: factor = max",
            "case .scaleAspectFill: factor = min",
            "photo lost its circle or cover crop",
        ),
        (
            "guard old?.face != face else { return }",
            "",
            "unchanged photo redrew",
        ),
        (
            "text = value",
            "text = \"A\"",
            "updated badge initial did not draw",
        ),
        (
            "item.image = old.image",
            "_ = old.image",
            "removed badge retained a stale image",
        ),
    ] {
        assert_eq!(badge_src.matches(from).count(), 1, "{from}");
        let mutation = tmp.path().join("BadgeSeed.swift");
        fs::write(&mutation, badge_src.replace(from, to)).unwrap();
        compile_swift(
            &[&chrome_path, &mutation, &identifiers, &harness_path],
            &[],
            &seeded_bin,
        );
        let result = run_on_sim(&sim, &seeded_bin);
        let error = String::from_utf8_lossy(&result.stderr);
        assert!(
            !result.status.success() && error.contains(failure),
            "badge seed {from:?} should fail at {failure}: {error}"
        );
    }
}

#[test]
fn detail_search_keeps_a_push_visible_across_result_replacement() {
    let root = repo_root();
    let source = root.join("apple/swift/SearchResults.swift");
    let probe = root.join("apple/tool/tests/navigation/DetailSearch.swift");
    let tmp = tempfile::tempdir().unwrap();
    let bin = tmp.path().join("detail_search");
    let header = root.join("apple/swift/HeaderSearch.swift");
    compile_swift(&[&source, &header, &probe], &[], &bin);
    let Some(sim) = acquire_simulator() else {
        eprintln!("no simulator runtime; verified compilation only");
        return;
    };
    let out = run_on_sim(&sim, &bin);
    assert!(
        out.status.success()
            && String::from_utf8_lossy(&out.stdout).contains("Search replacement passed"),
        "{out:?}"
    );
}

#[test]
fn spring_link_rechecks_the_window_hit_and_presented_destination() {
    let root = repo_root();
    let source = root.join("apple/swift/SpringLinks.swift");
    let hit = root.join("apple/swift/LinkHit.swift");
    let offer = root.join("apple/swift/LinkOffer.swift");
    let lift = root.join("apple/swift/DragLinks.swift");
    let probe = root.join("apple/tool/tests/navigation/SpringLinkProbe.swift");
    let tmp = tempfile::tempdir().unwrap();
    let bin = tmp.path().join("spring_link");
    compile_swift(&[&source, &hit, &offer, &lift, &probe], &[], &bin);
    let Some(sim) = acquire_simulator() else {
        eprintln!("no simulator runtime, verified compilation only");
        return;
    };
    let out = run_on_sim(&sim, &bin);
    assert!(
        out.status.success() && String::from_utf8_lossy(&out.stdout).contains("Spring link passed"),
        "{out:?}"
    );
}
