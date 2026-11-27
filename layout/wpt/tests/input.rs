use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fs,
    path::{Component, Path, PathBuf},
    process::Command,
};

pub const PIN: &str = include_str!("../manifest.txt");
pub type Files = BTreeMap<String, Vec<u8>>;

pub fn digest(hash: Sha256) -> String {
    format!("{:x}", hash.finalize())
}

pub fn digest_file(hash: &mut Sha256, path: &str, bytes: &[u8]) {
    hash.update(path.as_bytes());
    hash.update([0]);
    hash.update((bytes.len() as u64).to_be_bytes());
    hash.update(bytes);
}

fn collect(root: &Path, path: &Path, files: &mut Files) -> Result<(), String> {
    let mut pending = vec![path.to_path_buf()];
    while let Some(path) = pending.pop() {
        let metadata =
            fs::symlink_metadata(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        if metadata.is_dir() {
            for entry in fs::read_dir(&path).map_err(|e| format!("{}: {e}", path.display()))? {
                pending.push(entry.map_err(|e| e.to_string())?.path());
            }
        } else if metadata.is_file() {
            let path_name = path
                .strip_prefix(root)
                .unwrap()
                .to_str()
                .ok_or("non-UTF-8 path in pinned input")?;
            let bytes = fs::read(&path).map_err(|e| format!("{path_name}: {e}"))?;
            if files.insert(path_name.to_owned(), bytes).is_some() {
                return Err(format!("duplicate path {path_name} in manifest"));
            }
        } else {
            return Err(format!(
                "{} is not a regular file or directory",
                path.display()
            ));
        }
    }
    Ok(())
}

fn checkout_path(dir: &Path) -> PathBuf {
    let crate_dir = Path::new(env!("CARGO_MANIFEST_DIR"));
    crate_dir.parent().and_then(Path::parent).unwrap().join(dir)
}

#[test]
fn seeded_relative_checkout_uses_workspace() {
    let relative = "test-input/wpt";
    let from_workspace = std::env::current_dir()
        .unwrap()
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .join(relative);
    assert_eq!(checkout_path(Path::new(relative)), from_workspace);
    assert_eq!(checkout_path(&from_workspace), from_workspace);
}

pub fn load() -> Result<Files, String> {
    let mut manifest = PIN.lines();
    let commit = manifest.next().unwrap();
    let expected = manifest.next().unwrap();
    let fix = |reason| {
        format!("{reason}. Restore WPT at {commit} (see layout/wpt/README.md) and set EXACT_WPT_DIR to that checkout.")
    };
    let dir =
        std::env::var_os("EXACT_WPT_DIR").ok_or_else(|| fix("EXACT_WPT_DIR is unset".into()))?;
    let root = fs::canonicalize(checkout_path(Path::new(&dir))).map_err(|e| fix(e.to_string()))?;
    let actual = Command::new("git")
        .arg("-C")
        .arg(&root)
        .args(["rev-parse", "--verify", "HEAD^{commit}"])
        .output()
        .map_err(|e| fix(e.to_string()))?;
    if !actual.status.success() || actual.stdout.strip_suffix(b"\n") != Some(commit.as_bytes()) {
        return Err(fix(format!(
            "{} does not have the pinned Git HEAD",
            root.display()
        )));
    }
    let mut files = Files::new();
    for path in manifest {
        collect(&root, &root.join(path), &mut files).map_err(&fix)?;
    }
    let mut hash = Sha256::new();
    for (path, bytes) in &files {
        digest_file(&mut hash, path, bytes);
    }
    let actual = digest(hash);
    if actual != expected {
        return Err(fix(format!(
            "selected paths and contents hash to {actual}, expected {expected}"
        )));
    }
    Ok(files)
}

// Resolve only URL paths within the verified input. No document can cause I/O.
pub fn related<'a>(files: &'a Files, document: &str, url: &str) -> Option<&'a [u8]> {
    if url.is_empty()
        || url.starts_with("//")
        || !url
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'.' | b'_' | b'-' | b'/'))
    {
        return None;
    }
    let path = match url.strip_prefix('/') {
        Some(absolute) => absolute.into(),
        None => Path::new(document).parent()?.join(url),
    };
    let mut normalized = Vec::new();
    for component in path.components() {
        match component {
            Component::Normal(name) => normalized.push(name.to_str()?),
            Component::ParentDir => {
                normalized.pop()?;
            }
            Component::CurDir => (),
            _ => return None,
        }
    }
    let path = normalized.join("/");
    if has_headers(files, &path) {
        return None;
    }
    files.get(&path).map(Vec::as_slice)
}

pub fn has_headers(files: &Files, path: &str) -> bool {
    const HARNESS_HEADERS: &[u8] =
        b"Content-Type: text/javascript; charset=utf-8\nCache-Control: max-age=3600\n";
    files.get(&format!("{path}.headers")).is_some_and(|bytes| {
        !matches!(
            path,
            "resources/testharness.js" | "resources/testharnessreport.js"
        ) || bytes != HARNESS_HEADERS
    }) || Path::new(path).ancestors().skip(1).any(|dir| {
        dir.join("__dir__.headers")
            .to_str()
            .is_some_and(|name| files.contains_key(name))
    })
}
