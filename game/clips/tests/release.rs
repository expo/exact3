//! A release build exposes no fault: every seed, its entry points and its storage are
//! development-only. Rustdoc compiles doc tests with debug assertions on in every
//! profile, so this test compiles a probe against the library this profile built:
//! in a development build the probe compiles, and in a release build each of its
//! names is refused.

use std::collections::{BTreeSet, VecDeque};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::SystemTime;

/// The fault items, each named in a function of its own.
const PROBE: &[(&str, &str)] = &[
    (
        "Seeded",
        "pub fn a() -> exact_game_clips::Seeded { Default::default() }",
    ),
    (
        "sample_seeded",
        "pub fn b() { let _ = exact_game_clips::sample_seeded; }",
    ),
    (
        "seeded",
        "pub fn d() { let _ = exact_game_clips::Library::seeded; }",
    ),
    (
        "at_seeded",
        "pub fn e() { let _ = exact_game_clips::Spring::at_seeded; }",
    ),
];

/// The library this test binary was linked with. The probe names it alone, and rustc
/// finds each crate it depends on by the hash its metadata records, so no two builds
/// of a dependency can meet in the probe. A whole-workspace build also leaves a build
/// script's copy beside the test's; neither is written after the test binary that
/// links one of them, so of those the newest is taken, and none, or two equally new,
/// is a refusal that lists what was found.
fn library(deps: &Path, linked: SystemTime) -> Result<PathBuf, String> {
    let mut found: Vec<(SystemTime, PathBuf)> = Vec::new();
    let mut collect = |dir: &Path| {
        for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
            let p = entry.path();
            let name = p.file_name().and_then(|n| n.to_str()).unwrap_or("");
            if name.starts_with("libexact_game_clips-") && name.ends_with(".rlib") {
                found.push((p.metadata().and_then(|m| m.modified()).unwrap(), p));
            }
        }
    };
    if deps.ends_with("out")
        && deps
            .ancestors()
            .nth(3)
            .is_some_and(|p| p.ends_with("build"))
    {
        let pkg_build = deps.parent().unwrap().parent().unwrap();
        for unit in std::fs::read_dir(pkg_build)
            .expect("the clips build directory")
            .flatten()
        {
            collect(&unit.path().join("out"));
        }
    } else {
        collect(deps);
    }
    found.sort();
    let listing = format!("{found:?}");
    found.retain(|(written, _)| *written <= linked);
    match found.as_slice() {
        [.., (a, _), (b, _)] if a == b => Err(format!(
            "two clips libraries are equally new; remove the stale one: {listing}"
        )),
        [.., (_, newest)] => Ok(newest.clone()),
        [] => Err(format!(
            "no clips library written before the test binary: {listing}"
        )),
    }
}

fn fingerprint_deps(json: &str) -> Vec<(String, String)> {
    let Some(rest) = json.split("\"deps\":[").nth(1) else {
        return Vec::new();
    };
    let mut depth = 1usize;
    let end = rest
        .char_indices()
        .find_map(|(i, c)| {
            match c {
                '[' => depth += 1,
                ']' => {
                    depth -= 1;
                    if depth == 0 {
                        return Some(i);
                    }
                }
                _ => {}
            }
            None
        })
        .unwrap_or(0);
    rest[..end]
        .split("],[")
        .filter_map(|item| {
            let mut parts = item.trim_matches(|c| c == '[' || c == ']').split(',');
            let _ = parts.next()?;
            let name = parts.next()?.trim().trim_matches('"').to_string();
            let _ = parts.next()?;
            let hash: u64 = parts.next()?.trim().parse().ok()?;
            let hex: String = hash
                .to_le_bytes()
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect();
            Some((name, hex))
        })
        .collect()
}

fn dependency_dirs(library: &Path, crate_name: &str) -> Vec<PathBuf> {
    let out = library.parent().unwrap();
    if !(out.ends_with("out") && out.ancestors().nth(3).is_some_and(|p| p.ends_with("build"))) {
        return vec![out.to_path_buf()];
    }
    let unit = out.parent().unwrap().to_path_buf();
    let build = out.ancestors().nth(3).unwrap();
    let mut dirs = BTreeSet::from([out.to_path_buf()]);
    let mut seen = BTreeSet::from([unit.clone()]);
    let mut queue = VecDeque::from([(unit, crate_name.to_string())]);
    while let Some((cur, name)) = queue.pop_front() {
        let Ok(json) =
            std::fs::read_to_string(cur.join("fingerprint").join(format!("lib-{name}.json")))
        else {
            continue;
        };
        for (dep, wanted) in fingerprint_deps(&json) {
            if dep == "build_script_build" {
                continue;
            }
            let hyphen = dep.replace('_', "-");
            let mut candidates = Vec::new();
            for cand in [build.join(&dep), build.join(&hyphen)] {
                if cand.is_dir() && !candidates.contains(&cand) {
                    candidates.push(cand);
                }
            }
            let mut find_in = |pkgs: &[PathBuf]| -> Option<PathBuf> {
                pkgs.iter().find_map(|pkg| {
                    std::fs::read_dir(pkg).ok()?.flatten().find_map(|e| {
                        let u = e.path();
                        std::fs::read_to_string(u.join("fingerprint").join(format!("lib-{dep}")))
                            .is_ok_and(|h| h.trim() == wanted)
                            .then_some(u)
                    })
                })
            };
            let matched = find_in(&candidates).or_else(|| {
                let all: Vec<PathBuf> = std::fs::read_dir(build)
                    .ok()?
                    .flatten()
                    .map(|e| e.path())
                    .filter(|p| p.is_dir())
                    .collect();
                find_in(&all)
            });
            if let Some(dep_unit) = matched {
                dirs.insert(dep_unit.join("out"));
                if seen.insert(dep_unit.clone()) {
                    queue.push_back((dep_unit, dep));
                }
            }
        }
    }
    dirs.into_iter().collect()
}

/// The names of a probe a build of the library exposes: those rustc does not refuse.
fn exposed(probe: &[(&'static str, &str)]) -> Vec<&'static str> {
    let deps = std::env::current_exe()
        .unwrap()
        .parent()
        .unwrap()
        .to_path_buf();
    let name = format!("clips-probe-{}-{}", std::process::id(), probe[0].0);
    let dir = std::env::temp_dir().join(name);
    std::fs::create_dir_all(&dir).unwrap();
    let source = dir.join("probe.rs");
    let body: Vec<&str> = probe.iter().map(|(_, f)| *f).collect();
    std::fs::write(&source, body.join("\n")).unwrap();
    let test = std::env::current_exe().unwrap();
    let linked = test.metadata().and_then(|m| m.modified()).unwrap();
    let library = library(&deps, linked).unwrap_or_else(|refusal| panic!("{refusal}"));
    let extern_ = format!("exact_game_clips={}", library.display());
    let mut command = Command::new("rustc");
    command
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .args([
            "--edition",
            "2021",
            "--crate-type",
            "lib",
            "--emit",
            "metadata",
        ])
        .args(["--extern", &extern_])
        .arg("--out-dir")
        .arg(&dir)
        .arg(&source);
    for dep_dir in dependency_dirs(&library, "exact_game_clips") {
        command
            .arg("-L")
            .arg(format!("dependency={}", dep_dir.display()));
    }
    let output = command.output().expect("rustc runs");
    std::fs::remove_dir_all(&dir).unwrap();
    let errors = String::from_utf8_lossy(&output.stderr);
    let errors: Vec<&str> = errors.lines().filter(|l| l.starts_with("error")).collect();
    let refused = |name: &str| errors.iter().any(|l| l.contains(&format!("`{name}`")));
    probe
        .iter()
        .map(|p| p.0)
        .filter(|name| !refused(name))
        .collect()
}

#[test]
fn a_release_build_exposes_no_fault() {
    let names: Vec<&str> = PROBE.iter().map(|p| p.0).collect();
    match cfg!(debug_assertions) {
        true => assert_eq!(
            exposed(PROBE),
            names,
            "a development build exposes its faults"
        ),
        false => assert_eq!(
            exposed(PROBE),
            Vec::<&str>::new(),
            "a release build exposes them"
        ),
    }
}

/// The seed: a name every build exposes is seen as exposed.
#[test]
fn seeded_public_item_in_the_probe_is_refused() {
    let probe = [("sample", "pub fn f() { let _ = exact_game_clips::sample; }")];
    assert_eq!(exposed(&probe), ["sample"]);
}

/// The seed: a library written after the test binary, which cannot be the one it
/// linked, is not taken, and with nothing else beside it the choice is refused.
#[test]
fn seeded_a_library_written_after_the_test_is_refused() {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("clips-release-later");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("libexact_game_clips-aaaaaaaaaaaaaaaa.rlib");
    std::fs::write(&path, "").unwrap();
    let written = path.metadata().and_then(|m| m.modified()).unwrap();
    let before = written - std::time::Duration::from_secs(1);
    let refusal = library(&dir, before).unwrap_err();
    assert!(refusal.contains("no clips library"), "{refusal}");
    assert_eq!(library(&dir, written), Ok(path));
}
