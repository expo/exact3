#[path = "build/changes.rs"]
mod changes;

use std::fmt::Write as _;
use std::{env, fs, path::PathBuf};

fn main() {
    let reference = "../reference/src/lib.rs";
    println!("cargo:rerun-if-changed={reference}");
    let source = fs::read_to_string(reference).expect("read the reference server");
    // The changed versions exercise conformance through Wire. The reference's own tests
    // stay attached to the unchanged server.
    let source = source
        .strip_suffix("#[cfg(test)]\nmod tests;\n")
        .expect("the reference test module must be declared at the end of lib.rs");
    let out_dir = PathBuf::from(env::var_os("OUT_DIR").expect("Cargo provides OUT_DIR"));
    let mut modules = String::new();
    let mut rows = String::new();
    for change in changes::CHANGES {
        let body = change
            .apply(source)
            .unwrap_or_else(|error| panic!("{error}"));
        let module = change.name.replace('-', "_");
        let path = out_dir.join(format!("{module}.rs"));
        fs::write(&path, body).expect("write a changed version");
        writeln!(
            modules,
            "#[path = {path:?}]\nmod {module};\nexact_sync_conformance::wire_for!({module});"
        )
        .unwrap();
        writeln!(
            rows,
            "    ({:?}, {:?}, {}, hold_at::<{module}::Server>),",
            change.name, change.sentence, change.allowed
        )
        .unwrap();
    }
    write!(
        modules,
        "\npub(super) const ALL: &[(&str, &str, bool, Holder)] = &[\n{rows}];\n"
    )
    .unwrap();
    fs::write(out_dir.join("changed.rs"), modules).expect("write the changed-version table");
}
