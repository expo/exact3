#[cfg(feature = "profile-reads")]
#[path = "../../../web/tests/measure/mod.rs"]
mod allocations;
#[path = "../../../collection/tests/file_host/reading.rs"]
mod collection;
#[path = "../../../collection/tests/model/counted.rs"]
#[allow(dead_code)]
mod counted;
#[path = "../../../collection/tests/model/fixture.rs"]
#[allow(dead_code)]
mod fixture;
mod isolated;
#[cfg(feature = "profile-reads")]
mod maintenance;
#[allow(dead_code)]
mod merge_charge;
#[allow(dead_code)]
mod ratios;
#[allow(dead_code)]
mod session;
#[allow(dead_code)]
mod split;
#[allow(dead_code)]
mod strict;
mod values;
#[allow(dead_code)]
mod vfs;
#[allow(dead_code)]
mod workload;
#[allow(dead_code)]
mod write;

use exact_store_file_host::Io as FileIo;

// The shared SQLite meter is also used by the collection storage reading.
#[allow(dead_code)]
#[derive(Default, Clone, Copy)]
struct Io {
    calls: u64,
    bytes: u64,
    wal_calls: u64,
    wal_bytes: u64,
}

fn milliseconds(start: std::time::Instant) -> f64 {
    start.elapsed().as_secs_f64() * 1_000.0
}

fn nanos(start: std::time::Instant) -> u64 {
    start.elapsed().as_nanos().try_into().unwrap()
}
