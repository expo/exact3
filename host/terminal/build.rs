//! Compile and certify `src/raster.ibx.ts` (`LLP 1211.002` D3) to strict ISO C11 via the
//! pinned workspace `ibex-ts` library crate and link it into `exact-terminal` via `cc`.

use std::env;
use std::fs;
use std::path::PathBuf;

fn main() {
    let manifest_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"));
    let src_ibx = manifest_dir.join("src/raster.ibx.ts");
    let out_dir = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR"));
    let out_c = out_dir.join("raster_ibx.c");

    println!("cargo:rerun-if-changed={}", src_ibx.display());

    let checked = ibex_ts::check_and_certify_path(&src_ibx, true).unwrap_or_else(|diags| {
        let rendered = ibex_ts::format_diagnostics_human(&diags);
        panic!(
            "ibex-ts failed to check/certify `{}`:\n{rendered}",
            src_ibx.display()
        );
    });
    let c_src = ibex_ts::emit_c(
        &checked.module,
        &ibex_ts::CEmitOptions {
            emit_main: false,
            ..ibex_ts::CEmitOptions::default()
        },
    );
    fs::write(&out_c, c_src).unwrap_or_else(|e| panic!("write `{}` failed: {e}", out_c.display()));

    cc::Build::new()
        .file(&out_c)
        .opt_level(3)
        .flag_if_supported("-std=c11")
        .flag_if_supported("-ffp-contract=off")
        .flag_if_supported("-fno-fast-math")
        .flag_if_supported("-Wno-unused-function")
        .flag_if_supported("-Wno-unused-parameter")
        .compile("exact_terminal_raster_ibx");
}
