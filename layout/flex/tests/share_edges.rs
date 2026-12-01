//! The edge table's shares on this target and, hourly, on wasm32: every
//! operation of a share is a binary32 or binary64 operation the two round
//! alike, so both read the sizes the pinned browser measured.
#![forbid(unsafe_code)]

#[allow(dead_code)]
#[path = "../examples/share_edges.rs"]
mod edges;
use std::process::Command;

#[test]
fn edge_shares_are_the_measured_sizes_on_this_target() {
    assert_eq!(edges::TABLE.lines().count(), 577);
    assert_eq!(edges::differing(edges::TABLE), 0);
}

#[test]
fn an_edge_size_moved_one_unit_is_refused() {
    assert_eq!(edges::differing(&edges::moved()), 1);
}

#[test]
#[ignore = "builds the example for wasm32 and runs it under Bun"]
fn edge_shares_are_the_measured_sizes_on_wasm32() {
    let build = Command::new(env!("CARGO"))
        .args(["build", "--locked", "--offline", "--release"])
        .args([
            "--target",
            "wasm32-unknown-unknown",
            "-p",
            "exact-layout-flex",
        ])
        .args(["--example", "share_edges", "--message-format=json"])
        .output()
        .unwrap();
    let messages = String::from_utf8(build.stdout).unwrap();
    let name = "share_edges.wasm";
    let end = messages
        .find(&format!("{name}\""))
        .unwrap_or_else(|| panic!("{}", String::from_utf8_lossy(&build.stderr)))
        + name.len();
    let module = &messages[messages[..end].rfind('"').unwrap() + 1..end];
    // The module imports nothing. Its entry runs the table and the moved
    // size, and traps where the native program would panic.
    let script = format!(
        "const bytes = await Bun.file({module:?}).arrayBuffer();\
         const {{ instance }} = await WebAssembly.instantiate(bytes, {{}});\
         if (instance.exports.main(0, 0) !== 0) throw Error('the table differs');"
    );
    let run = Command::new("bun").args(["-e", &script]).output().unwrap();
    assert!(
        run.status.success(),
        "{}",
        String::from_utf8_lossy(&run.stderr)
    );
}
