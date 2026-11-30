//! Verification at the limits on wasm32 (LLP 1189): the bodies of
//! `examples/verification_limits.rs` verify in a 32-bit address space
//! within the stated memory.
use std::{path::Path, process::Command};

/// What verifying those bodies may grow the memory to: the 64 MiB a
/// function's points may list, twice over for a list being moved, and the
/// bodies themselves.
const MEMORY: u64 = 192 << 20;

#[test]
#[ignore = "requires the wasm32-unknown-unknown target and a WebAssembly host"]
fn bodies_at_the_limits_verify_on_wasm32() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .parent()
        .unwrap();
    let built = Command::new(env!("CARGO"))
        .current_dir(root)
        .args([
            "build",
            "--release",
            "-p",
            "exact-js-vm",
            "--example",
            "verification_limits",
            "--target",
            "wasm32-unknown-unknown",
        ])
        .status()
        .unwrap();
    assert!(built.success());
    let target = root.join(std::env::var_os("CARGO_TARGET_DIR").unwrap_or_else(|| "target".into()));
    let ran = Command::new("node")
        .args(["-e", "const fs = require('node:fs'); const m = new WebAssembly.Module(fs.readFileSync(process.argv[1])); const i = new WebAssembly.Instance(m); const code = i.exports.main(0, 0); console.log(i.exports.memory.buffer.byteLength); process.exit(code);"])
        .arg(target.join("wasm32-unknown-unknown/release/examples/verification_limits.wasm"))
        .output()
        .unwrap();
    let grown = String::from_utf8_lossy(&ran.stdout);
    assert!(
        ran.status.success(),
        "{grown}{}",
        String::from_utf8_lossy(&ran.stderr)
    );
    let grown: u64 = grown.trim().parse().unwrap();
    println!("memory grew to {grown} bytes");
    assert!(grown <= MEMORY, "memory grew to {grown} bytes");
}
