//! App input closure fingerprinting for `exact dev` (LLP 1199 D4).
//! Walks the app directory skipping build artifacts, tracking file metadata and optional
//! top-level files so edits, additions, and deletions all trigger a rebuild.

use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
    time::UNIX_EPOCH,
};

const SKIP_DIRS: &[&str] = &[".exact", ".git", "target", "node_modules"];
const OPTIONAL_ROOTS: &[&str] = &["app.contract", "app.forma", "app.json", "app.ts"];

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Snapshot {
    entries: BTreeMap<PathBuf, Option<(u64, u128)>>,
}

impl Snapshot {
    pub fn capture(app: &Path) -> Self {
        let mut entries = BTreeMap::new();
        for name in OPTIONAL_ROOTS {
            entries.insert(PathBuf::from(name), None);
        }
        walk(app, app, &mut entries);
        Self { entries }
    }

    pub fn rebuild(&mut self, app: &Path, mut manual: bool, mut build: impl FnMut()) {
        loop {
            let next = Self::capture(app);
            if !manual && next == *self {
                return;
            }
            *self = next;
            manual = false;
            build();
        }
    }
}

fn walk(root: &Path, dir: &Path, entries: &mut BTreeMap<PathBuf, Option<(u64, u128)>>) {
    let Ok(read) = fs::read_dir(dir) else { return };
    for entry in read.flatten() {
        let path = entry.path();
        let Some(name) = path.file_name().and_then(|s| s.to_str()) else {
            continue;
        };
        if SKIP_DIRS.contains(&name) || name.starts_with('.') {
            continue;
        }
        let Ok(meta) = fs::symlink_metadata(&path) else {
            continue;
        };
        if meta.file_type().is_symlink() {
            continue;
        }
        if meta.is_dir() {
            walk(root, &path, entries);
        } else if meta.is_file() {
            let rel = path.strip_prefix(root).unwrap_or(&path).to_path_buf();
            let modified = meta
                .modified()
                .ok()
                .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                .map(|d| d.as_nanos())
                .unwrap_or(0);
            entries.insert(rel, Some((meta.len(), modified)));
        }
    }
}
