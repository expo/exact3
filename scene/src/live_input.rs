//! Live target admission uses committed kernel records and sparse navigation bindings.
use crate::dom::{ChildListRevision, SceneDom, SceneNode};
#[cfg(exact_native)]
use crate::dom::{HostCover, SceneInvocation};
use crate::read::{inert_at, input_read, takes};
use crate::{flag, kind_of, Entry, Facts, Ids, Observed, Presentation, Snapshot, Target, Text};
use exact_scene_schema::controls::ControlKind;
use exact_scene_schema::dom::NodeKey;
use exact_scene_schema::{NodeType, PropId};
use std::collections::{BTreeMap, BTreeSet};

/// The reads made by one admission, over its held and live records.
#[doc(hidden)]
pub struct InputReader<'a> {
    held: &'a Snapshot,
    kernel: &'a dyn SceneDom,
    facts: &'a Facts<'a>,
    authored: bool,
}

#[doc(hidden)]
pub struct InputNode(u32);

impl Snapshot {
    #[doc(hidden)]
    pub fn admission<'a>(
        &'a self,
        kernel: &'a dyn SceneDom,
        facts: &'a Facts<'a>,
        authored: bool,
    ) -> InputReader<'a> {
        InputReader { held: self, kernel, facts, authored }
    }
}

impl<'a> InputReader<'a> {
    fn target(&self, target: Target, flags: bool) -> Option<InputNode> {
        #[cfg(debug_assertions)]
        if self.seed() == crate::walk::InputSeed::ReadArena {
            for slot in self.kernel.live_slots() {
                std::hint::black_box(self.read(|| self.kernel.slot_of(self.kernel.slot_id(slot))));
            }
        }
        let node = self.read(|| self.kernel.node(target.node))?;
        (node.key.generation == target.generation && (!flags || self.takes_live(&node)))
            .then_some(InputNode(node.key.index))
    }

    fn takes_live(&self, node: &SceneNode<'_>) -> bool {
        let Some(kind) = kind_of(node.node_type, ControlKind::of(node.node_type, node.props))
        else {
            return false;
        };
        let mut flags = kind.flags();
        if node.props.bool(PropId::Disabled) == Some(true) {
            flags |= flag::DISABLED;
        }
        #[cfg(exact_native)]
        {
            use exact_style_api::css::RowValue;
            use exact_style_api::StyleId;

            if node.props.link().is_some() {
                flags |= flag::PRESSABLE | flag::FOCUSABLE;
            }
            match node.props.bool(PropId::Focusable) {
                Some(true) => flags |= flag::FOCUSABLE,
                Some(false) => flags &= !flag::FOCUSABLE,
                None => {}
            }
            if let Some(input_flags) = self.facts.input_flags {
                flags |= self.read(|| input_flags(node, flags));
            }
            if !matches!(
                self.read(|| node.computed(StyleId::PointerEvents)),
                RowValue::Enum("auto")
            ) {
                return false;
            }
        }
        takes(flags)
    }

    pub(crate) fn read<T>(&self, read: impl FnOnce() -> T) -> T {
        input_read(Some(self.facts), read)
    }

    pub(crate) fn ordered<T>(&self, len: usize, read: impl FnOnce() -> T) -> T {
        input_ordered(Some(self.facts), len, read)
    }

    #[cfg(debug_assertions)]
    pub(crate) fn seed(&self) -> crate::walk::InputSeed {
        self.facts.input_seed
    }

    pub fn revision(&self) -> u64 {
        self.read(|| self.held.header.revision)
    }

    pub fn held_generation(&self, node: u32) -> Option<u32> {
        self.read(|| self.held.item(node).map(|item| item.node.generation))
    }

    #[doc(hidden)]
    pub fn mounted_scroll(
        &self,
        slot: u32,
        bindings: Option<&dyn LiveCoverage>,
        native_headers: bool,
    ) -> bool {
        #[cfg(debug_assertions)]
        let bindings = bindings.filter(|_| self.seed() != crate::walk::InputSeed::IgnoreCoverage);
        #[cfg(debug_assertions)]
        let native_headers =
            native_headers && self.seed() != crate::walk::InputSeed::IgnoreCoverage;
        let scroller = InputNode(slot);
        match bindings {
            Some(bindings) => bindings.permits(self, scroller, LiveInput::Scroll),
            None => {
                let covered = |_id| {
                    #[cfg(exact_native)]
                    return native_headers && self.projected_header(_id);
                    #[cfg(not(exact_native))]
                    {
                        let _ = native_headers;
                        false
                    }
                };
                attached(self, scroller, LiveInput::Scroll, covered, |_| false)
            }
        }
    }

    #[cfg(exact_native)]
    fn projected_header(&self, id: u32) -> bool {
        let Some(node) = self.read(|| self.kernel.node(id)) else { return false };
        let Some(route) = self.read(|| node.parent.and_then(|parent| self.kernel.node(parent)))
        else {
            return false;
        };
        candidate_node(&route)
            && self
                .read(|| route.child_nodes().into_iter().next().is_some_and(|first| first.id == id))
            && covered_header(self.kernel, &route, self.facts, &mut |_| {}) == Some(id)
    }

    pub fn held_text(&self, node: u32) -> Option<&str> {
        self.read(|| self.held.row::<Text>(node).map(|(_, text)| text.as_str()))
    }

    pub fn held_target(&self, target: &Target, observation: Option<Observed>) -> bool {
        self.held.target_refusal(target, Some(self.facts), observation).is_none()
    }
}

fn input_ordered<T>(facts: Option<&Facts>, _len: usize, read: impl FnOnce() -> T) -> T {
    #[cfg(debug_assertions)]
    if let Some(work) = facts.and_then(|facts| facts.work) {
        let probes = 1 + _len.saturating_add(1).ilog2() as usize;
        work.update(|[visits, records, text]| [visits + probes, records, text]);
    }
    #[cfg(not(debug_assertions))]
    let _ = facts;
    read()
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum LiveInput {
    Press,
    Text,
    Observation,
    Value,
    Scroll,
    Control { authored: bool, host_cover: bool },
}

/// Publication evidence available when a host refreshes its live input reader.
#[doc(hidden)]
#[derive(Clone, Copy, Debug)]
pub enum AdmissionCheck {
    Mounted,
    Committed,
    Published { all_records: bool },
    Walked { publishable: bool },
}

/// A routed host supplies the live navigation projection through its selected binding reader.
pub trait LiveCoverage: std::fmt::Debug {
    fn retain(
        &mut self,
        kernel: &dyn SceneDom,
        facts: &Facts,
        since: Option<u64>,
        check: AdmissionCheck,
    ) -> bool;
    fn select_scroll_coverage(&mut self);
    fn retain_scroll_coverage(&mut self, facts: &Facts);
    fn has_scroll_coverage(&self, authored: bool) -> bool;
    fn permits(&self, reader: &InputReader, node: InputNode, input: LiveInput) -> bool;
    fn visit_binding(&self, visit: u64) -> Option<(u32, u32)>;
}

/// The scene's binding candidates and covered roots at a settled kernel commit.
/// This state advances independently of whether the producer can publish a revision.
#[derive(Debug, Default)]
pub struct InputBindings {
    records_publish: bool,
    tracks_navigation: bool,
    scroll_roots: Option<(Ids, Ids)>,
    scroll_roots_dirty: bool,
    candidates: BTreeMap<NodeKey, Candidate>,
    dependencies: BTreeMap<NodeKey, Dependency>,
    roots: Vec<NodeKey>,
    visits: BTreeMap<u64, VisitBindings>,
    detached: BTreeMap<NodeKey, BTreeSet<NodeKey>>,
    #[cfg(exact_native)]
    headers: BTreeMap<u32, usize>,
    #[cfg(exact_native)]
    names: BTreeMap<String, BTreeSet<NodeKey>>,
}

type VisitBindings = BTreeMap<(Vec<usize>, NodeKey), (u32, u32)>;

#[derive(Debug, Default)]
struct Candidate {
    dependencies: BTreeSet<NodeKey>,
    visit: Option<u64>,
    order: Vec<(NodeKey, usize)>,
    detached: Option<NodeKey>,
    #[cfg(exact_native)]
    header: Option<u32>,
    #[cfg(exact_native)]
    header_nodes: BTreeSet<NodeKey>,
    #[cfg(exact_native)]
    names: BTreeSet<String>,
}

// The binding-relevant fields of one receipt key, shared by its dependents.
#[derive(Debug)]
struct Dependency {
    candidates: BTreeSet<NodeKey>,
    children: ChildListRevision,
    placement: Placement,
    visit: Option<u64>,
    #[cfg(exact_native)]
    id: Option<String>,
    #[cfg(exact_native)]
    header: Option<HeaderInputs>,
    /// Whether the page shows it: a covered header is read through every ancestor's
    /// `visibility`, which its descendants inherit unless they set their own.
    #[cfg(exact_native)]
    shown: bool,
}

/// Whether the page shows `n`: its computed `visibility` is `visible`, as layout's bar reads it.
#[cfg(exact_native)]
fn shown(n: &SceneNode<'_>, _facts: Option<&Facts>) -> bool {
    #[cfg(debug_assertions)]
    if _facts.is_some_and(|f| f.input_seed == Facts::HEADER_FACTS) {
        return true;
    }
    n.computed_row(exact_style_api::StyleId::Visibility, |s| s.visibility)
        == exact_style_api::Visibility::Visible
}

#[derive(Debug, PartialEq, Eq)]
struct Placement {
    parent: Option<u32>,
    root: bool,
    inline: bool,
    outlet: bool,
}

impl Placement {
    fn of(node: &SceneNode<'_>) -> Self {
        Self {
            parent: node.parent,
            root: node.is_root,
            inline: node.is_inline_run(),
            outlet: node.props.contains(PropId::NavigationBack),
        }
    }
}

impl Dependency {
    fn new(n: &SceneNode<'_>) -> Self {
        Self {
            candidates: BTreeSet::new(),
            children: n.watch_child_list(),
            placement: Placement::of(n),
            visit: visit(n),
            #[cfg(exact_native)]
            id: n.props.str(PropId::Id).map(str::to_owned),
            #[cfg(exact_native)]
            header: None,
            #[cfg(exact_native)]
            shown: shown(n, None),
        }
    }

    fn changed(
        &mut self,
        _kernel: &dyn SceneDom,
        n: &SceneNode<'_>,
        _facts: &Facts,
        layout: bool,
    ) -> bool {
        let placement = Placement::of(n);
        let mut changed = placement != self.placement;
        self.placement = placement;
        changed |= layout && self.children.changed();
        #[cfg(exact_native)]
        {
            let shown = shown(n, Some(_facts));
            changed |= shown != self.shown;
            self.shown = shown;
        }
        #[cfg(exact_native)]
        if let Some(header) = self.header.as_mut() {
            changed |= header.update(_kernel, n, _facts);
        }
        changed
    }
}

#[cfg(exact_native)]
#[derive(Debug, PartialEq)]
struct HeaderInputs {
    flags: u32,
    props: [Option<String>; HeaderInputs::PROPS.len()],
}

#[cfg(exact_native)]
impl HeaderInputs {
    const PROPS: [PropId; 5] = [
        PropId::Id,
        PropId::NavigationBack,
        PropId::NavigationBar,
        PropId::Commandfor,
        PropId::Popovertarget,
    ];

    /// The facts layout's bar reads of `n` ([`NodeRef::bar_facts`]), its computed
    /// `visibility` among them.
    fn flags(kernel: &dyn SceneDom, n: &SceneNode<'_>, facts: &Facts) -> u32 {
        let press = facts.pressed.is_some_and(|pressed| pressed(n.id));
        let opens = SceneInvocation::of(kernel, n).is_some_and(|i| i.opens());
        #[cfg(debug_assertions)]
        if facts.input_seed == Facts::HEADER_FACTS {
            return exact_style_api::css::bars::fact::of(&n.facts(), press, opens, None);
        }
        n.bar_facts(press, opens, None)
    }

    fn new(kernel: &dyn SceneDom, n: &SceneNode<'_>, facts: &Facts) -> Self {
        Self {
            flags: Self::flags(kernel, n, facts),
            props: Self::PROPS.map(|prop| n.props.str(prop).map(str::to_owned)),
        }
    }

    fn update(&mut self, kernel: &dyn SceneDom, n: &SceneNode<'_>, facts: &Facts) -> bool {
        let flags = Self::flags(kernel, n, facts);
        if flags == self.flags
            && Self::PROPS
                .into_iter()
                .zip(&self.props)
                .all(|(prop, old)| n.props.str(prop) == old.as_deref())
        {
            return false;
        }
        *self = Self::new(kernel, n, facts);
        true
    }
}

fn remove<K: Ord + Clone, V: Ord>(map: &mut BTreeMap<K, BTreeSet<V>>, key: &K, value: &V) {
    if let std::collections::btree_map::Entry::Occupied(mut row) = map.entry(key.clone()) {
        if row.get_mut().remove(value) && row.get().is_empty() {
            row.remove();
        }
    }
}

impl InputBindings {
    fn clear_bindings(&mut self) {
        let scroll = self.scroll_roots.take();
        *self = Self::default();
        self.scroll_roots = scroll.map(|_| Default::default());
        self.scroll_roots_dirty = self.scroll_roots.is_some();
    }

    fn refresh_bindings(&mut self, kernel: &dyn SceneDom, facts: &Facts, since: Option<u64>) {
        let navigation = (kernel.has_prop(PropId::NavigationBack)
            && kernel.has_prop(PropId::NavigationKey))
            || (cfg!(exact_native)
                && [PropId::NavigationKey, PropId::NavigationBar, PropId::NavigationScroll]
                    .into_iter()
                    .any(|prop| kernel.has_prop(prop)));
        if !navigation {
            if self.tracks_navigation {
                self.clear_bindings();
            }
            return;
        }
        let since = since.filter(|_| self.tracks_navigation);
        #[cfg(debug_assertions)]
        let since = since.filter(|_| facts.input_seed != crate::walk::InputSeed::RebuildBindings);
        let mut dirty = BTreeSet::new();
        if let Some(receipts) = since.and_then(|epoch| kernel.receipts_since(epoch)) {
            let mut layout = false;
            for receipt in receipts {
                layout |= receipt.layout_invalidated;
                for key in receipt
                    .destroyed
                    .into_iter()
                    .chain(receipt.created)
                    .chain(receipt.touched)
                    .chain(receipt.renewed)
                {
                    let node = kernel.node_by_key(key);
                    let candidate = node.as_ref().is_some_and(candidate_node);
                    let retained = self.candidates.contains_key(&key);
                    let mut changed = candidate != retained;
                    #[cfg(exact_native)]
                    let mut name_changed = true;
                    if let Some(watched) = self.dependencies.get_mut(&key) {
                        let dependency_changed = node.as_ref().is_none_or(|n| {
                            let current = visit(n);
                            changed |= current != watched.visit;
                            watched.visit = current;
                            #[cfg(exact_native)]
                            {
                                let id = n.props.str(PropId::Id);
                                name_changed = id != watched.id.as_deref();
                                if name_changed {
                                    watched.id = id.map(str::to_owned);
                                }
                            }
                            watched.changed(kernel, n, facts, receipt.layout_invalidated)
                        });
                        if dependency_changed {
                            dirty.extend(&watched.candidates);
                        }
                        changed |= dependency_changed;
                    }
                    if changed && (candidate || retained) {
                        dirty.insert(key);
                    }
                    #[cfg(exact_native)]
                    if name_changed {
                        if let Some(watched) = node
                            .and_then(|n| n.props.str(PropId::Id))
                            .and_then(|name| self.names.get(name))
                        {
                            dirty.extend(watched);
                        }
                    }
                }
            }
            if layout {
                let root_slots = kernel.root_slots();
                let current = root_slots.iter().map(|&slot| kernel.slot_key(slot));
                for (rank, root) in self.roots.iter().enumerate() {
                    let now = root_slots.get(rank).map(|&slot| kernel.slot_key(slot));
                    if now.as_ref() != Some(root) {
                        if let Some(watched) = self.dependencies.get(root) {
                            dirty.extend(&watched.candidates);
                        }
                    }
                }
                self.roots.clear();
                self.roots.extend(current);
            }
            // A receipt names the changed parent. A previously detached child can
            // acquire that parent without appearing as a touched node itself.
            for (&top, keys) in &self.detached {
                facts.count_input();
                if kernel.node_by_key(top).is_some_and(|node| node.parent.is_some()) {
                    dirty.extend(keys);
                }
            }
        } else {
            self.clear_bindings();
            dirty.extend(kernel.live_slots().into_iter().filter_map(|slot| {
                let key = kernel.slot_key(slot);
                kernel.node_by_key(key).as_ref().filter(|n| candidate_node(n)).map(|_| key)
            }));
            self.roots.extend(kernel.root_slots().into_iter().map(|slot| kernel.slot_key(slot)));
        }
        self.scroll_roots_dirty |= !dirty.is_empty();
        for key in dirty {
            self.replace(kernel, key, facts);
        }
        self.tracks_navigation = true;
    }

    fn replace(&mut self, kernel: &dyn SceneDom, key: NodeKey, facts: &Facts) {
        let mut previous_order = Vec::new();
        if let Some(old) = self.candidates.remove(&key) {
            previous_order = old.order;
            for dependency in old.dependencies {
                if let std::collections::btree_map::Entry::Occupied(mut row) =
                    self.dependencies.entry(dependency)
                {
                    row.get_mut().candidates.remove(&key);
                    if row.get().candidates.is_empty() {
                        row.remove();
                    }
                }
            }
            if let Some(top) = old.detached {
                remove(&mut self.detached, &top, &key);
            }
            if let Some(visit) = old.visit {
                let mut row = match self.visits.entry(visit) {
                    std::collections::btree_map::Entry::Occupied(row) => row,
                    _ => unreachable!("retained visit has a binding"),
                };
                row.get_mut().remove(&(ranks(&previous_order), key));
                if row.get().is_empty() {
                    row.remove();
                }
            }
            #[cfg(exact_native)]
            {
                if let Some(header) = old.header {
                    let count = self.headers.get_mut(&header).expect("retained header");
                    *count -= 1;
                    if *count == 0 {
                        self.headers.remove(&header);
                    }
                }
                for name in old.names {
                    remove(&mut self.names, &name, &key);
                }
            }
        }
        let Some(n) = kernel.node_by_key(key).filter(candidate_node) else { return };
        facts.count_input();
        let mut next = Candidate::default();
        let attachment = attached_outlet(kernel, n, &mut next.dependencies);
        if let Err(Some(top)) = attachment {
            next.detached = Some(top);
            self.detached.entry(top).or_default().insert(key);
        }
        if let Ok(outlet) = attachment {
            next.visit = visit(&n).filter(|_| outlet != 0);
            if let Some(visit) = next.visit {
                next.order = order_path(kernel, n, &previous_order, facts);
                self.visits
                    .entry(visit)
                    .or_default()
                    .insert((ranks(&next.order), key), (n.id, outlet));
            }
            #[cfg(exact_native)]
            {
                next.header_nodes.insert(key);
                next.header = covered_header(kernel, &n, facts, &mut |node| {
                    next.dependencies.insert(node.key);
                    next.header_nodes.insert(node.key);
                    for name in [PropId::Commandfor, PropId::Popovertarget]
                        .into_iter()
                        .filter_map(|prop| node.props.str(prop))
                        .filter(|name| !name.is_empty())
                    {
                        next.names.insert(name.to_owned());
                        for target in kernel.find_by_id(name) {
                            next.dependencies.insert(target);
                            next.header_nodes.insert(target);
                        }
                    }
                });
                if let Some(header) = next.header {
                    *self.headers.entry(header).or_default() += 1;
                }
                for name in &next.names {
                    self.names.entry(name.clone()).or_default().insert(key);
                }
            }
        }
        for &dependency in &next.dependencies {
            let Some(node) = kernel.node_by_key(dependency) else { continue };
            let row = self.dependencies.entry(dependency).or_insert_with(|| Dependency::new(&node));
            row.candidates.insert(key);
            #[cfg(exact_native)]
            if row.header.is_none() && next.header_nodes.contains(&dependency) {
                row.header = Some(HeaderInputs::new(kernel, &node, facts));
            }
        }
        self.candidates.insert(key, next);
    }
}

fn ranks(path: &[(NodeKey, usize)]) -> Vec<usize> {
    path.iter().map(|&(_, rank)| rank).collect()
}

impl LiveCoverage for InputBindings {
    fn retain(
        &mut self,
        kernel: &dyn SceneDom,
        facts: &Facts,
        since: Option<u64>,
        check: AdmissionCheck,
    ) -> bool {
        let since = since.filter(|_| {
            self.dependencies
                .first_key_value()
                .is_none_or(|(_, dependency)| dependency.children.belongs_to(kernel))
        });
        let (records_publish, publishable) = match check {
            AdmissionCheck::Mounted => {
                self.refresh_bindings(kernel, facts, since);
                return false;
            }
            AdmissionCheck::Published { all_records } => {
                // A whole revision has already validated every listed record.
                let local = !cfg!(exact_native) || !kernel.has_prop(PropId::AccessibilityRole);
                (all_records && local, true)
            }
            AdmissionCheck::Committed | AdmissionCheck::Walked { .. } => {
                let records = admission_records_publish(
                    kernel,
                    facts,
                    since.filter(|_| self.records_publish),
                );
                let publishable = match check {
                    AdmissionCheck::Walked { publishable } => publishable,
                    _ => {
                        records
                            || crate::walk::walk(kernel, facts)
                                .and_then(|tables| crate::Producer::new(1, 1)?.walked(tables))
                                .is_ok()
                    }
                };
                (records, publishable)
            }
        };
        self.refresh_bindings(kernel, facts, since);
        self.records_publish = records_publish;
        publishable
    }

    fn visit_binding(&self, visit: u64) -> Option<(u32, u32)> {
        self.visits.get(&visit)?.first_key_value().map(|(_, &entry)| entry)
    }

    fn select_scroll_coverage(&mut self) {
        self.scroll_roots = Some(Default::default());
        self.scroll_roots_dirty = true;
    }

    fn retain_scroll_coverage(&mut self, facts: &Facts) {
        if self.scroll_roots.is_some() && (self.scroll_roots_dirty || facts.routes_changed) {
            self.scroll_roots = Some(self.covered(facts, true));
            self.scroll_roots_dirty = false;
        }
    }

    fn has_scroll_coverage(&self, authored: bool) -> bool {
        #[cfg(exact_native)]
        if !self.headers.is_empty() {
            return true;
        }
        self.scroll_roots.as_ref().is_some_and(|(covered, active)| {
            !covered.is_empty() || (authored && !active.is_empty())
        })
    }

    fn permits(&self, reader: &InputReader, node: InputNode, input: LiveInput) -> bool {
        let scroll = self.scroll_roots.as_ref().filter(|_| input == LiveInput::Scroll);
        #[cfg(debug_assertions)]
        let scroll = scroll.filter(|_| reader.seed() != crate::walk::InputSeed::RebuildBindings);
        let live = (scroll.is_none() && !reader.facts.visits.is_empty())
            .then(|| self.covered(reader.facts, reader.authored));
        let coverage = scroll.or(live.as_ref());
        let covered = |id| {
            #[cfg(exact_native)]
            if reader.ordered(self.headers.len(), || self.headers.contains_key(&id)) {
                return true;
            }
            coverage
                .as_ref()
                .is_some_and(|(rows, _)| reader.ordered(rows.len(), || rows.contains(&id)))
        };
        let active = |id| {
            coverage
                .as_ref()
                .is_some_and(|(_, active)| reader.ordered(active.len(), || active.contains(&id)))
        };
        attached(reader, node, input, covered, active)
    }
}

impl InputBindings {
    fn covered(&self, facts: &Facts, authored: bool) -> (Ids, Ids) {
        #[cfg(exact_native)]
        let tabbed = facts.presented.is_some();
        #[cfg(exact_native)]
        let selected = facts
            .presented
            .into_iter()
            .flat_map(|stack| {
                stack.visits.iter().enumerate().rev().map(move |(order, &visit)| {
                    input_read(Some(facts), || (visit, (stack.route, order)))
                })
            })
            .fold(BTreeMap::new(), |mut visits, row| {
                input_ordered(Some(facts), visits.len(), || visits.insert(row.0, row.1));
                visits
            });
        let rows = facts.visits.iter().enumerate().map(|(order, (visit, _))| {
            let visit = input_read(Some(facts), || *visit);
            let (node, outlet) =
                input_ordered(Some(facts), self.visits.len(), || self.visits.get(&visit))
                    .and_then(|rows| {
                        input_ordered(Some(facts), rows.len(), || rows.first_key_value())
                    })
                    .map(|(_, &entry)| entry)
                    .unwrap_or_default();
            let entry = Entry::new(visit, node, outlet, order as u32, 0, 0, 0);
            #[cfg(exact_native)]
            let entry = if tabbed {
                let (presented_stack, order) =
                    input_ordered(Some(facts), selected.len(), || selected.get(&visit))
                        .copied()
                        .unwrap_or_default();
                Entry { presented_stack, order: order as u32, ..entry }
            } else {
                entry
            };
            entry
        });
        let (mut covered, mut active) = (Ids::new(), Ids::new());
        for (node, blocked) in entry_coverage(rows, Some(facts)) {
            if blocked {
                input_ordered(Some(facts), covered.len(), || covered.insert(node));
            } else if authored {
                input_ordered(Some(facts), active.len(), || active.insert(node));
            }
        }
        (covered, active)
    }
}

struct ValidateInputRecord;
impl crate::Sink for ValidateInputRecord {
    const TABLES: u32 = !0;
    fn roots(&mut self, _: Vec<u32>) -> crate::Refusal {
        Ok(())
    }
    fn item(&mut self, _: crate::Item) -> crate::Refusal {
        Ok(())
    }
    fn row<R: crate::Side>(&mut self, _: R, _: String) -> crate::Refusal {
        Ok(())
    }
}

/// Validate the changed records with the scene writer. A failed local check or a
/// row that depends on another branch requires the complete publication oracle.
fn admission_records_publish(kernel: &dyn SceneDom, facts: &Facts, since: Option<u64>) -> bool {
    #[cfg(exact_native)]
    if [PropId::Commandfor, PropId::NavigationScroll, PropId::Popover, PropId::AlertPart]
        .into_iter()
        .any(|prop| kernel.has_prop(prop))
    {
        return false;
    }

    let quiet = Facts {
        #[cfg(debug_assertions)]
        work: None,
        ..*facts
    };
    let authored_inert = facts.read_authored_inert(kernel);
    let mut valid = |key| {
        let Some(node) = kernel.node_by_key(key) else { return true };
        #[cfg(debug_assertions)]
        if let Some(work) = facts.work {
            work.update(|[reads, records, text]| [reads, records + 1, text]);
        }
        // An inline or detached node can gain a record on a later commit
        // whose receipt only names its old and new parents.
        #[cfg(exact_native)]
        if node.props.str(PropId::SemanticTag) == Some("dialog")
            || node.props.str(PropId::AccessibilityRole) == Some("alertdialog")
        {
            return false;
        }
        let presentation = node.props.str(PropId::NavigationPresentation).unwrap_or_default();
        lists_children(&node)
            && crate::Presentation::from_kernel(presentation).is_some()
            && crate::walk::record_node(
                kernel,
                &node,
                &quiet,
                authored_inert,
                &mut ValidateInputRecord,
            )
            .is_ok()
    };
    match since.and_then(|epoch| kernel.receipts_since(epoch)) {
        Some(receipts) => {
            receipts.into_iter().all(|r| r.created.into_iter().chain(r.touched).all(&mut valid))
        }
        None => kernel.live_slots().into_iter().map(|slot| kernel.slot_key(slot)).all(valid),
    }
}

fn candidate_node(n: &SceneNode<'_>) -> bool {
    visit(n).is_some()
        || (cfg!(exact_native)
            && [PropId::NavigationKey, PropId::NavigationBar, PropId::NavigationScroll]
                .into_iter()
                .any(|id| n.props.contains(id)))
}

fn visit(n: &SceneNode<'_>) -> Option<u64> {
    n.props.str(PropId::NavigationKey)?.parse().ok()
}

#[cfg(exact_native)]
fn covered_header(
    kernel: &dyn SceneDom,
    route: &SceneNode<'_>,
    facts: &Facts,
    visit: &mut dyn FnMut(&SceneNode<'_>),
) -> Option<u32> {
    use exact_style_api::css::bars;
    use std::cell::RefCell;

    struct Header<'a, 'b> {
        kernel: &'a dyn SceneDom,
        route: u32,
        back: Option<&'a str>,
        facts: &'a Facts<'a>,
        visit: RefCell<&'b mut dyn FnMut(&SceneNode<'_>)>,
    }
    impl bars::Tree for Header<'_, '_> {
        type Node = u32;

        fn facts(&self, id: u32) -> u32 {
            self.facts.count_input();
            let Some(node) = self.kernel.node(id) else { return 0 };
            (self.visit.borrow_mut())(&node);
            let opens = SceneInvocation::of(self.kernel, &node).is_some_and(|i| i.opens());
            node.bar_facts(self.facts.pressed.is_some_and(|pressed| pressed(id)), opens, self.back)
        }

        fn children(&self, id: u32) -> Vec<u32> {
            let first_only = id == self.route;
            #[cfg(debug_assertions)]
            let first_only =
                first_only && self.facts.input_seed != crate::walk::InputSeed::ReadArena;
            self.kernel
                .node(id)
                .into_iter()
                .flat_map(|n| n.child_nodes())
                .take(if first_only { 1 } else { usize::MAX })
                .map(|child| {
                    self.facts.count_input();
                    child.id
                })
                .collect()
        }
    }
    let mode = route.props.str(PropId::NavigationBar).unwrap_or("auto");
    if !kernel.is_route(route.id)
        || !matches!(mode, "auto" | "transparent")
        || !lists_children(route)
    {
        return None;
    }
    let tree = Header { kernel, route: route.id, back: None, facts, visit: RefCell::new(visit) };
    bars::header_bar(&tree, route.id, true).map(|shape| shape.header)
}

/// Inline runs and metadata's children have no separate scene record.
pub(crate) fn lists_children(n: &SceneNode<'_>) -> bool {
    exports_children(n.node_type)
}

fn exports_children(kind: NodeType) -> bool {
    !(cfg!(exact_scene_admission) && kind.is_metadata())
}

fn attached_outlet<'a>(
    kernel: &'a dyn SceneDom,
    mut n: SceneNode<'a>,
    dependencies: &mut BTreeSet<NodeKey>,
) -> Result<u32, Option<NodeKey>> {
    let mut outlet = 0;
    loop {
        dependencies.insert(n.key);
        if n.is_root {
            return Ok(outlet);
        }
        let parent = n.parent.and_then(|id| kernel.node(id)).ok_or(Some(n.key))?;
        dependencies.insert(parent.key);
        if n.is_inline_run() || !lists_children(&parent) {
            return Err(None);
        }
        if outlet == 0 && parent.props.contains(PropId::NavigationBack) {
            outlet = parent.id;
        }
        n = parent;
    }
}

fn order_path(
    kernel: &dyn SceneDom,
    node: SceneNode<'_>,
    previous: &[(NodeKey, usize)],
    facts: &Facts,
) -> Vec<(NodeKey, usize)> {
    let mut path = Vec::new();
    let mut at = Some(node.key.index);
    let mut old = previous.iter().rev();
    while let Some(slot) = at {
        let key = kernel.slot_key(slot);
        at = kernel.slot_parent(slot);
        let siblings =
            at.map_or_else(|| kernel.root_slots(), |parent| kernel.slot_children(parent));
        facts.count_input();
        let index = match old.next() {
            Some(&(before, index)) if key == before && siblings.get(index) == Some(&slot) => index,
            _ => siblings
                .iter()
                .inspect(|_| facts.count_input())
                .position(|&id| id == slot)
                .expect("attached binding has an ordinal"),
        };
        path.push((key, index));
    }
    path.reverse();
    path
}

/// Realized entry roots and their settled coverage for an authored Back reader.
#[doc(hidden)]
pub fn navigation_coverage(
    facts: &Facts<'_>,
    binding: impl Fn(u64) -> Option<(u32, u32)>,
) -> (Ids, Ids) {
    #[cfg(exact_native)]
    let selected: BTreeMap<_, _> = facts
        .presented
        .into_iter()
        .flat_map(|stack| {
            stack.visits.iter().zip(0..).map(move |(&visit, order)| (visit, (stack.route, order)))
        })
        .collect();
    let rows: Vec<_> = facts
        .visits
        .iter()
        .zip(0..)
        .map(|(&(visit, _), order)| {
            let (node, outlet) = binding(visit).unwrap_or_default();
            let entry = Entry::new(visit, node, outlet, order, 0, 0, 0);
            #[cfg(exact_native)]
            let entry = if facts.presented.is_some() {
                let (presented_stack, order) = selected.get(&visit).copied().unwrap_or_default();
                Entry { presented_stack, order, ..entry }
            } else {
                entry
            };
            entry
        })
        .collect();
    let roots = rows.iter().filter_map(|row| (row.node != 0).then_some(row.node)).collect();
    let covered = entry_coverage(rows.into_iter(), Some(facts))
        .filter_map(|(node, blocked)| blocked.then_some(node))
        .collect();
    (roots, covered)
}

fn entry_coverage<'a>(
    rows: impl Iterator<Item = Entry>,
    facts: Option<&'a Facts<'a>>,
) -> impl Iterator<Item = (u32, bool)> + 'a {
    use crate::snapshot::coverage_outlet;

    let rows: Vec<_> = rows.collect();
    let mut top = BTreeMap::<u32, u32>::new();
    #[cfg(exact_native)]
    let mut selected_top: Option<(u32, u64, u32)> = None;
    #[cfg(exact_native)]
    let mut active_top = BTreeMap::<u32, u32>::new();
    let mut outlet = 0;
    for row in &rows {
        #[cfg(exact_native)]
        if row.stack().is_some() {
            selected_top = selected_top.max(Some((row.order, row.visit, row.outlet)));
            let len = active_top.len();
            input_ordered(facts, len, || {
                active_top
                    .entry(row.outlet)
                    .and_modify(|order| *order = (*order).max(row.order))
                    .or_insert(row.order);
            });
        }
        outlet = coverage_outlet(outlet, row);
        let len = top.len();
        input_ordered(facts, len, || {
            top.entry(outlet)
                .and_modify(|order| *order = (*order).max(row.order))
                .or_insert(row.order);
        });
    }
    #[cfg(exact_native)]
    if selected_top.is_some() {
        top = active_top;
    }
    rows.into_iter().filter_map(move |row| {
        let covered = input_ordered(facts, top.len(), || top.get(&row.outlet)) != Some(&row.order);
        #[cfg(exact_native)]
        let covered = covered
            || selected_top.is_some_and(|(_, _, outlet)| outlet == 0 || row.stack().is_none());
        (row.node != 0).then_some((row.node, covered))
    })
}

#[cfg(all(exact_native, test))]
mod tests {
    use super::*;
    use crate::{Item, Kind, Node, Producer, Tables};

    #[test]
    fn an_unbound_visit_leaves_other_outlets_live_and_an_explicit_pending_entry_covers() {
        for (pending_outlet, covered) in [(0, false), (9, true)] {
            let rows =
                vec![Entry::new(1, 1, 9, 1, 0, 0, 0), Entry::new(2, 0, pending_outlet, 2, 0, 0, 0)];
            let mut tables = Tables {
                roots: vec![9],
                items: [(9, vec![1]), (1, vec![])]
                    .into_iter()
                    .map(|(node, children)| Item {
                        node: Node {
                            node,
                            generation: 1,
                            kind: Kind::Box as u32,
                            ..Node::default()
                        },
                        children,
                    })
                    .collect(),
                ..Tables::default()
            };
            for &row in &rows {
                tables.sides.entries.insert(row.visit, (row, String::new()));
            }
            let mut walk = Producer::new(1, 1).unwrap();
            walk.walked(tables).unwrap();
            assert_eq!(walk.snapshot().inert(1), covered, "pending outlet {pending_outlet}");
            assert_eq!(
                entry_coverage(rows.into_iter(), None).any(|row| row == (1, true)),
                covered,
                "pending outlet {pending_outlet}"
            );
        }
    }
}

/// Read the target and its ancestors in the current commit.
pub fn live_target(
    reader: &InputReader,
    target: Target,
    input: LiveInput,
    bindings: Option<&dyn LiveCoverage>,
) -> bool {
    #[cfg(debug_assertions)]
    let seed = reader.seed();
    let flags = matches!(input, LiveInput::Press | LiveInput::Text);
    #[cfg(debug_assertions)]
    let flags = flags
        && !matches!(
            seed,
            crate::walk::InputSeed::IgnoreFlags | crate::walk::InputSeed::AdmitAttached
        );
    let Some(n) = reader.target(target, flags) else { return false };
    #[cfg(debug_assertions)]
    if seed == crate::walk::InputSeed::IgnoreAncestry {
        return reader.kernel.slot_is_root(n.0) || reader.kernel.slot_parent(n.0).is_some();
    }

    #[cfg(debug_assertions)]
    let bindings = bindings.filter(|_| {
        !matches!(
            seed,
            crate::walk::InputSeed::IgnoreCoverage | crate::walk::InputSeed::AdmitAttached
        )
    });
    if let Some(bindings) = bindings.filter(|_| input != LiveInput::Observation) {
        return bindings.permits(reader, n, input);
    }
    attached(reader, n, input, |_| false, |_| false)
}

/// Check a named Back control against the same live ancestry as ordinary input.
#[doc(hidden)]
pub fn live_guard_target(
    kernel: &dyn SceneDom,
    node: NodeKey,
    facts: &Facts,
    roots: &Ids,
    covered: &Ids,
) -> bool {
    let empty = Snapshot::default();
    let reader = empty.admission(kernel, facts, true);
    attached(
        &reader,
        InputNode(node.index),
        LiveInput::Press,
        |id| covered.contains(&id),
        |id| roots.contains(&id) && !covered.contains(&id),
    )
}

#[inline]
fn attached(
    reader: &InputReader<'_>,
    InputNode(mut slot): InputNode,
    input: LiveInput,
    covered: impl Fn(u32) -> bool,
    active: impl Fn(u32) -> bool,
) -> bool {
    let kernel = reader.kernel;
    let mut inherits = reader.authored
        && !matches!(input, LiveInput::Observation | LiveInput::Control { authored: false, .. });
    loop {
        let id = || kernel.slot_id(slot);
        if covered(id()) {
            return false;
        }
        #[cfg(exact_native)]
        if matches!(input, LiveInput::Control { host_cover: true, .. })
            && kernel.slot_cover(slot) == Some(HostCover::Whole)
        {
            return false;
        }
        if inherits {
            let props = kernel.slot_props(slot);
            let own = reader.read(|| props.bool(PropId::Inert) == Some(true));
            #[cfg(debug_assertions)]
            let own = own && reader.seed() != crate::walk::InputSeed::IgnoreAuthoredInert;
            let sheet = || {
                if !active(id()) {
                    return false;
                }
                #[cfg(debug_assertions)]
                match reader.seed() {
                    crate::walk::InputSeed::InheritThroughSheet => return false,
                    crate::walk::InputSeed::CutAtPush => return true,
                    _ => {}
                }
                reader.read(|| {
                    props.str(PropId::NavigationPresentation).and_then(Presentation::from_kernel)
                        == Some(Presentation::Sheet)
                })
            };
            match inert_at(own, sheet) {
                Some(true) => return false,
                Some(false) => inherits = false,
                None => {}
            }
        }
        if kernel.slot_is_root(slot) {
            return true;
        }
        if kernel.slot_is_inline_run(slot) {
            return false;
        }
        let Some(parent) = kernel.slot_parent(slot) else { return false };
        if !reader.read(|| exports_children(kernel.slot_node_type(parent))) {
            return false;
        }
        slot = parent;
    }
}

#[cfg(test)]
#[test]
fn dependency_capture_copies_no_retained_children() {
    use crate::test_dom::TestDom as WebDom;
    use exact_engine_api::host_seams::web_runtime::DomOp as Op;
    for seed in [false, true] {
        let counts = [10, 1_000, 10_000].map(|rows| {
            let mut k = WebDom::with_monospace();
            let mut ops: Vec<_> =
                (1..=rows + 1).map(|id| Op::CreateView { id, node_type: NodeType::View }).collect();
            ops.extend([
                Op::SetChildren { id: 1, children: (2..=rows + 1).collect() },
                Op::SetProp { id: 1, prop: PropId::NavigationBack, value: "back".into() },
            ]);
            k.commit(&ops).unwrap();
            let start = std::time::Instant::now();
            let node = SceneDom::node(&k, 1).unwrap();
            let mut row = Dependency::new(&node);
            let copied = seed.then(|| k.slot_children(node.key.index));
            let copies = copied.as_ref().map_or(0, Vec::len);
            assert!(!row.changed(&k, &node, &Facts::default(), true));
            eprintln!("dependency capture {rows}: {copies} copied ids in {:?}", start.elapsed());
            copies
        });
        assert_eq!(counts == [0; 3], !seed, "an outlet dependency copies no child ids: {counts:?}");
    }
}

#[cfg(test)]
#[test]
fn retained_binding_reads_the_rehydrated_child_order() {
    use crate::test_dom::TestDom as WebDom;
    use exact_engine_api::host_seams::web_runtime::DomOp as Op;

    let mut kernel = WebDom::with_monospace();
    let initial = [
        Op::CreateView { id: 1, node_type: NodeType::View },
        Op::CreateView { id: 2, node_type: NodeType::View },
        Op::CreateView { id: 3, node_type: NodeType::View },
        Op::SetProp { id: 1, prop: PropId::NavigationBack, value: "back".into() },
        Op::SetProp { id: 2, prop: PropId::NavigationKey, value: "7".into() },
        Op::SetProp { id: 3, prop: PropId::NavigationKey, value: "7".into() },
        Op::SetChildren { id: 1, children: vec![2, 3] },
        Op::AttachRoot { id: 1 },
    ];
    kernel.commit(&initial).unwrap();
    let facts = Facts::default();
    let mut bindings = InputBindings::default();
    bindings.retain(&kernel, &facts, None, AdmissionCheck::Mounted);
    assert_eq!(bindings.visit_binding(7), Some((2, 1)));
    let epoch = kernel.epoch();
    let mut copy = kernel.rehydrated();
    copy.commit(&[Op::SetChildren { id: 1, children: vec![3, 2] }]).unwrap();
    assert!(SceneDom::receipts_since(&copy, epoch).is_some());
    let mut fresh = InputBindings::default();
    fresh.retain(&copy, &facts, None, AdmissionCheck::Mounted);
    assert_eq!(fresh.visit_binding(7), Some((3, 1)));
    bindings.retain(&copy, &facts, Some(epoch), AdmissionCheck::Mounted);
    assert_eq!(bindings.visit_binding(7), fresh.visit_binding(7));

    bindings.retain(&kernel, &facts, Some(epoch), AdmissionCheck::Mounted);
    assert_eq!(bindings.visit_binding(7), Some((2, 1)));

    copy.reset();
    copy.commit(&initial).unwrap();
    copy.commit(&[Op::SetChildren { id: 1, children: vec![3, 2] }]).unwrap();
    bindings.retain(&copy, &facts, Some(copy.epoch()), AdmissionCheck::Mounted);
    assert_eq!(bindings.visit_binding(7), Some((3, 1)));
}

#[cfg(test)]
#[test]
fn clearing_navigation_releases_binding_dependencies() {
    use crate::test_dom::TestDom as WebDom;
    use exact_engine_api::host_seams::web_runtime::DomOp as Op;

    let mut kernel = WebDom::with_monospace();
    kernel
        .commit(&[
            Op::CreateView { id: 1, node_type: NodeType::View },
            Op::CreateView { id: 2, node_type: NodeType::View },
            Op::SetProp { id: 1, prop: PropId::NavigationBack, value: "back".into() },
            Op::SetProp { id: 2, prop: PropId::NavigationKey, value: "7".into() },
            Op::SetChildren { id: 1, children: vec![2] },
            Op::AttachRoot { id: 1 },
        ])
        .unwrap();
    let mut bindings = InputBindings::default();
    let facts = Facts::default();
    bindings.retain(&kernel, &facts, None, AdmissionCheck::Mounted);
    assert_eq!(bindings.visit_binding(7), Some((2, 1)));
    assert_eq!(bindings.dependencies.len(), 2);
    let epoch = kernel.epoch();
    kernel
        .commit(&[
            Op::ClearProp { id: 1, prop: PropId::NavigationBack },
            Op::ClearProp { id: 2, prop: PropId::NavigationKey },
        ])
        .unwrap();
    bindings.retain(&kernel, &facts, Some(epoch), AdmissionCheck::Mounted);
    assert_eq!(bindings.visit_binding(7), None);
    assert!(bindings.dependencies.is_empty());
    assert!(kernel.node(1).is_some() && kernel.node(2).is_some());
}
