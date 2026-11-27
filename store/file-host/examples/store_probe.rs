#[cfg(unix)]
#[path = "store_probe/barriers.rs"]
mod barriers;
#[cfg(unix)]
#[path = "store_probe/cache.rs"]
mod cache;

#[cfg(unix)]
include!("../tests/comparison/shared.rs");

#[cfg(unix)]
use std::path::Path;

#[cfg(unix)]
fn main() {
    let args: Vec<_> = std::env::args().skip(1).collect();
    match args.as_slice() {
        [directory, mode, case, layout] if matches!(mode.as_str(), "barrier" | "loaded") => {
            barriers::run(Path::new(directory), case, layout, mode == "loaded");
        }
        [directory, mode, backend, shape, run] if matches!(mode.as_str(), "store" | "maintenance") => {
            store(Path::new(directory), mode, backend, shape, run.parse().unwrap());
        }
        _ => panic!("usage: store-probe DIRECTORY barrier|loaded CASE LAYOUT or store-probe DIRECTORY store|maintenance files|native|sqlite SHAPE SESSION"),
    }
}

#[cfg(unix)]
fn store(root: &Path, mode: &str, backend: &str, shape: &str, run: usize) {
    assert!(
        matches!(
            shape,
            "1000" | "64000" | "512000" | "mixed-3000" | "mixed" | "collections"
        ),
        "unknown store shape: {shape}"
    );
    let temporary = tempfile::tempdir_in(root).unwrap();
    let probe = match mode {
        "store" => "probe",
        "maintenance" if shape != "collections" => "probe-maintenance",
        _ => panic!("maintenance needs a byte-store shape"),
    };
    crate::workload::dispatch(probe, backend, shape, run, temporary.path());
    #[cfg(target_os = "android")]
    {
        let status = std::fs::read_to_string("/proc/self/status").unwrap();
        let peak = status
            .lines()
            .find_map(|line| line.strip_prefix("VmHWM:"))
            .unwrap();
        let kib = peak.split_whitespace().next().unwrap();
        println!(
            r#"{{"kind":"rss","backend":"{backend}","shape":"{shape}","session":{run},"kib":{kib}}}"#
        );
    }
    temporary.close().unwrap();
}

#[cfg(not(unix))]
fn main() {
    panic!("the store probe requires Unix positioned I/O");
}
