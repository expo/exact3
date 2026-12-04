//! Referenced local asset bytes and package-declared web assets (LLP 1203 D3)
//! are fingerprinted and published under their authored names.
use crate::plan::Plan;
use exact_kernel::PropId;
use exact_plan::BindingKind;
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
};

#[derive(PartialEq, Eq, Clone, Copy)]
struct Stamp {
    device: u64,
    inode: u64,
    len: u64,
    seconds: i64,
    nanos: i64,
}
impl Stamp {
    fn of(meta: &fs::Metadata) -> Self {
        Self {
            device: meta.dev(),
            inode: meta.ino(),
            len: meta.len(),
            seconds: meta.mtime(),
            nanos: meta.mtime_nsec(),
        }
    }
}

#[derive(Clone)]
pub(crate) struct Fingerprint {
    stamp: Stamp,
    pub digest: String,
    emitted: Option<Emitted>,
}

#[derive(Clone)]
struct Emitted {
    path: PathBuf,
    stamp: Stamp,
    brotli: usize,
}

impl Fingerprint {
    pub fn reuse(&self, to: &Path) -> std::io::Result<(u64, usize)> {
        let emitted = self
            .emitted
            .as_ref()
            .ok_or_else(|| std::io::Error::other("the asset has no installed artifact"))?;
        if Stamp::of(&fs::symlink_metadata(&emitted.path)?) != emitted.stamp {
            return Err(std::io::Error::other("the installed asset changed"));
        }
        fs::hard_link(&emitted.path, to)?;
        Ok((emitted.stamp.len, emitted.brotli))
    }

    pub fn installed(
        &mut self,
        staged: &Path,
        published: PathBuf,
        brotli: usize,
    ) -> std::io::Result<()> {
        self.emitted = Some(Emitted {
            path: published,
            stamp: Stamp::of(&fs::metadata(staged)?),
            brotli,
        });
        Ok(())
    }
}

pub(crate) type Cache = BTreeMap<String, Fingerprint>;

#[derive(Default)]
pub(crate) struct Collected {
    pub files: BTreeMap<String, Vec<u8>>,
    pub fingerprints: Cache,
    pub reads: usize,
    pub hashed: usize,
}

pub(crate) fn collect(
    plan: &Plan,
    app: &Path,
    installed: Option<&Cache>,
    emit: bool,
) -> Result<Collected, String> {
    let mut result = Collected::default();
    for binding in plan
        .view_bindings()
        .filter(|b| b.kind == BindingKind::Prop && b.id == PropId::ImageSource as u16)
    {
        let Ok(crate::lowering::Body {
            value: crate::lowering::Expr::Text(source),
            ..
        }) = crate::lowering::lower(plan, binding.expr)
        else {
            continue;
        };
        if source.starts_with("//") {
            continue;
        }
        let name = source
            .trim_start_matches('/')
            .split(['?', '#'])
            .next()
            .unwrap();
        if !name.starts_with("assets/") || result.fingerprints.contains_key(name) {
            continue;
        }
        if name
            .split('/')
            .any(|p| p.is_empty() || p == "." || p == "..")
        {
            return Err(format!(
                "Local asset {name} needs a path without empty or dot segments"
            ));
        }
        collect_file(
            name,
            app,
            name,
            "Local asset",
            "app",
            installed,
            emit,
            &mut result,
        )?;
    }
    Ok(result)
}

/// Collect static browser assets declared via `"web": { "assets": [...] }` in
/// `exact.json` for every package depended on by `app` (LLP 1203 D3).
/// Apps with no package `web.assets` emit zero extra bytes (P9).
pub(crate) fn collect_app_packages(
    app: &Path,
    graph_packages: &[contract::Package],
    installed: Option<&Cache>,
    emit: bool,
    result: &mut Collected,
) -> Result<(), String> {
    let mut packages: BTreeMap<String, PathBuf> = BTreeMap::new();
    for pkg in graph_packages {
        packages
            .entry(pkg.name.clone())
            .or_insert_with(|| pkg.root.clone());
    }
    let manifest_path = app.join("package.json");
    match fs::read_to_string(&manifest_path) {
        Ok(text) => {
            let manifest: serde_json::Value = serde_json::from_str(&text)
                .map_err(|e| format!("Cannot parse {}: {e}", manifest_path.display()))?;
            if let Some(deps) = manifest.get("dependencies").and_then(|v| v.as_object()) {
                for dep in deps.keys() {
                    if packages.contains_key(dep) {
                        continue;
                    }
                    if let Some(dir) = app
                        .ancestors()
                        .map(|a| a.join("node_modules").join(dep))
                        .find(|candidate| candidate.join("exact.json").is_file())
                    {
                        packages.insert(dep.clone(), dir);
                    }
                }
            }
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(format!("Cannot read {}: {e}", manifest_path.display())),
    }
    for (name, root) in packages {
        collect_package_assets(&name, &root, installed, emit, result)?;
    }
    Ok(())
}

/// Read `"web": { "assets": ["<relpath>", ...] }` from `package_root/exact.json`
/// and publish each asset under `assets/<package>/<relpath>` (LLP 1203 D3).
pub(crate) fn collect_package_assets(
    package: &str,
    package_root: &Path,
    installed: Option<&Cache>,
    emit: bool,
    result: &mut Collected,
) -> Result<(), String> {
    validate_package_name(package)?;
    let manifest_path = package_root.join("exact.json");
    let text = match fs::read_to_string(&manifest_path) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => {
            return Err(format!(
                "Cannot read package `{package}` declaration {}: {e}",
                manifest_path.display()
            ))
        }
    };
    let json: serde_json::Value = serde_json::from_str(&text).map_err(|e| {
        format!(
            "Package `{package}` declaration {} is not valid JSON: {e}",
            manifest_path.display()
        )
    })?;
    let Some(web) = json.get("web").filter(|v| !v.is_null()) else {
        return Ok(());
    };
    let Some(web_obj) = web.as_object() else {
        return Err(format!(
            "Package `{package}` exact.json `web` must be an object"
        ));
    };
    let Some(assets) = web_obj.get("assets").filter(|v| !v.is_null()) else {
        return Ok(());
    };
    let Some(entries) = assets.as_array() else {
        return Err(format!(
            "Package `{package}` exact.json `web.assets` must be an array of relative paths"
        ));
    };
    if entries.is_empty() {
        return Ok(());
    }
    let root = package_root.canonicalize().map_err(|e| {
        format!(
            "Cannot open package `{package}` directory {}: {e}",
            package_root.display()
        )
    })?;
    let mut seen = BTreeSet::new();
    for entry in entries {
        let Some(rel) = entry.as_str() else {
            return Err(format!(
                "Package `{package}` exact.json `web.assets` entries must be strings"
            ));
        };
        validate_relative_asset(package, rel)?;
        let published = format!("assets/{package}/{rel}");
        if !seen.insert(published.clone()) {
            return Err(format!(
                "Package `{package}` exact.json `web.assets` declares `{rel}` more than once"
            ));
        }
        if result.fingerprints.contains_key(&published) {
            return Err(format!(
                "Package `{package}` web asset `{published}` collides with an existing asset"
            ));
        }
        collect_file(
            &published,
            &root,
            rel,
            "Package web asset",
            "package",
            installed,
            emit,
            result,
        )?;
    }
    Ok(())
}

fn validate_package_name(package: &str) -> Result<(), String> {
    if package.is_empty()
        || package.starts_with('/')
        || package.ends_with('/')
        || package.contains(['\\', '\0'])
        || package.chars().any(|c| c.is_whitespace() || c.is_control())
    {
        return Err(format!(
            "Invalid package name `{package}` for web.assets: use `<name>` or `@<scope>/<name>`"
        ));
    }
    let parts: Vec<&str> = package.split('/').collect();
    let valid = match parts.as_slice() {
        [scope, name] if scope.starts_with('@') => {
            let scope_body = &scope[1..];
            !scope_body.is_empty()
                && scope_body != "."
                && scope_body != ".."
                && !name.is_empty()
                && *name != "."
                && *name != ".."
                && !name.starts_with('@')
        }
        [name] => !name.is_empty() && !name.starts_with('@') && *name != "." && *name != "..",
        _ => false,
    };
    if !valid {
        return Err(format!(
            "Invalid package name `{package}` for web.assets: use `<name>` or `@<scope>/<name>`"
        ));
    }
    Ok(())
}

fn validate_relative_asset(package: &str, rel: &str) -> Result<(), String> {
    if rel.is_empty()
        || rel.starts_with('/')
        || Path::new(rel).is_absolute()
        || rel.contains(['\\', '\0'])
        || rel
            .split('/')
            .any(|p| p.is_empty() || p == "." || p == "..")
    {
        return Err(format!(
            "Package `{package}` web asset `{rel}` must be a relative path without leading `/`, `\\`, or dot segments"
        ));
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn collect_file(
    name: &str,
    root: &Path,
    relative: &str,
    label: &str,
    owner: &str,
    installed: Option<&Cache>,
    emit: bool,
    result: &mut Collected,
) -> Result<(), String> {
    let path = root.join(relative).canonicalize().map_err(|e| {
        format!("{label} {name} cannot be opened: {e}; add it to the {owner} or correct its path")
    })?;
    if !path.starts_with(root) {
        return Err(format!(
            "{label} {name} escapes the {owner}; put its bytes inside the {owner} directory"
        ));
    }
    let refused = |error: std::io::Error| {
        format!("Cannot read {label} {name}: {error}; restore its readable bytes")
    };
    let stamp = Stamp::of(&fs::metadata(&path).map_err(refused)?);
    let prior = installed.and_then(|assets| assets.get(name));
    if let Some(previous) =
        prior.filter(|asset| asset.stamp == stamp && (!emit || asset.emitted.is_some()))
    {
        result.fingerprints.insert(name.into(), previous.clone());
        return Ok(());
    }
    let bytes = fs::read(&path).map_err(refused)?;
    if Stamp::of(&fs::metadata(&path).map_err(refused)?) != stamp {
        return Err(format!(
            "{label} {name} changed while reading it; save the asset and retry"
        ));
    }
    result.reads += 1;
    result.hashed += bytes.len();
    let digest = format!("{:x}", Sha256::digest(&bytes));
    let emitted = prior
        .filter(|asset| asset.digest == digest)
        .and_then(|asset| asset.emitted.clone());
    result.fingerprints.insert(
        name.into(),
        Fingerprint {
            stamp,
            digest,
            emitted,
        },
    );
    if emit {
        result.files.insert(name.into(), bytes);
    }
    Ok(())
}

pub(crate) fn fingerprint(digest: &mut Sha256, assets: &Cache, inputs: &BTreeMap<String, Vec<u8>>) {
    for (name, asset) in assets {
        if inputs.contains_key(name) {
            continue;
        }
        digest.update(b"exact-static-asset\0");
        digest.update((name.len() as u64).to_le_bytes());
        digest.update(name);
        digest.update(asset.stamp.len.to_le_bytes());
        digest.update(asset.digest.as_bytes());
    }
}

/// Collected asset names are relative to the publication, independent of route depth.
pub(crate) fn url(source: &str) -> std::borrow::Cow<'_, str> {
    if source.starts_with("assets/") {
        format!("/{source}").into()
    } else {
        source.into()
    }
}

#[cfg(test)]
#[path = "assets_tests.rs"]
mod tests;
