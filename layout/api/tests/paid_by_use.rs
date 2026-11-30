#![forbid(unsafe_code)]
//! A release example that registers no measured leaf links no leaf code; one
//! that registers and posts a leaf links it, and so does the seed that keeps
//! leaf storage beside an unregistered tree.
use std::{
    env,
    path::Path,
    process::{Command, Output},
};

fn checked(cmd: &mut Command) -> Output {
    let output = cmd.output().unwrap();
    assert!(
        output.status.success(),
        "{cmd:?}\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
    output
}

#[test]
#[ignore = "hourly: builds two release examples and reads their symbols"]
fn release_examples_link_leaf_code_only_when_they_register_it() {
    let manifest = Path::new(env!("CARGO_MANIFEST_DIR"));
    let workspace = manifest.parent().unwrap().parent().unwrap();
    let target = workspace.join(
        env::var_os("CARGO_TARGET_DIR")
            .as_deref()
            .unwrap_or("target".as_ref()),
    );
    let mut counts = vec![];
    for name in ["no_leaf", "seeded_leaf_storage", "with_leaf"] {
        checked(Command::new(env!("CARGO")).current_dir(workspace).args([
            "rustc",
            "--release",
            "-p",
            "exact-layout",
            "--example",
            name,
            "--",
            "-C",
            "strip=none",
        ]));
        let binary = target.join("release/examples").join(name);
        checked(&mut Command::new(&binary));
        let nm = checked(
            Command::new("nm")
                .args(["--defined-only", "--demangle"])
                .arg(&binary),
        );
        let symbols = String::from_utf8(nm.stdout).unwrap();
        let count = |needle: &str| symbols.lines().filter(|l| l.contains(needle)).count();
        // None of these products installs a calculation, paragraph options or line output.
        for optional in [
            "calculation::resolve_comparison",
            "TextProperties>::refusal",
            "TextProperties::refusal",
            "lines::LineRecord",
            "lines::LineGlyph",
        ] {
            assert_eq!(count(optional), 0, "{name} links {optional}");
        }
        let leaf = count("exact_layout::leaf::") + count("MeasureLeaf") + count("LeafTable");
        println!(
            "{name}: {leaf} leaf symbols, {} job symbols",
            count("exact_layout::job::")
        );
        assert!(count("exact_layout::job::") > 0, "{name} links the job");
        counts.push(leaf);
    }
    assert_eq!(counts[0], 0, "an example with no leaf links leaf code");
    assert!(counts[1] > 0, "the seeded leaf storage must be seen");
    assert!(counts[2] > 0, "the leaf example must link leaf code");
}
