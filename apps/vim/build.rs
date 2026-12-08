//! Precompile `terminal.contract` -> `$OUT_DIR/terminal.plan` and `app.ts` -> `$OUT_DIR/app.ibc`
//! at build time so the shipped `exact-vim` binary links neither the Contract compiler nor
//! the TypeScript compiler (P9).

use std::path::{Path, PathBuf};

fn main() {
    println!("cargo:rerun-if-changed=terminal.contract");
    println!("cargo:rerun-if-changed=app.ts");
    let out_dir = PathBuf::from(std::env::var_os("OUT_DIR").expect("OUT_DIR"));

    let plan = contract::compile_path_terminal_with_options(
        Path::new("terminal.contract"),
        contract::CompileOptions::edition(contract::ContractEdition::Slate1),
    )
    .unwrap_or_else(|errs| panic!("compile terminal.contract failed: {errs:?}"));
    std::fs::write(out_dir.join("terminal.plan"), plan.encode())
        .expect("write precompiled terminal.plan");
    let links = exact_core_link::emit_terminal_module(&plan)
        .unwrap_or_else(|err| panic!("emit terminal links failed: {err}"));
    std::fs::write(out_dir.join("terminal_links.rs"), links)
        .expect("write generated terminal_links.rs");

    let ts_src = std::fs::read_to_string("app.ts").expect("read app.ts");
    let module = exact_js_ibex_compile::compile_module("app.ts", &ts_src)
        .unwrap_or_else(|err| panic!("compile app.ts failed: {err}"));
    std::fs::write(out_dir.join("app.ibc"), module.bytes).expect("write precompiled app.ibc");
}
