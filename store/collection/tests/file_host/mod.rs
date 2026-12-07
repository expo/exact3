#![cfg(unix)]

include!("../acceptance.rs");

#[path = "suite.rs"]
mod real;

#[test]
fn real_file_acceptance() {
    real::acceptance();
}

#[test]
fn real_file_work_laws() {
    real::work();
}

mod sync_clock;
mod sync_data;
mod sync_interrupt;
#[cfg(feature = "observe")]
mod sync_meter;
#[cfg(feature = "observe")]
mod sync_parts;
#[cfg(feature = "observe")]
mod sync_reading;
mod sync_reopen;
mod sync_run;
mod sync_store;
mod sync_work;

mod origin_disk;
mod reload_disk;
