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

/// One file of a listing: its path below the root, its size and the
/// SHA-256 of its bytes.
pub type Entry = (String, u64, String);

/// Every file below `test/` and `harness/` with its size and content digest,
/// sorted by path.
fn listing(root: &Path) -> Result<Vec<Entry>, String> {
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
                let bytes =
                    std::fs::read(entry.path()).map_err(|e| format!("{rel}: {e}"))?;
                out.push((rel, meta.len(), hex(&Sha256::digest(&bytes))));
            }
        }
    }
    out.sort();
    Ok(out)
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// The digest of a listing: SHA-256 over `path\tsize\tsha256\n` lines.
pub fn digest(listing: &[Entry]) -> String {
    let mut h = Sha256::new();
    for (path, size, content) in listing {
        h.update(format!("{path}\t{size}\t{content}\n"));
    }
    hex(&h.finalize())
}

/// The file count and digest of the tree below `root`, as a manifest
/// records them.
pub fn fingerprint(root: &Path) -> Result<(usize, String), String> {
    let list = listing(root)?;
    Ok((list.len(), digest(&list)))
}

/// The git directory of a checkout: `.git` itself, or the directory a
/// `.git` file names (`gitdir: <path>`, as a linked worktree has). `None`
/// when the directory carries no git metadata.
fn git_dir(root: &Path) -> Result<Option<PathBuf>, String> {
    let dot = root.join(".git");
    let Ok(meta) = std::fs::metadata(&dot) else {
        return Ok(None);
    };
    if meta.is_dir() {
        return Ok(Some(dot));
    }
    let text = std::fs::read_to_string(&dot).map_err(|e| format!("{}: {e}", dot.display()))?;
    let named = text
        .trim()
        .strip_prefix("gitdir:")
        .ok_or_else(|| format!("{} names no gitdir", dot.display()))?;
    Ok(Some(root.join(named.trim())))
}

/// The commit a checkout with git metadata is at; an error when its HEAD
/// cannot be resolved to a commit.
fn head(root: &Path) -> Result<Option<String>, String> {
    let Some(git) = git_dir(root)? else {
        return Ok(None);
    };
    let unresolved = |why: &str| format!("the checkout's HEAD ({}) {why}", git.display());
    let head = std::fs::read_to_string(git.join("HEAD")).map_err(|e| unresolved(&e.to_string()))?;
    let head = head.trim();
    let Some(name) = head.strip_prefix("ref: ") else {
        return Ok(Some(head.to_string()));
    };
    // A linked worktree keeps its refs in the common directory it names.
    let common = std::fs::read_to_string(git.join("commondir"))
        .map(|c| git.join(c.trim()))
        .unwrap_or_else(|_| git.clone());
    for dir in [&git, &common] {
        if let Ok(id) = std::fs::read_to_string(dir.join(name)) {
            return Ok(Some(id.trim().to_string()));
        }
    }
    let packed = std::fs::read_to_string(common.join("packed-refs")).unwrap_or_default();
    packed
        .lines()
        .find_map(|l| l.strip_suffix(name)?.strip_suffix(' ').map(str::to_string))
        .map(Some)
        .ok_or_else(|| unresolved(&format!("names {name}, which resolves to no commit")))
}

/// Check the checkout against the manifest and answer its selected tests.
pub fn verify(root: &Path) -> Result<Vec<String>, String> {
    verify_against(root, &manifest())
}

/// Check the tree below `root` against `m`: the commit, when the tree has
/// git metadata (a `.git` directory or file), must resolve and be `m`'s; the
/// file count and the digest of every path, size and content must be `m`'s.
pub fn verify_against(root: &Path, m: &Manifest) -> Result<Vec<String>, String> {
    let fix = format!(
        "the directory {} does not hold test262 at commit {}; check that commit out there (js/test262/README.md)",
        root.display(),
        m.commit
    );
    if let Some(id) = head(root).map_err(|e| format!("{e}: {fix}"))? {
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
        .map(|(p, ..)| p)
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
/// it includes each have at most 1,500 lines and no [`flagged`] line.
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

/// Engines other than the ones this repository runs, by name.
const ENGINES: [&str; 6] = [
    "V8",
    "SpiderMonkey",
    "JavaScriptCore",
    "JSC",
    "Chakra",
    "ChakraCore",
];

/// A line the repository's public-text rules keep out of a checked-in file:
/// a pull-request, issue or bug-tracker link; a code-hosting link to an
/// account other than the suite's own (`github.com/tc39/`), which names a
/// person; another engine named outside a copyright line; or a dotted
/// number in a private address range.
pub fn flagged(line: &str) -> bool {
    const TRACKERS: [&str; 6] = [
        "/pull/",
        "/issues/",
        "bugzilla",
        "show_bug",
        "crbug.com",
        "atlassian.net/browse",
    ];
    if TRACKERS.iter().any(|t| line.contains(t)) {
        return true;
    }
    if line
        .match_indices("github.com/")
        .any(|(i, m)| !line[i + m.len()..].starts_with("tc39/"))
    {
        return true;
    }
    // A copyright line stays as its authors wrote it.
    let copyright = line.trim_start().trim_start_matches(['/', '*', ' ']).starts_with("Copyright");
    if !copyright
        && line
            .split(|c: char| !c.is_ascii_alphanumeric())
            .any(|w| ENGINES.contains(&w))
    {
        return true;
    }
    line.split(|c: char| !c.is_ascii_digit() && c != '.')
        .any(|token| {
            let parts: Vec<u32> = token.split('.').map_while(|p| p.parse().ok()).collect();
            parts.len() >= 4
                && matches!(parts[..2], [10, _] | [127, _] | [192, 168] | [172, 16..=31])
        })
}

/// The path below the suite root a relative module specifier names from
/// the test at `test_path`: `./` and `../` segments resolved, never above
/// the root. A bare specifier names no file.
pub fn resolve(test_path: &str, specifier: &str) -> Option<String> {
    if !specifier.starts_with("./") && !specifier.starts_with("../") {
        return None;
    }
    let mut parts: Vec<&str> = test_path.split('/').collect();
    parts.pop();
    for seg in specifier.split('/') {
        match seg {
            "." | "" => {}
            ".." => {
                parts.pop()?;
            }
            s => parts.push(s),
        }
    }
    Some(parts.join("/"))
}

/// A directory laid out as the suite is: `harness/` and `test/`.
pub struct Dir(pub PathBuf);

impl Files for Dir {
    fn harness(&self, name: &str) -> Result<String, String> {
        std::fs::read_to_string(self.0.join("harness").join(name)).map_err(|e| e.to_string())
    }
    fn fixture(&self, test_path: &str, specifier: &str) -> Option<String> {
        std::fs::read_to_string(self.0.join(resolve(test_path, specifier)?)).ok()
    }
}

/// Every file in the selected list below `root`'s `test/`, sorted.
pub fn tests_in(root: &Path) -> Result<Vec<String>, String> {
    let list = listing(root)?;
    Ok(list
        .into_iter()
        .map(|(p, ..)| p)
        .filter(|p| selected(p))
        .collect())
}
