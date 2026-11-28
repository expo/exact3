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
    const DEFAULT_INTERVAL_MS: u64 = 200;
    const USAGE: &str = concat!(
        "usage: store-probe DIRECTORY barrier|loaded CASE LAYOUT\n",
        "       store-probe DIRECTORY store|maintenance files|native|sqlite SHAPE SESSION [edits=KIND]\n",
        "       store-probe DIRECTORY isolated mixed-3000|mixed COMMITS [INTERVAL_MS]\n",
        "\nStore output is JSON Lines. Strict-100 reports ranks, totals, kinds, batches, calls and p50/p95/most calls waited behind.\n",
        "Native kinds come from the selected job and step or the host operation. A call's kind covers its full time and I/O.\n",
        "A call also reports any retirements and witness causes it shares with its primary work.\n",
        "edit-rest and fill-rest add summaries and service calls for the final drain.\n",
        "\nIsolated runs native and SQLite by turns on the same monotonic clock, with fresh stores for widths 1, 10 and 100.\n",
        "Each store is filled, given the store mode's strict, relaxed and strict-100 edit history, then drained before timing.\n",
        "From the first arrival it issues COMMITS strict mixed batches at fixed intervals (200 ms by default).\n",
        "The worker calls maintain between arrivals until it reaches idle or the next arrival is due.\n",
        "Reports p50, p95, p99 and slowest replies, with offer and service times. Between replies it reads calls,\n",
        "time and I/O by kind and whether the worker had reached idle before each arrival.\n",
        "Reply time starts at scheduled arrival. Service includes overlap with a background call, whose I/O stays between replies.\n",
        "Offer includes elapsed time outside measured service. Times are nanoseconds except the per-kind ms per batch."
    );
    match args.as_slice() {
        [help] if help == "--help" => println!("{USAGE}\n{}", values::EditKind::USAGE),
        [directory, mode, shape, count, interval @ ..]
            if mode == "isolated" && interval.len() <= 1 =>
        {
            crate::workload::isolated(
                Path::new(directory),
                shape,
                count.parse().expect("COMMITS must be a positive integer"),
                interval.first().map_or(DEFAULT_INTERVAL_MS, |text| {
                    text.parse()
                        .expect("INTERVAL_MS must be a positive integer")
                }),
            );
        }
        [directory, mode, case, layout] if matches!(mode.as_str(), "barrier" | "loaded") => {
            barriers::run(Path::new(directory), case, layout, mode == "loaded");
        }
        [directory, mode, backend, shape, run, choice @ ..]
            if matches!(mode.as_str(), "store" | "maintenance") && choice.len() <= 1 =>
        {
            assert!(
                choice.is_empty() || shape != "collections",
                "collections do not edit byte-store values"
            );
            let edits = values::EditKind::argument(choice.first().map(String::as_str));
            store(
                Path::new(directory),
                mode,
                backend,
                shape,
                run.parse().unwrap(),
                edits,
            );
        }
        _ => panic!("{USAGE}\n{}", values::EditKind::USAGE),
    }
}

#[cfg(unix)]
fn store(root: &Path, mode: &str, backend: &str, shape: &str, run: usize, edits: values::EditKind) {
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
    crate::workload::dispatch(probe, backend, shape, run, temporary.path(), edits);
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
