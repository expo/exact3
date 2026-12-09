use super::inventory::root;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

fn rlib(deps: &Path, name: &str) -> PathBuf {
    let exe = std::env::current_exe().unwrap();
    let stem = exe.file_stem().unwrap().to_str().unwrap();
    let (_, hash) = stem.rsplit_once('-').unwrap();
    let fingerprints = deps.parent().unwrap().join(".fingerprint");
    let test = fingerprints
        .join(format!("exact-engine-api-{hash}"))
        .join("test-integration-test-completions.json");
    let test: serde_json::Value = serde_json::from_slice(&std::fs::read(test).unwrap()).unwrap();
    let dependency = test["deps"]
        .as_array()
        .unwrap()
        .iter()
        .find(|d| d[1].as_str() == Some(name))
        .unwrap();
    let wanted: String = dependency[3]
        .as_u64()
        .unwrap()
        .to_le_bytes()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    let prefix = format!("{}-", name.replace('_', "-"));
    let matches: Vec<_> = std::fs::read_dir(&fingerprints)
        .unwrap()
        .map(|p| p.unwrap().path())
        .filter(|p| {
            p.file_name()
                .unwrap()
                .to_str()
                .unwrap()
                .starts_with(&prefix)
        })
        .filter(|p| {
            std::fs::read_to_string(p.join(format!("lib-{name}")))
                .is_ok_and(|hash| hash.trim() == wanted)
        })
        .map(|p| {
            let p = p.file_name().unwrap().to_str().unwrap();
            let hash = p.strip_prefix(&prefix).unwrap();
            deps.join(format!("lib{name}-{hash}.rlib"))
        })
        .filter(|p| p.is_file())
        .collect();
    assert_eq!(
        matches.len(),
        1,
        "resolve {name} from this test's Cargo fingerprint, never file recency"
    );
    matches[0].clone()
}
fn compile(source: &str, name: &str) -> Output {
    probe(source, name, &[], false)
}
pub fn probe(source: &str, name: &str, cfgs: &[String], run: bool) -> Output {
    let deps = std::env::current_exe()
        .unwrap()
        .parent()
        .unwrap()
        .to_path_buf();
    let directory = root()
        .join("target")
        .join(format!("door-compile-{}-{name}", std::process::id()));
    std::fs::create_dir_all(&directory).unwrap();
    let input = directory.join("probe.rs");
    std::fs::write(&input, source).unwrap();
    let mut command = Command::new(std::env::var_os("RUSTC").unwrap_or("rustc".into()));
    command
        .args([
            "--edition=2021",
            "--crate-name=completion_probe",
            if run {
                "--crate-type=bin"
            } else {
                "--crate-type=lib"
            },
        ])
        .arg(&input)
        .arg("--out-dir")
        .arg(&directory)
        .arg("-L")
        .arg(format!("dependency={}", deps.display()));
    if !run {
        command.arg("--emit=metadata");
    }
    for cfg in cfgs {
        command.args(["--cfg", cfg]);
    }
    for name in [
        "serde",
        "exact_scene",
        "exact_engine_api",
        "exact_image_api",
    ] {
        command
            .arg("--extern")
            .arg(format!("{name}={}", rlib(&deps, name).display()));
    }
    let compiled = command.output().unwrap();
    assert!(run || cfgs.is_empty());
    let result = if run && compiled.status.success() {
        Command::new(directory.join("completion_probe"))
            .output()
            .unwrap()
    } else {
        compiled
    };
    std::fs::remove_dir_all(directory).unwrap();
    result
}
const PREFIX: &str = "use exact_engine_api::{Engine, Event, Reply};\n";
#[test]
fn completion_delivery_cannot_reenter_the_exclusively_borrowed_issuing_turn() {
    let blocked = format!("{PREFIX}fn turn<E: Engine>(e: &mut E, c: &E::Capability, r: Reply) {{ let mut reply = || e.deliver(c, r.clone()); e.post(Event::Back); reply(); }}");
    let result = compile(&blocked, "blocked");
    let error = String::from_utf8_lossy(&result.stderr);
    assert!(
        !result.status.success() && error.contains("E0501"),
        "{error}"
    );
    // Retain a compiling seed: if the issuing mutable borrow ends first, delivery becomes
    // an ordinary later call. The same compiler check must distinguish the two.
    let later = format!("{PREFIX}fn turn<E: Engine>(e: &mut E, c: &E::Capability, r: Reply) {{ e.post(Event::Back); e.deliver(c, r); }}");
    let result = compile(&later, "later");
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
}
