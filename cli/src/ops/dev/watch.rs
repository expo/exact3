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
pub struct Snapshot {
    files: BTreeMap<PathBuf, Stamp>,
    mac_imports: Option<BTreeMap<PathBuf, Option<Stamp>>>,
}

impl Snapshot {
    pub fn capture(app: &Path) -> Self {
        let mut entries = BTreeMap::new();
        walk(app, app, &mut entries);
        Self {
            files: entries,
            mac_imports: None,
        }
    }

    pub fn watch_macos(&mut self, app: &Path) {
        self.mac_imports = Some(
            exact_macos::calls::watch_inputs(app)
                .into_iter()
                .map(|path| {
                    let stamp = probe(&path);
                    (path, stamp)
                })
                .collect(),
        );
    }

    pub fn rebuild(&mut self, app: &Path, mut manual: bool, mut build: impl FnMut()) {
        loop {
            let mut next = Self::capture(app);
            if !manual
                && next.files == self.files
                && self
                    .mac_imports
                    .as_ref()
                    .is_none_or(|inputs| inputs.iter().all(|(path, stamp)| probe(path) == *stamp))
            {
                return;
            }
            // Resolve only when rebuilding. A quiet poll reads metadata for known paths.
            if self.mac_imports.is_some() {
                next.watch_macos(app);
            }
            *self = next;
            manual = false;
            build();
        }
    }
}

fn stamp(meta: &fs::Metadata) -> Stamp {
    #[cfg(unix)]
    let id = std::os::unix::fs::MetadataExt::ino(meta);
    #[cfg(not(unix))]
    let id = 0;
    if meta.is_dir() {
        // Only existence and replacement matter. Sibling dependencies change mtime.
        (0, None, id)
    } else {
        (meta.len(), meta.modified().ok(), id)
    }
}

fn probe(path: &Path) -> Option<Stamp> {
    fs::metadata(path).ok().as_ref().map(stamp)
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
            entries.insert(rel, stamp(&meta));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn seeded_macos_dev_watch_tracks_only_reachable_package_inputs() {
        let root = tempfile::tempdir().unwrap();
        let app = root.path().join("apps/notes");
        let modules = root.path().join("node_modules");
        let package = modules.join("@shared/notes");
        fs::create_dir_all(&app).unwrap();
        fs::create_dir_all(&package).unwrap();
        fs::write(app.join("app.ts"), "export { answer } from './helper';").unwrap();
        let helper = app.join("helper.ts");
        fs::write(&helper, "export { answer } from '@shared/notes';").unwrap();
        let manifest = package.join("package.json");
        fs::write(&manifest, r#"{"main":"index.ts"}"#).unwrap();
        let entry = package.join("index.ts");
        fs::write(&entry, "export { answer } from './value';").unwrap();
        let value = package.join("value.ts");
        fs::write(&value, "export const answer = 1;").unwrap();
        let mut inputs = Snapshot::capture(&app);
        inputs.watch_macos(&app);
        fs::write(package.join("unused.ts"), "unreachable").unwrap();
        fs::create_dir_all(modules.join("unrelated")).unwrap();
        fs::create_dir_all(app.join("node_modules/@shared/unrelated")).unwrap();
        inputs.rebuild(&app, false, || {
            panic!("unrelated dependency triggered a reload")
        });

        let mut builds = 0;
        fs::write(&value, "export const answer = 100;").unwrap();
        inputs.rebuild(&app, false, || builds += 1);
        assert_eq!(builds, 1);
        fs::write(&manifest, r#"{"main":"next.ts"}"#).unwrap();
        inputs.rebuild(&app, false, || builds += 1);
        assert_eq!(builds, 2);
        fs::write(&value, "retired").unwrap();
        inputs.rebuild(&app, false, || panic!("retired transitive dependency"));
        let next = package.join("next.ts");
        fs::write(&next, "export const answer = 2;").unwrap();
        inputs.rebuild(&app, false, || {
            builds += 1;
            if builds == 3 {
                fs::write(&next, "export const answer = 30;").unwrap();
            }
        });
        assert_eq!(builds, 4);
        fs::remove_file(&next).unwrap();
        inputs.rebuild(&app, false, || builds += 1);
        assert_eq!(builds, 5);
        let local = app.join("node_modules/@shared/notes");
        fs::create_dir_all(&local).unwrap();
        fs::write(local.join("index.ts"), "export const answer = 6;").unwrap();
        inputs.rebuild(&app, false, || builds += 1);
        assert_eq!(builds, 6);
        fs::write(&next, "export const answer = 60;").unwrap();
        inputs.rebuild(&app, false, || panic!("shadowed hoisted dependency"));
        fs::remove_dir_all(&local).unwrap();
        inputs.rebuild(&app, false, || builds += 1);
        assert_eq!(builds, 7);
        fs::write(&helper, "export const answer = 4;").unwrap();
        inputs.rebuild(&app, false, || builds += 1);
        fs::write(&next, "export const answer = 500;").unwrap();
        inputs.rebuild(&app, false, || panic!("dependency is no longer imported"));
    }
}
