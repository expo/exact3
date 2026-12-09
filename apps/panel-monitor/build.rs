//! Compile `panel.contract` into `$OUT_DIR/panel.plan`, so that the binary decodes plan
//! bytes and does not link the Contract compiler (P9).

fn main() {
    println!("cargo:rerun-if-changed=panel.contract");
    let plan = contract::compile_path(std::path::Path::new("panel.contract"))
        .unwrap_or_else(|error| panic!("panel.contract does not compile: {error:?}"));
    let out = std::path::PathBuf::from(std::env::var_os("OUT_DIR").expect("OUT_DIR"));
    std::fs::write(out.join("panel.plan"), plan.encode()).expect("write panel.plan");
}
