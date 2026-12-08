use std::path::PathBuf;

fn main() {
    let manifest_dir = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap());
    let contract_path = manifest_dir.join("terminal.contract");
    println!("cargo:rerun-if-changed={}", contract_path.display());

    let plan = contract::compile_path_terminal_with_options(
        &contract_path,
        contract::CompileOptions::edition(contract::ContractEdition::Slate1),
    )
    .unwrap_or_else(|errs| panic!("compile apps/tui-fire/terminal.contract failed: {errs:?}"));
    let out_dir = PathBuf::from(std::env::var("OUT_DIR").unwrap());
    std::fs::write(out_dir.join("terminal.plan"), plan.encode())
        .expect("write compiled terminal.plan");
    let links = exact_core_link::emit_terminal_module(&plan)
        .unwrap_or_else(|err| panic!("emit apps/tui-fire terminal links failed: {err}"));
    std::fs::write(out_dir.join("terminal_links.rs"), links)
        .expect("write generated terminal_links.rs");
}
