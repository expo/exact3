//! Referenced local asset bytes are published under their authored names.
use crate::plan::Plan;
use exact_kernel_style::PropId;
use exact_plan::{
    bytecode::{instructions, MAX_VALUE_DEPTH},
    ActionsId, ArmsId, BindingKind, Code, ComponentUsesId, NodesId, Opcode, RegionKind, Stdlib,
    StrId, TypesId, Value,
};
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

fn local_asset_literal(s: &str) -> bool {
    if s.starts_with("//") {
        return false;
    }
    let trimmed = s.trim_start_matches('/').split(['?', '#']).next().unwrap();
    trimmed.starts_with("assets/") && trimmed.len() > "assets/".len() && !trimmed.ends_with('/')
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Default)]
enum CaseTransform {
    #[default]
    Identity,
    Lower,
    Upper,
}

impl CaseTransform {
    fn apply(self, s: &str) -> String {
        match self {
            Self::Identity => s.to_owned(),
            Self::Lower => s.to_lowercase(),
            Self::Upper => s.to_uppercase(),
        }
    }

    fn compose(self, outer: Self) -> Self {
        match outer {
            Self::Identity => self,
            Self::Lower | Self::Upper => outer,
        }
    }
}

#[derive(Clone, Default)]
struct AssetFlow {
    /// Local `assets/...` string literals that may appear in this value (or inside a list/record/option
    /// built from it), excluding literals consumed by `Concat` or comparison/predicate operations.
    strings: BTreeSet<String>,
    /// True when this expression represents a query/fragment suffix (starting with `?` or `#`, or
    /// a concatenation starting with one), used to preserve `lhs` across `lhs + "?v=..."`.
    url_suffix: bool,
    /// True when this expression already holds a local asset path followed by `?` or `#` (either a
    /// literal like `"assets/hero.svg?v="` or a `Concat` with a `url_suffix`), so left-associative
    /// template continuations like `${path}?v=${ver}` preserve `lhs` instead of dropping it.
    has_query_or_fragment: bool,
    /// Per-field flows when this value is constructed by `Opcode::Record` (preserving field
    /// precision for `Opcode::Field` so unrelated record fields like `id`/`note` don't pollute
    /// `ImageSource`).
    fields: BTreeMap<u16, AssetFlow>,
    /// Handler/action parameter indices (`LoadParam`) plus projected field path and case transform.
    params: BTreeSet<(u16, Vec<u16>, CaseTransform)>,
    /// Data sources (derives, slots, resources, enclosing Each/Match regions) plus projected
    /// field path and case transform flowing into this value.
    derives: BTreeSet<(u32, Vec<u16>, CaseTransform)>,
    slots: BTreeSet<(u32, Vec<u16>, CaseTransform)>,
    resources: BTreeSet<(u32, Vec<u16>, CaseTransform)>,
    items: BTreeSet<(u16, bool, Vec<u16>, CaseTransform)>,
}

const MAX_FIELD_PATH_DEPTH: usize = MAX_VALUE_DEPTH as usize;

fn push_field_path(mut path: Vec<u16>, field_idx: u16) -> Vec<u16> {
    if path.len() < MAX_FIELD_PATH_DEPTH {
        path.push(field_idx);
    }
    path
}

impl AssetFlow {
    fn extend_from(&mut self, other: &Self) -> bool {
        let mut changed = false;
        if other.url_suffix && !self.url_suffix {
            self.url_suffix = true;
            changed = true;
        }
        if other.has_query_or_fragment && !self.has_query_or_fragment {
            self.has_query_or_fragment = true;
            changed = true;
        }
        for s in &other.strings {
            changed |= self.strings.insert(s.clone());
        }
        for (&idx, field_flow) in &other.fields {
            changed |= self.fields.entry(idx).or_default().extend_from(field_flow);
        }
        for p in &other.params {
            changed |= self.params.insert(p.clone());
        }
        for d in &other.derives {
            changed |= self.derives.insert(d.clone());
        }
        for s in &other.slots {
            changed |= self.slots.insert(s.clone());
        }
        for r in &other.resources {
            changed |= self.resources.insert(r.clone());
        }
        for i in &other.items {
            changed |= self.items.insert(i.clone());
        }
        changed
    }

    /// Flatten all field flows into a single `AssetFlow` (used when an unprojected value is
    /// returned or stored without an outer field selection).
    fn flatten_fields(&self) -> Self {
        let mut out = Self {
            strings: self.strings.clone(),
            url_suffix: false,
            has_query_or_fragment: false,
            fields: BTreeMap::new(),
            params: self.params.clone(),
            derives: self.derives.clone(),
            slots: self.slots.clone(),
            resources: self.resources.clone(),
            items: self.items.clone(),
        };
        for field_flow in self.fields.values() {
            let flat = field_flow.flatten_fields();
            out.extend_from(&flat);
        }
        out
    }

    /// Select field `field_idx` from this flow: uses exact per-field flow for constructed
    /// records, and appends `field_idx` onto upstream producers (slots/derives/resources/items/params)
    /// so `p.file` only inspects field `file` when resolving `p`'s producer.
    fn select_field(&self, field_idx: u16) -> Self {
        let mut out = Self {
            strings: self.strings.clone(),
            url_suffix: false,
            has_query_or_fragment: false,
            fields: BTreeMap::new(),
            params: self
                .params
                .iter()
                .map(|(id, p, c)| (*id, push_field_path(p.clone(), field_idx), *c))
                .collect(),
            derives: self
                .derives
                .iter()
                .map(|(id, p, c)| (*id, push_field_path(p.clone(), field_idx), *c))
                .collect(),
            slots: self
                .slots
                .iter()
                .map(|(id, p, c)| (*id, push_field_path(p.clone(), field_idx), *c))
                .collect(),
            resources: self
                .resources
                .iter()
                .map(|(id, p, c)| (*id, push_field_path(p.clone(), field_idx), *c))
                .collect(),
            items: self
                .items
                .iter()
                .map(|(d, is_item, p, c)| (*d, *is_item, push_field_path(p.clone(), field_idx), *c))
                .collect(),
        };
        if let Some(selected) = self.fields.get(&field_idx) {
            out.extend_from(selected);
        }
        out
    }

    /// Apply an outer field path (when this flow is returned by a derive/slot/param/subject whose
    /// consumer selects `path`): selects from `fields` if constructed locally, and preserves
    /// inner-to-outer order (`inner_path ++ remaining_outer_path`) for upstream producers.
    fn apply_path(&self, path: &[u16]) -> Self {
        let mut cur = self.clone();
        for &idx in path {
            cur = cur.select_field(idx);
        }
        cur
    }

    fn clear_url_flags(&mut self) {
        self.url_suffix = false;
        self.has_query_or_fragment = false;
    }

    fn has_any_source(&self) -> bool {
        !self.strings.is_empty()
            || !self.params.is_empty()
            || !self.derives.is_empty()
            || !self.slots.is_empty()
            || !self.resources.is_empty()
            || !self.items.is_empty()
    }

    fn apply_case(&mut self, case: CaseTransform) {
        if case == CaseTransform::Identity {
            return;
        }
        let transformed: BTreeSet<String> = self
            .strings
            .iter()
            .map(|s| case.apply(s))
            .filter(|s| local_asset_literal(s))
            .collect();
        self.strings = transformed;
        self.params = self
            .params
            .iter()
            .map(|(id, p, c)| (*id, p.clone(), c.compose(case)))
            .collect();
        self.derives = self
            .derives
            .iter()
            .map(|(id, p, c)| (*id, p.clone(), c.compose(case)))
            .collect();
        self.slots = self
            .slots
            .iter()
            .map(|(id, p, c)| (*id, p.clone(), c.compose(case)))
            .collect();
        self.resources = self
            .resources
            .iter()
            .map(|(id, p, c)| (*id, p.clone(), c.compose(case)))
            .collect();
        self.items = self
            .items
            .iter()
            .map(|(d, is_item, p, c)| (*d, *is_item, p.clone(), c.compose(case)))
            .collect();
    }
}

fn stdlib_preserves_asset_strings(f: Stdlib) -> Option<bool> {
    match f {
        Stdlib::Slice
        | Stdlib::First
        | Stdlib::At
        | Stdlib::SortBy
        | Stdlib::Trim
        | Stdlib::ToString
        | Stdlib::ToLowerCase
        | Stdlib::ToUpperCase
        | Stdlib::Flat => Some(false),
        Stdlib::Concat => Some(true),
        _ => None,
    }
}

fn collect_value_assets(
    value: &Value,
    field_path: &[u16],
    case: CaseTransform,
    out: &mut Vec<String>,
) {
    match value {
        Value::HeapStr(_) | Value::InlineStr(_) if field_path.is_empty() => {
            if let Some(s) = value.as_str() {
                let candidate = case.apply(s);
                if local_asset_literal(&candidate) {
                    out.push(candidate);
                }
            }
        }
        Value::Option(Some(inner)) => collect_value_assets(inner, field_path, case, out),
        Value::List(items) => {
            for item in items.iter() {
                collect_value_assets(item, field_path, case, out);
            }
        }
        Value::Record(fields) => {
            if let Some((&idx, rest)) = field_path.split_first() {
                if let Some(field) = fields.get(idx as usize) {
                    collect_value_assets(field, rest, case, out);
                }
            } else {
                for field in fields.iter() {
                    collect_value_assets(field, &[], case, out);
                }
            }
        }
        _ => {}
    }
}

struct BodyFlow {
    returned: AssetFlow,
    stored: BTreeMap<u32, AssetFlow>,
}

fn analyze_flow(plan: &Plan, code: Code) -> Option<BodyFlow> {
    let insns = instructions(plan.code(code))
        .collect::<Result<Vec<_>, _>>()
        .ok()?;
    let pc_map: BTreeMap<usize, usize> = insns
        .iter()
        .enumerate()
        .map(|(i, ins)| (ins.pc, i))
        .collect();
    let mut stored: BTreeMap<u32, AssetFlow> = BTreeMap::new();
    let returned = analyze_flow_range(plan, &insns, &pc_map, 0, insns.len(), &[], &mut stored);
    Some(BodyFlow { returned, stored })
}

fn join_flow_vec(cur: &mut Vec<AssetFlow>, incoming: &[AssetFlow]) -> bool {
    let mut changed = false;
    if cur.len() < incoming.len() {
        cur.resize_with(incoming.len(), AssetFlow::default);
        changed = true;
    }
    for (c, i) in cur.iter_mut().zip(incoming.iter()) {
        changed |= c.extend_from(i);
    }
    changed
}

fn analyze_flow_range(
    plan: &Plan,
    insns: &[exact_plan::bytecode::Instruction],
    pc_map: &BTreeMap<usize, usize>,
    start: usize,
    end: usize,
    init_locals: &[AssetFlow],
    stored: &mut BTreeMap<u32, AssetFlow>,
) -> AssetFlow {
    if start >= end {
        return AssetFlow::default();
    }
    // Only retain saved states at explicit jump targets (join points) to avoid quadratic
    // stack cloning across long straight-line list/record literals.
    let len = end - start;
    let mut is_join = vec![false; len];
    for ins in &insns[start..end] {
        if matches!(
            ins.op,
            Opcode::Jump | Opcode::JumpIfFalse | Opcode::JumpIfNone
        ) {
            if let Some(&target) = pc_map.get(&(ins.args[0] as usize)) {
                if target >= start && target < end {
                    is_join[target - start] = true;
                }
            }
        }
    }
    let mut states: Vec<Option<(Vec<AssetFlow>, Vec<AssetFlow>)>> = vec![None; len];
    let mut worklist: Vec<(usize, Vec<AssetFlow>, Vec<AssetFlow>)> =
        vec![(start, Vec::new(), init_locals.to_vec())];
    let mut returned = AssetFlow::default();

    let enqueue_edge = |states: &mut Vec<Option<(Vec<AssetFlow>, Vec<AssetFlow>)>>,
                        worklist: &mut Vec<(usize, Vec<AssetFlow>, Vec<AssetFlow>)>,
                        returned: &mut AssetFlow,
                        target: usize,
                        in_stack: Vec<AssetFlow>,
                        in_locals: Vec<AssetFlow>| {
        if target == end {
            if let Some(top) = in_stack.last() {
                returned.extend_from(top);
            }
            return;
        }
        if target < start || target > end {
            return;
        }
        if !is_join[target - start] {
            worklist.push((target, in_stack, in_locals));
            return;
        }
        let slot = &mut states[target - start];
        match slot {
            None => {
                *slot = Some((in_stack.clone(), in_locals.clone()));
                worklist.push((target, in_stack, in_locals));
            }
            Some((cur_stack, cur_locals)) => {
                let changed =
                    join_flow_vec(cur_stack, &in_stack) | join_flow_vec(cur_locals, &in_locals);
                if changed {
                    worklist.push((target, cur_stack.clone(), cur_locals.clone()));
                }
            }
        }
    };

    while let Some((mut idx, mut stack, mut locals)) = worklist.pop() {
        while idx < end {
            let ins = insns[idx];
            let a0 = ins.args[0];
            let mut next_idx = Some(idx + 1);

            match ins.op {
                Opcode::Number
                | Opcode::Bool
                | Opcode::None
                | Opcode::Unit
                | Opcode::LoadIndex
                | Opcode::PendingResource
                | Opcode::PendingMutation
                | Opcode::FailedResource
                | Opcode::FailedMutation
                | Opcode::CurrentResource
                | Opcode::HasMoreResource
                | Opcode::CappedResource
                | Opcode::FailedMoreResource
                | Opcode::FailureMoreResource
                | Opcode::PendingMoreResource
                | Opcode::FailureResource
                | Opcode::FailureMutation => stack.push(AssetFlow::default()),
                Opcode::Str => {
                    let mut f = AssetFlow::default();
                    let s = plan.str(StrId(a0 as u32));
                    if local_asset_literal(s) {
                        f.strings.insert(s.to_owned());
                        if s.contains(['?', '#']) {
                            f.has_query_or_fragment = true;
                        }
                    } else if s.starts_with('?') || s.starts_with('#') {
                        f.url_suffix = true;
                    }
                    stack.push(f);
                }
                Opcode::Some | Opcode::Unwrap => {
                    let mut v = stack.pop().unwrap_or_default();
                    v.clear_url_flags();
                    stack.push(v);
                }
                Opcode::Field => {
                    let v = stack.pop().unwrap_or_default();
                    stack.push(v.select_field(a0 as u16));
                }
                Opcode::LoadSlot => {
                    let mut f = AssetFlow::default();
                    f.slots
                        .insert((a0 as u32, Vec::new(), CaseTransform::Identity));
                    stack.push(f);
                }
                Opcode::LoadDerive => {
                    let mut f = AssetFlow::default();
                    f.derives
                        .insert((a0 as u32, Vec::new(), CaseTransform::Identity));
                    stack.push(f);
                }
                Opcode::LoadResource => {
                    let mut f = AssetFlow::default();
                    f.resources
                        .insert((a0 as u32, Vec::new(), CaseTransform::Identity));
                    stack.push(f);
                }
                Opcode::LoadParam => {
                    let mut f = AssetFlow::default();
                    f.params
                        .insert((a0 as u16, Vec::new(), CaseTransform::Identity));
                    stack.push(f);
                }
                Opcode::LoadItem => {
                    let mut f = AssetFlow::default();
                    f.items
                        .insert((a0 as u16, true, Vec::new(), CaseTransform::Identity));
                    stack.push(f);
                }
                Opcode::LoadBound => {
                    let mut f = AssetFlow::default();
                    f.items
                        .insert((a0 as u16, false, Vec::new(), CaseTransform::Identity));
                    stack.push(f);
                }
                Opcode::Record => {
                    let count = plan.type_(TypesId(a0 as u32)).fields.len as usize;
                    let mut fields = BTreeMap::new();
                    for fi in (0..count).rev() {
                        if let Some(mut v) = stack.pop() {
                            v.clear_url_flags();
                            fields.insert(fi as u16, v);
                        }
                    }
                    stack.push(AssetFlow {
                        fields,
                        ..AssetFlow::default()
                    });
                }
                Opcode::List => {
                    let mut merged = AssetFlow::default();
                    for _ in 0..(a0 as usize) {
                        if let Some(mut v) = stack.pop() {
                            v.clear_url_flags();
                            merged.extend_from(&v);
                        }
                    }
                    stack.push(merged);
                }
                Opcode::NativeProps => {
                    for _ in 0..(a0 as usize * 2) {
                        stack.pop();
                    }
                    stack.push(AssetFlow::default());
                }
                Opcode::Concat => {
                    let rhs = stack.pop().unwrap_or_default();
                    let mut lhs = stack.pop().unwrap_or_default();
                    if lhs.has_query_or_fragment {
                        // Already past `?` or `#` on a local asset (e.g. `${path}?v=${ver}` or
                        // `assets/hero.svg?v=${ver}`): keep lhs unchanged across further suffixes.
                        lhs.url_suffix = false;
                        stack.push(lhs);
                    } else if rhs.url_suffix && lhs.has_any_source() {
                        // `${localAsset}?v=1` or `${localAsset}#frag`: preserve lhs and mark that
                        // its pathname is now fixed before `?`/`#`.
                        lhs.url_suffix = false;
                        lhs.has_query_or_fragment = true;
                        stack.push(lhs);
                    } else if lhs.url_suffix {
                        // `"?v=" + version` remains a URL suffix for an outer `${icon}${suffix}`.
                        stack.push(AssetFlow {
                            url_suffix: true,
                            ..AssetFlow::default()
                        });
                    } else {
                        stack.push(AssetFlow::default());
                    }
                }
                Opcode::Add
                | Opcode::Sub
                | Opcode::Mul
                | Opcode::Div
                | Opcode::Rem
                | Opcode::Eq
                | Opcode::Ne
                | Opcode::Lt
                | Opcode::Le
                | Opcode::Gt
                | Opcode::Ge => {
                    stack.pop();
                    stack.pop();
                    stack.push(AssetFlow::default());
                }
                Opcode::Neg | Opcode::Not => {
                    stack.pop();
                    stack.push(AssetFlow::default());
                }
                Opcode::Pop => {
                    stack.pop();
                }
                Opcode::StoreSlot => {
                    let v = stack.pop().unwrap_or_default();
                    stored.entry(a0 as u32).or_default().extend_from(&v);
                }
                Opcode::BindLocal => {
                    locals.push(stack.pop().unwrap_or_default());
                }
                Opcode::LoadLocal => {
                    stack.push(locals.get(a0 as usize).cloned().unwrap_or_default());
                }
                Opcode::DropLocal => {
                    locals.pop();
                }
                Opcode::Command => {
                    for _ in 0..(ins.args[1] as usize) {
                        stack.pop();
                    }
                }
                Opcode::Send => {
                    for _ in 0..(ins.args[2] as usize) {
                        stack.pop();
                    }
                }
                Opcode::Refresh | Opcode::MoreResource | Opcode::RetryResource => {}
                Opcode::Return => {
                    if let Some(top) = stack.pop() {
                        returned.extend_from(&top);
                    }
                    next_idx = None;
                }
                Opcode::Jump => {
                    let target = pc_map.get(&(a0 as usize)).copied().unwrap_or(end);
                    enqueue_edge(
                        &mut states,
                        &mut worklist,
                        &mut returned,
                        target,
                        stack,
                        locals,
                    );
                    break;
                }
                Opcode::JumpIfFalse => {
                    stack.pop();
                    let target = pc_map.get(&(a0 as usize)).copied().unwrap_or(end);
                    enqueue_edge(
                        &mut states,
                        &mut worklist,
                        &mut returned,
                        target,
                        stack.clone(),
                        locals.clone(),
                    );
                }
                Opcode::JumpIfNone => {
                    let target = pc_map.get(&(a0 as usize)).copied().unwrap_or(end);
                    enqueue_edge(
                        &mut states,
                        &mut worklist,
                        &mut returned,
                        target,
                        stack.clone(),
                        locals.clone(),
                    );
                }
                Opcode::Map | Opcode::Filter => {
                    let list_flow = stack.pop().unwrap_or_default();
                    let cb_end = pc_map.get(&(a0 as usize)).copied().unwrap_or(end);
                    let mut cb_locals = locals.clone();
                    cb_locals.push(list_flow.clone());
                    cb_locals.push(AssetFlow::default());
                    let cb_out = analyze_flow_range(
                        plan,
                        insns,
                        pc_map,
                        idx + 1,
                        cb_end,
                        &cb_locals,
                        stored,
                    );
                    stack.push(if ins.op == Opcode::Filter {
                        list_flow
                    } else {
                        cb_out
                    });
                    next_idx = Some(cb_end);
                }
                Opcode::Call => {
                    let Some(f) = Stdlib::from_wire(a0 as u8) else {
                        stack.push(AssetFlow::default());
                        idx += 1;
                        continue;
                    };
                    let arity = f.arity();
                    let mut args = Vec::with_capacity(arity);
                    for _ in 0..arity {
                        args.push(stack.pop().unwrap_or_default());
                    }
                    args.reverse();
                    let mut out = AssetFlow::default();
                    if let Some(all_args) = stdlib_preserves_asset_strings(f) {
                        if all_args {
                            for arg in &args {
                                out.extend_from(arg);
                            }
                        } else if let Some(first) = args.first() {
                            out.extend_from(first);
                        }
                    }
                    match f {
                        Stdlib::ToLowerCase => out.apply_case(CaseTransform::Lower),
                        Stdlib::ToUpperCase => out.apply_case(CaseTransform::Upper),
                        _ => {}
                    }
                    if !matches!(
                        f,
                        Stdlib::ToString | Stdlib::ToLowerCase | Stdlib::ToUpperCase
                    ) {
                        out.clear_url_flags();
                    }
                    stack.push(out);
                }
            }

            match next_idx {
                None => break,
                Some(next) if next >= end => {
                    if let Some(top) = stack.last() {
                        returned.extend_from(top);
                    }
                    break;
                }
                Some(next) if is_join[next - start] => {
                    enqueue_edge(
                        &mut states,
                        &mut worklist,
                        &mut returned,
                        next,
                        stack,
                        locals,
                    );
                    break;
                }
                Some(next) => {
                    idx = next;
                }
            }
        }
    }

    returned
}

struct AssetWalker<'a, 'b> {
    plan: &'a Plan<'b>,
    slot_owners: BTreeMap<exact_plan::RegionsId, ComponentUsesId>,
    slot_writer_actions: BTreeMap<u32, Vec<u32>>,
    action_flows: BTreeMap<u32, Option<BodyFlow>>,
    out: Vec<String>,
    seen_code: BTreeSet<(
        u32,
        u32,
        Option<ArmsId>,
        Option<ComponentUsesId>,
        Vec<u16>,
        CaseTransform,
    )>,
    seen_slots: BTreeSet<(u32, Vec<u16>, CaseTransform)>,
    seen_derives: BTreeSet<(u32, Option<ComponentUsesId>, Vec<u16>, CaseTransform)>,
    seen_resources: BTreeSet<(u32, Vec<u16>, CaseTransform)>,
    seen_regions: BTreeSet<(u32, Option<ComponentUsesId>, Vec<u16>, CaseTransform)>,
    seen_action_params: BTreeSet<(u32, u16, Option<ComponentUsesId>, Vec<u16>, CaseTransform)>,
    queue: Vec<(
        Code,
        Option<ArmsId>,
        Option<ComponentUsesId>,
        Vec<u16>,
        CaseTransform,
    )>,
}

impl<'a, 'b> AssetWalker<'a, 'b> {
    fn new(plan: &'a Plan<'b>, seeds: &[(Code, Option<ArmsId>)]) -> Self {
        let slot_owners = plan
            .component_use_frames
            .iter()
            .filter_map(|uf| Some((plan.arm(uf.slot_arm?).region, uf.use_id)))
            .collect();
        let mut slot_writer_actions: BTreeMap<u32, Vec<u32>> = BTreeMap::new();
        for (aid, action) in plan.actions.iter().enumerate() {
            if action.body.len == 0 {
                continue;
            }
            let mut recorded = false;
            for w in action.writes.iter() {
                let slot_id = plan.writes[w.0 as usize].slot.0;
                slot_writer_actions
                    .entry(slot_id)
                    .or_default()
                    .push(aid as u32);
                recorded = true;
            }
            if !recorded {
                if let Ok(insns) =
                    instructions(plan.code(action.body)).collect::<Result<Vec<_>, _>>()
                {
                    for ins in insns {
                        if ins.op == Opcode::StoreSlot {
                            slot_writer_actions
                                .entry(ins.args[0] as u32)
                                .or_default()
                                .push(aid as u32);
                        }
                    }
                }
            }
        }
        Self {
            plan,
            slot_owners,
            slot_writer_actions,
            action_flows: BTreeMap::new(),
            out: Vec::new(),
            seen_code: BTreeSet::new(),
            seen_slots: BTreeSet::new(),
            seen_derives: BTreeSet::new(),
            seen_resources: BTreeSet::new(),
            seen_regions: BTreeSet::new(),
            seen_action_params: BTreeSet::new(),
            queue: seeds
                .iter()
                .map(|&(code, arm)| (code, arm, None, Vec::new(), CaseTransform::Identity))
                .collect(),
        }
    }

    fn enclosing_use_arm(&self, parent: Option<NodesId>, arm: Option<ArmsId>) -> Option<ArmsId> {
        arm.or_else(|| parent.and_then(|n| crate::projection::enclosing_arm(self.plan, n)))
    }

    fn skip_slot_carriers(&self, mut arm: Option<ArmsId>) -> Option<ArmsId> {
        let mut hops = 0usize;
        while let Some(arm_id) = arm {
            let rid = self.plan.arm(arm_id).region;
            if let Some(&use_id) = self.slot_owners.get(&rid) {
                hops += 1;
                if hops > self.plan.component_use_frames.len() {
                    return None;
                }
                let u = self.plan.component_use(use_id);
                arm = self.enclosing_use_arm(u.parent, u.arm);
            } else {
                break;
            }
        }
        arm
    }

    fn step_outer_arm(&self, arm: ArmsId) -> Option<ArmsId> {
        let rid = self.plan.arm(arm).region;
        if let Some(&use_id) = self.slot_owners.get(&rid) {
            let u = self.plan.component_use(use_id);
            return self.enclosing_use_arm(u.parent, u.arm);
        }
        crate::projection::enclosing_region_arm(self.plan, self.plan.region(rid))
    }

    fn resolve_scope_arm(&self, arm: Option<ArmsId>, depth: u16) -> Option<ArmsId> {
        let mut cur = self.skip_slot_carriers(arm);
        for _ in 0..depth {
            cur = self.skip_slot_carriers(cur.and_then(|a| self.step_outer_arm(a)));
        }
        cur
    }

    fn enqueue_action_param(
        &mut self,
        action_id: ActionsId,
        param_idx: u16,
        use_ctx: Option<ComponentUsesId>,
        path: &[u16],
        case: CaseTransform,
    ) {
        let mut pending = vec![(action_id, param_idx, use_ctx)];
        while let Some((aid, pidx, active_use)) = pending.pop() {
            if !self
                .seen_action_params
                .insert((aid.0, pidx, active_use, path.to_vec(), case))
            {
                continue;
            }
            for (site, node) in self.plan.view_nodes() {
                if node.handlers.is_empty() {
                    continue;
                }
                let mut node_arm: Option<Option<ArmsId>> = None;
                for hid in node.handlers.iter() {
                    let h = self.plan.handler(hid);
                    if h.action == aid {
                        if let Some(arg) = h.args.iter().nth(pidx as usize) {
                            let arm = *node_arm.get_or_insert_with(|| {
                                crate::projection::enclosing_arm(self.plan, NodesId(site as u32))
                            });
                            self.queue.push((
                                self.plan.arg(arg).expr,
                                arm,
                                active_use,
                                path.to_vec(),
                                case,
                            ));
                        }
                    }
                }
            }
            for uf in &self.plan.component_use_frames {
                let u = self.plan.component_use(uf.use_id);
                let use_arm = self.enclosing_use_arm(u.parent, u.arm);
                let df = self.plan.def_frame(u.def);
                for (slot_idx, act_id) in uf.action_args.iter().enumerate() {
                    let ua = self.plan.component_use_action(act_id);
                    if ua.target != aid {
                        continue;
                    }
                    let curried = ua.curried.len as u16;
                    if pidx < curried {
                        if let Some(arg) = ua.curried.iter().nth(pidx as usize) {
                            self.queue.push((
                                self.plan.arg(arg).expr,
                                use_arm,
                                None,
                                path.to_vec(),
                                case,
                            ));
                        }
                    } else if let Some(prop_action) =
                        df.and_then(|df| df.action_props.iter().nth(slot_idx))
                    {
                        // Scope the forwarded prop_action back to `uf.use_id` so value props
                        // read inside that component's handler only resolve against this use.
                        pending.push((prop_action, pidx - curried, Some(uf.use_id)));
                    }
                }
            }
        }
    }

    fn project_flow(flow: &AssetFlow, path: &[u16], case: CaseTransform) -> AssetFlow {
        let mut out = flow.apply_path(path).flatten_fields();
        out.apply_case(case);
        out
    }

    fn follow(
        &mut self,
        flow: &AssetFlow,
        arm: Option<ArmsId>,
        use_ctx: Option<ComponentUsesId>,
        path: &[u16],
        case: CaseTransform,
    ) {
        let mut pending_flows: Vec<(AssetFlow, Option<ArmsId>, Option<ComponentUsesId>)> =
            vec![(Self::project_flow(flow, path, case), arm, use_ctx)];
        while let Some((cur, cur_arm, cur_use)) = pending_flows.pop() {
            self.out.extend(cur.strings.iter().cloned());
            for (id, sub_path, sub_case) in &cur.derives {
                if let Some((def_id, prop_idx)) = self.plan.component_prop(*id) {
                    let scoped_use =
                        cur_use.filter(|&uid| self.plan.component_use(uid).def == def_id);
                    if !self
                        .seen_derives
                        .insert((*id, scoped_use, sub_path.clone(), *sub_case))
                    {
                        continue;
                    }
                    if let Some(uid) = scoped_use {
                        let u = self.plan.component_use(uid);
                        if let Some(arg) = u.args.iter().nth(prop_idx as usize) {
                            self.queue.push((
                                self.plan.arg(arg).expr,
                                self.enclosing_use_arm(u.parent, u.arm),
                                None,
                                sub_path.clone(),
                                *sub_case,
                            ));
                        }
                    } else {
                        for u in &self.plan.component_uses {
                            if u.def == def_id {
                                if let Some(arg) = u.args.iter().nth(prop_idx as usize) {
                                    self.queue.push((
                                        self.plan.arg(arg).expr,
                                        self.enclosing_use_arm(u.parent, u.arm),
                                        None,
                                        sub_path.clone(),
                                        *sub_case,
                                    ));
                                }
                            }
                        }
                    }
                } else {
                    if !self
                        .seen_derives
                        .insert((*id, cur_use, sub_path.clone(), *sub_case))
                    {
                        continue;
                    }
                    if let Some(d) = self.plan.derives.get(*id as usize) {
                        self.queue
                            .push((d.body, d.owner, cur_use, sub_path.clone(), *sub_case));
                    }
                }
            }
            for (id, sub_path, sub_case) in &cur.slots {
                if !self.seen_slots.insert((*id, sub_path.clone(), *sub_case)) {
                    continue;
                }
                let slot_arm = self.plan.slots.get(*id as usize).and_then(|slot| {
                    self.queue
                        .push((slot.init, slot.owner, None, sub_path.clone(), *sub_case));
                    slot.owner
                });
                let writer_ids = self
                    .slot_writer_actions
                    .get(id)
                    .cloned()
                    .unwrap_or_default();
                let mut writers = Vec::new();
                for aid in writer_ids {
                    let plan = self.plan;
                    let body_flow = self
                        .action_flows
                        .entry(aid)
                        .or_insert_with(|| analyze_flow(plan, plan.actions[aid as usize].body));
                    if let Some(written) = body_flow.as_ref().and_then(|bf| bf.stored.get(id)) {
                        writers.push((aid, Self::project_flow(written, sub_path, *sub_case)));
                    }
                }
                for (aid, written) in writers {
                    for (pidx, param_path, param_case) in &written.params {
                        self.enqueue_action_param(
                            ActionsId(aid),
                            *pidx,
                            None,
                            param_path,
                            *param_case,
                        );
                    }
                    pending_flows.push((written, slot_arm, None));
                }
            }
            for (id, sub_path, sub_case) in &cur.resources {
                let mut res_stack = vec![*id];
                while let Some(rid) = res_stack.pop() {
                    if !self
                        .seen_resources
                        .insert((rid, sub_path.clone(), *sub_case))
                    {
                        continue;
                    }
                    let Some(r) = self.plan.resources.get(rid as usize) else {
                        continue;
                    };
                    if r.initial.len != 0 {
                        if let Ok(v) = Value::from_bytes(self.plan.bytes(r.initial)) {
                            collect_value_assets(&v, sub_path, *sub_case, &mut self.out);
                        }
                    }
                    if r.placeholder_value.len != 0 {
                        if let Ok(v) = Value::from_bytes(self.plan.bytes(r.placeholder_value)) {
                            collect_value_assets(&v, sub_path, *sub_case, &mut self.out);
                        }
                    }
                    if let Some(ph) = r.placeholder {
                        res_stack.push(ph.0);
                    }
                }
            }
            for (depth, is_item, sub_path, sub_case) in &cur.items {
                let expected = if *is_item {
                    RegionKind::Each
                } else {
                    RegionKind::Match
                };
                if let Some(arm_id) = self.resolve_scope_arm(cur_arm, *depth) {
                    let rid = self.plan.arm(arm_id).region;
                    let region = self.plan.region(rid);
                    if region.kind == expected
                        && self
                            .seen_regions
                            .insert((rid.0, cur_use, sub_path.clone(), *sub_case))
                    {
                        let outer = self.step_outer_arm(arm_id);
                        self.queue.push((
                            region.subject,
                            outer,
                            cur_use,
                            sub_path.clone(),
                            *sub_case,
                        ));
                    }
                }
            }
        }
    }

    fn run(mut self) -> Vec<String> {
        while let Some((code, arm, use_ctx, path, case)) = self.queue.pop() {
            if code.len == 0
                || !self
                    .seen_code
                    .insert((code.offset, code.len, arm, use_ctx, path.clone(), case))
            {
                continue;
            }
            let Some(body_flow) = analyze_flow(self.plan, code) else {
                continue;
            };
            self.follow(&body_flow.returned, arm, use_ctx, &path, case);
        }
        self.out
    }
}

/// Collect local `assets/...` string literals reachable from dynamic `ImageSource` bindings
/// (including through derives, compiled-once component props, slots and their action/action-prop
/// writes, resources, and enclosing `Each`/`Match` collection subjects), without scanning
/// unrelated UI text in `plan.strings` or treating template-concatenation fragments
/// (like `"/assets/product/"` in `` `${base}/assets/product/${id}` ``) as standalone local files.
fn dynamic_asset_sources(plan: &Plan, seeds: &[(Code, Option<ArmsId>)]) -> Vec<String> {
    AssetWalker::new(plan, seeds).run()
}

pub(crate) fn collect(
    plan: &Plan,
    app: &Path,
    installed: Option<&Cache>,
    emit: bool,
) -> Result<Collected, String> {
    let mut result = Collected::default();
    let mut sources: Vec<String> = Vec::new();
    let mut dynamic_seeds: Vec<(Code, Option<ArmsId>)> = Vec::new();
    for (site, node) in plan.view_nodes() {
        for bid in node.bindings.iter() {
            let binding = plan.binding(bid);
            let is_media_src = binding.id == PropId::Src as u16
                && node.node_type == exact_kernel_style::NodeType::Video as u8;
            if binding.kind != BindingKind::Prop
                || !(binding.id == PropId::ImageSource as u16
                    || binding.id == PropId::Poster as u16
                    || is_media_src)
            {
                continue;
            }
            match crate::lowering::lower(plan, binding.expr) {
                Ok(crate::lowering::Body {
                    value: crate::lowering::Expr::Text(source),
                    ..
                }) => sources.push(source),
                _ => dynamic_seeds.push((
                    binding.expr,
                    crate::projection::enclosing_arm(plan, NodesId(site as u32)),
                )),
            }
        }
    }
    if !dynamic_seeds.is_empty() {
        sources.extend(dynamic_asset_sources(plan, &dynamic_seeds));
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
