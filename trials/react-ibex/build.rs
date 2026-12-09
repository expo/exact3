fn main() {
    println!("cargo:rerun-if-env-changed=CARGO_FEATURE_SELECTIVE_AOT");
    if std::env::var_os("CARGO_FEATURE_SELECTIVE_AOT").is_some() {
        let manifest_dir = std::env::var("CARGO_MANIFEST_DIR").unwrap();
        let aot_dir = std::path::Path::new(&manifest_dir).join("artifacts/aot");
        println!(
            "cargo:rerun-if-changed={}",
            aot_dir.join("libreact_ibex_aot.a").display()
        );
        println!("cargo:rustc-link-search=native={}", aot_dir.display());
        println!("cargo:rustc-link-lib=static=react_ibex_aot");
    }
}
