use crate::resolve::{read_under, Resolved};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// Declaration bytes already opened during this source resolution.
#[derive(Default)]
pub(crate) struct DeclarationFiles {
    texts: BTreeMap<PathBuf, Arc<str>>,
    pub(crate) boundary: Option<PathBuf>,
    #[cfg(test)]
    pub(crate) opens: usize,
}

impl DeclarationFiles {
    pub(crate) fn read(&mut self, resolved: &Resolved, app: &Path) -> std::io::Result<Arc<str>> {
        self.capture(&resolved.key, || resolved.read(app))
    }

    pub(crate) fn read_at(&mut self, root: &Path, path: &Path) -> std::io::Result<Arc<str>> {
        let key = path.canonicalize()?;
        if !key.starts_with(root) {
            return Err(exact_filesystem::refuse(
                "keep the declaration inside its authorized root",
            ));
        }
        self.capture(&key, || read_under(root, &key))
    }

    fn capture(
        &mut self,
        key: &Path,
        read: impl FnOnce() -> std::io::Result<String>,
    ) -> std::io::Result<Arc<str>> {
        if let Some(text) = self.texts.get(key) {
            return Ok(text.clone());
        }
        #[cfg(test)]
        {
            self.opens += 1;
        }
        let text: Arc<str> = read()?.into();
        self.texts.insert(key.to_owned(), text.clone());
        Ok(text)
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use crate::resolve::{resolve, Origin};
    use std::{fs, os::unix::fs::symlink};

    #[test]
    fn import_reads_require_real_parents_and_keep_captured_declarations() {
        let fixture =
            std::env::temp_dir().join(format!("exact-import-parents-{}", std::process::id()));
        fs::create_dir(&fixture).unwrap();
        let result = std::panic::catch_unwind(|| {
            let root = fixture.canonicalize().unwrap();
            let package = root.join("node_modules/fixture-imports");
            let original = package.join("original");
            fs::create_dir_all(&original).unwrap();
            fs::write(
                package.join("package.json"),
                r#"{"exports":"./original/exact.json"}"#,
            )
            .unwrap();
            fs::write(original.join("ui.contract"), "original component").unwrap();
            fs::write(original.join("exact.json"), "original declaration").unwrap();
            let declaration = resolve(
                "fixture-imports",
                &root,
                &Origin::App,
                &root,
                &mut Vec::new(),
            )
            .unwrap();
            let contract = resolve(
                "./original/ui.contract",
                &package,
                &declaration.origin,
                &root,
                &mut Vec::new(),
            )
            .unwrap();
            let mut captured = DeclarationFiles::default();
            assert_eq!(contract.read(&root).unwrap(), "original component");
            assert_eq!(
                &*captured.read(&declaration, &root).unwrap(),
                "original declaration"
            );
            fs::rename(&original, package.join("moved")).unwrap();
            symlink("moved", original).unwrap();
            assert!(contract
                .read(&root)
                .unwrap_err()
                .to_string()
                .contains("cannot be symlinks"));
            assert!(DeclarationFiles::default()
                .read(&declaration, &root)
                .unwrap_err()
                .to_string()
                .contains("cannot be symlinks"));
            assert_eq!(
                &*captured.read(&declaration, &root).unwrap(),
                "original declaration"
            );
        });
        fs::remove_dir_all(fixture).unwrap();
        if let Err(error) = result {
            std::panic::resume_unwind(error);
        }
    }
}
