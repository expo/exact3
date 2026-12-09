use crate::CompileError;
use exact_filesystem::Directory;
use std::io;
use std::path::{Path, PathBuf};

pub(crate) struct EntrySource {
    pub(crate) key: PathBuf,
    pub(crate) text: String,
}

pub(crate) fn read_entry_source(root: &Path, path: &Path) -> Result<EntrySource, CompileError> {
    resolve_entry(root, path)?.read()
}

struct ValidatedEntry<'a> {
    directory: Directory,
    root: &'a Path,
    path: &'a Path,
    key: PathBuf,
}

impl ValidatedEntry<'_> {
    fn read(self) -> Result<EntrySource, CompileError> {
        let Self {
            directory,
            root,
            path,
            key,
        } = self;
        let relative = key
            .strip_prefix(root)
            .expect("entry checked inside its root");
        let text = match held_contract_text(&key).or_else(|| held_contract_text(path)) {
            Some(text) => text,
            None => if crate::workspace_policy::active_root().is_some() {
                crate::workspace_policy::read_bounded_under(root, &key, false)
            } else {
                read_relative(directory, relative)
            }
            .map_err(|error| entry_error(path, "contract-use-unreadable", error.to_string()))?,
        };
        Ok(EntrySource { key, text })
    }
}

fn resolve_entry<'a>(root: &'a Path, path: &'a Path) -> Result<ValidatedEntry<'a>, CompileError> {
    let unreadable =
        |error: io::Error| entry_error(path, "contract-use-unreadable", error.to_string());
    let directory = Directory::root(utf8(root).map_err(unreadable)?, false).map_err(unreadable)?;
    let resolved = path.canonicalize();
    // An unsaved buffer can introduce a file. Its canonical parent still
    // has to be in the source directory.
    let key = resolved
        .or_else(|error| {
            if error.kind() != io::ErrorKind::NotFound {
                return Err(error);
            }
            let parent = crate::entry_parent(path).map_err(|_| error)?;
            Ok(parent.join(path.file_name().unwrap_or_default()))
        })
        .map_err(unreadable)?;
    if !key.starts_with(root) {
        return Err(entry_error(
            path,
            "contract-use-path",
            format!(
                "{} leaves the app directory; move the entry inside the app",
                path.display()
            ),
        ));
    }
    Ok(ValidatedEntry {
        directory,
        root,
        path,
        key,
    })
}

fn entry_error(path: &Path, id: &str, message: String) -> CompileError {
    let mut error = super::name_error(id, message, Default::default());
    error.file = Some(path.into());
    error
}

pub(super) fn held_contract_text(key: &Path) -> Option<String> {
    super::CONTRACT_TEXT.with(|t| {
        t.borrow()
            .iter()
            .find(|(p, _)| p == key)
            .map(|(_, s)| s.clone())
    })
}

fn utf8(path: &Path) -> io::Result<&str> {
    path.to_str()
        .ok_or_else(|| exact_filesystem::refuse("entry path must be UTF-8"))
}

pub(crate) fn read_relative(mut directory: Directory, relative: &Path) -> io::Result<String> {
    let mut parts = relative.components().peekable();
    while let Some(part) = parts.next() {
        let std::path::Component::Normal(part) = part else {
            return Err(exact_filesystem::refuse(
                "source path must be relative to its root",
            ));
        };
        let leaf = utf8(Path::new(part))?;
        if parts.peek().is_none() {
            return String::from_utf8(directory.read(leaf)?)
                .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error));
        }
        directory = directory.child(leaf, false)?;
    }
    Err(exact_filesystem::refuse("entry must name a regular file"))
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::fs;
    use std::os::unix::fs::symlink;

    #[test]
    fn a_validated_entry_cannot_be_redirected_before_its_read() {
        let fixture = std::env::temp_dir().join(format!("entry-capture-{}", std::process::id()));
        fs::create_dir(&fixture).unwrap();
        let result = std::panic::catch_unwind(|| {
            let fixture = fixture.canonicalize().unwrap();
            let app = fixture.join("app");
            let outside = fixture.join("outside");
            fs::create_dir_all(app.join("ui")).unwrap();
            fs::create_dir(&outside).unwrap();
            fs::write(app.join("ui/main.contract"), "inside").unwrap();
            fs::write(outside.join("main.contract"), "outside").unwrap();
            let alias = app.join("app.contract");
            symlink("ui/main.contract", &alias).unwrap();
            let captured = read_entry_source(&app, &alias).unwrap();
            assert_eq!(captured.text, "inside");
            assert_eq!(captured.key, app.join("ui/main.contract"));
            let before_alias_swap = resolve_entry(&app, &alias).unwrap();
            let before_parent_swap = resolve_entry(&app, &alias).unwrap();

            fs::remove_file(&alias).unwrap();
            symlink(outside.join("main.contract"), &alias).unwrap();
            assert_eq!(before_alias_swap.read().unwrap().text, "inside");
            assert_eq!(
                read_entry_source(&app, &alias).err().unwrap().id,
                "contract-use-path"
            );

            fs::rename(app.join("ui"), app.join("previous")).unwrap();
            symlink(outside, app.join("ui")).unwrap();
            let error = before_parent_swap.read().err().unwrap();
            assert!(error.to_string().contains("cannot be symlinks"), "{error}");
        });
        fs::remove_dir_all(fixture).unwrap();
        if let Err(error) = result {
            std::panic::resume_unwind(error);
        }
    }
}
