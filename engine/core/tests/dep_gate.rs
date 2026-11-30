//! Check the resolved product edges and compile core without a standard library.
use std::{
    fs,
    path::Path,
    process::{Command, Output},
};

fn successful(output: Output) -> String {
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap()
}

/// Cargo separates the roots of a multi-package tree by a blank line.
fn check_trees(root: &Path, allowed: &[&[&str]], locked: bool) -> Result<(), String> {
    let mut cargo = Command::new(env!("CARGO"));
    cargo.current_dir(root).args([
        "tree",
        "--offline",
        "--target",
        "all",
        "--edges",
        "normal",
        "--prefix",
        "none",
        "--no-dedupe",
        "--format",
        "{p}",
    ]);
    for tree in allowed {
        cargo.args(["-p", tree[0]]);
    }
    if locked {
        cargo.arg("--locked");
    }
    let output = successful(cargo.output().unwrap());
    let actual: Vec<Vec<_>> = output
        .trim_end()
        .split("\n\n")
        .map(|group| {
            group
                .lines()
                .map(|line| line.split_whitespace().next().unwrap())
                .collect()
        })
        .collect();
    if actual == allowed {
        Ok(())
    } else {
        Err(format!(
            "normal dependency trees: {actual:?}, expected {allowed:?}"
        ))
    }
}

#[test]
fn core_product_closure() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    check_trees(
        root,
        &[&["exact-core"], &["exact-core-http", "exact-core"]],
        true,
    )
    .unwrap();
}

/// The closure check refuses a product whose normal tree gains a dependency. It is the
/// check's own seed, so it runs with the full suite and not in the blocking row.
#[test]
fn the_closure_check_refuses_an_extra_dependency() {
    let seed = tempfile::tempdir().unwrap();
    fs::write(seed.path().join("lib.rs"), "#![no_std]\n").unwrap();
    fs::create_dir(seed.path().join("extra")).unwrap();
    fs::write(seed.path().join("extra/lib.rs"), "#![no_std]\n").unwrap();
    fs::write(
        seed.path().join("extra/Cargo.toml"),
        "[package]\nname = \"extra\"\nversion = \"0.1.0\"\n[lib]\npath = \"lib.rs\"\n",
    )
    .unwrap();
    let manifest = seed.path().join("Cargo.toml");
    let base = "[package]\nname = \"exact-core\"\nversion = \"0.1.0\"\n[lib]\npath = \"lib.rs\"\n";
    fs::write(&manifest, base).unwrap();
    check_trees(seed.path(), &[&["exact-core"]], false).unwrap();
    fs::write(
        &manifest,
        format!("{base}[dependencies]\nextra = {{ path = \"extra\" }}\n"),
    )
    .unwrap();
    let refusal = check_trees(seed.path(), &[&["exact-core"]], false).unwrap_err();
    assert!(refusal.contains("[\"exact-core\", \"extra\"]"), "{refusal}");
    println!("dependency seed refused: {refusal}");
}

fn rustc() -> Command {
    Command::new(std::env::var_os("RUSTC").unwrap_or_else(|| "rustc".into()))
}

#[test]
fn core_builds_with_no_std_sysroot() {
    let scratch = tempfile::tempdir().unwrap();
    let libdir = successful(rustc().args(["--print", "target-libdir"]).output().unwrap());
    let libdir = Path::new(libdir.trim());
    let target = libdir.parent().unwrap().file_name().unwrap();
    let sysroot = scratch.path().join("lib/rustlib").join(target).join("lib");
    fs::create_dir_all(&sysroot).unwrap();
    for file in fs::read_dir(libdir).unwrap() {
        let file = file.unwrap();
        let name = file.file_name();
        let name_text = name.to_string_lossy();
        if name_text.ends_with(".rmeta")
            && ["libcore-", "liballoc-", "libcompiler_builtins-"]
                .iter()
                .any(|prefix| name_text.starts_with(prefix))
        {
            fs::copy(file.path(), sysroot.join(name)).unwrap();
        }
    }

    let compile = |source: &Path| {
        rustc()
            .args([
                "--crate-name",
                "exact_core",
                "--crate-type",
                "lib",
                "--edition",
                "2021",
            ])
            .args(["--emit", "metadata"])
            .arg("--sysroot")
            .arg(scratch.path())
            .arg("--out-dir")
            .arg(scratch.path())
            .arg(source)
            .output()
            .unwrap()
    };
    successful(compile(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("src/lib.rs")
            .as_path(),
    ));
    let seed = scratch.path().join("with_std.rs");
    fs::write(&seed, "#![no_std]\nextern crate std;\n").unwrap();
    let result = compile(&seed);
    assert!(!result.status.success());
    let error = String::from_utf8_lossy(&result.stderr);
    assert!(error.contains("can't find crate for `std`"), "{error}");
    println!("standard library seed refused: error[E0463]: can't find crate for `std`");
}
