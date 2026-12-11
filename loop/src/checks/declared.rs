//! Inputs a package reads from outside its directory must be declared in the
//! paths of a unit naming it: build scripts, static includes and `#[path]`.
use crate::tree::Inputs;
use crate::under;
use crate::units::{Unit, Units};
use regex::Regex;
use std::path::{Component, Path, PathBuf};

fn blocking_units<'a>(units: &'a Units, package: &str) -> Vec<&'a Unit> {
    units.units.iter().filter(|u| u.gate() && u.package.as_deref() == Some(package)).collect()
}

fn declared_by_unit(unit: &Unit, target: &str) -> bool {
    unit.paths.iter().any(|p| p == "." || under(target, p))
}

/// Rust inputs outside a package that no unit of the package declares:
/// static includes, `#[path]` modules and build scripts.
pub(crate) fn undeclared(
    units: &Units,
    inputs: &Inputs,
    cache: Option<&Path>,
) -> Result<Vec<(String, usize, String)>, String> {
    let include = Regex::new(
        r##"(?:include(?:_str|_bytes)?!\s*\(\s*(?:r#*)?"([^"]+)"|#\s*\[\s*path\s*=\s*"([^"]+)"\s*\]|include(?:_str|_bytes)?!\s*\(\s*concat!\s*\(\s*env!\s*\(\s*"CARGO_MANIFEST_DIR"\s*\)\s*,\s*"([^"]*)"\s*\))"##,
    )
    .unwrap();
    let mut findings = Vec::new();
    for (name, package) in &units.packages {
        let build_script =
            package.targets.iter().any(|t| t.kind.iter().any(|k| k == "custom-build"));
        if !package.member || !build_script {
            continue;
        }
        let script = package
            .targets
            .iter()
            .find(|t| t.kind.iter().any(|k| k == "custom-build"))
            .map_or(format!("{}/build.rs", package.directory), |t| t.src_path.clone());
        let blocking = blocking_units(units, name);
        if blocking.is_empty() {
            let declared = units.inputs.get(name);
            if declared.is_none_or(|d| !d.iter().any(|p| p == "." || !under(p, &package.directory)))
            {
                findings.push((script, 1, format!(
                    "the build script's inputs are undeclared; add paths (its outside inputs, or [\".\"]) to a unit with package = {name:?}"
                )));
            }
        } else {
            let missing: Vec<_> = blocking
                .iter()
                .filter(|u| !u.paths.iter().any(|p| p == "." || !under(p, &package.directory)))
                .map(|u| u.id.as_str())
                .collect();
            if !missing.is_empty() {
                findings.push((script, 1, format!(
                    "the build script's inputs are undeclared for blocking unit(s) {}; add paths (its outside inputs, or [\".\"]) to each blocking unit with package = {name:?}",
                    missing.join(", ")
                )));
            }
        }
    }
    // These are exactly the configuration values the per-file include check reads.
    let owners: Vec<_> =
        units.packages.iter().map(|(name, p)| (name, &p.directory, p.member)).collect();
    let blocking_paths: Vec<_> = units
        .units
        .iter()
        .filter(|u| u.gate())
        .filter_map(|u| u.package.as_deref().map(|pkg| (pkg, &u.id, &u.paths)))
        .collect();
    let context = format!("{:?}{blocking_paths:?}{owners:?}", units.inputs);
    let scope =
        crate::tree::digest([context.as_bytes(), env!("EXACT_LOOP_IMPLEMENTATION").as_bytes()]);
    let path = cache.map(|c| c.join("declarations").join(format!("{scope}.json")));
    let mut saved: std::collections::BTreeMap<String, Vec<(String, usize, String)>> =
        path.as_ref().map(|p| crate::read_json(p)).transpose()?.flatten().unwrap_or_default();
    crate::tree::prefetch(
        inputs
            .iter()
            .filter(|(f, i)| f.ends_with(".rs") && !saved.contains_key(&i.fingerprint))
            .map(|(_, i)| i),
    )?;
    let mut changed = false;
    for (file, input) in inputs.iter().filter(|(f, _)| f.ends_with(".rs")) {
        if !saved.contains_key(&input.fingerprint) {
            saved.insert(input.fingerprint.clone(), inspect(units, file, input, &include)?);
            changed = true;
        }
        findings.extend(saved[&input.fingerprint].clone());
    }
    if changed {
        if let Some(path) = path {
            std::fs::create_dir_all(path.parent().unwrap()).map_err(|e| e.to_string())?;
            crate::write_json(&path, &saved)?;
        }
    }
    Ok(findings)
}

fn inspect(
    units: &Units,
    file: &str,
    input: &crate::tree::Input,
    include: &Regex,
) -> Result<Vec<(String, usize, String)>, String> {
    let mut findings = Vec::new();
    let Some(package) = units.owner(file) else {
        return Ok(findings);
    };
    if !units.packages[package].member || input.link.is_some() {
        return Ok(findings);
    }
    input.visit();
    let text = String::from_utf8_lossy(input.bytes()?);
    if !text.contains("include") && !text.contains("path") {
        return Ok(findings);
    }
    let blocking = blocking_units(units, package);
    for capture in include.captures_iter(&text) {
        let number =
            text[..capture.get(0).unwrap().start()].bytes().filter(|b| *b == b'\n').count();
        let target = match (capture.get(1).or(capture.get(2)), capture.get(3)) {
            (Some(relative), _) => Path::new(file).parent().unwrap().join(relative.as_str()),
            (None, Some(suffix)) => Path::new(&units.packages[package].directory)
                .join(suffix.as_str().trim_start_matches('/')),
            _ => continue,
        };
        let Some(target) = normalize(&target) else {
            findings.push((
                file.to_string(),
                number + 1,
                "a Rust input escapes the repository; move it into the tree".into(),
            ));
            continue;
        };
        let inside = units.owner(&target) == Some(package);
        if inside {
            continue;
        }
        if blocking.is_empty() {
            let declared = units
                .inputs
                .get(package)
                .is_some_and(|d| d.iter().any(|p| p == "." || under(&target, p)));
            if !declared {
                findings.push((file.to_string(), number + 1, format!(
                    "{target} is outside package {package}; add it to the paths of a unit with package = {package:?}"
                )));
            }
        } else {
            let missing: Vec<_> = blocking
                .iter()
                .filter(|u| !declared_by_unit(u, &target))
                .map(|u| u.id.as_str())
                .collect();
            if !missing.is_empty() {
                findings.push((file.to_string(), number + 1, format!(
                    "{target} is outside package {package} and missing from blocking unit(s) {}; add it to their paths",
                    missing.join(", ")
                )));
            }
        }
    }
    Ok(findings)
}

fn normalize(path: &Path) -> Option<String> {
    let mut normalized = PathBuf::new();
    for part in path.components() {
        match part {
            Component::Normal(p) => normalized.push(p),
            Component::CurDir => {}
            Component::ParentDir if normalized.pop() => {}
            _ => return None,
        }
    }
    Some(normalized.to_string_lossy().into_owned())
}
