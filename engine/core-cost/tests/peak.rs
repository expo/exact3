//! Peak physical footprint per subject and size, on the platform allocator: this binary
//! installs no resident allocator, so the peak is live memory, not allocation volume. Each
//! cell runs in its own child process from the plan bytes the build compiled, so no
//! compiler runs in it, and keeps no frame or text for a comparison: the engine, one
//! applying host and the reply bodies. The platform's `time -l` reads the child's peak; a
//! baseline child does everything but construct the engine, and the cell's figure is the
//! peak above that baseline's.
//!
//! The counter these readings take exists only on macOS, so the file compiles only there.
#![cfg(target_os = "macos")]
use exact_core_cost::drive::{self, repeat, type_repeatedly, Op};
use exact_core_cost::*;

const READINGS: usize = 5;
const CELLS: [(&str, usize); 4] = [
    ("rows", 10),
    ("rows", 10_000),
    ("notes", 10),
    ("notes", 10_000),
];

/// One cell in this process: Rows boots and takes a reply changing one row; Notes
/// boots, opens the first note and takes one typed character.
fn child(cell: &str) {
    let parts: Vec<&str> = cell.split(':').collect();
    let (family, subject, n) = (parts[0], parts[1], parts[2].parse().unwrap());
    let bytes = match family {
        "rows" => product::rows::BYTES,
        _ => product::notes::BYTES,
    };
    let plan = decode(bytes);
    let done = match (family, subject) {
        (_, "baseline") => {
            // The reply bodies the engine cells generate, generated and dropped.
            drop((drive::body(n, Op::Boot), drive::body(n, Op::One(0))));
            1
        }
        ("rows", "dynamic") => repeat(core(&plan).unwrap(), n, Op::One(0), 1, u64::MAX),
        ("rows", "core") => repeat(product::rows::core(&plan), n, Op::One(0), 1, u64::MAX),
        (_, "dynamic") => type_repeatedly(core(&plan).unwrap(), n, 1, u64::MAX),
        (_, "core") => type_repeatedly(product::notes::core(&plan), n, 1, u64::MAX),
        _ => panic!("name baseline, dynamic or core"),
    };
    assert_eq!(done, 1);
}

/// The child's peak footprint in bytes, from the `time -l` report.
fn peak(cell: &str) -> u64 {
    let exe = std::env::current_exe().unwrap();
    let out = std::process::Command::new("/usr/bin/time")
        .arg("-l")
        .arg(&exe)
        .args(["--ignored", "--exact", "peak_memory", "--nocapture"])
        .env("EXACT_CORE_COST_PEAK", cell)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{cell}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let report = String::from_utf8_lossy(&out.stderr);
    let line = report
        .lines()
        .find(|l| l.ends_with("peak memory footprint"))
        .unwrap_or_else(|| panic!("{cell}: no footprint in {report}"));
    line.split_whitespace().next().unwrap().parse().unwrap()
}

#[test]
#[ignore = "spawns one process per subject and size on macOS"]
fn peak_memory() {
    if let Ok(cell) = std::env::var("EXACT_CORE_COST_PEAK") {
        return child(&cell);
    }
    assert!(!cfg!(debug_assertions), "read footprint in a release build");
    for (family, n) in CELLS {
        let base: Vec<u64> = (0..READINGS)
            .map(|_| peak(&format!("{family}:baseline:{n}")))
            .collect();
        let floor = *base.iter().min().unwrap();
        for subject in ["dynamic", "core"] {
            let peaks: Vec<u64> = (0..READINGS)
                .map(|_| peak(&format!("{family}:{subject}:{n}")))
                .collect();
            let low = *peaks.iter().min().unwrap();
            let line = serde_json::json!({"family": family, "subject": subject, "n": n,
                "peak_bytes": low, "baseline_bytes": floor, "above_baseline_bytes": low - floor,
                "readings": peaks, "baselines": base});
            println!("PEAKMEM {line}");
        }
    }
}
