//! Every integration source is a module of the harness or a program of its own with a test in it.
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::process::Command;

/// The files no program runs. A module is registered by a test the harness lists under its name;
/// a path the manifest names as a program is registered when its source holds a test.
pub fn missing(
    files: &BTreeSet<String>,
    listing: &str,
    manifest: &str,
    sources: &BTreeMap<String, String>,
) -> Vec<String> {
    let mut registered: BTreeSet<String> = listing
        .lines()
        .filter_map(|line| line.strip_suffix(": test")?.split_once("::"))
        .map(|(module, _)| format!("{module}.rs"))
        .collect();
    for target in manifest.split("[[test]]").skip(1) {
        let fields = target.lines().take_while(|line| !line.starts_with('['));
        for field in fields {
            let path = field
                .strip_prefix("path = \"tests/")
                .and_then(|s| s.strip_suffix('"'));
            if let Some(path) = path {
                let harness = path == "suite.rs";
                if harness || sources.get(path).is_some_and(|s| s.contains("#[test]")) {
                    registered.insert(path.to_owned());
                }
            }
        }
    }
    files.difference(&registered).cloned().collect()
}

pub fn check() {
    let tests = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests");
    let mut sources = BTreeMap::new();
    let files: BTreeSet<String> = tests
        .read_dir()
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter_map(|path| {
            let name = path.file_name()?.to_str()?.to_owned();
            if path.extension().is_some_and(|ext| ext == "rs") {
                sources.insert(name.clone(), std::fs::read_to_string(&path).unwrap());
                Some(name)
            } else if path.join("main.rs").is_file() {
                Some(format!("{name}/main.rs"))
            } else {
                None
            }
        })
        .collect();
    let result = Command::new(std::env::current_exe().unwrap())
        .arg("--list")
        .output()
        .unwrap();
    assert!(result.status.success());
    let listing = String::from_utf8(result.stdout).unwrap();
    let manifest = include_str!("../../Cargo.toml");
    let none = Vec::<String>::new();
    assert_eq!(
        missing(&files, &listing, manifest, &sources),
        none,
        "declare each missing test file"
    );
    // Seed: a module whose tests the harness no longer lists.
    let omitted = listing
        .lines()
        .filter(|line| !line.starts_with("light::"))
        .collect::<Vec<_>>()
        .join("\n");
    assert_eq!(missing(&files, &omitted, manifest, &sources), ["light.rs"]);
    // Seed: files nobody declares, one of them named as this check's own module is.
    let mut more = files.clone();
    more.extend(["registered.rs".to_owned(), "undeclared.rs".to_owned()]);
    assert_eq!(
        missing(&more, &listing, manifest, &sources),
        ["registered.rs", "undeclared.rs"]
    );
    // Seed: a program of its own that has lost its tests.
    let mut emptied = sources.clone();
    emptied.insert("models.rs".to_owned(), "fn helper() {}".to_owned());
    assert_eq!(missing(&files, &listing, manifest, &emptied), ["models.rs"]);
}
