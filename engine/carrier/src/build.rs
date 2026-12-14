//! The carrier built from an app's data crate: a generated `main` over [`crate::serve`],
//! compiled against this tree, and kept by the digest of its inputs, so that a second
//! session of an unchanged app starts it without building.
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::process::Command;

/// What every refusal here says to do.
const FIX: &str = "an app's sources are answered by its data crate: a Cargo package at `data/` whose library has one `impl DataSource for <unit struct>`";

/// The carrier of the app at `app`, built from `<app>/data` if no build of these inputs is
/// kept under `<app>/.exact/carrier`. Building is long work: a first build compiles the
/// runner the crate is written against.
pub fn built(app: &Path) -> Result<PathBuf, String> {
    build(app, false)
}

/// Build the worker selected by a plan that declares Canvas 2D surfaces.
pub fn built_drawing(app: &Path) -> Result<PathBuf, String> {
    build(app, true)
}

fn build(app: &Path, drawing: bool) -> Result<PathBuf, String> {
    let (data, package, source) = drawing_module(app)?;
    let toolchain = std::env::current_exe().and_then(std::fs::metadata);
    let toolchain = toolchain.map_err(|e| format!("the session's own executable: {e}"))?;
    let tree = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .map_err(|e| e.to_string())?;
    let cwd = std::env::current_dir().map_err(|e| e.to_string())?;
    let env: BTreeMap<OsString, OsString> = std::env::vars_os().collect();
    let digest = carrier_digest(
        &data,
        &package,
        &source,
        drawing,
        &tree,
        &cwd,
        &env,
        Some((toolchain.len(), toolchain.modified().ok())),
    )?;
    let root = app.join(if drawing {
        ".exact/drawing"
    } else {
        ".exact/carrier"
    });
    let dir = root.join(&digest);
    build_cached(&root, &dir, |dir, target| {
        let write = |name: &str, text: &str| {
            std::fs::write(dir.join(name), text)
                .map_err(|e| format!("{}: {e}", dir.join(name).display()))
        };
        let root_manifest =
            std::fs::read_to_string(tree.join("Cargo.toml")).map_err(|e| e.to_string())?;
        let carrier = tree.join("engine/carrier");
        let (data_path, carrier_path) = (manifest_path(&data)?, manifest_path(&carrier)?);
        write(
            "Cargo.toml",
            &format!(
                "[package]\nname = \"exact-carrier\"\nversion = \"0.0.0\"\nedition = \"2021\"\npublish = false\n\n\
                 [[bin]]\nname = \"exact-carrier\"\npath = \"main.rs\"\n\n\
                 [dependencies]\napp-data = {{ path = \"{data_path}\", package = \"{package}\" }}\n\
                 exact-engine-carrier = {{ path = \"{carrier_path}\" }}\n\n[workspace]\n\n{}",
                patches(&root_manifest, &tree)?
            ),
        )?;
        let serve = if drawing { "serve_drawing" } else { "serve" };
        write(
            "main.rs",
            &format!("fn main() {{\n    exact_engine_carrier::{serve}(app_data::{source});\n}}\n"),
        )?;
        for kept in ["Cargo.lock", "rust-toolchain.toml"] {
            write(
                kept,
                &std::fs::read_to_string(tree.join(kept)).map_err(|e| e.to_string())?,
            )?;
        }
        let mut cargo = Command::new("cargo");
        cargo.args([
            "build",
            "--offline",
            "--quiet",
            "--message-format=json-render-diagnostics",
        ]);
        if drawing {
            cargo.args(["--config", "build.rustflags=['--cfg','exact_canvas_draw']"]);
        }
        let output = cargo
            .arg("--manifest-path")
            .arg(dir.join("Cargo.toml"))
            .arg("--target-dir")
            .arg(target)
            .env_remove("CARGO_TARGET_DIR")
            .env_remove("RUSTUP_TOOLCHAIN")
            .output()
            .map_err(|e| format!("cargo did not run: {e}"))?;
        if !output.status.success() {
            let said = String::from_utf8_lossy(&output.stderr);
            let tail: Vec<&str> = said.lines().rev().take(20).collect();
            let tail: Vec<&str> = tail.into_iter().rev().collect();
            return Err(format!(
                "the data crate did not build:\n{}",
                tail.join("\n")
            ));
        }
        String::from_utf8_lossy(&output.stdout)
            .lines()
            .filter_map(|line| serde_json::from_str::<serde_json::Value>(line).ok())
            .filter(|artifact| {
                artifact["reason"] == "compiler-artifact"
                    && artifact["target"]["name"] == "exact-carrier"
            })
            .find_map(|artifact| artifact["executable"].as_str().map(PathBuf::from))
            .ok_or_else(|| "Cargo did not report the exact-carrier executable".into())
    })
}

fn build_cached(
    root: &Path,
    dir: &Path,
    compile: impl FnOnce(&Path, &Path) -> Result<PathBuf, String>,
) -> Result<PathBuf, String> {
    let exe = dir.join(format!("carrier{}", std::env::consts::EXE_SUFFIX));
    if exe.is_file() {
        return Ok(exe);
    }
    std::fs::create_dir_all(root).map_err(|e| format!("{}: {e}", root.display()))?;
    let lock_path = root.join("build.lock");
    let lock = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(&lock_path)
        .map_err(|e| format!("{}: {e}", lock_path.display()))?;
    // Keep ownership after Cargo releases its target lock and until the executable is copied.
    lock.lock()
        .map_err(|e| format!("{}: {e}", lock_path.display()))?;
    if exe.is_file() {
        return Ok(exe);
    }
    std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let target = root.join("target");
    let product = compile(dir, &target)?;
    // Copy to a unique staging path and rename into place so a later build never
    // rewrites a running carrier and concurrent attempts never share a staging file.
    stage_copy(&product, dir, &exe)?;
    Ok(exe)
}

fn stage_copy(from: &Path, dir: &Path, exe: &Path) -> Result<(), String> {
    let mut attempt = 0u32;
    let fresh = loop {
        let candidate = dir.join(format!("carrier.{}.{attempt}.new", std::process::id()));
        match std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&candidate)
        {
            Ok(_) => break candidate,
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => attempt += 1,
            Err(e) => return Err(format!("{}: {e}", candidate.display())),
        }
    };
    let result = std::fs::copy(from, &fresh)
        .and_then(|_| std::fs::rename(&fresh, exe))
        .map_err(|e| e.to_string());
    if result.is_err() {
        let _ = std::fs::remove_file(&fresh);
    }
    result
}

/// Locate the unit data source that the generated carrier owns.
pub fn drawing_module(app: &Path) -> Result<(PathBuf, String, String), String> {
    let data = app.join("data");
    let manifest = std::fs::read_to_string(data.join("Cargo.toml"))
        .map_err(|e| format!("{}: {e}; {FIX}", data.join("Cargo.toml").display()))?;
    let data = data.canonicalize().map_err(|e| e.to_string())?;
    let package = package(&manifest).ok_or(format!("data/Cargo.toml names no package; {FIX}"))?;
    let lib = std::fs::read_to_string(data.join("src/lib.rs")).unwrap_or_default();
    let source = source(&lib)?;
    Ok((data, package, source))
}

/// The package a manifest names.
fn package(manifest: &str) -> Option<String> {
    let section = manifest.split("[package]").nth(1)?;
    let section = section.split("\n[").next()?;
    let line = section
        .lines()
        .find(|l| l.trim_start().starts_with("name"))?;
    let name = line.split('"').nth(1)?;
    Some(name.to_string())
}

/// The one unit struct the crate's library implements `DataSource` for.
fn source(lib: &str) -> Result<String, String> {
    let named: Vec<&str> = lib
        .lines()
        .filter_map(|l| l.trim_start().strip_prefix("impl DataSource for "))
        .filter_map(|rest| rest.split([' ', '{']).next())
        .collect();
    match named.as_slice() {
        [one] => Ok(one.to_string()),
        _ => Err(format!(
            "data/src/lib.rs implements DataSource {} times, not once; {FIX}",
            named.len()
        )),
    }
}

/// Escape paths inside the generated manifest's TOML basic strings.
fn manifest_path(path: &Path) -> Result<String, String> {
    let quoted = serde_json::to_string(path).map_err(|e| e.to_string())?;
    Ok(quoted[1..quoted.len() - 1].to_owned())
}

/// The tree's `[patch.crates-io]` section, if any, with its paths made absolute,
/// so that the carrier compiles the crates the session did.
pub fn patches(manifest: &str, tree: &Path) -> Result<String, String> {
    let header = "[patch.crates-io]";
    let found = manifest.matches(header).count();
    if found == 0 {
        return Ok(String::new());
    }
    if found > 1 {
        return Err(format!(
            "the tree's Cargo.toml has {found} `{header}` sections, not one"
        ));
    }
    let section = manifest.split(header).nth(1).unwrap_or_default();
    let section = section.split("\n[").next().unwrap_or_default();
    let tree = format!("path = \"{}/", manifest_path(tree)?);
    Ok(format!("{header}{}\n", section.replace("path = \"", &tree)))
}

#[allow(clippy::too_many_arguments)]
fn carrier_digest(
    data: &Path,
    package: &str,
    source: &str,
    drawing: bool,
    tree: &Path,
    cwd: &Path,
    env: &BTreeMap<OsString, OsString>,
    toolchain: Option<(u64, Option<std::time::SystemTime>)>,
) -> Result<String, String> {
    let mut hash = Sha256::new();
    hash.frame(b"exact-carrier-v2");
    hash.frame(&[u8::from(drawing)]);
    hash.frame(package.as_bytes());
    hash.frame(source.as_bytes());
    if let Some((len, modified)) = toolchain {
        hash.frame(&len.to_le_bytes());
        hash.frame(format!("{modified:?}").as_bytes());
    }
    let mut roots = vec![data.to_path_buf(), tree.join("engine/carrier")];
    for kept in ["Cargo.toml", "Cargo.lock", "rust-toolchain.toml"] {
        let path = tree.join(kept);
        let bytes = std::fs::read(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        hash.frame(b"workspace-file");
        hash.frame(kept.as_bytes());
        hash.frame(&bytes);
        if kept == "Cargo.toml" {
            let manifest =
                String::from_utf8(bytes).map_err(|e| format!("{}: {e}", path.display()))?;
            let patch = patches(&manifest, tree)?;
            roots.extend(manifest_path_deps(&patch));
        }
    }
    hash_crate_graph(&mut hash, &roots)?;
    hash.frame(b"carrier-env");
    for (name, value) in env {
        if carrier_build_environment(name) {
            hash.frame(name.as_encoded_bytes());
            hash.frame(value.as_encoded_bytes());
        }
    }
    hash_cargo_configs(&mut hash, cwd, data, env)?;
    Ok(hex(&hash.finalize()))
}

fn carrier_build_environment(name: &OsStr) -> bool {
    let Some(name) = name.to_str() else {
        return false;
    };
    matches!(
        name,
        "ICU4X_DATA_DIR"
            | "LIBC_BUILD_VERBOSE"
            | "RUSTC_BOOTSTRAP"
            | "RUST_LIBC_UNSTABLE_FREEBSD_VERSION"
            | "RUSTC"
            | "CC"
            | "AR"
            | "CXX"
            | "CARGO_INCREMENTAL"
    ) || ([
        "CARGO_PROFILE_",
        "CARGO_TARGET_",
        "CARGO_BUILD_",
        "CARGO_CFG_",
        "CARGO_FEATURE_",
        "CARGO_UNSTABLE_",
        "RUSTC_",
        "RUSTFLAGS",
        "RUSTDOCFLAGS",
        "SOURCE_DATE_EPOCH",
        "CARGO_ENCODED_RUSTFLAGS",
        "SDKROOT",
        "DEVELOPER_DIR",
        "MACOSX_DEPLOYMENT_TARGET",
        "IPHONEOS_DEPLOYMENT_TARGET",
        "CC_",
        "CFLAGS",
        "AR_",
        "CXX_",
        "CXXFLAGS",
        "LDFLAGS",
    ]
    .into_iter()
    .any(|prefix| name.starts_with(prefix))
        && !matches!(
            name,
            "CARGO_TARGET_DIR" | "CARGO_BUILD_JOBS" | "CARGO_BUILD_TARGET_DIR"
        ))
}

fn hash_cargo_configs(
    hash: &mut Sha256,
    cwd: &Path,
    data: &Path,
    env: &BTreeMap<OsString, OsString>,
) -> Result<(), String> {
    hash.frame(b"cargo-configs");
    let cargo_home = env
        .get(OsStr::new("CARGO_HOME"))
        .map(PathBuf::from)
        .or_else(|| {
            env.get(OsStr::new("HOME"))
                .map(|path| PathBuf::from(path).join(".cargo"))
        })
        .map(|path| cwd.join(path));
    let mut seen = BTreeSet::new();
    let mut dirs = Vec::new();
    let mut push_dir = |tag: &'static str, dir: PathBuf| {
        if seen.insert(dir.clone()) {
            dirs.push((tag, dir));
        }
    };
    for ancestor in cwd.ancestors() {
        push_dir("cwd", ancestor.join(".cargo"));
    }
    for ancestor in data.ancestors() {
        push_dir("data", ancestor.join(".cargo"));
    }
    if let Some(home) = cargo_home {
        push_dir("home", home);
    }
    for (tag, directory) in dirs {
        for file in ["config", "config.toml"] {
            let path = directory.join(file);
            match std::fs::read(&path) {
                Ok(bytes) => {
                    hash.frame(tag.as_bytes());
                    hash.frame(path.as_os_str().as_encoded_bytes());
                    hash.frame(&bytes);
                }
                Err(error)
                    if matches!(
                        error.kind(),
                        std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory
                    ) => {}
                Err(error) => return Err(format!("{}: {error}", path.display())),
            }
        }
    }
    Ok(())
}

fn hash_crate_graph(hash: &mut Sha256, roots: &[PathBuf]) -> Result<(), String> {
    let mut visited = BTreeSet::new();
    let mut queue = VecDeque::new();
    for root in roots {
        let canonical = root
            .canonicalize()
            .map_err(|e| format!("{}: {e}", root.display()))?;
        if visited.insert(canonical.clone()) {
            queue.push_back(canonical);
        }
    }
    while let Some(dir) = queue.pop_front() {
        let manifest_path = dir.join("Cargo.toml");
        let manifest = std::fs::read_to_string(&manifest_path)
            .map_err(|e| format!("{}: {e}", manifest_path.display()))?;
        for rel in manifest_path_deps(&manifest) {
            let dep = dir.join(&rel);
            let canonical = dep
                .canonicalize()
                .map_err(|e| format!("{}: {e}", dep.display()))?;
            if visited.insert(canonical.clone()) {
                queue.push_back(canonical);
            }
        }
    }
    for crate_root in visited {
        hash.frame(b"crate");
        hash.frame(crate_root.as_os_str().as_encoded_bytes());
        let mut ancestors = BTreeSet::from([crate_root.clone()]);
        hash_dir(&crate_root, &crate_root, hash, &mut ancestors)?;
    }
    Ok(())
}

fn hash_dir(
    dir: &Path,
    root: &Path,
    hash: &mut Sha256,
    ancestors: &mut BTreeSet<PathBuf>,
) -> Result<(), String> {
    let mut entries = Vec::new();
    for entry in std::fs::read_dir(dir).map_err(|e| format!("{}: {e}", dir.display()))? {
        entries.push(entry.map_err(|e| format!("{}: {e}", dir.display()))?);
    }
    entries.sort_by_key(|entry| entry.file_name());
    for entry in entries {
        let name = entry.file_name();
        let name_str = name.to_string_lossy();
        if name_str == "target" || name_str.starts_with('.') {
            continue;
        }
        let path = entry.path();
        let relative = path.strip_prefix(root).unwrap_or(&path);
        let file_type = entry
            .file_type()
            .map_err(|e| format!("{}: {e}", path.display()))?;
        if file_type.is_dir() {
            hash.frame(b"dir");
            hash.frame(relative.as_os_str().as_encoded_bytes());
            hash_dir(&path, root, hash, ancestors)?;
        } else if file_type.is_file() {
            let bytes = std::fs::read(&path).map_err(|e| format!("{}: {e}", path.display()))?;
            hash.frame(b"file");
            hash.frame(relative.as_os_str().as_encoded_bytes());
            hash.frame(&bytes);
        } else if file_type.is_symlink() {
            let meta = std::fs::metadata(&path).map_err(|e| format!("{}: {e}", path.display()))?;
            if meta.is_dir() {
                let canon = path
                    .canonicalize()
                    .map_err(|e| format!("{}: {e}", path.display()))?;
                if ancestors.insert(canon.clone()) {
                    hash.frame(b"dir");
                    hash.frame(relative.as_os_str().as_encoded_bytes());
                    hash_dir(&path, root, hash, ancestors)?;
                    ancestors.remove(&canon);
                }
            } else if meta.is_file() {
                let bytes = std::fs::read(&path).map_err(|e| format!("{}: {e}", path.display()))?;
                hash.frame(b"file");
                hash.frame(relative.as_os_str().as_encoded_bytes());
                hash.frame(&bytes);
            }
        }
    }
    Ok(())
}

/// Local path dependencies declared in build-time dependency or patch sections of a Cargo manifest.
fn manifest_path_deps(manifest: &str) -> Vec<PathBuf> {
    let mut deps = Vec::new();
    let mut active = false;
    for raw in manifest.lines() {
        let line = strip_toml_comment(raw).trim();
        if line.is_empty() {
            continue;
        }
        if line.starts_with("[[") {
            active = false;
            continue;
        }
        if line.starts_with('[') && line.ends_with(']') {
            active = is_build_dep_section(&line[1..line.len() - 1]);
            continue;
        }
        if active {
            extract_path_values(line, &mut deps);
        }
    }
    deps
}

fn strip_toml_comment(line: &str) -> &str {
    let bytes = line.as_bytes();
    let mut i = 0;
    let mut quote = 0u8;
    while i < bytes.len() {
        let b = bytes[i];
        if quote == 0 {
            if b == b'#' {
                return &line[..i];
            }
            if b == b'"' || b == b'\'' {
                quote = b;
            }
        } else if b == b'\\' && quote == b'"' {
            i += 1;
        } else if b == quote {
            quote = 0;
        }
        i += 1;
    }
    line
}

fn is_build_dep_section(header: &str) -> bool {
    let mut segments = Vec::new();
    let bytes = header.as_bytes();
    let mut start = 0;
    let mut i = 0;
    let mut quote = 0u8;
    while i < bytes.len() {
        let b = bytes[i];
        if quote == 0 {
            if b == b'.' {
                segments.push(header[start..i].trim().trim_matches(['"', '\'']));
                start = i + 1;
            } else if b == b'"' || b == b'\'' {
                quote = b;
            }
        } else if b == b'\\' && quote == b'"' {
            i += 1;
        } else if b == quote {
            quote = 0;
        }
        i += 1;
    }
    segments.push(header[start..].trim().trim_matches(['"', '\'']));
    match segments.as_slice() {
        ["dependencies" | "build-dependencies"]
        | ["dependencies" | "build-dependencies", _]
        | ["target", _, "dependencies" | "build-dependencies"]
        | ["target", _, "dependencies" | "build-dependencies", _] => true,
        ["patch", ..] => true,
        _ => false,
    }
}

fn extract_path_values(line: &str, out: &mut Vec<PathBuf>) {
    let bytes = line.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        if b == b'"' || b == b'\'' {
            let quote = b;
            i += 1;
            while i < bytes.len() {
                if quote == b'"' && bytes[i] == b'\\' {
                    i += 2;
                    continue;
                }
                if bytes[i] == quote {
                    i += 1;
                    break;
                }
                i += 1;
            }
            continue;
        }
        let boundary = i == 0 || matches!(bytes[i - 1], b' ' | b'\t' | b'{' | b',' | b'.');
        if boundary && line[i..].starts_with("path") {
            let mut j = i + 4;
            while j < bytes.len() && matches!(bytes[j], b' ' | b'\t') {
                j += 1;
            }
            if j < bytes.len() && bytes[j] == b'=' {
                j += 1;
                while j < bytes.len() && matches!(bytes[j], b' ' | b'\t') {
                    j += 1;
                }
                if let Some((value, next)) = parse_toml_string(line, j) {
                    out.push(PathBuf::from(value));
                    i = next;
                    continue;
                }
            }
        }
        i += 1;
    }
}

fn parse_toml_string(line: &str, start: usize) -> Option<(String, usize)> {
    let bytes = line.as_bytes();
    let &quote = bytes.get(start)?;
    if quote == b'\'' {
        let end = line[start + 1..].find('\'')? + start + 1;
        return Some((line[start + 1..end].to_owned(), end + 1));
    }
    if quote != b'"' {
        return None;
    }
    let mut out = String::new();
    let mut chars = line[start + 1..].char_indices();
    while let Some((offset, ch)) = chars.next() {
        match ch {
            '"' => return Some((out, start + 1 + offset + 1)),
            '\\' => {
                let (_, escaped) = chars.next()?;
                match escaped {
                    '"' => out.push('"'),
                    '\\' => out.push('\\'),
                    'n' => out.push('\n'),
                    'r' => out.push('\r'),
                    't' => out.push('\t'),
                    other => out.push(other),
                }
            }
            other => out.push(other),
        }
    }
    None
}

struct Sha256 {
    state: [u32; 8],
    buffer: [u8; 64],
    filled: usize,
    bytes: u64,
}

impl Sha256 {
    const INIT: [u32; 8] = [
        0x6a09_e667,
        0xbb67_ae85,
        0x3c6e_f372,
        0xa54f_f53a,
        0x510e_527f,
        0x9b05_688c,
        0x1f83_d9ab,
        0x5be0_cd19,
    ];
    const K: [u32; 64] = [
        0x428a_2f98,
        0x7137_4491,
        0xb5c0_fbcf,
        0xe9b5_dba5,
        0x3956_c25b,
        0x59f1_11f1,
        0x923f_82a4,
        0xab1c_5ed5,
        0xd807_aa98,
        0x1283_5b01,
        0x2431_85be,
        0x550c_7dc3,
        0x72be_5d74,
        0x80de_b1fe,
        0x9bdc_06a7,
        0xc19b_f174,
        0xe49b_69c1,
        0xefbe_4786,
        0x0fc1_9dc6,
        0x240c_a1cc,
        0x2de9_2c6f,
        0x4a74_84aa,
        0x5cb0_a9dc,
        0x76f9_88da,
        0x983e_5152,
        0xa831_c66d,
        0xb003_27c8,
        0xbf59_7fc7,
        0xc6e0_0bf3,
        0xd5a7_9147,
        0x06ca_6351,
        0x1429_2967,
        0x27b7_0a85,
        0x2e1b_2138,
        0x4d2c_6dfc,
        0x5338_0d13,
        0x650a_7354,
        0x766a_0abb,
        0x81c2_c92e,
        0x9272_2c85,
        0xa2bf_e8a1,
        0xa81a_664b,
        0xc24b_8b70,
        0xc76c_51a3,
        0xd192_e819,
        0xd699_0624,
        0xf40e_3585,
        0x106a_a070,
        0x19a4_c116,
        0x1e37_6c08,
        0x2748_774c,
        0x34b0_bcb5,
        0x391c_0cb3,
        0x4ed8_aa4a,
        0x5b9c_ca4f,
        0x682e_6ff3,
        0x748f_82ee,
        0x78a5_636f,
        0x84c8_7814,
        0x8cc7_0208,
        0x90be_fffa,
        0xa450_6ceb,
        0xbef9_a3f7,
        0xc671_78f2,
    ];

    fn new() -> Self {
        Self {
            state: Self::INIT,
            buffer: [0; 64],
            filled: 0,
            bytes: 0,
        }
    }

    fn frame(&mut self, bytes: &[u8]) {
        self.update(&(bytes.len() as u64).to_le_bytes());
        self.update(bytes);
    }

    fn update(&mut self, mut input: &[u8]) {
        self.bytes += input.len() as u64;
        if self.filled > 0 {
            let take = (64 - self.filled).min(input.len());
            self.buffer[self.filled..self.filled + take].copy_from_slice(&input[..take]);
            self.filled += take;
            input = &input[take..];
            if self.filled == 64 {
                let block = self.buffer;
                self.compress(&block);
                self.filled = 0;
            }
        }
        let mut chunks = input.chunks_exact(64);
        for chunk in &mut chunks {
            self.compress(chunk.try_into().unwrap());
        }
        let rest = chunks.remainder();
        if !rest.is_empty() {
            self.buffer[..rest.len()].copy_from_slice(rest);
            self.filled = rest.len();
        }
    }

    fn finalize(mut self) -> [u8; 32] {
        let bits = self.bytes * 8;
        self.update(&[0x80]);
        if self.filled > 56 {
            self.buffer[self.filled..].fill(0);
            let block = self.buffer;
            self.compress(&block);
            self.filled = 0;
        }
        self.buffer[self.filled..56].fill(0);
        self.buffer[56..64].copy_from_slice(&bits.to_be_bytes());
        let block = self.buffer;
        self.compress(&block);
        let mut out = [0u8; 32];
        for (slot, word) in out.chunks_exact_mut(4).zip(self.state) {
            slot.copy_from_slice(&word.to_be_bytes());
        }
        out
    }

    fn compress(&mut self, block: &[u8; 64]) {
        let mut w = [0u32; 64];
        for (dst, chunk) in w[..16].iter_mut().zip(block.chunks_exact(4)) {
            *dst = u32::from_be_bytes(chunk.try_into().unwrap());
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }
        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut h] = self.state;
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let t1 = h
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(Self::K[i])
                .wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let t2 = s0.wrapping_add(maj);
            h = g;
            g = f;
            f = e;
            e = d.wrapping_add(t1);
            d = c;
            c = b;
            b = a;
            a = t1.wrapping_add(t2);
        }
        for (dst, add) in self.state.iter_mut().zip([a, b, c, d, e, f, g, h]) {
            *dst = dst.wrapping_add(add);
        }
    }
}

fn hex(bytes: &[u8; 32]) -> String {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(64);
    for &byte in bytes {
        out.push(DIGITS[(byte >> 4) as usize] as char);
        out.push(DIGITS[(byte & 0xf) as usize] as char);
    }
    out
}

#[cfg(test)]
#[path = "build_tests.rs"]
mod build_tests;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_source_is_the_one_implementation() {
        assert_eq!(
            source("pub struct A;\nimpl DataSource for A {\n}").unwrap(),
            "A"
        );
        let two = "impl DataSource for A {}\nimpl DataSource for B {}";
        assert!(source(two).unwrap_err().contains("2 times"));
        assert!(source("").unwrap_err().contains("0 times"));
    }

    #[test]
    fn the_package_is_named_in_its_section() {
        let manifest = "[package]\nname = \"caltrain-data\"\n\n[lib]\nname = \"caltrain_data\"\n";
        assert_eq!(package(manifest).as_deref(), Some("caltrain-data"));
    }

    #[test]
    fn patches_are_the_one_section_made_absolute() {
        let manifest =
            "[a]\n[patch.crates-io]\ncrate_a = { path = \"vendor/crate_a\" }\n\n[profile.release]\n";
        let made = patches(manifest, Path::new("/t")).unwrap();
        assert_eq!(
            made,
            "[patch.crates-io]\ncrate_a = { path = \"/t/vendor/crate_a\" }\n\n"
        );
        assert_eq!(patches("[a]\n", Path::new("/t")).unwrap(), "");
        assert!(patches("[patch.crates-io]\n[patch.crates-io]\n", Path::new("/t")).is_err());
    }

    #[cfg(unix)]
    fn write_script(path: &Path, tag: &str) -> Result<(), String> {
        use std::os::unix::fs::PermissionsExt;
        std::fs::create_dir_all(path.parent().unwrap()).map_err(|e| e.to_string())?;
        std::fs::write(path, format!("#!/bin/sh\necho {tag}\n")).map_err(|e| e.to_string())?;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755))
            .map_err(|e| e.to_string())
    }

    #[cfg(unix)]
    #[test]
    fn concurrent_same_digest_builds_serialize_and_produce_valid_binary() {
        use std::sync::{
            atomic::{AtomicBool, AtomicUsize, Ordering},
            Barrier,
        };
        let root =
            std::env::temp_dir().join(format!("exact-carrier-same-digest-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let dir = root.join("0000000000000001");
        let barrier = Barrier::new(4);
        let builds = AtomicUsize::new(0);
        let active = AtomicBool::new(false);
        let paths: Vec<PathBuf> = std::thread::scope(|scope| {
            (0..4)
                .map(|_| {
                    scope.spawn(|| {
                        barrier.wait();
                        build_cached(&root, &dir, |dir, target| {
                            assert!(
                                !active.swap(true, Ordering::SeqCst),
                                "concurrent compile overlapped under build.lock"
                            );
                            builds.fetch_add(1, Ordering::SeqCst);
                            std::fs::write(dir.join("Cargo.toml"), "manifest").unwrap();
                            std::thread::sleep(std::time::Duration::from_millis(20));
                            let product = target.join("fixture-carrier");
                            write_script(&product, "same-digest")?;
                            active.store(false, Ordering::SeqCst);
                            Ok(product)
                        })
                        .unwrap()
                    })
                })
                .collect::<Vec<_>>()
                .into_iter()
                .map(|h| h.join().unwrap())
                .collect()
        });
        assert_eq!(builds.load(Ordering::SeqCst), 1);
        let expected = dir.join("carrier");
        for path in paths {
            assert_eq!(path, expected);
            let out = Command::new(&path).output().unwrap();
            assert!(out.status.success());
            assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "same-digest");
        }
        assert!(
            std::fs::read_dir(&dir)
                .unwrap()
                .flatten()
                .all(|entry| !entry.file_name().to_string_lossy().ends_with(".new")),
            "no leftover staging files"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[cfg(unix)]
    #[test]
    fn concurrent_different_digest_builds_do_not_clobber_shared_target() {
        use std::sync::{
            atomic::{AtomicBool, Ordering},
            Barrier,
        };
        let root =
            std::env::temp_dir().join(format!("exact-carrier-diff-digest-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let barrier = Barrier::new(4);
        let active = AtomicBool::new(false);
        let results: Vec<(String, PathBuf)> = std::thread::scope(|scope| {
            (0..4)
                .map(|i| {
                    let root = &root;
                    let barrier = &barrier;
                    let active = &active;
                    scope.spawn(move || {
                        let tag = format!("digest-{i}");
                        let dir = root.join(&tag);
                        barrier.wait();
                        let exe = build_cached(root, &dir, |_dir, target| {
                            assert!(
                                !active.swap(true, Ordering::SeqCst),
                                "concurrent compile overlapped under build.lock"
                            );
                            let product = target.join("fixture-carrier");
                            write_script(&product, &tag)?;
                            std::thread::sleep(std::time::Duration::from_millis(15));
                            active.store(false, Ordering::SeqCst);
                            Ok(product)
                        })
                        .unwrap();
                        (tag, exe)
                    })
                })
                .collect::<Vec<_>>()
                .into_iter()
                .map(|h| h.join().unwrap())
                .collect()
        });
        for (tag, exe) in results {
            let out = Command::new(&exe).output().unwrap();
            assert!(out.status.success());
            assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), tag);
        }
        let _ = std::fs::remove_dir_all(&root);
    }
}
