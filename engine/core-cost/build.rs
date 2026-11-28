//! Each measured plan compiled, with the core links its product would generate, as
//! `engine/core-engine`'s product example builds Hello's: Hello, the E18 Rows plan, that
//! plan in a scroll container, and Notes' cut copy.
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
        ("rows", contract::compile(&read(rows)).unwrap()),
        (
            "scroll",
            contract::compile(&sources::scroll(&read(rows))).unwrap(),
        ),
        (
            "notes_cut",
            contract::compile_path_source(
                std::path::Path::new(notes),
                &sources::notes_cut(&read(notes)),
            )
            .unwrap(),
        ),
    ];
    for (name, plan) in plans {
        fs::write(output.join(format!("{name}.plan")), plan.encode()).unwrap();
        let links = exact_core_link::emit(&plan).unwrap();
        fs::write(output.join(format!("{name}.links.rs")), links).unwrap();
    }
}
