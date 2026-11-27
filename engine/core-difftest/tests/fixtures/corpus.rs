//! Resolve the corpus's local packages in a private project. Case names stay
//! relative to the semantics project because the reference seeds from the name.
use contract_difftest::{self as diff, leanrun, script};
use std::{fs, path::Path, process::Command};

pub fn install(root: &Path) {
    let project = leanrun::project();
    let inputs = ["corpus", "fixtures", "package.json"].map(|file| project.join(file));
    assert!(Command::new("cp")
        .arg("-R")
        .args(inputs)
        .arg(root)
        .status()
        .unwrap()
        .success());
    let bun = Command::new("bun")
        .args(["install", "--offline", "--no-save"])
        .current_dir(root)
        .env("BUN_INSTALL_CACHE_DIR", root.join("cache"))
        .output()
        .unwrap();
    assert!(
        bun.status.success(),
        "{}",
        String::from_utf8_lossy(&bun.stderr)
    );
}

pub fn cases(root: &Path) -> Vec<(String, script::Scripted)> {
    let corpus = root.join("corpus");
    let mut files = Vec::new();
    diff::collect(&corpus, &mut files).unwrap();
    files.sort();
    let mut out = Vec::new();
    for file in files {
        let name = file.strip_prefix(root).unwrap().to_str().unwrap();
        let family = name.split('/').take(2).collect::<Vec<_>>().join("/");
        let source = fs::read_to_string(&file).unwrap();
        let property = file.with_extension("test.contract");
        let scripts = if property.is_file() {
            // The corpus driver validates positive and negative property fixtures.
            let (validated, errors) = diff::corpus(std::slice::from_ref(&file)).unwrap();
            assert!(errors.is_empty(), "{errors:?}");
            if validated.is_empty() {
                continue;
            }
            let tests = contract::tests(&fs::read_to_string(property).unwrap()).unwrap();
            let mut scripts: Vec<_> = tests
                .iter()
                .map(|t| script::test_case(name, &source, Some(&file), t, None).unwrap())
                .collect();
            if tests.is_empty() {
                scripts.push(diff::explore(name, &source, Some(&file)));
            }
            assert_eq!(scripts.len(), validated.len());
            scripts
        } else {
            let mut cases = script::scripted(name, &source, Some(&file)).unwrap();
            if cases.is_empty() {
                cases.push(diff::explore(name, &source, Some(&file)));
            }
            diff::prerendered_variants(diff::stored_variants(cases))
        };
        out.extend(scripts.into_iter().map(|s| (family.clone(), s)));
    }
    out
}

#[test]
fn package_resolution_uses_the_private_fixture() {
    let project = tempfile::tempdir().unwrap();
    let root = project.path();
    install(root);
    let file = root.join("corpus/resources/module.contract");
    let source = fs::read_to_string(&file).unwrap();
    contract::compile_path_source(&file, &source).unwrap();
    let package = root.join("node_modules/@fixture/location");
    fs::rename(&package, root.join("absent-location")).unwrap();
    let error = contract::compile_path_source(&file, &source)
        .unwrap_err()
        .to_string();
    assert!(
        error.contains("@fixture/location") && error.contains("not installed"),
        "{error}"
    );
}
