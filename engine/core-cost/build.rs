//! Each measured plan compiled, with the core links its product would generate, as
//! `engine/core-engine`'s product example builds Hello's: Hello, Hello with a button that
//! counts presses, the E18 Rows plan, that plan in a scroll container and with a label on
//! its rows' parent, its rows as a keyed list mounted whole and windowed, and Notes.
use std::{env, fs, path::PathBuf};

#[path = "src/sources.rs"]
mod sources;

fn main() {
    let output = PathBuf::from(env::var_os("OUT_DIR").expect("Cargo output directory"));
    let hello = "../../apps/hello/app.contract";
    let rows = "../cost/src/rows.contract";
    let notes = "../../apps/notes/app.contract";
    for path in [hello, rows, notes, "src/sources.rs"] {
        println!("cargo:rerun-if-changed={path}");
    }
    let read = |path: &str| fs::read_to_string(path).unwrap();
    let plans = [
        ("hello", contract::compile(&read(hello)).unwrap()),
        (
            "press",
            contract::compile(&sources::press(&read(hello))).unwrap(),
        ),
        ("rows", contract::compile(&read(rows)).unwrap()),
        (
            "scroll",
            contract::compile(&sources::scroll(&read(rows))).unwrap(),
        ),
        (
            "parent",
            contract::compile(&sources::parent(&read(rows))).unwrap(),
        ),
        (
            "list",
            contract::compile(&sources::list(&read(rows), false)).unwrap(),
        ),
        (
            "window",
            contract::compile(&sources::list(&read(rows), true)).unwrap(),
        ),
        (
            "notes",
            contract::compile_path(std::path::Path::new(notes)).unwrap(),
        ),
        (
            "notes",
            contract::compile_path(std::path::Path::new(notes)).unwrap(),
        ),
    ];
    for (name, plan) in plans {
        fs::write(output.join(format!("{name}.plan")), plan.encode()).unwrap();
        let links = exact_core_link::emit(&plan).unwrap();
        fs::write(output.join(format!("{name}.links.rs")), links).unwrap();
    }
}
