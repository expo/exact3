//! App input closure fingerprinting for `exact dev` (LLP 1199 D4).
//! Walks the app directory skipping build artifacts, tracking file metadata and optional
//! top-level files so edits, additions, and deletions all trigger a rebuild.

use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
    time::SystemTime,
};

type Stamp = (u64, Option<SystemTime>, u64);

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Snapshot(BTreeMap<PathBuf, Stamp>);

impl Snapshot {
    pub fn capture(app: &Path) -> Self {
        let mut entries = BTreeMap::new();
        walk(app, app, &mut entries);
        Self(entries)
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

fn walk(root: &Path, dir: &Path, entries: &mut BTreeMap<PathBuf, Stamp>) {
    let Ok(read) = fs::read_dir(dir) else { return };
    for entry in read.flatten() {
        let path = entry.path();
        let Some(name) = path.file_name().and_then(|s| s.to_str()) else {
            continue;
        };
        if matches!(name, "target" | "node_modules") || name.starts_with('.') {
            continue;
        }
        let Ok(meta) = entry.metadata() else {
            continue;
        };
        if meta.is_dir() {
            walk(root, &path, entries);
        } else if meta.is_file() {
            let rel = path.strip_prefix(root).unwrap_or(&path).to_path_buf();
            #[cfg(unix)]
            let id = std::os::unix::fs::MetadataExt::ino(&meta);
            #[cfg(not(unix))]
            let id = 0;
            entries.insert(rel, (meta.len(), meta.modified().ok(), id));
        }
    }
}
