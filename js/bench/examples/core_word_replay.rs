//! Replay the eleventh checked library answer and export its fuel total.
#[cfg(target_arch = "wasm32")]
#[allow(dead_code)]
#[path = "../src/main.rs"]
mod bench;

#[cfg(target_arch = "wasm32")]
#[link(wasm_import_module = "env")]
unsafe extern "C" {
    // The timing host accepts one integer and touches no guest memory.
    safe fn mark_call(start: u32);
}

#[cfg(target_arch = "wasm32")]
#[no_mangle]
pub extern "C" fn warm_fuel(job: u32) -> u64 {
    let (name, bytes): (_, &[u8]) = match job {
        4 => (
            "j4",
            include_bytes!(concat!(env!("CORE_TRIAL_INPUT"), "/j4.exbc")),
        ),
        5 => (
            "j5",
            include_bytes!(concat!(env!("CORE_TRIAL_INPUT"), "/j5.exbc")),
        ),
        _ => panic!("unknown workload"),
    };
    bench::warm_fuel_observed(name, bytes, |start| mark_call(u32::from(start)))
}

fn main() {}
