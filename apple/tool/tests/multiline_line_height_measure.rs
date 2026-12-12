#![cfg(target_os = "macos")]

//! iOS Simulator regression test for multiline `<text>` measurement with explicit `line-height`
//! in `apple/swift/TextMeasureTypography.swift`.
//!
//! Verifies that `measureStyledText`'s `NSAttributedString.boundingRect` fast path matches
//! `TypographyLabel.sizeThatFits` and rendered `TypographyLabel` line bands across wrapped
//! multiline paragraphs, tall line heights, and tight line heights, paired with a W1 negative
//! control seed that restores positive `baselineOffset` during measurement.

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

fn compile_swift(files: &[&Path], out_bin: &Path) {
    let sdk_out = Command::new("xcrun")
        .args(["--sdk", "iphonesimulator", "--show-sdk-path"])
        .output()
        .expect("xcrun --sdk iphonesimulator --show-sdk-path");
    assert!(sdk_out.status.success());
    let sdk = String::from_utf8(sdk_out.stdout).unwrap().trim().to_owned();
    let arch = if std::env::consts::ARCH == "aarch64" {
        "arm64"
    } else {
        "x86_64"
    };
    let mut args = vec![
        "swiftc".to_owned(),
        "-parse-as-library".to_owned(),
        "-sdk".to_owned(),
        sdk,
        "-target".to_owned(),
        format!("{arch}-apple-ios16.0-simulator"),
        "-swift-version".to_owned(),
        "5".to_owned(),
        "-D".to_owned(),
        "TYPOGRAPHY".to_owned(),
    ];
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

const HARNESS: &str = r#"
import CoreText
import UIKit

struct ExactSceneMetrics {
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
enum SceneKind: UInt32 { case box = 0, text = 1, button = 2, field = 3, select = 4 }
struct ExactSceneNode { var kind: UInt32 = 0 }
final class Snapshot {
  func row<T>(_ id: UInt32, _ table: SceneTable) -> T? { nil }
  func text(_ id: UInt32) -> String { "" }
  func parent(_ id: UInt32) -> Int32 { -1 }
  func parent(_ id: Int32) -> Int32 { -1 }
  func node(_ id: Int32) -> ExactSceneNode? { nil }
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

func countDrawnLineBands(
  _ text: String, font: UIFont, lineHeight: CGFloat, width: CGFloat, height: CGFloat
) -> Int {
  let attrs = lineAttributes(font, lineHeight, .natural, .byWordWrapping, 0, .leftToRight)
  let label = TypographyLabel(frame: CGRect(x: 0, y: 0, width: width, height: height))
  label.numberOfLines = 0
  label.lineBreakMode = .byWordWrapping
  label.lineBreakStrategy = []
  label.font = font
  label.textColor = .black
  label.attributedText = NSAttributedString(string: text, attributes: attrs)
  let w = Int(ceil(width))
  let h = Int(ceil(height))
  let format = UIGraphicsImageRendererFormat()
  format.scale = 1
  format.opaque = false
  let image = UIGraphicsImageRenderer(size: CGSize(width: w, height: h), format: format).image { _ in
    label.drawText(in: label.bounds)
  }
  guard let cg = image.cgImage, let data = cg.dataProvider?.data, let ptr = CFDataGetBytePtr(data) else {
    return 0
  }
  let bpr = cg.bytesPerRow
  let bpp = cg.bitsPerPixel / 8
  var bands = 0
  var inBand = false
  for y in 0..<h {
    let row = ptr + y * bpr
    var hasInk = false
    for x in 0..<w where row[x * bpp + (bpp - 1)] > 10 {
      hasInk = true
      break
    }
    if hasInk && !inBand {
      bands += 1
      inBand = true
    } else if !hasInk && inBand {
      inBand = false
    }
  }
  return bands
}

@main
@MainActor
struct MultilineLineHeightMain {
  static func check(_ cond: Bool, _ msg: String) {
    if !cond {
      fputs("FAIL: \(msg)\n", stderr)
      exit(2)
    }
  }

  static func measure(
    _ text: String, fontSize: Float, lineHeight: Float?, width: Float,
    whitespace: UInt32 = SceneKernelWhiteSpace.normal.rawValue
  ) -> ExactSceneMetrics {
    let arena = Array(text.utf8)
    var style = ExactSceneResolvedStyle()
    style.size = fontSize
    style.weight = 400
    if let lineHeight {
      style.line_height_set = 1
      style.line_height = lineHeight
    }
    var run = ExactSceneMeasureRun(style: style, text_offset: 0, text_count: UInt32(arena.count))
    var p = ExactSceneMeasureParagraph()
    p.strut = style
    p.whitespace = whitespace
    var out = ExactSceneMetrics()
    arena.withUnsafeBufferPointer { buf in
      measureStyledText(&run, 1, &p, buf.baseAddress, buf.count, width, &out)
    }
    return out
  }

  static func main() {
    let paragraph =
      "Drag the handle or list to move the sheet between three stops. At the top, dragging down lowers the sheet; dragging up expands it before scrolling. Grab it while settling to interrupt."

    // 1. Wrapped multiline paragraph must match TypographyLabel.sizeThatFits across widths and line heights.
    for fontSize: Float in [15.058824, 16.0] {
      let font = UIFont.systemFont(ofSize: CGFloat(fontSize), weight: .regular)
      for mult: Float in [0.8, 1.5625, 2.5] {
        let lh = fontSize * mult
        let lhCG = CGFloat(lh)
        let attrs = lineAttributes(font, lhCG, .natural, .byWordWrapping, 0, .leftToRight)
        let expectedBaselineOffset = (lhCG - font.ascender + font.descender) / 2
        let actualOffset = (attrs[.baselineOffset] as? CGFloat) ?? .nan
        check(
          abs(actualOffset - expectedBaselineOffset) < 0.001,
          "drawn lineAttributes must preserve baselineOffset: got=\(actualOffset) exp=\(expectedBaselineOffset)"
        )
        let attrStr = NSAttributedString(string: paragraph, attributes: attrs)
        for w in stride(from: 280, through: 360, by: 2) {
          let wF = Float(w)
          let metrics = measure(paragraph, fontSize: fontSize, lineHeight: lh, width: wF)
          let label = TypographyLabel()
          label.numberOfLines = 0
          label.lineBreakMode = .byWordWrapping
          label.lineBreakStrategy = []
          label.font = font
          label.attributedText = attrStr
          let fit = label.sizeThatFits(CGSize(width: CGFloat(w), height: .greatestFiniteMagnitude))
          let expectedH = Float(ceil(fit.height))
          let expectedW = Float(ceil(fit.width))
          check(
            metrics.height == expectedH,
            "height mismatch fs=\(fontSize) mult=\(mult) w=\(w): measured=\(metrics.height) labelFit=\(expectedH)"
          )
          check(
            metrics.width == expectedW,
            "width mismatch fs=\(fontSize) mult=\(mult) w=\(w): measured=\(metrics.width) labelFit=\(expectedW)"
          )
          let expectedBase = clampBaseline(font.ascender + expectedBaselineOffset, height: expectedH)
          check(
            abs(metrics.baseline - expectedBase) < 0.001,
            "baseline mismatch fs=\(fontSize) mult=\(mult) w=\(w): got=\(metrics.baseline) exp=\(expectedBase)"
          )
        }
      }
    }

    // 2. Pixel readback at card content width 318pt (16pt / 1.5625 line-height -> 5 wrapped lines = 125pt):
    //    drawing TypographyLabel into the measured box must render all 5 lines without clipping.
    let cardMetrics = measure(paragraph, fontSize: 16.0, lineHeight: 25.0, width: 318.0)
    check(cardMetrics.height == 125.0, "expected 5 lines (125pt) at w=318, got \(cardMetrics.height)")
    let font16 = UIFont.systemFont(ofSize: 16.0, weight: .regular)
    let bands = countDrawnLineBands(
      paragraph, font: font16, lineHeight: 25.0, width: 318.0, height: CGFloat(cardMetrics.height)
    )
    check(bands == 5, "expected 5 drawn line bands at measured height \(cardMetrics.height), got \(bands)")

    // 3. Explicit 10-line text with tall line-height (2.5x = 40pt) must measure 400pt, not 360pt.
    let tenLines = Array(repeating: "Ag 12", count: 10).joined(separator: "\n")
    let tenMetrics = measure(
      tenLines, fontSize: 16.0, lineHeight: 40.0, width: 300.0,
      whitespace: SceneKernelWhiteSpace.preline.rawValue
    )
    check(tenMetrics.height == 400.0, "10 lines at 40pt must measure 400pt, got \(tenMetrics.height)")

    print("MULTILINE_LINE_HEIGHT_MEASURE_PASSED")
    exit(0)
  }
}
"#;

#[test]
fn multiline_line_height_measurement_matches_rendered_label() {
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
    let bin = tmp.path().join("multiline_measure_check");

    fs::write(&tm_path, &tm_src).unwrap();
    fs::write(&tmt_path, &tmt_src).unwrap();
    fs::write(&typo_path, &typo_src).unwrap();
    fs::write(&ts_path, &ts_src).unwrap();
    fs::write(&harness_path, HARNESS).unwrap();
    compile_swift(
        &[&tm_path, &tmt_path, &typo_path, &ts_path, &harness_path],
        &bin,
    );

    let Some(sim) = acquire_simulator() else {
        eprintln!("no simulator runtime; verified compilation only");
        return;
    };
    let res = Command::new("xcrun")
        .args(["simctl", "spawn", &sim.udid, bin.to_str().unwrap()])
        .output()
        .expect("simctl spawn");
    let stdout = String::from_utf8_lossy(&res.stdout);
    let stderr = String::from_utf8_lossy(&res.stderr);
    assert!(
        res.status.success() && stdout.contains("MULTILINE_LINE_HEIGHT_MEASURE_PASSED"),
        "multiline line-height measurement test failed:\nstdout:\n{stdout}\nstderr:\n{stderr}"
    );

    // W1 seed: restoring positive baselineOffset in measurement attributes must fail.
    let seed_anchor = "if useBounds, height != nil { built[.baselineOffset] = 0 }";
    let seeded_tmt = tmt_src.replacen(seed_anchor, "", 1);
    assert_ne!(
        seeded_tmt, tmt_src,
        "W1 TextMeasureTypography baselineOffset seed anchor must exist"
    );
    let seeded_tmt_path = tmp.path().join("TextMeasureTypographySeed.swift");
    let seeded_bin = tmp.path().join("multiline_measure_seed");
    fs::write(&seeded_tmt_path, &seeded_tmt).unwrap();
    compile_swift(
        &[
            &tm_path,
            &seeded_tmt_path,
            &typo_path,
            &ts_path,
            &harness_path,
        ],
        &seeded_bin,
    );
    let seeded_res = Command::new("xcrun")
        .args(["simctl", "spawn", &sim.udid, seeded_bin.to_str().unwrap()])
        .output()
        .expect("simctl spawn seeded");
    assert!(
        !seeded_res.status.success(),
        "W1 seeded TextMeasureTypography keeping baselineOffset during measurement must fail"
    );
}
