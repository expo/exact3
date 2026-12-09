//! Links selectively AOT-compiled native C11 function tables (`artifacts/aot/libreact_ibex_aot.a`)
//! and binds them to matching `.ibc` modules by 64-bit FNV-1a content hash.

use ibex_vm::abi::IbexAotFn;
use ibex_vm::aot_rt::fnv1a64;

pub struct AotTable {
    pub name: &'static str,
    pub hash: u64,
    pub abi_version: u32,
    pub fns: &'static [Option<IbexAotFn>],
}

extern "C" {
    static rn_tester_aot_ibc_hash: u64;
    static rn_tester_aot_abi_version: u32;
    static rn_tester_aot_num_fns: usize;
    static rn_tester_aot_fns: [Option<IbexAotFn>; 0];

    static rn_bench_100_aot_ibc_hash: u64;
    static rn_bench_100_aot_abi_version: u32;
    static rn_bench_100_aot_num_fns: usize;
    static rn_bench_100_aot_fns: [Option<IbexAotFn>; 0];

    static rn_bench_500_aot_ibc_hash: u64;
    static rn_bench_500_aot_abi_version: u32;
    static rn_bench_500_aot_num_fns: usize;
    static rn_bench_500_aot_fns: [Option<IbexAotFn>; 0];

    static custom_bench_100_aot_ibc_hash: u64;
    static custom_bench_100_aot_abi_version: u32;
    static custom_bench_100_aot_num_fns: usize;
    static custom_bench_100_aot_fns: [Option<IbexAotFn>; 0];
}

fn all_tables() -> [AotTable; 4] {
    unsafe {
        [
            AotTable {
                name: "rn_tester_aot",
                hash: rn_tester_aot_ibc_hash,
                abi_version: rn_tester_aot_abi_version,
                fns: std::slice::from_raw_parts(rn_tester_aot_fns.as_ptr(), rn_tester_aot_num_fns),
            },
            AotTable {
                name: "rn_bench_100_aot",
                hash: rn_bench_100_aot_ibc_hash,
                abi_version: rn_bench_100_aot_abi_version,
                fns: std::slice::from_raw_parts(
                    rn_bench_100_aot_fns.as_ptr(),
                    rn_bench_100_aot_num_fns,
                ),
            },
            AotTable {
                name: "rn_bench_500_aot",
                hash: rn_bench_500_aot_ibc_hash,
                abi_version: rn_bench_500_aot_abi_version,
                fns: std::slice::from_raw_parts(
                    rn_bench_500_aot_fns.as_ptr(),
                    rn_bench_500_aot_num_fns,
                ),
            },
            AotTable {
                name: "custom_bench_100_aot",
                hash: custom_bench_100_aot_ibc_hash,
                abi_version: custom_bench_100_aot_abi_version,
                fns: std::slice::from_raw_parts(
                    custom_bench_100_aot_fns.as_ptr(),
                    custom_bench_100_aot_num_fns,
                ),
            },
        ]
    }
}

/// Look up a linked selective-AOT function table matching `ibc_bytes` by content hash.
/// Respects `IBEX_DISABLE_AOT=1` so interpreter vs AOT can be A/B-measured in the same binary.
pub fn lookup(ibc_bytes: &[u8]) -> Option<AotTable> {
    if std::env::var("IBEX_DISABLE_AOT").as_deref() == Ok("1") {
        return None;
    }
    let h = fnv1a64(ibc_bytes);
    all_tables().into_iter().find(|t| t.hash == h)
}
