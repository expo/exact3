//! A keyed region that is the root's only content, rendered and kept one occurrence at a
//! time (LLP 1190 C9.2). Each occurrence keeps the item it rendered, the cells it read,
//! the bytes it charged and its rows' slots. A turn renders the occurrences whose reads,
//! item or local state changed and places only their rows; an unchanged occurrence keeps
//! its rows, bindings and receipt, and is not visited. A keyed region that is a node's
//! only content inside an occurrence is kept the same way, with the frames that enclose
//! it, so that a change it alone reads renders only its own changed occurrences.
use super::*;
#[cfg(exact_core_no_std)]
#[allow(unused_imports)]
use crate::vocab::no_std_prelude::*;
use exact_core::keyed::tree::{place, Node, Placed};
use exact_core_eval::equivalent;
use exact_core_regions::template::{
    Enclosing, Forest, Fresh, Keyed, Occurrences, Rendered, Sole, SoleSite,
};

/// A keyed region kept inside an occurrence: the path of the node it fills, the frames
/// that enclose it from the outermost, its rows and the node's slot once placed.
pub(crate) struct Nested {
    node: String,
    frames: Vec<Enclosing>,
    rows: Rows,
    parent: Option<SlotId>,
}

/// What an occurrence rendered from, and where its rows are.
pub(crate) struct Kept {
    identity: String,
    key: Value,
    item: Value,
    reads: BTreeSet<usize>,
    key_bytes: usize,
    /// The key read nothing but the item and its index.
    own: bool,
    bytes: usize,
    slots: Vec<SlotId>,
    nested: Vec<Nested>,
}

/// The kept occurrences of a keyed region.
pub(crate) struct Rows {
    region: u32,
    /// The region's site, which prefixes its frame addresses, and its enclosing context.
    path: String,
    context: Context<Value>,
    /// The nodes every occurrence places at the parent; `None` when they differ.
    width: Option<usize>,
    /// The occurrences in order, and each identity's position among them.
    kept: Vec<Kept>,
    at: index::PositionMap,
    readers: BTreeMap<usize, BTreeSet<String>>,
    /// The occurrences whose nested regions read each cell.
    inner: BTreeMap<usize, BTreeSet<String>>,
    subject: BTreeSet<usize>,
    bytes: usize,
    /// Some body of the plan reads an occurrence's index.
    positions: bool,
    /// Whether any kept occurrence carries a numbered duplicate identity (`d<n>:...`).
    duplicates: bool,
    /// Whether the occurrences keep the regions nested in them.
    nest: bool,
    /// The most bytes the region may charge; a unit test lowers it.
    limit: usize,
    /// Seed: each replacement is checked against the limit while later rows' superseded
    /// charges still count.
    #[cfg(test)]
    eager: bool,
}

/// A turn's change to the kept rows, installed when the turn commits.
pub(crate) struct Patch {
    order: Option<Vec<String>>,
    runs: Option<runs::RunPatch>,
    /// Each occurrence rendered again, or removed, by identity.
    kept: Vec<(String, Option<Kept>)>,
    subject: Option<BTreeSet<usize>>,
    bytes: usize,
    replaced: Vec<String>,
    dropped: Vec<SlotId>,
    pub live: Instances<Value>,
    /// The nodes this turn rendered, for the unit tests' work checks.
    #[cfg(test)]
    pub rendered: usize,
    /// A nested region's patch, by its occurrence's identity and its place among them.
    nested: Vec<(String, usize, Patch)>,
}

pub(crate) enum Failure {
    Trap(Trap),
    Fault(CoreFault),
}
impl From<CoreFault> for Failure {
    fn from(f: CoreFault) -> Self {
        Failure::Fault(f)
    }
}
impl From<Trap> for Failure {
    fn from(t: Trap) -> Self {
        Failure::Trap(t)
    }
}

/// The region's lowered program and the entries that render it one occurrence at a time.
pub(crate) struct Program<'a> {
    pub links: crate::KeptLinks,
    pub program: &'a dyn core::any::Any,
    /// Staged member deliveries for direct, index-keyed subjects.
    pub member_questions: Option<(
        &'a dyn exact_core_data::Book,
        &'a BTreeMap<usize, exact_core_data::Question>,
    )>,
    pub theme: Option<crate::ThemeLink>,
    /// Some body of the plan reads an occurrence's index.
    pub positions: bool,
    /// The publisher of a row's field.
    pub publish: &'a crate::Repeated<'a>,
}

/// Whether any body of the plan reads an occurrence's index.
pub(crate) fn reads_index(p: &Plan) -> bool {
    let mut found = false;
    p.each_code(&mut |c| {
        let mut r = exact_plan::bytes::Reader::new(p.code(c));
        while !r.is_empty() && !found {
            match exact_core_eval::instruction(&mut r) {
                Ok((op, _)) => found = op == Opcode::LoadIndex,
                Err(_) => return,
            }
        }
    });
    found
}

/// The frame address of an occurrence of the region at `path`, as its render names it.
fn prefix(path: &str, identity: &str) -> String {
    exact_core_regions::template::address(path, identity)
}

/// The occurrence of the region at `path` a frame address belongs to: its identity.
fn owner<'a>(path: &str, address: &'a str) -> Option<&'a str> {
    let rest = address.strip_prefix(path)?.strip_prefix(':')?;
    let (len, rest) = rest.split_once(':')?;
    let len: usize = len.parse().ok()?;
    let identity = rest.get(..len)?;
    let tail = &rest[len..];
    (tail.is_empty() || tail.starts_with('/')).then_some(identity)
}

/// The kept-rows entries, reached only through a product's region link, so that a product
/// without a keyed region links none of this module's code.
#[derive(Clone, Copy)]
pub(crate) struct Fns {
    pub whole: Whole,
    pub placed: fn(&mut dyn Any, &Turn<'_>, SlotId),
    pub turn: TurnFn,
    pub install: fn(&mut dyn Any, Box<dyn Any>, &mut Instances<Value>),
    pub reads_any: fn(&dyn Any, &BTreeSet<usize>) -> bool,
    pub reads_index: fn(&Plan) -> bool,
    /// The nodes a patch rendered, for the unit tests' work checks.
    #[cfg(test)]
    pub rendered: fn(&dyn Any) -> usize,
    /// What the kept rows retain, as text; development builds only.
    #[cfg(debug_assertions)]
    pub describe: fn(&dyn Any, &mut String),
}

pub(crate) type Whole = fn(
    &Program<'_>,
    &Plan,
    u32,
    &mut dyn Scope,
    &Instances<Value>,
    &LocalWrites<Value>,
    &mut Instances<Value>,
) -> Result<(Vec<Node<Value>>, Box<dyn Any>), Trap>;
pub(crate) type TurnFn = fn(
    &dyn Any,
    &Program<'_>,
    &Plan,
    &mut Turn<'_>,
    SlotId,
    &mut dyn Scope,
    &BTreeSet<usize>,
    &Instances<Value>,
    &LocalWrites<Value>,
) -> Result<Option<Box<dyn Any>>, Failure>;
use core::any::Any;
fn rows(kept: &dyn Any) -> &Rows {
    kept.downcast_ref().expect("kept rows")
}
fn rows_mut(kept: &mut dyn Any) -> &mut Rows {
    kept.downcast_mut().expect("kept rows")
}
pub(crate) const FNS: Fns = Fns {
    whole: |program, p, region, scope, previous, writes, live| {
        let root = Context::default();
        let at = (region, "/0", &root);
        let (nodes, rows) = program.whole(
            p,
            at,
            true,
            scope,
            previous,
            writes,
            live,
            program.positions,
        )?;
        Ok((nodes, Box::new(rows)))
    },
    placed: |kept, turn, parent| rows_mut(kept).placed(turn, parent, None),
    turn: |kept, program, p, turn, parent, scope, changed, previous, writes| {
        let patch = rows(kept).turn(program, p, turn, parent, scope, changed, previous, writes)?;
        Ok(patch.map(|patch| Box::new(patch) as Box<dyn Any>))
    },
    install: |kept, patch, live| {
        let patch = *patch.downcast::<Patch>().expect("a kept-rows patch");
        rows_mut(kept).install(patch, live)
    },
    reads_any: |kept, changed| rows(kept).reads_any(changed.iter()),
    reads_index,
    #[cfg(test)]
    rendered: |patch| patch.downcast_ref::<Patch>().map_or(0, |p| p.rendered),
    #[cfg(debug_assertions)]
    describe: |kept, out| rows(kept).describe(out, 0),
};

/// Keeps each keyed region an occurrence's render meets as a node's only content.
struct Nest<'a> {
    program: &'a Program<'a>,
    previous: &'a Instances<Value>,
    writes: &'a LocalWrites<Value>,
    found: Vec<Nested>,
}
impl Sole for Nest<'_> {
    fn render(
        &mut self,
        _: &Forest,
        site: SoleSite,
        p: &Plan,
        scope: &mut dyn Scope,
        live: &mut Instances<Value>,
    ) -> Result<(Vec<Node<Value>>, usize), Trap> {
        // The nested region's reads are its own, not its occurrence's.
        let earlier = scope.reads().map(core::mem::take);
        let at = (site.region, site.path.as_str(), &site.context);
        let result = self.program.whole(
            p,
            at,
            true,
            scope,
            self.previous,
            self.writes,
            live,
            self.program.positions,
        );
        if let (Some(now), Some(earlier)) = (scope.reads(), earlier) {
            *now = earlier;
        }
        let (nodes, rows) = result?;
        let bytes = rows.bytes;
        let node = site.path.strip_suffix("/0").unwrap_or(&site.path).into();
        self.found.push(Nested {
            node,
            frames: site.frames,
            rows,
            parent: None,
        });
        Ok((nodes, bytes))
    }
}

fn charge(total: usize, bytes: usize) -> Result<usize, Trap> {
    let total = total.saturating_add(bytes);
    if total > exact_plan::strings::MAX_STRING {
        return Err(Trap::ValueTooLarge { pc: 0 });
    }
    Ok(total)
}

/// Run `f` with the scope's reads recorded apart; returns what `f` read, which the scope
/// keeps as well.
fn reading<T>(
    scope: &mut dyn Scope,
    f: impl FnOnce(&mut dyn Scope) -> Result<T, Trap>,
) -> Result<(T, BTreeSet<usize>), Trap> {
    let earlier = scope.reads().map(core::mem::take);
    let value = f(scope);
    let mine = match (scope.reads(), earlier) {
        (Some(now), Some(earlier)) => {
            let mine = core::mem::replace(now, earlier);
            now.extend(mine.iter().copied());
            mine
        }
        _ => BTreeSet::new(),
    };
    Ok((value?, mine))
}

impl Program<'_> {
    /// One occurrence of `rows`' region; a region that is a node's only content inside
    /// it is kept when `nest` is set, and returned with it.
    #[allow(clippy::too_many_arguments)]
    fn render(
        &self,
        p: &Plan,
        at: (u32, &str, &Context<Value>),
        scope: &mut dyn Scope,
        previous: &Instances<Value>,
        writes: &LocalWrites<Value>,
        live: &mut Instances<Value>,
        keyed: &Keyed,
        index: usize,
        nest: bool,
    ) -> Result<(Rendered, Vec<Nested>), Trap> {
        let (region, path, context) = at;
        let mut hook = Nest {
            program: self,
            previous,
            writes,
            found: Vec::new(),
        };
        let mut sole: exact_core_regions::template::Hook<'_> = nest.then_some(&mut hook as _);
        let mut r = (self.links.occurrence)(
            self.program,
            p,
            region,
            path,
            context,
            scope,
            previous,
            writes,
            live,
            keyed,
            index,
            &mut sole,
        )?;
        drop(sole);
        if let Some(theme) = self.theme {
            (theme.rows)(p, &mut r.nodes);
        }
        Ok((r, hook.found))
    }

    /// Render every occurrence, as a whole render does, and keep each; the rows' slots
    /// are kept by [`Rows::placed`] once the nodes are reconciled.
    #[allow(clippy::too_many_arguments)]
    pub fn whole(
        &self,
        p: &Plan,
        at: (u32, &str, &Context<Value>),
        nest: bool,
        scope: &mut dyn Scope,
        previous: &Instances<Value>,
        writes: &LocalWrites<Value>,
        live: &mut Instances<Value>,
        positions: bool,
    ) -> Result<(Vec<Node<Value>>, Rows), Trap> {
        let (region, path, context) = at;
        let (items, subject) = reading(scope, |scope| {
            (self.links.occurrences)(self.program, p, region, scope, &Fresh)
        })?;
        let mut rows = Rows {
            region,
            path: path.into(),
            context: context.clone(),
            inner: BTreeMap::new(),
            width: None,
            kept: Vec::with_capacity(items.len),
            at: index::PositionMap::with_capacity(items.len),
            readers: BTreeMap::new(),
            subject,
            bytes: 0,
            positions,
            duplicates: false,
            nest,
            limit: exact_plan::strings::MAX_STRING,
            #[cfg(test)]
            eager: false,
        };
        let mut nodes = Vec::new();
        // The node count every occurrence places, while they agree.
        let mut widths: Option<Option<usize>> = None;
        for (index, keyed) in items.keyed {
            let (r, nested) =
                self.render(p, at, scope, previous, writes, live, &keyed, index, nest)?;
            rows.bytes = charge(rows.bytes, r.bytes)
                .map_err(|e| e.at(exact_core_eval::ReadSite::Region(rows.region)))?;
            let width = r.nodes.len();
            widths = match widths {
                None => Some(Some(width)),
                Some(w) => Some(w.filter(|&w| w == width)),
            };
            nodes.extend(r.nodes);
            rows.readers_add(&keyed.identity, &r.reads);
            rows.inner_add(&keyed.identity, &nested);
            rows.duplicates |= keyed.identity.starts_with('d');
            rows.at.insert(keyed.identity.clone(), index);
            rows.kept.push(Kept {
                identity: keyed.identity,
                key: keyed.key,
                item: keyed.item,
                reads: r.reads,
                key_bytes: keyed.bytes,
                own: keyed.own,
                bytes: r.bytes,
                slots: Vec::with_capacity(width),
                nested,
            });
        }
        rows.width = widths.flatten();
        Ok((nodes, rows))
    }
}

/// The kept occurrences as a turn's keys read them, with the count of those read, which a
/// development build keeps.
struct Recurring<'r>(&'r Rows, core::cell::Cell<u64>);
impl Recurring<'_> {
    fn visit(&self) {
        #[cfg(debug_assertions)]
        self.1.set(self.1.get() + 1);
    }
}
impl exact_core_regions::template::Kept for Recurring<'_> {
    /// Reads the occurrence `stands` read at the same index, so it counts no visit.
    fn identity(&self, index: usize, key: &Value) -> Option<String> {
        let k = self.0.kept.get(index)?;
        equivalent(&k.key, key).then(|| k.identity.clone())
    }
    fn stands(&self, index: usize, item: &Value) -> Option<usize> {
        let k = self.0.kept.get(index)?;
        self.visit();
        (k.own && identical(&k.item, item)).then_some(k.key_bytes)
    }
    fn at(&self, index: usize) -> &str {
        self.visit();
        &self.0.kept[index].identity
    }
    fn unique_len(&self) -> Option<usize> {
        (!self.0.duplicates && self.0.width == Some(1) && !self.0.positions)
            .then_some(self.0.kept.len())
    }
    fn identity_index(&self, id: &str) -> Option<usize> {
        self.0.at.get(id).copied()
    }
}

/// One allocation for a list, record, option or heap text; equal bits for a number.
pub(super) fn identical(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::List(a), Value::List(b)) | (Value::Record(a), Value::Record(b)) => {
            exact_plan::Items::ptr_eq(a, b)
        }
        (Value::Number(a), Value::Number(b)) => a.to_bits() == b.to_bits(),
        (Value::Bool(a), Value::Bool(b)) => a == b,
        (Value::Unit, Value::Unit) | (Value::Option(None), Value::Option(None)) => true,
        (Value::Option(Some(a)), Value::Option(Some(b))) => alloc::rc::Rc::ptr_eq(a, b),
        _ => Value::same_str(a, b),
    }
}

impl Kept {
    /// The occurrence as its key last ran.
    fn keyed(&self) -> Keyed {
        Keyed {
            identity: self.identity.clone(),
            key: self.key.clone(),
            item: self.item.clone(),
            bytes: self.key_bytes,
            own: self.own,
        }
    }
}

impl Rows {
    /// Every occurrence in order, each whose key stood taken from the one kept there.
    fn every(&self, items: Occurrences, kept: &Recurring<'_>) -> Vec<Keyed> {
        let mut out = Vec::with_capacity(items.len);
        for (index, keyed) in items.keyed {
            if out.len() < index {
                let from = out.len();
                out.extend(self.kept[from..index].iter().map(|k| copied(kept, k)));
            }
            out.push(keyed);
        }
        if out.len() < items.len {
            let from = out.len();
            out.extend(self.kept[from..items.len].iter().map(|k| copied(kept, k)));
        }
        out
    }
    fn readers_add(&mut self, identity: &str, reads: &BTreeSet<usize>) {
        for &cell in reads {
            self.readers
                .entry(cell)
                .or_default()
                .insert(identity.into());
        }
    }
    /// Every cell a region's kept rows read, nested regions included.
    fn cells(&self) -> BTreeSet<usize> {
        let mut cells = self.subject.clone();
        cells.extend(self.readers.keys().copied());
        cells.extend(self.inner.keys().copied());
        cells
    }
    fn inner_add(&mut self, identity: &str, nested: &[Nested]) {
        for n in nested {
            for cell in n.rows.cells() {
                self.inner.entry(cell).or_default().insert(identity.into());
            }
        }
    }
    fn inner_drop(&mut self, identity: &str) {
        self.inner.retain(|_, ids| {
            ids.remove(identity);
            !ids.is_empty()
        });
    }
    fn readers_drop(&mut self, identity: &str, reads: &BTreeSet<usize>) {
        for cell in reads {
            if let Some(ids) = self.readers.get_mut(cell) {
                ids.remove(identity);
                if ids.is_empty() {
                    self.readers.remove(cell);
                }
            }
        }
    }

    /// Keep each occurrence's row slots after a whole render was reconciled at `parent`.
    pub fn placed(&mut self, turn: &Turn<'_>, parent: SlotId, widths: Option<usize>) {
        let Some(c) = turn.collection(parent) else {
            return;
        };
        let mut slots = c.iter();
        let width = widths.or(self.width).unwrap_or(0);
        for kept in &mut self.kept {
            kept.slots = slots.by_ref().take(width).collect();
            nested_placed(turn, parent, &kept.slots, &mut kept.nested);
        }
    }

    /// Whether a change to `cells` reaches anything the rows read.
    pub fn reads_any<'a>(&self, mut cells: impl Iterator<Item = &'a usize>) -> bool {
        cells.any(|c| {
            self.subject.contains(c) || self.readers.contains_key(c) || self.inner.contains_key(c)
        })
    }

    /// The kept occurrence with this identity.
    fn get(&self, identity: &str) -> Option<&Kept> {
        self.at.get(identity).map(|&i| &self.kept[i])
    }
    /// The kept occurrence with this identity, which while the order stands is the one
    /// kept at `index`: one comparison in place of a search among every identity.
    fn get_at(&self, index: usize, identity: &str) -> Option<&Kept> {
        match self.kept.get(index) {
            Some(kept) if kept.identity == identity => Some(kept),
            _ => self.get(identity),
        }
    }

    /// Install a committed turn's patch.
    pub fn install(&mut self, patch: Patch, live: &mut Instances<Value>) {
        for (identity, kept) in &patch.kept {
            // An occurrence rendered again that reads the cells it read, with no nested
            // region before or after, stands among their readers as it stood.
            let stands = |old: &Kept, new: &Kept| {
                old.reads == new.reads && old.nested.is_empty() && new.nested.is_empty()
            };
            let old = self.get(identity);
            if let (Some(old), Some(new)) = (old, kept) {
                if stands(old, new) {
                    continue;
                }
            }
            if let Some(old) = old {
                let (reads, nested) = (old.reads.clone(), !old.nested.is_empty());
                self.readers_drop(identity, &reads);
                if nested {
                    self.inner_drop(identity);
                }
            }
            if let Some(kept) = kept {
                self.readers_add(identity, &kept.reads);
                self.inner_add(identity, &kept.nested);
            }
        }
        match (patch.runs, patch.order) {
            (Some(run_patch), _) => {
                self.install_runs(run_patch, patch.kept);
            }
            (None, None) => {
                for (identity, kept) in patch.kept {
                    if let (Some(&i), Some(kept)) = (self.at.get(&identity), kept) {
                        self.kept[i] = kept;
                    }
                }
            }
            (None, Some(order)) => {
                self.duplicates = order.iter().any(|id| id.starts_with('d'));
                let mut old: Vec<Option<Kept>> = core::mem::take(&mut self.kept)
                    .into_iter()
                    .map(Some)
                    .collect();
                let mut fresh: BTreeMap<String, Option<Kept>> = patch.kept.into_iter().collect();
                for identity in &order {
                    let kept = match fresh.remove(identity) {
                        Some(Some(kept)) => kept,
                        _ => old[self.at[identity]].take().expect("a kept occurrence"),
                    };
                    self.kept.push(kept);
                }
                for (identity, _) in fresh {
                    self.at.remove(&identity);
                }
                for (i, identity) in order.into_iter().enumerate() {
                    match self.at.get_mut(&identity) {
                        Some(at) => *at = i,
                        None => {
                            self.at.insert(identity, i);
                        }
                    }
                }
                if self.kept.is_empty() {
                    self.width = None;
                }
            }
        }
        if let Some(subject) = patch.subject {
            self.subject = subject;
        }
        self.bytes = patch.bytes;
        live.patch(&patch.replaced, &patch.dropped, patch.live);
        for (identity, k, nested) in patch.nested {
            let i = self.at[&identity];
            let kept = &mut self.kept[i];
            let before = kept.nested[k].rows.bytes;
            kept.nested[k].rows.install(nested, live);
            kept.bytes = kept.bytes - before + kept.nested[k].rows.bytes;
            self.inner_drop(&identity);
            let nested = core::mem::take(&mut self.kept[i].nested);
            self.inner_add(&identity, &nested);
            self.kept[i].nested = nested;
        }
    }

    /// The region's work for one turn: `Ok(None)` when it must render whole. `changed`
    /// holds every changed cell, the clock among them when it moved.
    #[allow(clippy::too_many_arguments)]
    pub fn turn(
        &self,
        program: &Program<'_>,
        p: &Plan,
        turn: &mut Turn<'_>,
        parent: SlotId,
        scope: &mut dyn Scope,
        changed: &BTreeSet<usize>,
        previous: &Instances<Value>,
        writes: &LocalWrites<Value>,
    ) -> Result<Option<Patch>, Failure> {
        let Some(width) = self.width else {
            return Ok(None);
        };
        let mut dirty = BTreeSet::new();
        // Occurrences whose nested regions a change reaches, with the writes under them.
        let mut inner: BTreeMap<&str, LocalWrites<Value>> = BTreeMap::new();
        for cell in changed {
            if let Some(ids) = self.readers.get(cell) {
                dirty.extend(ids.iter().map(String::as_str));
            }
            if let Some(ids) = self.inner.get(cell) {
                for id in ids {
                    inner.entry(id.as_str()).or_default();
                }
            }
        }
        for (address, write) in writes {
            let Some((id, &idx)) =
                owner(&self.path, address).and_then(|id| Some((id, self.at.get(id)?)))
            else {
                return Ok(None);
            };
            let kept = &self.kept[idx];
            let under = |n: &Nested| {
                address
                    .strip_prefix(n.rows.path.as_str())
                    .is_some_and(|t| t.starts_with(':'))
            };
            if kept.nested.iter().any(under) {
                let at = inner.entry(id).or_default();
                at.insert(address.clone(), write.clone());
            } else {
                dirty.insert(id);
            }
        }
        let mut patch = Patch {
            order: None,
            runs: None,
            kept: Vec::new(),
            subject: None,
            bytes: self.bytes,
            replaced: Vec::new(),
            dropped: Vec::new(),
            live: Instances::default(),
            #[cfg(test)]
            rendered: 0,
            nested: Vec::new(),
        };
        // Which occurrences render again, move or go is decided before any nested region
        // turns, so that a nested region of an occurrence rebuilt or removed is not placed.
        let mut render: Vec<(Keyed, usize)> = Vec::new();
        // The occurrences whose nested regions alone a change reaches, as they stay.
        let mut staying: BTreeMap<String, (Keyed, usize)> = BTreeMap::new();
        let stay = |keyed: Keyed, index: usize, staying: &mut BTreeMap<String, (Keyed, usize)>| {
            if inner.contains_key(keyed.identity.as_str()) {
                staying.insert(keyed.identity.clone(), (keyed, index));
            }
        };
        let (mut first, mut order_edits) = (Vec::new(), Vec::new());
        let subject_changed = changed.iter().any(|c| self.subject.contains(c));
        let items = program.member_questions.and_then(|(data, questions)| {
            if subject_changed {
                data.indexed_changes(p, self.region, questions)
            } else {
                None
            }
        });
        if !subject_changed || items.is_some() {
            let items = items.unwrap_or_default();
            let mut ids: BTreeSet<&str> = dirty.iter().chain(inner.keys()).copied().collect();
            for index in items.keys().copied() {
                ids.insert(&self.kept.get(index).ok_or(CoreFault::StaleBase)?.identity);
            }
            for id in ids {
                let index = self.at[id];
                let kept = &self.kept[index];
                let item = items.get(&index);
                let keyed = Keyed {
                    identity: id.into(),
                    key: kept.key.clone(),
                    item: item.unwrap_or(&kept.item).clone(),
                    bytes: kept.key_bytes,
                    own: kept.own && item.is_none(),
                };
                if item.is_some() || dirty.contains(id) {
                    render.push((keyed, index));
                } else {
                    stay(keyed, index, &mut staying);
                }
            }
        } else {
            let kept = Recurring(self, Default::default());
            let (items, subject) = reading(scope, |scope| {
                (program.links.occurrences)(program.program, p, self.region, scope, &kept)
            })?;
            patch.subject = Some(subject);
            turn.table_work().count(|c| {
                c.keys_compared += items.keyed.len() as u64;
                c.rows_visited += kept.1.take();
            });
            if let Some(runs) = items.runs {
                (first, order_edits) =
                    self.structure_runs(turn, &runs, items.len, &items.keyed, &kept, &mut patch);
                let run_patch = patch.runs.as_ref().expect("runs patch");
                for id in dirty.iter().chain(inner.keys()) {
                    if items.keyed.iter().any(|(_, k)| k.identity == *id) {
                        continue;
                    }
                    let old_idx = self.at[*id];
                    let Some(new_idx) = run_patch.map_old(old_idx) else {
                        continue;
                    };
                    let keyed = self.kept[old_idx].keyed();
                    if dirty.contains(*id) {
                        render.push((keyed, new_idx));
                    } else {
                        stay(keyed, new_idx, &mut staying);
                    }
                }
                for (index, keyed) in items.keyed {
                    let changed = match self.at.get(&keyed.identity) {
                        None => true,
                        Some(&old_idx) => {
                            dirty.contains(keyed.identity.as_str())
                                || !equivalent(&self.kept[old_idx].item, &keyed.item)
                        }
                    };
                    if changed {
                        render.push((keyed, index));
                    } else {
                        stay(keyed, index, &mut staying);
                    }
                }
                render.sort_unstable_by_key(|&(_, idx)| idx);
                turn.table_work().count(|c| c.rows_visited += kept.1.take());
            } else {
                let same = items.len == self.kept.len()
                    && items
                        .keyed
                        .iter()
                        .all(|(i, k)| k.identity == self.kept[*i].identity);
                if same {
                    // An occurrence whose key stands is its kept item; it renders when a change
                    // it read or a write under it reaches it.
                    let mut reached: BTreeMap<usize, Keyed> = BTreeMap::new();
                    for id in dirty.iter().chain(inner.keys()) {
                        let index = self.at[*id];
                        let kept = &self.kept[index];
                        reached.entry(index).or_insert_with(|| kept.keyed());
                    }
                    for (index, keyed) in items.keyed {
                        reached.insert(index, keyed);
                    }
                    for (index, keyed) in reached {
                        let kept = &self.kept[index];
                        if dirty.contains(keyed.identity.as_str())
                            || !equivalent(&kept.item, &keyed.item)
                        {
                            render.push((keyed, index));
                        } else {
                            stay(keyed, index, &mut staying);
                        }
                    }
                } else if width != 1 || self.positions {
                    return Ok(None);
                } else {
                    // Each occurrence copied into the new order, and each whose item is compared,
                    // is read again.
                    let items = self.every(items, &kept);
                    (first, order_edits) = self.structure(turn, &items, &mut patch);
                    for (index, keyed) in items.into_iter().enumerate() {
                        let changed = match self.get(&keyed.identity) {
                            None => true,
                            Some(old) => {
                                dirty.contains(keyed.identity.as_str())
                                    || !equivalent(compared(&kept, old), &keyed.item)
                            }
                        };
                        if changed {
                            render.push((keyed, index));
                        } else {
                            stay(keyed, index, &mut staying);
                        }
                    }
                    let order = patch.order.as_ref().expect("a new order");
                    turn.table_work()
                        .count(|c| ordered(c, order.len() as u64, kept.1.take()));
                }
            }
        }
        // A nested region a change reaches turns on its own, inside its frames, in an
        // occurrence that stays; one that must render whole renders its occurrence.
        for (id, (keyed, index)) in staying {
            let kept = &self.kept[self.at[id.as_str()]];
            let writes = &inner[id.as_str()];
            let mut whole = false;
            for (k, n) in kept.nested.iter().enumerate() {
                let n_writes: LocalWrites<Value> = writes
                    .iter()
                    .filter(|(addr, _)| {
                        addr.strip_prefix(n.rows.path.as_str())
                            .is_some_and(|t| t.starts_with(':'))
                    })
                    .map(|(addr, write)| (addr.clone(), write.clone()))
                    .collect();
                if n_writes.is_empty() && !n.rows.reads_any(changed.iter()) {
                    continue;
                }
                let Some(parent) = n.parent else {
                    whole = true;
                    break;
                };
                let mut out = None;
                exact_core_regions::template::within(&n.frames, scope, &mut |scope| {
                    let r = n.rows.turn(
                        program, p, turn, parent, scope, changed, previous, &n_writes,
                    );
                    out = Some(r);
                    Ok(())
                })?;
                match out.expect("the nested turn ran")? {
                    Some(nested) => {
                        #[cfg(test)]
                        {
                            patch.rendered += nested.rendered;
                        }
                        patch.nested.push((id.clone(), k, nested));
                    }
                    None => {
                        whole = true;
                        break;
                    }
                }
            }
            if whole {
                let mut kept_nested = Vec::new();
                for entry in patch.nested.drain(..) {
                    if entry.0 == id {
                        collect_dropped(&entry.2, &mut patch.dropped);
                    } else {
                        kept_nested.push(entry);
                    }
                }
                patch.nested = kept_nested;
                render.push((keyed, index));
            }
        }
        // Inserted occurrences are placed in index order among the order edits; changed
        // ones are updated in place by slot.
        let mut edits: Vec<Placed<Value>> = first;
        let mut inserted: Vec<(String, Kept)> = Vec::new();
        let mut updated = Vec::new();
        let mut moves = order_edits.into_iter().peekable();
        #[cfg(test)]
        let mut eager = self.bytes;
        for (keyed, index) in render {
            let at = (self.region, self.path.as_str(), &self.context);
            let (r, nested) = program.render(
                p,
                at,
                scope,
                previous,
                writes,
                &mut patch.live,
                &keyed,
                index,
                self.nest,
            )?;
            #[cfg(test)]
            {
                patch.rendered += subtree_size(&r.nodes);
            }
            turn.table_work().count(|c| {
                c.rows_rendered += r.nodes.len() as u64;
                c.bindings_run += super::rendered_fields(&r.nodes);
            });
            if r.nodes.len() != width {
                return Ok(None);
            }
            let old = self.get_at(index, &keyed.identity);
            #[cfg(test)]
            if self.eager {
                eager = eager - old.map_or(0, |k| k.bytes) + r.bytes;
                if eager > self.limit {
                    return Err(Trap::ValueTooLarge { pc: 0 }
                        .at(exact_core_eval::ReadSite::Region(self.region))
                        .into());
                }
            }
            // A row whose key changed, as an `if` flipped to its `else`, is not the row it
            // updates: the region renders whole.
            if let Some(old) = old {
                let same = |(&id, node): (&SlotId, &Node<Value>)| {
                    matches!(
                        turn.collection(parent).and_then(|c| c.row(id)).and_then(|r| r.fields().first()),
                        Some(exact_core::keyed::Scalar::Utf8(key)) if *key == node.row.key
                    )
                };
                if !old.slots.iter().zip(&r.nodes).all(same) {
                    return Ok(None);
                }
            }
            patch.replaced.push(prefix(&self.path, &keyed.identity));
            let mut kept = Kept {
                identity: keyed.identity.clone(),
                key: keyed.key,
                item: keyed.item,
                reads: r.reads,
                key_bytes: keyed.bytes,
                own: keyed.own,
                bytes: r.bytes,
                slots: Vec::new(),
                nested,
            };
            match old {
                Some(old) => {
                    for (&id, node) in old.slots.iter().zip(r.nodes) {
                        subtree(turn, id, &mut patch.dropped);
                        updated.push(Placed::Update { id, node });
                    }
                    kept.slots = old.slots.clone();
                    patch.kept.push((keyed.identity, Some(kept)));
                }
                None => {
                    while moves.peek().is_some_and(|(at, _)| *at < index) {
                        edits.push(moves.next().unwrap().1);
                    }
                    for node in r.nodes {
                        edits.push(Placed::Insert {
                            at: index as u32,
                            node,
                        });
                    }
                    inserted.push((keyed.identity, kept));
                }
            }
        }
        edits.extend(moves.map(|(_, e)| e));
        edits.extend(updated);
        if edits.is_empty() && patch.order.is_none() && patch.runs.is_none() {
            self.charged(&mut patch, &inserted)?;
            return Ok(Some(patch));
        }
        self.charged(&mut patch, &inserted)?;
        let mut live = core::mem::take(&mut patch.live);
        let slots = place(
            turn,
            parent,
            edits,
            previous,
            &mut live,
            Value::text,
            crate::held,
            program.publish,
        )?;
        patch.live = live;
        for ((identity, mut kept), id) in inserted.into_iter().zip(slots) {
            kept.slots = vec![id];
            patch.kept.push((identity, Some(kept)));
        }
        for (_, kept) in &mut patch.kept {
            if let Some(kept) = kept {
                nested_placed(turn, parent, &kept.slots, &mut kept.nested);
            }
        }
        Ok(Some(patch))
    }

    /// The region's charge once the turn is decided: every superseded charge (an occurrence
    /// removed or rendered again, a nested region turned) is deducted before the candidate
    /// total is checked against the limit, once.
    fn charged(&self, patch: &mut Patch, inserted: &[(String, Kept)]) -> Result<(), Failure> {
        let (mut gone, mut fresh) = (0usize, 0usize);
        for (id, kept) in &patch.kept {
            gone += self.get(id).map_or(0, |k| k.bytes);
            fresh += kept.as_ref().map_or(0, |k| k.bytes);
        }
        fresh += inserted.iter().map(|(_, k)| k.bytes).sum::<usize>();
        for (id, k, nested) in &patch.nested {
            gone += self.kept[self.at[id.as_str()]].nested[*k].rows.bytes;
            fresh += nested.bytes;
        }
        let kept = self
            .bytes
            .checked_sub(gone)
            .ok_or(CoreFault::IntegerOverflow)?;
        let total = kept.checked_add(fresh).ok_or(CoreFault::IntegerOverflow)?;
        if total > self.limit {
            return Err(Trap::ValueTooLarge { pc: 0 }
                .at(exact_core_eval::ReadSite::Region(self.region))
                .into());
        }
        patch.bytes = total;
        Ok(())
    }

    /// The order edits that take the kept order to `items`' (one row per occurrence): the
    /// removals and the moved rows taken to the end, which apply first, then each moved row
    /// with the index it is placed at. Rows on a longest increasing run of old positions
    /// stay where they are.
    #[allow(clippy::type_complexity)]
    fn structure(
        &self,
        turn: &Turn<'_>,
        items: &[Keyed],
        patch: &mut Patch,
    ) -> (Vec<Placed<Value>>, Vec<(usize, Placed<Value>)>) {
        let survivors: Vec<Option<usize>> = items
            .iter()
            .map(|k| self.at.get(k.identity.as_str()).copied())
            .collect();
        let mut kept_old = vec![false; self.kept.len()];
        for &j in survivors.iter().flatten() {
            kept_old[j] = true;
        }
        let (mut edits, mut placed) = (Vec::new(), Vec::new());
        let mut len = self.kept.len();
        for (j, kept) in self.kept.iter().enumerate() {
            if !kept_old[j] {
                let id = &kept.identity;
                for &slot in &kept.slots {
                    subtree(turn, slot, &mut patch.dropped);
                    edits.push(Placed::Delete(slot));
                }
                len -= 1;
                patch.replaced.push(prefix(&self.path, id));
                patch.kept.push((id.clone(), None));
            }
        }
        let steady = increasing(&survivors);
        let slot = |j: usize| self.kept[j].slots[0];
        for (i, s) in survivors.iter().enumerate() {
            if let (Some(j), false) = (s, steady[i]) {
                edits.push(Placed::Move {
                    id: slot(*j),
                    to: len as u32 - 1,
                });
            }
        }
        for (i, s) in survivors.iter().enumerate() {
            if let (Some(j), false) = (s, steady[i]) {
                placed.push((
                    i,
                    Placed::Move {
                        id: slot(*j),
                        to: i as u32,
                    },
                ));
            }
        }
        patch.order = Some(items.iter().map(|k| k.identity.clone()).collect());
        (edits, placed)
    }
}

/// For each entry, whether it lies on one longest strictly increasing run of the present
/// values, found by patience sorting.
fn increasing(values: &[Option<usize>]) -> Vec<bool> {
    let mut tails: Vec<usize> = Vec::new();
    let mut back = vec![usize::MAX; values.len()];
    for (i, v) in values.iter().enumerate() {
        let Some(v) = *v else { continue };
        let at = tails.partition_point(|&t| values[t].unwrap() < v);
        if at > 0 {
            back[i] = tails[at - 1];
        }
        if at == tails.len() {
            tails.push(i);
        } else {
            tails[at] = i;
        }
    }
    let mut on = vec![false; values.len()];
    let mut at = tails.last().copied();
    while let Some(i) = at {
        on[i] = true;
        at = (back[i] != usize::MAX).then_some(back[i]);
    }
    on
}

#[cfg(test)]
pub(super) fn subtree_size(nodes: &[Node<Value>]) -> usize {
    nodes.iter().map(|n| 1 + subtree_size(&n.children)).sum()
}

#[cfg(debug_assertions)]
impl Rows {
    /// Every retained fact but the slots, which number differently in two sessions of the
    /// same state: the region's bytes, reads and readers, and each occurrence in order.
    fn describe(&self, out: &mut String, depth: usize) {
        use core::fmt::Write;
        let pad = "  ".repeat(depth);
        let w = |out: &mut String, line: String| writeln!(out, "{pad}{line}").unwrap();
        w(
            out,
            format!(
                "rows {} at {:?} bytes {} width {:?}",
                self.region, self.path, self.bytes, self.width
            ),
        );
        w(out, format!("subject {:?}", self.subject));
        w(out, format!("readers {:?}", self.readers));
        w(out, format!("inner {:?}", self.inner));
        for (i, k) in self.kept.iter().enumerate() {
            w(
                out,
                format!(
                    "{i} {} key {:?} item {:?} reads {:?} key bytes {} bytes {} slots {} at {:?}",
                    k.identity,
                    k.key,
                    k.item,
                    k.reads,
                    k.key_bytes,
                    k.bytes,
                    k.slots.len(),
                    self.at.get(&k.identity)
                ),
            );
            for n in &k.nested {
                w(
                    out,
                    format!("  nested {} placed {}", n.node, n.parent.is_some()),
                );
                n.rows.describe(out, depth + 2);
            }
        }
        if self.at.len() != self.kept.len() {
            w(
                out,
                format!(
                    "positions {} for {} occurrences",
                    self.at.len(),
                    self.kept.len()
                ),
            );
        }
    }
}

#[cfg(test)]
pub(crate) fn kept(kept: &mut dyn Any) -> &mut Rows {
    rows_mut(kept)
}
#[cfg(test)]
impl Rows {
    /// The nested regions the occurrences keep, with a placed parent, at every depth.
    pub fn nested_placed(&self) -> usize {
        let placed = |k: &Kept| {
            k.nested
                .iter()
                .map(|n| usize::from(n.parent.is_some()) + n.rows.nested_placed())
                .sum::<usize>()
        };
        self.kept.iter().map(placed).sum()
    }
    /// The region's charge, and the limit it is checked against.
    pub fn charge_and_limit(&mut self) -> (usize, &mut usize) {
        (self.bytes, &mut self.limit)
    }
    /// Seed: check each replacement against the limit as it is rendered.
    pub fn seed_eager(&mut self) {
        self.eager = true;
    }
    /// Seed: every occurrence reads `cell`.
    pub fn seed_reader(&mut self, cell: usize) {
        let all: BTreeSet<String> = self.kept.iter().map(|k| k.identity.clone()).collect();
        self.readers.insert(cell, all);
    }
}

/// Find each nested region's node under an occurrence's rows at `parent` and keep the
/// region's row slots there.
fn nested_placed(turn: &Turn<'_>, parent: SlotId, slots: &[SlotId], nested: &mut [Nested]) {
    for n in nested {
        n.parent = find(turn, parent, slots, &n.node);
        if let Some(at) = n.parent {
            n.rows.placed(turn, at, None);
        }
    }
}

/// The slot of the node at `path` among `slots` at `parent` and the rows below them.
fn find(turn: &Turn<'_>, parent: SlotId, slots: &[SlotId], path: &str) -> Option<SlotId> {
    let mut queue: Vec<(SlotId, SlotId)> = slots.iter().map(|&s| (parent, s)).collect();
    while let Some((at, id)) = queue.pop() {
        let Some(exact_core::keyed::Scalar::Utf8(key)) = turn
            .collection(at)
            .and_then(|c| c.row(id))
            .and_then(|r| r.fields().first())
        else {
            continue;
        };
        if key == path {
            return Some(id);
        }
        if path.starts_with(key.as_str()) {
            if let Some(c) = turn.collection(id) {
                queue.extend(c.iter().map(|child| (id, child)));
            }
        }
    }
    None
}

/// Every slot dropped by `patch` and its nested patches, added to `out`.
fn collect_dropped(patch: &Patch, out: &mut Vec<SlotId>) {
    out.extend_from_slice(&patch.dropped);
    for (_, _, nested) in &patch.nested {
        collect_dropped(nested, out);
    }
}

/// Every slot at or under `id`, through the keyed collections mounted below it, added to
/// `out`.
fn subtree(turn: &Turn<'_>, id: SlotId, out: &mut Vec<SlotId>) {
    let mut at = out.len();
    out.push(id);
    while at < out.len() {
        if let Some(c) = turn.collection(out[at]) {
            out.extend(c.iter());
        }
        at += 1;
    }
}

mod index;
mod remade;
mod runs;

/// An occurrence copied into a new order, and one's item compared with the reply's: each
/// read of a kept occurrence, counted in a development build.
fn copied(kept: &Recurring<'_>, old: &Kept) -> Keyed {
    kept.visit();
    old.keyed()
}
fn compared<'k>(kept: &Recurring<'_>, old: &'k Kept) -> &'k Value {
    kept.visit();
    &old.item
}
fn ordered(c: &mut exact_core::table_work::TableCounters, keys: u64, read: u64) {
    c.keys_compared += keys;
    c.rows_visited += read;
}
