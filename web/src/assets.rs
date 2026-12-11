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

/// Extract local `assets/...` string literals reachable from dynamic `ImageSource` bindings
/// (following derives, slots, action writes, component props, enclosing region subjects, and
/// baked resource data), leaving unrelated UI text literals untouched.
fn dynamic_asset_sources(
    plan: &Plan,
    dynamic_bindings: &[(usize, exact_plan::Code)],
) -> Vec<String> {
    use exact_plan::{Opcode, RegionKind, StrId};
    use std::collections::BTreeSet;

    fn push_candidate(out: &mut Vec<String>, s: &str) {
        if s.starts_with("//") {
            return;
        }
        let trimmed = s.trim_start_matches('/').split(['?', '#']).next().unwrap();
        if trimmed.starts_with("assets/")
            && trimmed.len() > "assets/".len()
            && !trimmed.ends_with('/')
        {
            out.push(s.to_owned());
        }
    }

    fn scan_value(val: &exact_plan::Value, out: &mut Vec<String>) {
        if let Some(s) = val.as_str() {
            push_candidate(out, s);
            return;
        }
        match val {
            exact_plan::Value::Option(Some(inner)) => scan_value(inner, out),
            exact_plan::Value::List(items) | exact_plan::Value::Record(items) => {
                for item in items.iter() {
                    scan_value(item, out);
                }
            }
            _ => {}
        }
    }

    struct Walker<'a> {
        plan: &'a Plan<'a>,
        pending: Vec<(exact_plan::Code, Option<exact_plan::ArmsId>)>,
        seen_code: BTreeSet<(u32, u32)>,
        seen_arms: BTreeSet<u32>,
    }

    impl<'a> Walker<'a> {
        fn enqueue_code(&mut self, code: exact_plan::Code, arm: Option<exact_plan::ArmsId>) {
            if code.len > 0 && self.seen_code.insert((code.offset, code.len)) {
                self.pending.push((code, arm));
            }
        }

        fn enclosing_arm(
            &self,
            mut arm: Option<exact_plan::ArmsId>,
            mut parent: Option<exact_plan::NodesId>,
        ) -> Option<exact_plan::ArmsId> {
            while arm.is_none() {
                let p = parent?;
                let pn = self.plan.node(p);
                arm = pn.arm;
                parent = pn.parent;
            }
            arm
        }

        fn enqueue_arm_chain(&mut self, start_arm: Option<exact_plan::ArmsId>) {
            let mut cur = start_arm;
            while let Some(arm_id) = cur {
                if !self.seen_arms.insert(arm_id.0) {
                    break;
                }
                let region_id = self.plan.arms[arm_id.0 as usize].region;
                let region = &self.plan.regions[region_id.0 as usize];
                let region_arm = self.enclosing_arm(region.arm, region.parent);
                if matches!(region.kind, RegionKind::Each | RegionKind::Match) {
                    self.enqueue_code(region.subject, region_arm);
                }
                cur = region_arm;
            }
        }
    }

    let mut w = Walker {
        plan,
        pending: Vec::new(),
        seen_code: BTreeSet::new(),
        seen_arms: BTreeSet::new(),
    };
    let mut seen_slots: BTreeSet<u32> = BTreeSet::new();
    let mut seen_derives: BTreeSet<u32> = BTreeSet::new();
    let mut seen_resources: BTreeSet<u32> = BTreeSet::new();
    let mut out = Vec::new();

    // Map component_def prop derive id -> all argument expressions passed at component_uses sites.
    let mut prop_use_args: BTreeMap<u32, Vec<(exact_plan::Code, Option<exact_plan::ArmsId>)>> =
        BTreeMap::new();
    for u in &plan.component_uses {
        let def = &plan.component_defs[u.def.0 as usize];
        let use_arm = w.enclosing_arm(u.arm, u.parent);
        for (prop_id, arg_id) in def.props.iter().zip(u.args.iter()) {
            prop_use_args
                .entry(prop_id.0)
                .or_default()
                .push((plan.args[arg_id.0 as usize].expr, use_arm));
        }
    }

    // Index handlers by action id along with their enclosing arm so `LoadItem`/`LoadBound` in handler args resolves.
    let mut action_handler_args: BTreeMap<
        u32,
        Vec<(exact_plan::Code, Option<exact_plan::ArmsId>)>,
    > = BTreeMap::new();
    for (_, node) in plan.view_nodes() {
        if node.handlers.is_empty() {
            continue;
        }
        let h_arm = w.enclosing_arm(node.arm, node.parent);
        for hid in node.handlers.iter() {
            let h = plan.handler(hid);
            for arg_id in h.args.iter() {
                action_handler_args
                    .entry(h.action.0)
                    .or_default()
                    .push((plan.args[arg_id.0 as usize].expr, h_arm));
            }
        }
    }

    for &(node_idx, code) in dynamic_bindings {
        let node = plan.node(exact_plan::NodesId(node_idx as u32));
        let arm = w.enclosing_arm(node.arm, node.parent);
        w.enqueue_code(code, arm);
        w.enqueue_arm_chain(arm);
    }

    while let Some((code, arm)) = w.pending.pop() {
        let ops: Vec<_> = exact_plan::bytecode::instructions(plan.code(code))
            .flatten()
            .collect();
        let has_concat = ops.iter().any(|ins| ins.op == Opcode::Concat);
        for ins in ops {
            match ins.op {
                Opcode::Str if !has_concat => {
                    push_candidate(&mut out, plan.str(StrId(ins.args[0] as u32)));
                }
                Opcode::LoadDerive => {
                    let id = ins.args[0] as u32;
                    if seen_derives.insert(id) {
                        if let Some(d) = plan.derives.get(id as usize) {
                            w.enqueue_code(d.body, d.owner);
                            w.enqueue_arm_chain(d.owner);
                        }
                        if let Some(use_args) = prop_use_args.get(&id) {
                            for &(arg_code, arg_arm) in use_args {
                                w.enqueue_code(arg_code, arg_arm);
                                w.enqueue_arm_chain(arg_arm);
                            }
                        }
                    }
                }
                Opcode::LoadSlot => {
                    let id = ins.args[0] as u32;
                    if seen_slots.insert(id) {
                        if let Some(slot) = plan.slots.get(id as usize) {
                            w.enqueue_code(slot.init, slot.owner);
                            w.enqueue_arm_chain(slot.owner);
                        }
                        // Include any action body that writes this slot (and its handler arguments).
                        for (action_idx, action) in plan.actions.iter().enumerate() {
                            if action
                                .writes
                                .iter()
                                .any(|w| plan.writes[w.0 as usize].slot.0 == id)
                            {
                                w.enqueue_code(action.body, None);
                                if let Some(hargs) = action_handler_args.get(&(action_idx as u32)) {
                                    for &(arg_code, arg_arm) in hargs {
                                        w.enqueue_code(arg_code, arg_arm);
                                        w.enqueue_arm_chain(arg_arm);
                                    }
                                }
                            }
                        }
                    }
                }
                Opcode::LoadResource => {
                    let id = ins.args[0] as u32;
                    if seen_resources.insert(id) {
                        if let Some(res) = plan.resources.get(id as usize) {
                            if res.initial.len > 0 {
                                if let Ok(v) =
                                    exact_plan::Value::from_bytes(plan.bytes(res.initial))
                                {
                                    scan_value(&v, &mut out);
                                }
                            }
                            if res.placeholder_value.len > 0 {
                                if let Ok(v) =
                                    exact_plan::Value::from_bytes(plan.bytes(res.placeholder_value))
                                {
                                    scan_value(&v, &mut out);
                                }
                            }
                            if let Some(ph) = res.placeholder {
                                if let Some(ph_res) = plan.resources.get(ph.0 as usize) {
                                    if ph_res.initial.len > 0 {
                                        if let Ok(v) = exact_plan::Value::from_bytes(
                                            plan.bytes(ph_res.initial),
                                        ) {
                                            scan_value(&v, &mut out);
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
                Opcode::LoadItem | Opcode::LoadBound => {
                    w.enqueue_arm_chain(arm);
                }
                _ => {}
            }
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
    let mut dynamic_bindings: Vec<(usize, exact_plan::Code)> = Vec::new();
    for (node_idx, node) in plan.view_nodes() {
        for bid in node.bindings.iter() {
            let binding = plan.binding(bid);
            if binding.kind != BindingKind::Prop || binding.id != PropId::ImageSource as u16 {
                continue;
            }
            match crate::lowering::lower(plan, binding.expr) {
                Ok(crate::lowering::Body {
                    value: crate::lowering::Expr::Text(source),
                    ..
                }) => sources.push(source),
                _ => dynamic_bindings.push((node_idx, binding.expr)),
            }
        }
    }
    if !dynamic_bindings.is_empty() {
        sources.extend(dynamic_asset_sources(plan, &dynamic_bindings));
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
