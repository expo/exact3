//! Ship the existing dependency-free Markdown reader inside the publisher.
//! Build it once with the pinned toolchain, never on an app author's machine.
use std::{env, path::PathBuf, process::Command};
fn main() {
    println!("cargo:rerun-if-changed=../markdown/src");
    println!("cargo:rerun-if-changed=src/live_reader.rs");
    let out = PathBuf::from(env::var_os("OUT_DIR").expect("Cargo output"));
    let compile = || {
        let mut cmd = Command::new(env::var_os("RUSTC").expect("Cargo compiler"));
        cmd.args([
            "--edition=2021",
            "--target=wasm32-unknown-unknown",
            "-Copt-level=z",
            "-Cstrip=symbols",
            "-Cpanic=abort",
        ]);
        cmd
    };
    let library = out.join("libexact_markdown.rlib");
    assert!(
        compile()
            .args([
                "--crate-name=exact_markdown",
                "--crate-type=rlib",
                "../markdown/src/lib.rs",
                "-o"
            ])
            .arg(&library)
            .status()
            .expect("compile Markdown")
            .success(),
        "Install the workspace wasm32-unknown-unknown target"
    );
    assert!(compile()
        .args(["--crate-type=cdylib", "src/live_reader.rs", "--extern"])
        .arg(format!("exact_markdown={}", library.display()))
        .arg("-o")
        .arg(out.join("reader.wasm"))
        .status()
        .expect("compile reader")
        .success());
}
