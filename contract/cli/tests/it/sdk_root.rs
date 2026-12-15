//! The checkout the compiler reads exact3's files from is the one it runs
//! for, never the one that compiled it (LLP 1174 D1).

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

const APP: &str =
    "use probe from \"@exact/root-probe\"\n\ncomponent App\n  action go\n    probe()\n  view\n    text \"hi\"\n";

struct Dir(PathBuf);
impl Dir {
    fn new(name: &str) -> Self {
        let path =
            std::env::temp_dir().join(format!("exact-sdk-root-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).unwrap();
        Self(path.canonicalize().unwrap())
    }
    fn write(&self, name: &str, text: &str) -> PathBuf {
        let path = self.0.join(name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, text).unwrap();
        path
    }
}
impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// `contract build` of `app` with neither of the variables that name a
/// checkout, then whatever `env` sets.
fn build(binary: &Path, app: &Path, env: &[(&str, &Path)]) -> Output {
    let mut command = Command::new(binary);
    command
        .args(["build", "app.contract", "-o", "app.plan"])
        .current_dir(app)
        .env_remove("CARGO_MANIFEST_DIR")
        .env_remove("EXACT_TOOLCHAIN_ROOT")
        .env_remove("EXACT_ROOT");
    for (key, value) in env {
        command.env(key, value);
    }
    command.output().unwrap()
}

#[test]
fn under_exact_root_a_standard_module_is_that_checkouts() {
    let app = Dir::new("app");
    app.write("app.contract", APP);
    app.write(
        "app.json",
        r#"{"app":{"id":"example.probe","name":"Probe"},"packages":["@exact/root-probe"]}"#,
    );
    let root = Dir::new("checkout");
    root.write("contract/cli/Cargo.toml", "");
    root.write(
        "modules/registry/declarations/root-probe.json",
        r#"{"kind":"module-schema","schemaVersion":1,"name":"@exact/root-probe","operations":[{"name":"probe","slice":"core","answers":null,"grants":[]}],"slices":{"core":{"linkUnit":"probe","grants":[]}},"targetRefusals":{}}"#,
    );
    let binary = Path::new(env!("CARGO_BIN_EXE_contract"));

    let theirs = build(binary, &app.0, &[("EXACT_ROOT", &root.0)]);
    assert!(theirs.status.success(), "{theirs:?}");
    let plan = exact_plan::Plan::decode(&std::fs::read(app.0.join("app.plan")).unwrap()).unwrap();
    assert_eq!(
        contract::reached_module_slices(&plan),
        vec![("@exact/root-probe".into(), "core".into())]
    );

    // An installed core supplies declarations and contains no Cargo checkout.
    std::fs::remove_file(root.0.join("contract/cli/Cargo.toml")).unwrap();
    let installed = build(binary, &app.0, &[("EXACT_TOOLCHAIN_ROOT", &root.0)]);
    assert!(installed.status.success(), "{installed:?}");
    std::fs::remove_dir_all(root.0.join("modules")).unwrap();
    let missing = build(binary, &app.0, &[("EXACT_TOOLCHAIN_ROOT", &root.0)]);
    assert_eq!(missing.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&missing.stderr).contains("declarations"));

    // Its own checkout, found from the binary's directory, has no such module.
    let own = build(binary, &app.0, &[]);
    let said = String::from_utf8_lossy(&own.stderr);
    assert!(
        said.contains("[contract-use-standard-unavailable]")
            && said.contains("standard module `@exact/root-probe` is not available in this tree")
            && said.contains("remove its import and uses"),
        "{said}"
    );
}

#[test]
fn a_binary_outside_a_checkout_needs_exact_root() {
    let app = Dir::new("outside");
    app.write("app.contract", APP);
    // As the machine's cache holds a kept binary: a copy, under no checkout.
    let binary = app.0.join("bin/contract");
    std::fs::create_dir_all(binary.parent().unwrap()).unwrap();
    if std::fs::hard_link(env!("CARGO_BIN_EXE_contract"), &binary).is_err() {
        std::fs::copy(env!("CARGO_BIN_EXE_contract"), &binary).unwrap();
    }

    let refused = build(&binary, &app.0, &[]);
    assert_eq!(refused.status.code(), Some(2), "{refused:?}");
    assert!(
        String::from_utf8_lossy(&refused.stderr).contains("set EXACT_ROOT"),
        "{refused:?}"
    );

    let checkout = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let named = build(&binary, &app.0, &[("EXACT_ROOT", &checkout)]);
    let said = String::from_utf8_lossy(&named.stderr);
    assert!(
        said.contains("[contract-use-standard-unavailable]")
            && said.contains("standard module `@exact/root-probe` is not available in this tree"),
        "{said}"
    );
}
