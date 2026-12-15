//! Single-writer, static release sets (LLP 1265.006 D4).
use super::*;
use crate::decode_hex;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::io::Write;
use std::os::unix::fs::symlink;
use tempfile::TempDir;

const INDEX_LIMIT: usize = 64 << 20;

pub struct SetReceipt {
    pub comparison: String,
    pub fleet_sha256: String,
    pub changed: usize,
    pub excluded: usize,
    pub unchanged: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Plan {
    fleet: PathBuf,
    changes: Vec<Change>,
    exclude: Vec<String>,
    #[serde(default)]
    shared: Vec<Shared>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Shared {
    asset: String,
    sha256: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Change {
    route: String,
    candidate: PathBuf,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Member {
    route: String,
    bootstrap: PathBuf,
    recovery: PathBuf,
    bootstrap_sha256: Option<String>,
    recovery_sha256: Option<String>,
}

#[derive(Serialize, Deserialize, Default)]
#[serde(deny_unknown_fields)]
struct Index {
    prefix: String,
    routes: BTreeMap<String, Route>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Route {
    scope: (String, String, String),
    bootstrap: String,
    recovery: String,
    heads: Vec<String>,
    approval: String,
    intent: String,
}

fn digest(bytes: &[u8]) -> String {
    encode_hex(sha256_bytes(bytes))
}

fn invalid(message: impl Into<String>) -> Error {
    Error::Io(io::Error::new(io::ErrorKind::InvalidData, message.into()))
}

fn document(path: &Path) -> Result<Vec<u8>> {
    let mut bytes = Vec::new();
    record::open(path)?
        .ok_or_else(|| Error::MissingAsset(path.display().to_string()))?
        .take(INDEX_LIMIT as u64 + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() > INDEX_LIMIT {
        return Err(invalid("release document exceeds 64 MiB"));
    }
    Ok(bytes)
}

fn current(root: &Path) -> Result<Index> {
    let link = match fs::read_link(root.join("current")) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Index::default()),
        other => other?,
    };
    let (dir, hash) = link
        .to_str()
        .and_then(|s| s.split_once('/'))
        .filter(|(dir, hash)| dir.starts_with("release-") && decode_hex(hash).is_some())
        .ok_or_else(|| invalid("invalid origin pointer"))?;
    let bytes = document(&root.join(dir).join("index.json"))?;
    if digest(&bytes) != hash || !root.join(link).is_dir() {
        return Err(invalid("incomplete origin snapshot"));
    }
    Ok(serde_json::from_slice(&bytes)?)
}

// Sync each file, then issue a full barrier on the completed index before
// switching. A full device flush for every small brand asset dominates a set.
fn sync_object(file: &File) -> Result<()> {
    rustix::fs::fsync(file).map_err(io::Error::from)?;
    Ok(())
}

fn persist(path: &Path, bytes: &[u8]) -> Result<()> {
    let mut file = File::create_new(path)?;
    file.write_all(bytes)?;
    sync_object(&file)
}

// Only private scratch files exist until every route has passed and the
// approval matches. Never install hard links to mutable job inputs.
struct Output {
    temp: TempDir,
    blobs: PathBuf,
    archive: PathBuf,
}

impl Output {
    fn new(root: &Path) -> Result<Self> {
        let temp = tempfile::Builder::new()
            .prefix("release-")
            .tempdir_in(root)?;
        let blobs = temp.path().join("blobs");
        let archive = temp.path().join("archive");
        fs::create_dir(&blobs)?;
        fs::create_dir(&archive)?;
        Ok(Self {
            temp,
            blobs,
            archive,
        })
    }

    fn stage(
        &self,
        root: &Path,
        src: &Directory,
        manifest: &BundleManifest,
        bytes: &[u8],
    ) -> Result<()> {
        for b in
            blob_index(manifest.assets.iter().map(|(name, b)| (name.as_str(), *b)))?.into_values()
        {
            let name = encode_hex(b.sha256);
            let dest = self.blobs.join(&name);
            let file = open(src, &name)?;
            if let Some(existing) = record::open(&root.join("blobs").join(&name))? {
                verify_blob(existing, b)?;
                verify_blob(file, b)?;
            } else if dest.try_exists()? {
                verify_blob(file, b)?;
            } else {
                let mut out = File::create_new(dest)?;
                transfer_blob(file, b, &mut out)?;
                sync_object(&out)?;
            }
        }
        persist(&self.archive.join(digest(bytes)), bytes)
    }

    fn commit(self, root: &Path, index: &Index, at: u64, until: u64) -> Result<()> {
        let bytes = serde_json::to_vec(index)?;
        if bytes.len() > INDEX_LIMIT {
            return Err(invalid("release history exceeds 64 MiB"));
        }
        persist(&self.temp.path().join("index.json"), &bytes)?;
        let index_hash = digest(&bytes);
        let serving = self.temp.path().join(&index_hash);
        fs::create_dir(&serving)?;
        for source in [&self.archive, &self.blobs] {
            let destination = root.join(source.file_name().unwrap());
            fs::create_dir_all(&destination)?;
            for entry in fs::read_dir(source)? {
                let entry = entry?;
                let path = destination.join(entry.file_name());
                if path.try_exists()? {
                    if source != &self.archive
                        || digest(&input(&path)?) != entry.file_name().to_string_lossy()
                    {
                        return Err(invalid("origin object collision"));
                    }
                } else {
                    fs::rename(entry.path(), path)?;
                }
            }
            record::sync_dir(&destination)?;
        }
        for (name, route) in &index.routes {
            let head = route.heads.last().ok_or_else(|| invalid("empty history"))?;
            let linked = serving.join(format!("{name}.json"));
            fs::hard_link(root.join("archive").join(head), &linked)?;
            if digest(&input(&linked)?) != *head {
                return Err(invalid(format!(
                    "route {name}: linked head differs from index"
                )));
            }
        }
        symlink("../../blobs", serving.join("blobs"))?;
        record::sync_dir(&serving)?;
        let link = self.temp.path().join("switch");
        let dir = self
            .temp
            .path()
            .file_name()
            .ok_or_else(|| invalid("missing snapshot name"))?;
        symlink(Path::new(dir).join(index_hash), &link)?;
        record::sync_dir(self.temp.path())?;
        record::sync_dir(root)?;
        File::open(self.temp.path().join("index.json"))?.sync_all()?;
        check_time(at, until, clock()?)?;
        // On an ambiguous failure leave a complete generation for inspection.
        // Dropping the temporary directory after rename would break live reads.
        let _ = self.temp.keep();
        fs::rename(link, root.join("current"))?;
        record::sync_dir(root)
    }
}

fn check_time(at: u64, until: u64, now: u64) -> Result<()> {
    if now < at || now >= until {
        return Err(invalid(
            "clock moved backwards or the set expired during preparation",
        ));
    }
    Ok(())
}

struct Candidate<'a> {
    path: &'a Path,
    bytes: &'a [u8],
    recovery: &'a Path,
    initial: &'a [u8],
    app: &'a DeliveryBootstrap,
    past: &'a [String],
    shared: &'a [Shared],
}

impl Candidate<'_> {
    fn verify(&self, root: &Path, output: Option<&Output>, now: u64) -> Result<u64> {
        let v = self.app.schema_version;
        let config = self.app.into_host_config(
            PathBuf::new(),
            PathBuf::new(),
            Schema {
                min_read: v,
                max_read: v,
                writes: v,
            },
            Default::default(),
        );
        let state = config.bootstrap.into_trust_state();
        let meta: SignedUpdateMetadata = serde_json::from_slice(self.bytes)?;
        if !meta.root_chain.is_empty() {
            return Err(invalid("release sets require a fixed bootstrap root"));
        }
        let current = authenticate(&state, &meta, now)?;
        let (id, new) = verify_head(&current, meta.manifest.as_bytes(), &config.envelope)?;
        for item in self.shared {
            if !new
                .assets
                .get(&item.asset)
                .is_some_and(|b| encode_hex(b.sha256) == item.sha256)
            {
                return Err(invalid(format!(
                    "signed head omits or differs on shared asset {}",
                    item.asset
                )));
            }
        }
        let src = blobs(self.path)?;
        let new_state = evolution(&src, &new)?;
        let check = |data: &[u8], dir: Directory| -> Result<()> {
            let prior: SignedUpdateMetadata = serde_json::from_slice(data)?;
            let verified = historical(&state, &prior, now)?;
            let (old_id, old) =
                verify_head(&verified, prior.manifest.as_bytes(), &config.envelope)?;
            check_advance(old_id, &prior, &verified, id, &meta, now)?;
            content(&dir, &old, None)?;
            check_data(v, &old, &new, &evolution(&dir, &old)?, &new_state)
        };
        check(self.initial, blobs(self.recovery)?)?;
        for head in self.past {
            let bytes = input(&root.join("archive").join(head))?;
            if digest(&bytes) != *head {
                return Err(invalid("published predecessor differs from index"));
            }
            check(&bytes, Directory::open(&root.join("blobs"))?)?;
        }
        if let Some(out) = output {
            out.stage(root, &src, &new, self.bytes)?;
        } else {
            content(&src, &new, None)?;
        }
        let mut until = current.root.expires_at.min(current.targets.expires_at);
        if let Some(ts) = meta.timestamp {
            until = until.min(
                exact_trust::parse_timestamp(ts.as_bytes())
                    .map_err(Error::Trust)?
                    .1
                    .expires_at,
            );
        }
        Ok(until)
    }
}

fn relative(file: &Path, path: &Path) -> PathBuf {
    file.parent().unwrap_or(Path::new(".")).join(path)
}

fn valid_name(name: &str) -> bool {
    (1..=96).contains(&name.len())
        && name
            .bytes()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-')
}

fn membership(plan: &Plan, fleet: Vec<Member>) -> Result<BTreeMap<String, Member>> {
    let mut routes = BTreeMap::new();
    for member in fleet {
        if !valid_name(&member.route) || routes.insert(member.route.clone(), member).is_some() {
            return Err(invalid("invalid or duplicate inventory route"));
        }
    }
    let mut shared = BTreeSet::new();
    for item in &plan.shared {
        if !shared.insert(&item.asset) {
            return Err(invalid("duplicate shared asset"));
        }
    }
    let mut selected = BTreeSet::new();
    for name in plan.changes.iter().map(|c| &c.route).chain(&plan.exclude) {
        if !routes.contains_key(name) || !selected.insert(name) {
            return Err(invalid(format!("unknown or duplicate route {name}")));
        }
    }
    if plan.changes.is_empty() || selected.len() != routes.len() {
        return Err(invalid(
            "supply a change or explicit exclusion for every route and at least one change",
        ));
    }
    Ok(routes)
}

/// Check without writing, or publish only the approved comparison. A caller
/// pinning a fleet requires the complete inventory and pinned enrollment files.
pub fn release_set(
    path: &Path,
    root: &Path,
    fleet_sha256: Option<&str>,
    publish: Option<&str>,
) -> Result<SetReceipt> {
    let raw = document(path)?;
    let plan: Plan = serde_json::from_slice(&raw)?;
    let inventory = relative(path, &plan.fleet);
    let bytes = document(&inventory)?;
    let fleet = digest(&bytes);
    if fleet_sha256.is_some_and(|pin| pin != fleet || !plan.exclude.is_empty()) {
        return Err(invalid(
            "whole-fleet publication requires the pinned inventory and no exclusions",
        ));
    }
    let members = membership(&plan, serde_json::from_slice(&bytes)?)?;
    let _writer = if publish.is_some() {
        fs::create_dir_all(root)?;
        Some(record::transaction(root)?)
    } else {
        None
    };
    let mut index = current(root)?;
    let mut scopes: BTreeSet<_> = index.routes.values().map(|r| r.scope.clone()).collect();
    let replay = publish.is_some_and(|expected| {
        plan.changes.iter().all(|c| {
            index
                .routes
                .get(&c.route)
                .is_some_and(|r| r.approval == expected)
        })
    });
    let output = publish
        .filter(|_| !replay)
        .map(|_| Output::new(root))
        .transpose()?;
    let mut inputs = vec![];
    let mut predecessors = vec![];
    let now = clock()?;
    let mut until = u64::MAX;
    for change in &plan.changes {
        let name = &change.route;
        let member = &members[name];
        let mut process = || -> Result<()> {
            let bootstrap = input(&relative(&inventory, &member.bootstrap))?;
            let recovery = relative(&inventory, &member.recovery);
            let initial = input(&recovery)?;
            let candidate = relative(path, &change.candidate);
            let bytes = input(&candidate)?;
            let boot_hash = digest(&bootstrap);
            let initial_hash = digest(&initial);
            let head = digest(&bytes);
            inputs.push((boot_hash.clone(), initial_hash.clone(), head.clone()));
            if replay {
                return Ok(());
            }
            for (pin, hash) in [
                (&member.bootstrap_sha256, &boot_hash),
                (&member.recovery_sha256, &initial_hash),
            ] {
                if pin.as_ref().map_or(fleet_sha256.is_some(), |p| p != hash) {
                    return Err(invalid("missing or changed enrollment digest"));
                }
            }
            let (app, _) = DeliveryBootstrap::parse_for_launch(&bootstrap)?;
            let suffix = format!("/{name}.json");
            let prefix = app
                .origin
                .strip_suffix(&suffix)
                .filter(|s| s.contains("://"))
                .ok_or_else(|| invalid("bootstrap URL does not match the route"))?;
            if index.prefix.is_empty() {
                index.prefix = prefix.into();
            }
            if index.prefix != prefix {
                return Err(invalid("routes need one common origin directory"));
            }
            let scope = (app.domain.clone(), app.channel.clone(), app.target.clone());
            let route = match index.routes.entry(name.clone()) {
                std::collections::btree_map::Entry::Occupied(e) => e.into_mut(),
                std::collections::btree_map::Entry::Vacant(e) => {
                    if !scopes.insert(scope.clone()) {
                        return Err(invalid("signed stream already bound to another route"));
                    }
                    e.insert(Route {
                        scope,
                        bootstrap: boot_hash.clone(),
                        recovery: initial_hash.clone(),
                        heads: vec![],
                        approval: String::new(),
                        intent: String::new(),
                    })
                }
            };
            if route.bootstrap != boot_hash || route.recovery != initial_hash {
                return Err(invalid(
                    "bootstrap or initial recovery differs from enrollment",
                ));
            }
            predecessors.push(digest(&serde_json::to_vec(&route.heads)?));
            let proposed = Candidate {
                path: &candidate,
                bytes: &bytes,
                recovery: &recovery,
                initial: &initial,
                app: &app,
                past: &route.heads,
                shared: &plan.shared,
            };
            until = until.min(proposed.verify(root, output.as_ref(), now)?);
            route.heads.push(head);
            Ok(())
        };
        process().map_err(|e| invalid(format!("route {name}: {e}")))?;
    }
    let intent = digest(&serde_json::to_vec(&(
        "exact-set-v1",
        digest(&raw),
        &fleet,
        fleet_sha256.is_some(),
        inputs,
    ))?);
    let mut comparison = digest(&serde_json::to_vec(&(&intent, predecessors))?);
    if let Some(expected) = publish {
        if replay {
            if plan
                .changes
                .iter()
                .any(|c| index.routes[&c.route].intent != intent)
            {
                return Err(Error::CompatibilityReceipt);
            }
            comparison = expected.to_owned();
        } else if expected != comparison {
            return Err(Error::CompatibilityReceipt);
        }
    }
    if let Some(output) = output {
        for change in &plan.changes {
            let route = index.routes.get_mut(&change.route).unwrap();
            route.approval = comparison.clone();
            route.intent = intent.clone();
        }
        output.commit(root, &index, now, until)?;
    } else if !replay {
        check_time(now, until, clock()?)?;
    }
    Ok(SetReceipt {
        comparison,
        fleet_sha256: fleet,
        changed: plan.changes.len(),
        excluded: plan.exclude.len(),
        unchanged: replay,
    })
}

#[cfg(test)]
mod tests {
    #[test]
    fn expiry_during_preparation_refuses_the_switch() {
        assert!(super::check_time(5, 10, 9).is_ok());
        assert!(super::check_time(5, 10, 10).is_err());
        assert!(super::check_time(5, 10, 4).is_err());
    }
}
