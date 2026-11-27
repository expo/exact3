//! The suite as a pinned external input: a checkout named by
//! [`ENV`], verified against the checked-in manifest before use.
use crate::run::Files;
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};

/// The environment variable naming the checkout.
pub const ENV: &str = "EXACT_TEST262_DIR";
/// The checked-in manifest: the commit and the digest of its file list.
pub const MANIFEST: &str = include_str!("../suite.toml");
/// The checked-in sample is one test in this many, in path order from the
/// first, and every test whose `negative` phase is runtime or resolution.
pub const SAMPLE_EVERY: usize = 128;

pub struct Manifest {
    pub commit: String,
    pub digest: String,
    pub files: usize,
}

pub fn manifest() -> Manifest {
    let field = |key: &str| {
        MANIFEST
            .lines()
            .find_map(|l| {
                l.strip_prefix(key)?
                    .trim_start()
                    .strip_prefix('=')?
                    .trim()
                    .strip_prefix('"')
            })
            .map(|v| v.trim_end_matches('"').to_string())
            .unwrap_or_else(|| panic!("suite.toml lacks {key}"))
    };
    let files = MANIFEST
        .lines()
        .find_map(|l| l.strip_prefix("files =")?.trim().parse().ok())
        .expect("suite.toml lacks files");
    Manifest {
        commit: field("commit"),
        digest: field("digest"),
        files,
    }
}

/// The checkout's directory from [`ENV`], made absolute once.
pub fn root() -> Result<PathBuf, String> {
    let fix = format!(
        "fetch the suite at commit {} and set {ENV} to its directory (see js/test262/README.md)",
        manifest().commit
    );
    let dir = std::env::var_os(ENV).ok_or_else(|| format!("{ENV} is not set: {fix}"))?;
    std::fs::canonicalize(&dir)
        .map_err(|e| format!("{ENV}={}: {e}: {fix}", Path::new(&dir).display()))
}

/// Every file below `test/` and `harness/` with its size, sorted by path.
fn listing(root: &Path) -> Result<Vec<(String, u64)>, String> {
    let mut out = Vec::new();
    let mut stack = vec![root.join("test"), root.join("harness")];
    while let Some(dir) = stack.pop() {
        for entry in std::fs::read_dir(&dir).map_err(|e| format!("{}: {e}", dir.display()))? {
            let entry = entry.map_err(|e| e.to_string())?;
            let meta = entry.metadata().map_err(|e| e.to_string())?;
            if meta.is_dir() {
                stack.push(entry.path());
            } else {
                let rel = entry
                    .path()
                    .strip_prefix(root)
                    .unwrap()
                    .to_string_lossy()
                    .replace('\\', "/");
                out.push((rel, meta.len()));
            }
        }
    }
    out.sort();
    Ok(out)
}

/// The digest of a listing: SHA-256 over `path\tsize\n` lines.
pub fn digest(listing: &[(String, u64)]) -> String {
    let mut h = Sha256::new();
    for (path, size) in listing {
        h.update(format!("{path}\t{size}\n"));
    }
    h.finalize().iter().map(|b| format!("{b:02x}")).collect()
}

/// The commit a git checkout is at, when it carries its metadata.
fn head(root: &Path) -> Option<String> {
    let git = root.join(".git");
    let head = std::fs::read_to_string(git.join("HEAD")).ok()?;
    let head = head.trim();
    let Some(name) = head.strip_prefix("ref: ") else {
        return Some(head.to_string());
    };
    if let Ok(id) = std::fs::read_to_string(git.join(name)) {
        return Some(id.trim().to_string());
    }
    let packed = std::fs::read_to_string(git.join("packed-refs")).ok()?;
    packed
        .lines()
        .find_map(|l| l.strip_suffix(name)?.strip_suffix(' ').map(str::to_string))
}

/// Check the checkout against the manifest and answer its selected tests.
pub fn verify(root: &Path) -> Result<Vec<String>, String> {
    let m = manifest();
    let fix = format!(
        "the directory {} does not hold test262 at commit {}; check that commit out there (js/test262/README.md)",
        root.display(),
        m.commit
    );
    if let Some(id) = head(root) {
        if id != m.commit {
            return Err(format!("checkout is at commit {id}: {fix}"));
        }
    }
    let list = listing(root).map_err(|e| format!("{e}: {fix}"))?;
    let found = digest(&list);
    if list.len() != m.files || found != m.digest {
        return Err(format!(
            "{} files with digest {found}, manifest has {} files with digest {}: {fix}",
            list.len(),
            m.files,
            m.digest
        ));
    }
    Ok(list
        .into_iter()
        .map(|(p, _)| p)
        .filter(|p| selected(p))
        .collect())
}

/// The suite's test files: `.js` below `test/`, not a module fixture, not staging.
pub fn selected(path: &str) -> bool {
    path.starts_with("test/")
        && path.ends_with(".js")
        && !path.contains("_FIXTURE")
        && !path.starts_with("test/staging/")
}

/// The sample rule ([`SAMPLE_EVERY`]) over the selected list below `root`.
/// A drawn test that cannot be checked in under the repository's text
/// rules ([`fits`]) is replaced by the next selected test that can.
pub fn sample(root: &Path, selected: &[String]) -> Vec<String> {
    let (mut out, mut owed) = (Vec::new(), 0);
    for (i, path) in selected.iter().enumerate() {
        let text = std::fs::read_to_string(root.join(path)).unwrap_or_default();
        let meta = crate::meta::parse(&text).unwrap_or_default();
        let late = meta
            .negative
            .is_some_and(|n| n.phase != crate::Phase::Parse);
        if i % SAMPLE_EVERY == 0 || late {
            owed += 1;
        }
        if owed > 0 && fits(root, path, &text, &meta.includes) {
            out.push(path.clone());
            owed -= 1;
        }
    }
    out
}

/// A test fits when it, the module fixtures it names and the harness files
/// it includes each have at most 1,500 lines and no line with a pull-request
/// or issue URL or a dotted number in a private address range.
fn fits(root: &Path, path: &str, text: &str, includes: &[String]) -> bool {
    let ok = |t: &str| t.lines().count() <= 1500 && !t.lines().any(flagged);
    let dir = root.join(path);
    let dir = dir.parent().unwrap();
    let fixtures = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            name.contains("_FIXTURE") && text.contains(&name)
        });
    let read = |p: PathBuf| std::fs::read_to_string(p).unwrap_or_default();
    ok(text)
        && fixtures.into_iter().all(|e| ok(&read(e.path())))
        && includes
            .iter()
            .all(|h| ok(&read(root.join("harness").join(h))))
}

fn flagged(line: &str) -> bool {
    if line.contains("/pull/") || line.contains("/issues/") {
        return true;
    }
    line.split(|c: char| !c.is_ascii_digit() && c != '.')
        .any(|token| {
            let parts: Vec<u32> = token.split('.').map_while(|p| p.parse().ok()).collect();
            parts.len() >= 4
                && matches!(parts[..2], [10, _] | [127, _] | [192, 168] | [172, 16..=31])
        })
}

/// A directory laid out as the suite is: `harness/` and `test/`.
pub struct Dir(pub PathBuf);

impl Files for Dir {
    fn harness(&self, name: &str) -> Result<String, String> {
        std::fs::read_to_string(self.0.join("harness").join(name)).map_err(|e| e.to_string())
    }
    fn fixture(&self, test_path: &str, specifier: &str) -> Option<String> {
        let rel = specifier.strip_prefix("./")?;
        let dir = Path::new(test_path).parent()?;
        std::fs::read_to_string(self.0.join(dir).join(rel)).ok()
    }
}

/// Every file in the selected list below `root`'s `test/`, sorted.
pub fn tests_in(root: &Path) -> Result<Vec<String>, String> {
    let list = listing(root)?;
    Ok(list
        .into_iter()
        .map(|(p, _)| p)
        .filter(|p| selected(p))
        .collect())
}
