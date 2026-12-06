//! Resolve literal manifest arguments against Cargo and the tracked tree.
use super::parse;
use crate::{process, units::Unit};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Component, Path, PathBuf};
use std::time::Instant;

#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Workspaces {
    pub check: Option<PathBuf>,
    pub shell_prepare: Option<PathBuf>,
    pub mismatched: bool,
}

/// A checkout-relative `Cargo.toml` path, folding `.` and `..` without escaping the checkout.
pub(crate) fn relative_manifest(text: &str) -> Option<PathBuf> {
    let mut relative = PathBuf::new();
    for component in Path::new(text).components() {
        match component {
            Component::Normal(name) => relative.push(name),
            Component::CurDir => {}
            Component::ParentDir if relative.pop() => {}
            _ => return None,
        }
    }
    (relative.file_name()? == "Cargo.toml").then_some(relative)
}

fn tracked_path(root: &Path, tracked: &BTreeSet<&str>, text: &str) -> Option<PathBuf> {
    let relative = relative_manifest(text)?;
    tracked.contains(relative.to_str()?).then(|| root.join(relative))
}

fn resolve(
    root: &Path,
    tracked: &BTreeSet<&str>,
    manifest: &str,
    deadline: Option<Instant>,
    environment: Option<&process::BlockingEnvironment>,
) -> Result<Option<PathBuf>, String> {
    let Some(expected) = tracked_path(root, tracked, manifest) else { return Ok(None) };
    let canonical = root.join(manifest).canonicalize();
    if canonical.as_ref().is_ok_and(|path| path != &expected || !path.is_file()) {
        return Ok(None);
    }
    let text = process::capture_blocking(
        root,
        &["cargo", "locate-project", "--workspace", "--manifest-path", manifest],
        deadline,
        environment,
    )?;
    canonical.map_err(|error| format!("resolve tracked manifest {manifest}: {error}"))?;
    let project: serde_json::Value =
        serde_json::from_str(&text).map_err(|error| error.to_string())?;
    let workspace =
        project["root"].as_str().ok_or("cargo locate-project returned no workspace root")?;
    let reported = Path::new(workspace);
    Ok(reported
        .strip_prefix(root)
        .ok()
        .and_then(|path| tracked_path(root, tracked, path.to_str()?))
        .filter(|path| {
            reported.canonicalize().is_ok_and(|canonical| canonical == *path && canonical.is_file())
        })
        .and_then(|path| path.parent()?.strip_prefix(root).ok().map(Path::to_path_buf)))
}

pub(crate) fn identify(
    root: &Path,
    units: &mut [Unit],
    deadline: Option<Instant>,
    environment: Option<&process::BlockingEnvironment>,
) -> Result<(), String> {
    let candidates: Vec<_> = units
        .iter()
        .map(|unit| {
            let check = parse(&unit.check)
                .filter(|cargo| cargo.manifest.is_none() || cargo.workspace_test());
            let prepare = unit
                .prepare
                .as_deref()
                .or(unit.build_prepare.as_deref())
                .or(unit.tool_build.as_deref());
            (check, prepare.and_then(parse))
        })
        .collect();
    let names: BTreeSet<_> = candidates
        .iter()
        .flat_map(|(check, prepare)| check.iter().chain(prepare))
        .filter_map(|cargo| cargo.manifest.as_deref())
        .collect();
    if names.is_empty() {
        return Ok(());
    }
    let listing = process::capture(
        root,
        &["git", "ls-files", "--cached", "-z", "--", ":(glob)**/Cargo.toml"],
        &[],
        deadline,
    )?;
    let tracked = listing.split_terminator('\0').collect();
    let mut projects = BTreeMap::new();
    for name in names {
        projects.insert(name, resolve(root, &tracked, name, deadline, environment)?);
    }
    let workspace = |cargo: &super::Cargo| match cargo.manifest.as_deref() {
        Some(manifest) => projects[manifest].as_deref(),
        None => Some(Path::new("")),
    };
    for (unit, (check, prepare)) in units.iter_mut().zip(&candidates) {
        let check_root = check.as_ref().and_then(workspace);
        let prepare_root = prepare.as_ref().and_then(workspace);
        let alternate_check = check_root.filter(|path| !path.as_os_str().is_empty());
        let has_prepare =
            unit.prepare.is_some() || unit.build_prepare.is_some() || unit.tool_build.is_some();
        unit.workspaces.mismatched = if alternate_check.is_some() {
            has_prepare && prepare_root != check_root
        } else {
            check_root == Some(Path::new(""))
                && prepare.as_ref().is_some_and(|cargo| cargo.manifest.is_some())
                && prepare_root != check_root
        };
        if !unit.workspaces.mismatched {
            unit.workspaces.check = alternate_check.map(Path::to_path_buf);
            if unit.prepare.is_some()
                && unit.builds.is_none()
                && unit.exclusive.is_empty()
                && prepare.as_ref().is_some_and(|cargo| cargo.words[1] == "build")
            {
                unit.workspaces.shell_prepare =
                    prepare_root.filter(|path| !path.as_os_str().is_empty()).map(Path::to_path_buf);
            }
        }
    }
    Ok(())
}

pub(crate) fn directory(workspace: &Path) -> String {
    let path = workspace.to_str().expect("tracked workspace path is UTF-8");
    crate::tree::digest([b"workspace".as_slice(), path.as_bytes()])
}
