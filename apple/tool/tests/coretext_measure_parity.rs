//! Automated iOS Simulator parity and W1 seeded-mismatch CI harness for `LLP 1237.001` D2:
//! extracts the real `measureSingleLineCoreText` function from `apple/swift/Applier.swift`,
//! compiles it against `UILabel.sizeThatFits` for `arm64-apple-ios16.0-simulator`, and runs
//! the 5,600-case adversarial Dynamic Type / Unicode / wrap-boundary matrix on Simulator.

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

fn extract_measure_single_line_coretext(applier_swift: &str) -> String {
    let start = applier_swift
        .find("func measureSingleLineCoreText(")
        .expect("apple/swift/Applier.swift must define measureSingleLineCoreText");
    let tail = &applier_swift[start..];
    let mut depth = 0i32;
    let mut seen_open = false;
    for (idx, ch) in tail.char_indices() {
        match ch {
            '{' => {
                depth += 1;
                seen_open = true;
            }
            '}' => {
                depth -= 1;
                if seen_open && depth == 0 {
                    return tail[..=idx].to_owned();
                }
            }
            _ => {}
        }
    }
    panic!("unbalanced braces while extracting measureSingleLineCoreText");
}

fn build_harness_source(measure_fn: &str) -> String {
    format!(
        r#"import CoreText
import Foundation
import UIKit

struct ExactSceneMetrics: Equatable {{
  let width: Float
  let height: Float
  let baseline: Float
}}

{measure_fn}

func refUILabel(_ text: String, _ font: UIFont, _ width: Float) -> ExactSceneMetrics {{
  let label = UILabel()
  label.font = font
  label.numberOfLines = 0
  label.text = text
  let m = label.sizeThatFits(CGSize(width: CGFloat(width), height: .greatestFiniteMagnitude))
  return ExactSceneMetrics(
    width: Float(ceil(m.width)), height: Float(ceil(m.height)), baseline: Float(font.ascender))
}}

let categories: [UIContentSizeCategory] = [
  .extraSmall, .medium, .large, .extraExtraLarge, .accessibilityExtraExtraExtraLarge,
]

let texts: [String] = [
  "", " ", "   ", "A", "Hello, world!", " hello ", "hello ", " hello",
  "Row #123 — Paged virtualized item title",
  "0123756789 $1,234.56 (99.9%)",
  "Short\nTwo lines", "Tab\tseparated",
  "café naïve résumé über",
  "東京タワー 123", "中文测试文本", "مرحبا بالعالم",
  "🚀 Launch ready", "Family 👨‍👩‍👧‍👦 emoji", "e\u{{0301}} combining",
  "Multi-word line that wraps at narrow widths like 100pt or 150pt cleanly.",
]

let sizes: [Float] = [11, 13, 15, 17, 20, 24, 34]
let widths: [Float] = [0, 1, 50, 100, 200, 390, 1000, .infinity]

var totalMatched = 0
var totalMismatched = 0
var totalFallback = 0

for cat in categories {{
  let traits = UITraitCollection(preferredContentSizeCategory: cat)
  for size in sizes {{
    let font = UIFont.preferredFont(forTextStyle: .body, compatibleWith: traits)
      .withSize(CGFloat(size))
    for text in texts {{
      var utf8 = Array(text.utf8)
      for width in widths {{
        let r = refUILabel(text, font, width)
        let candidate: ExactSceneMetrics? = utf8.withUnsafeBufferPointer {{ raw in
          measureSingleLineCoreText(raw, font, width)
        }}
        if let c = candidate {{
          if c == r {{
            totalMatched += 1
          }} else {{
            totalMismatched += 1
            if totalMismatched <= 5 {{
              print("MISMATCH cat=\(cat.rawValue) size=\(size) w=\(width) text=\(text.debugDescription) got=\(c) ref=\(r)")
            }}
          }}
        }} else {{
          totalFallback += 1
        }}
      }}
    }}
  }}
}}

print("matched=\(totalMatched) mismatched=\(totalMismatched) fallback=\(totalFallback)")
if totalMismatched != 0 {{
  fputs("CTLine fast path had \(totalMismatched) mismatches\n", stderr)
  exit(2)
}}
if totalMatched < 2000 {{
  fputs("CTLine fast path hit too few cases: \(totalMatched)\n", stderr)
  exit(3)
}}
print("PARITY_VERIFIED_ZERO_MISMATCHES")
"#
    )
}

fn compile_simulator_binary(dir: &Path, source: &str) -> PathBuf {
    let swift_path = dir.join("parity.swift");
    let bin_path = dir.join("parity_sim");
    fs::write(&swift_path, source).expect("write parity harness");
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
    let status = Command::new("xcrun")
        .args([
            "--sdk",
            "iphonesimulator",
            "swiftc",
            "-O",
            "-sdk",
            &sdk,
            "-target",
            arch,
            swift_path.to_str().unwrap(),
            "-o",
            bin_path.to_str().unwrap(),
        ])
        .output()
        .expect("compile iphonesimulator parity binary");
    assert!(
        status.status.success(),
        "swiftc failed:\n{}",
        String::from_utf8_lossy(&status.stderr)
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
            let is_avail = dev
                .get("isAvailable")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            if !is_avail {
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
    if !boot.status.success() {
        // Ignore "already booted" race; verify with bootstatus.
        let stderr = String::from_utf8_lossy(&boot.stderr);
        if !stderr.contains("Unable to boot device in current state: Booted") {
            return None;
        }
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
fn coretext_single_line_fast_path_matches_uilabel_across_adversarial_matrix() {
    let applier = fs::read_to_string(repo_root().join("apple/swift/Applier.swift"))
        .expect("read Applier.swift");
    let measure_fn = extract_measure_single_line_coretext(&applier);
    let tmp = tempfile::tempdir().expect("tempdir");
    let bin = compile_simulator_binary(tmp.path(), &build_harness_source(&measure_fn));

    let Some(sim) = acquire_simulator() else {
        eprintln!(
            "no available iPhone Simulator runtime; verified iphonesimulator compilation only"
        );
        return;
    };
    let run = Command::new("xcrun")
        .args(["simctl", "spawn", &sim.udid, bin.to_str().unwrap()])
        .output()
        .expect("simctl spawn parity_sim");
    let stdout = String::from_utf8_lossy(&run.stdout);
    let stderr = String::from_utf8_lossy(&run.stderr);
    assert!(
        run.status.success(),
        "CoreText parity harness failed:\nstdout:\n{stdout}\nstderr:\n{stderr}"
    );
    assert!(
        stdout.contains("PARITY_VERIFIED_ZERO_MISMATCHES"),
        "expected PARITY_VERIFIED_ZERO_MISMATCHES in output:\n{stdout}"
    );
}

#[test]
fn seeded_coretext_parity_mismatch_is_refused() {
    let applier = fs::read_to_string(repo_root().join("apple/swift/Applier.swift"))
        .expect("read Applier.swift");
    let measure_fn = extract_measure_single_line_coretext(&applier);
    let seeded = measure_fn.replacen(
        "Float(ceil(font.lineHeight))",
        "Float(ceil(font.lineHeight) + 2)",
        1,
    );
    assert_ne!(
        seeded, measure_fn,
        "seed must mutate measureSingleLineCoreText height"
    );
    let tmp = tempfile::tempdir().expect("tempdir");
    let bin = compile_simulator_binary(tmp.path(), &build_harness_source(&seeded));

    let Some(sim) = acquire_simulator() else {
        return;
    };
    let run = Command::new("xcrun")
        .args(["simctl", "spawn", &sim.udid, bin.to_str().unwrap()])
        .output()
        .expect("simctl spawn seeded parity_sim");
    assert!(
        !run.status.success(),
        "seeded CoreText height mismatch MUST fail the parity harness"
    );
    let stderr = String::from_utf8_lossy(&run.stderr);
    assert!(
        stderr.contains("mismatches"),
        "expected mismatch report in stderr, got:\n{stderr}"
    );
}
