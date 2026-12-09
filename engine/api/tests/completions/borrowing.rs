use super::inventory::root;
use std::collections::{BTreeSet, VecDeque};
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

fn wanted_hex(dep: &serde_json::Value) -> String {
    dep[3]
        .as_u64()
        .unwrap()
        .to_le_bytes()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

fn find_unit(build: &Path, name: &str, wanted: &str) -> PathBuf {
    let hyphen = name.replace('_', "-");
    let mut dirs = Vec::new();
    for cand in [build.join(name), build.join(&hyphen)] {
        if cand.is_dir() && !dirs.contains(&cand) {
            dirs.push(cand);
        }
    }
    let search = |pkg_dirs: &[PathBuf]| -> Vec<PathBuf> {
        let mut hits = Vec::new();
        for pkg in pkg_dirs {
            for entry in std::fs::read_dir(pkg).into_iter().flatten().flatten() {
                let unit = entry.path();
                if std::fs::read_to_string(unit.join("fingerprint").join(format!("lib-{name}")))
                    .is_ok_and(|hash| hash.trim() == wanted)
                {
                    hits.push(unit);
                }
            }
        }
        hits
    };
    let mut matches = search(&dirs);
    if matches.is_empty() {
        let all: Vec<PathBuf> = std::fs::read_dir(build)
            .unwrap()
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.is_dir())
            .collect();
        matches = search(&all);
    }
    assert_eq!(
        matches.len(),
        1,
        "resolve {name} from this test's Cargo fingerprint, never file recency"
    );
    matches.pop().unwrap()
}

fn resolve_fine(deps: &Path, names: &[&str]) -> (Vec<(String, PathBuf)>, BTreeSet<PathBuf>) {
    let unit = deps.parent().unwrap();
    let build = unit.parent().unwrap().parent().unwrap();
    let test_fp = unit
        .join("fingerprint")
        .join("test-integration-test-completions.json");
    let test: serde_json::Value = serde_json::from_slice(&std::fs::read(test_fp).unwrap()).unwrap();
    let mut externs = Vec::new();
    let mut queue = VecDeque::new();
    let mut seen = BTreeSet::new();
    let mut search_dirs = BTreeSet::new();
    for &name in names {
        let dep = test["deps"]
            .as_array()
            .unwrap()
            .iter()
            .find(|d| d[1].as_str() == Some(name))
            .unwrap();
        let dep_unit = find_unit(build, name, &wanted_hex(dep));
        let hash = dep_unit.file_name().unwrap().to_str().unwrap();
        let out = dep_unit.join("out");
        let rlib = out.join(format!("lib{name}-{hash}.rlib"));
        assert!(rlib.is_file(), "missing {}", rlib.display());
        externs.push((name.to_string(), rlib));
        search_dirs.insert(out);
        if seen.insert(dep_unit.clone()) {
            queue.push_back((dep_unit, name.to_string()));
        }
    }
    while let Some((cur, cur_name)) = queue.pop_front() {
        let fp_path = cur.join("fingerprint").join(format!("lib-{cur_name}.json"));
        let Ok(bytes) = std::fs::read(&fp_path) else {
            continue;
        };
        let fp: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        for dep in fp["deps"].as_array().into_iter().flatten() {
            let Some(dep_name) = dep[1].as_str() else {
                continue;
            };
            if dep_name == "build_script_build" {
                continue;
            }
            let dep_unit = find_unit(build, dep_name, &wanted_hex(dep));
            search_dirs.insert(dep_unit.join("out"));
            if seen.insert(dep_unit.clone()) {
                queue.push_back((dep_unit, dep_name.to_string()));
            }
        }
    }
    (externs, search_dirs)
}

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
    let wanted = wanted_hex(dependency);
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
        .arg(&directory);
    if !run {
        command.arg("--emit=metadata");
    }
    for cfg in cfgs {
        command.args(["--cfg", cfg]);
    }
    let extern_names = [
        "serde",
        "exact_scene",
        "exact_engine_api",
        "exact_image_api",
    ];
    if deps.ends_with("out") {
        let (externs, search_dirs) = resolve_fine(&deps, &extern_names);
        for dir in search_dirs {
            command
                .arg("-L")
                .arg(format!("dependency={}", dir.display()));
        }
        for (crate_name, path) in externs {
            command
                .arg("--extern")
                .arg(format!("{crate_name}={}", path.display()));
        }
    } else {
        command
            .arg("-L")
            .arg(format!("dependency={}", deps.display()));
        for name in extern_names {
            command
                .arg("--extern")
                .arg(format!("{name}={}", rlib(&deps, name).display()));
        }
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
