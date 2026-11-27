use std::{path::Path, process::Command};

const PHASES: [&str; 4] = ["gets", "gathers", "forward", "reverse"];
const CONTROL: [&str; 2] = ["files", "sqlite"];
const REPEATS: usize = 3;
const MARGIN: f64 = 1.40;

// Native file store to SQLite, on warm files.
const RATIOS: [(&str, [f64; 4]); 3] = [
    ("64000", [0.446, 0.987, 0.656, 0.771]),
    ("512000", [0.509, 0.821, 0.683, 0.759]),
    ("mixed", [0.644, 1.082, 1.290, 1.398]),
];

fn timed(exe: &Path, backend: &str, shape: &str, run: usize, path: &Path) -> [f64; 4] {
    let output = Command::new(exe)
        .args(["read", backend, shape, &run.to_string()])
        .arg(path)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{backend} {shape} read {run}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let mut times = [None; 4];
    let run = run.to_string();
    for line in String::from_utf8(output.stdout).unwrap().lines() {
        if line.starts_with("PROFILE,") {
            continue;
        }
        let mut fields = line.split(',');
        for wanted in ["ROW", backend, shape, &run] {
            assert_eq!(fields.next(), Some(wanted));
        }
        let phase = fields.next().unwrap();
        if let Some(at) = PHASES.iter().position(|expected| *expected == phase) {
            let time: f64 = fields.next().unwrap().parse().unwrap();
            assert!(time.is_finite() && time > 0.0);
            assert!(times[at].replace(time).is_none(), "{phase} is repeated");
        }
    }
    times.map(|time| time.expect("a read workload did not report a measurement"))
}

fn median(mut readings: [f64; REPEATS]) -> f64 {
    readings.sort_by(f64::total_cmp);
    readings[REPEATS / 2]
}

pub(super) fn run() {
    let target = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target");
    let root = tempfile::tempdir_in(target).unwrap();
    let exe = std::env::current_exe().unwrap();
    let mut failures = Vec::new();
    for (shape, baseline) in RATIOS {
        let paths = CONTROL.map(|backend| root.path().join(format!("{shape}-{backend}")));
        for (backend, path) in CONTROL.into_iter().zip(&paths) {
            super::workload::child(&exe, "fill", backend, shape, 0, path);
        }
        let mut times = [[[0.0; REPEATS]; 4]; CONTROL.len()];
        for run in 0..REPEATS {
            for side in [0, 1].map(|at| (at + run) % CONTROL.len()) {
                let reading = timed(&exe, CONTROL[side], shape, run, &paths[side]);
                for (phase, elapsed) in reading.into_iter().enumerate() {
                    times[side][phase][run] = elapsed;
                }
            }
        }
        // Keep the two sides of the existing timing limit adjacent.
        let native_path = root.path().join(format!("{shape}-native"));
        super::workload::child(&exe, "fill", "native", shape, 0, &native_path);
        let native_times =
            std::array::from_fn(|run| timed(&exe, "native", shape, run, &native_path));
        for (at, phase) in PHASES.into_iter().enumerate() {
            let files = median(times[0][at]);
            let sqlite = median(times[1][at]);
            let native = median(native_times.map(|time| time[at]));
            let ratio = files / sqlite;
            let limit = baseline[at] * MARGIN;
            let limit = if shape == "mixed" {
                limit
            } else {
                limit.min(1.25)
            };
            println!(
                "{shape} {phase}: files {files:.2} ms ({ratio:.3}x, limit {limit:.3}x), native {native:.2} ms ({:.3}x), SQLite {sqlite:.2} ms",
                native / sqlite
            );
            if ratio > limit {
                failures.push(format!(
                    "{shape} {phase}: {ratio:.3}x exceeds {limit:.3}x SQLite"
                ));
            }
        }
        for path in paths {
            std::fs::remove_dir_all(path).unwrap();
        }
        std::fs::remove_dir_all(native_path).unwrap();
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}
