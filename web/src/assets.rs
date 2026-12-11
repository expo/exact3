//! Referenced local asset bytes are published under their authored names.
use crate::plan::Plan;
use exact_kernel_style::PropId;
use exact_plan::BindingKind;
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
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
    pub published_path: String,
    pub dims: Option<Option<(u32, u32)>>,
    emitted: Option<Emitted>,
}

#[derive(Clone)]
struct Emitted {
    path: PathBuf,
    stamp: Stamp,
    brotli: Option<usize>,
}

impl Fingerprint {
    pub fn reuse(&self, to: &Path) -> std::io::Result<(u64, Option<usize>)> {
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
        brotli: Option<usize>,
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

impl Collected {
    pub(crate) fn dims(&self) -> BTreeMap<String, (u32, u32)> {
        self.fingerprints
            .iter()
            .filter_map(|(name, fp)| fp.dims.flatten().map(|d| (name.clone(), d)))
            .collect()
    }

    pub(crate) fn urls(&self) -> BTreeMap<String, String> {
        self.fingerprints
            .iter()
            .map(|(name, fp)| (name.clone(), fp.published_path.clone()))
            .collect()
    }
}

/// Content-hashed immutable path for a local `assets/*` file (`LLP 1240.006` D1):
/// `assets/dir/hero.svg` -> `assets/dir/hero.<12hex>.svg`, or `assets/dir/blob.<12hex>` if extensionless.
pub(crate) fn hashed_path(name: &str, digest: &str) -> String {
    let short = &digest[..12.min(digest.len())];
    match name.rsplit_once('/') {
        Some((dir, file)) => match file.rsplit_once('.') {
            Some((stem, ext)) if !stem.is_empty() && !ext.is_empty() => {
                format!("{dir}/{stem}.{short}.{ext}")
            }
            _ => format!("{dir}/{file}.{short}"),
        },
        None => match name.rsplit_once('.') {
            Some((stem, ext)) if !stem.is_empty() && !ext.is_empty() => {
                format!("{stem}.{short}.{ext}")
            }
            _ => format!("{name}.{short}"),
        },
    }
}

/// Build a view of `cache` keyed by `published_path` for `output::publish_recorded` /
/// `output::check_document_assets`, avoiding key mismatches between authored and published paths.
pub(crate) fn by_published_path(cache: &Cache) -> Cache {
    cache
        .values()
        .map(|fp| (fp.published_path.clone(), fp.clone()))
        .collect()
}

/// Sync updated `Emitted` hard-link metadata from a `published_path`-keyed map back to the
/// authored-path incremental cache.
pub(crate) fn sync_published_back(authored: &mut Cache, published: &Cache) {
    for fp in authored.values_mut() {
        if let Some(updated) = published.get(&fp.published_path) {
            fp.emitted = updated.emitted.clone();
        }
    }
}

/// Extract any local `assets/...` string literals referenced by `code` (including through
/// derives, slots, and `LoadItem` collection sources) when an `ImageSource` is non-literal.
fn dynamic_asset_sources(plan: &Plan) -> Vec<String> {
    let mut out = Vec::new();
    for s in plan.strings.iter() {
        if s.starts_with("//") {
            continue;
        }
        let trimmed = s.trim_start_matches('/').split(['?', '#']).next().unwrap();
        if trimmed.starts_with("assets/") && trimmed.len() > "assets/".len() {
            out.push(s.to_owned());
        }
    }
    out
}

pub(crate) fn collect(
    plan: &Plan,
    app: &Path,
    installed: Option<&Cache>,
    emit: bool,
) -> Result<Collected, String> {
    let mut result = Collected::default();
    let mut sources: Vec<String> = Vec::new();
    let mut has_dynamic_image = false;
    for binding in plan
        .view_bindings()
        .filter(|b| b.kind == BindingKind::Prop && b.id == PropId::ImageSource as u16)
    {
        match crate::lowering::lower(plan, binding.expr) {
            Ok(crate::lowering::Body {
                value: crate::lowering::Expr::Text(source),
                ..
            }) => sources.push(source),
            _ => has_dynamic_image = true,
        }
    }
    if has_dynamic_image {
        sources.extend(dynamic_asset_sources(plan));
    }
    for source in sources {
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
        let path=app.join(name).canonicalize().map_err(|e|format!("Cannot open local asset {name}: {e}; add it to the app or correct its image source"))?;
        if !path.starts_with(app) {
            return Err(format!(
                "Local asset {name} escapes the app; put its bytes inside the app directory"
            ));
        }
        let refused = |error: std::io::Error| {
            format!("Cannot read local asset {name}: {error}; restore its readable bytes")
        };
        let stamp = Stamp::of(&fs::metadata(&path).map_err(refused)?);
        let prior = installed.and_then(|assets| assets.get(name));
        if let Some(previous) = prior.filter(|asset| {
            asset.stamp == stamp && asset.dims.is_some() && (!emit || asset.emitted.is_some())
        }) {
            result.fingerprints.insert(name.into(), previous.clone());
            continue;
        }
        let bytes = fs::read(&path).map_err(refused)?;
        if Stamp::of(&fs::metadata(&path).map_err(refused)?) != stamp {
            return Err(format!(
                "Local asset {name} changed while reading it; save the asset and retry"
            ));
        }
        result.reads += 1;
        result.hashed += bytes.len();
        let digest = format!("{:x}", Sha256::digest(&bytes));
        let published_path = hashed_path(name, &digest);
        let dims = Some(crate::img_dims::decode(&bytes));
        let emitted = prior
            .filter(|asset| asset.digest == digest)
            .and_then(|asset| asset.emitted.clone());
        result.fingerprints.insert(
            name.into(),
            Fingerprint {
                stamp,
                digest,
                published_path: published_path.clone(),
                dims,
                emitted,
            },
        );
        if emit {
            result.files.insert(published_path, bytes);
        }
    }
    Ok(result)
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

/// Resolve an authored image source against the plan's content-hashed asset map (`LLP 1240.006` D1),
/// preserving any `?query` or `#fragment` suffix.
pub(crate) fn url_for<'a>(plan: &Plan, source: &'a str) -> std::borrow::Cow<'a, str> {
    if source.starts_with("//") {
        return source.into();
    }
    let trimmed = source.trim_start_matches('/');
    if !trimmed.starts_with("assets/") {
        return url(source);
    }
    let split = trimmed.find(['?', '#']).unwrap_or(trimmed.len());
    let (name, suffix) = trimmed.split_at(split);
    if let Some(published) = plan.facts.asset_urls.get(name) {
        return format!("/{published}{suffix}").into();
    }
    url(source)
}
