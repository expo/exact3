//! Document-ordered nodes and regions in the lexical frame that owns them.
use super::{Budget, Region};
#[cfg(exact_core_no_std)]
#[allow(unused_imports)]
use crate::no_std_prelude::*;
use exact_core::keyed::{
    instances::{Context, Instances, LocalWrites},
    schedule::{Group, Place, Site, Topology},
    tree::{Declarations, Node},
};
use exact_core::{layout_seam::LayoutKind, scene_delta::Field};
use exact_core_eval::{run, ReadSite, Scope, Step, Trap};
use exact_plan::{BindingsId, NodesId, Opcode, Plan, RegionKind, SlotsId, Value};

type Body = Vec<Step>;
pub struct Template {
    tree: Topology,
    nodes: Declarations<BindingsId>,
}
pub type Render = fn(
    &Forest,
    &Plan,
    &mut dyn Scope,
    &Instances<Value>,
    &LocalWrites<Value>,
) -> Result<(Vec<Node<Value>>, Instances<Value>), Trap>;
pub struct LeafBindingPlan {
    declaration: u32,
    branch_regions: Vec<u32>,
    dynamic_indices: Vec<usize>,
}

pub struct Forest {
    tree: Topology,
    nodes: Declarations<(BindingsId, Body)>,
    regions: Vec<Region>,
    /// Lowered argument expressions per `component_uses` row (`LLP 1243.002` D2).
    use_args: Vec<Vec<Body>>,
    initializers: Vec<Vec<(SlotsId, Body)>>,
    scoped: bool,
}
type Lower = fn(&[u8]) -> Result<Body, String>;
/// Where a branch renders: its region, which arm, the path of its site and its key.
#[derive(Clone, Copy)]
struct Arm<'a> {
    region: u32,
    branch: usize,
    path: &'a str,
    key: &'a str,
}
/// An occurrence of a keyed region: its identity among the region's keys, its item, the
/// bytes its key charges to the render's budget, and whether its key read nothing but its
/// item and index.
#[derive(Clone)]
pub struct Keyed {
    pub identity: String,
    pub key: Value,
    pub item: Value,
    pub bytes: usize,
    pub own: bool,
}

/// What an earlier render kept of a keyed region's occurrences, by index.
pub trait Kept {
    /// The identity kept at `index`, when it was given the same `key`.
    fn identity(&self, index: usize, key: &Value) -> Option<String>;
    /// The bytes of the key kept at `index`, when `item` is the item kept there, one
    /// allocation, under a key that read nothing but its item and index: that key and its
    /// identity stand without running it.
    fn stands(&self, index: usize, item: &Value) -> Option<usize>;
    /// The identity kept at `index`, which an earlier answer named.
    fn at(&self, index: usize) -> &str;
    /// The kept count when every kept occurrence has a distinct identity, width is one and
    /// no body reads an occurrence's index, allowing run-based structural matching.
    fn unique_len(&self) -> Option<usize> {
        None
    }
    /// Appending keeps earlier indices valid even for position-dependent bodies.
    fn append_len(&self) -> Option<usize> {
        self.unique_len()
    }
    /// The old index of `identity` among the kept occurrences, if present.
    fn identity_index(&self, _: &str) -> Option<usize> {
        None
    }
}
/// No earlier render: every key runs.
pub struct Fresh;
impl Kept for Fresh {
    fn identity(&self, _: usize, _: &Value) -> Option<String> {
        None
    }
    fn stands(&self, _: usize, _: &Value) -> Option<usize> {
        None
    }
    fn at(&self, _: usize) -> &str {
        unreachable!("a fresh render names no kept identity")
    }
}

/// A keyed region's occurrences: `len` items, and each whose key ran, by index; every
/// other index holds the occurrence kept there, whose key and identity stand. When `runs`
/// is `Some`, each `(old_start, new_start, count)` names a contiguous run of surviving
/// occurrences whose keys depend only on their items.
pub struct Occurrences {
    /// The full key charge when the render saw every key or a checked prefix.
    pub key_bytes: Option<usize>,
    pub len: usize,
    pub keyed: Vec<(usize, Keyed)>,
    pub runs: Option<Vec<(usize, usize, usize)>>,
}
/// Slot-fill binding carried down a framed component invocation (`LLP 1243.002` D1/D2):
/// remembers the caller's `slot_arm`, `Context`, and enclosing slot chain so `Site::Slot`
/// renders the caller's children in the caller's lexical context.
pub(crate) struct SlotLink<'a> {
    pub(crate) def: u32,
    pub(crate) slot_arm: Option<u32>,
    pub(crate) caller_context: Context<Value>,
    pub(crate) up: Option<&'a SlotLink<'a>>,
}

/// Restores a caller's [`Context`] while delegating global/root reads to `base` when rendering
/// a `slot` fill inside a framed component body (`LLP 1243.002` D1/D2).
pub(crate) struct CallerScope<'a> {
    pub(crate) context: &'a Context<Value>,
    pub(crate) base: &'a mut dyn Scope,
}

impl Scope for CallerScope<'_> {
    fn component_prop(
        &mut self,
        plan: &Plan,
        derive: u32,
        pc: usize,
        depth: usize,
    ) -> Result<Option<Value>, Trap> {
        if let Some(v) = self.context.component_prop(derive) {
            return Ok(Some(v.clone()));
        }
        self.base.component_prop(plan, derive, pc, depth)
    }
    fn slot(&mut self, id: SlotsId, pc: usize) -> Result<Value, Trap> {
        if let Some((_, v)) = self.context.owner_slot(id.0) {
            return Ok(v.clone());
        }
        self.base.slot(id, pc)
    }
    fn derive(&mut self, id: u32, pc: usize) -> Result<Value, Trap> {
        self.base.derive(id, pc)
    }
    fn resource(
        &mut self,
        index: u32,
        part: exact_core_eval::ResourcePart,
        pc: usize,
    ) -> Result<Value, Trap> {
        self.base.resource(index, part, pc)
    }
    fn mutation(&mut self, index: usize, failed: bool, pc: usize) -> Result<Value, Trap> {
        self.base.mutation(index, failed, pc)
    }
    fn resource_failure(&mut self, index: usize, pc: usize) -> Result<Value, Trap> {
        self.base.resource_failure(index, pc)
    }
    fn mutation_failure(&mut self, index: usize, pc: usize) -> Result<Value, Trap> {
        self.base.mutation_failure(index, pc)
    }
    fn executable(&self, id: u32) -> Option<alloc::rc::Rc<[Step]>> {
        self.base.executable(id)
    }
    fn cut(&self, region: Option<u32>) -> Option<u16> {
        self.context.cut(region)
    }
    fn clock(&mut self) -> Option<f64> {
        self.base.clock()
    }
    fn routes(&self) -> Option<&exact_core_eval::routes::Routes> {
        self.base.routes()
    }
    fn refuse(&mut self, intent: &str, message: &str) {
        self.base.refuse(intent, message)
    }
    fn bound(&self, depth: u16, pc: usize) -> Result<Value, Trap> {
        self.context
            .bound(depth)
            .cloned()
            .ok_or(Trap::BadScope { pc, depth })
    }
    fn item(&self, depth: u16, pc: usize) -> Result<Value, Trap> {
        self.context
            .item(depth)
            .map(|(v, _)| v.clone())
            .ok_or(Trap::BadScope { pc, depth })
    }
    fn index(&self, depth: u16, pc: usize) -> Result<Value, Trap> {
        self.context
            .item(depth)
            .map(|(_, i)| Value::Number(i as f64))
            .ok_or(Trap::BadScope { pc, depth })
    }
    fn reads(&mut self) -> Option<&mut alloc::collections::BTreeSet<usize>> {
        self.base.reads()
    }
}

/// The frame of an enclosing arm: its region, item, index and lexical context.
#[derive(Clone)]
pub struct Enclosing {
    pub region: u32,
    pub value: Option<Value>,
    pub index: Option<usize>,
    pub context: Context<Value>,
}
/// The enclosing frames as a render descends, innermost first.
pub struct Link<'a> {
    frame: Enclosing,
    up: Option<&'a Link<'a>>,
}
/// A keyed region that is a node's only content, met inside an occurrence: its region,
/// the path of its site, its enclosing frames from the outermost, and its context.
#[derive(Clone)]
pub struct SoleSite {
    pub region: u32,
    pub node: String,
    pub path: String,
    pub frames: Vec<Enclosing>,
    pub context: Context<Value>,
}
/// Renders a keyed region that is a node's only content, so that its caller can keep it:
/// the node's children and the bytes they charge.
pub trait Sole {
    fn keeps(&self, plan: &Plan, region: u32, inside_gate: bool) -> bool;
    fn tracks_owned(&self) -> bool;
    fn keeps_window(&self, region: u32) -> bool;
    fn begin(&mut self);

    /// Charge the enclosing traversal before it evaluates the next site.
    fn charge_outer(&mut self, p: &Plan, bytes: usize) -> Result<(), Trap>;
    fn release_outer(&mut self, bytes: usize);
    fn panel_facts(&mut self, facts: Box<dyn core::any::Any>);
    fn collects_panel_facts(&self) -> bool;
    /// The panel facts of the rows of the window at the node `node`, as this render leaves
    /// them; none where the hook keeps no windows.
    fn window_facts(&self, _node: &str) -> Option<Vec<&dyn core::any::Any>> {
        None
    }
    fn selects_panels(&self) -> bool;
    fn placed(&mut self, key: &str, id: exact_core::SlotId) -> bool;
    fn replaced(&mut self, ids: &[exact_core::SlotId]);
    fn retiring(&mut self, ids: &[exact_core::SlotId]);
    /// The nodes of occurrences about to render again: their kept regions' charges are
    /// spent before any of them renders.
    fn released(&mut self, _: &[exact_core::SlotId]) {}
    /// Whether kept regions wait to be visited in document order.
    fn schedules(&self) -> bool {
        false
    }
    fn before_kept(
        &mut self,
        plan: &Plan,
        node: exact_core::SlotId,
        scope: &mut dyn Scope,
        turn: &exact_core::Turn<'_>,
    ) -> Result<(), Trap>;

    fn render(
        &mut self,
        forest: &Forest,
        site: SoleSite,
        p: &Plan,
        scope: &mut dyn Scope,
        writes: &LocalWrites<Value>,
        live: &mut Instances<Value>,
    ) -> Result<(Vec<Node<Value>>, usize), Trap>;
}
pub type Hook<'h> = Option<&'h mut dyn Sole>;

/// Run `f` in the scope `frames` enclose, outermost first, over `scope`.
pub fn within<T>(
    frames: &[Enclosing],
    scope: &mut dyn Scope,
    f: impl FnOnce(&mut dyn Scope) -> T,
) -> T {
    within_tracking(frames, scope, false, f)
}

pub(crate) fn within_tracking<T>(
    frames: &[Enclosing],
    scope: &mut dyn Scope,
    track_owned: bool,
    f: impl FnOnce(&mut dyn Scope) -> T,
) -> T {
    match frames.split_first() {
        None => f(scope),
        Some((e, rest)) => {
            let mut item = super::Item {
                region: Some(e.region),
                value: e.value.as_ref(),
                index: e.index,
                outer: scope,
                context: e.context.clone(),
                initializing: Default::default(),
                track_owned,
            };
            within_tracking(rest, &mut item, track_owned, f)
        }
    }
}

/// Collect dependencies on values in frames enclosing a window's subject.
pub fn window_subject<T>(
    context: &Context<Value>,
    scope: &mut dyn Scope,
    f: impl FnOnce(&mut dyn Scope) -> T,
) -> T {
    f(&mut super::Item {
        region: None,
        value: None,
        index: None,
        outer: scope,
        context: context.clone(),
        initializing: Default::default(),
        track_owned: true,
    })
}

/// The frame address of the occurrence keyed `key` of the region at `path`: the path, the
/// key's length and the key, with a colon after each of the first two.
pub fn address(path: &str, key: &str) -> String {
    let mut out = String::with_capacity(path.len() + key.len() + 6);
    out.push_str(path);
    out.push(':');
    push_decimal(&mut out, key.len());
    out.push(':');
    out.push_str(key);
    out
}

/// `n` in decimal, appended to `out`.
fn push_decimal(out: &mut String, mut n: usize) {
    let mut digits = [b'0'; 20];
    let mut at = digits.len();
    loop {
        at -= 1;
        digits[at] += (n % 10) as u8;
        n /= 10;
        if n == 0 {
            break;
        }
    }
    out.extend(digits[at..].iter().map(|&d| char::from(d)));
}

/// One occurrence rendered on its own.
pub struct Rendered {
    pub nodes: Vec<Node<Value>>,
    pub reads: alloc::collections::BTreeSet<usize>,
    pub bytes: usize,
}
/// The single keyed collection occupies this interval among its parent's children.
/// Synthetic `component_defs` carrier regions are excluded, while static `component_uses`
/// (`u.arm.is_none()`) enter the common interval so component-only and mixed plans mount
/// through the same keyed forest (`LLP 1243.002` D2).
pub fn interval(p: &Plan) -> Option<exact_core::keyed::schedule::Interval<NodesId>> {
    let regions = p
        .regions
        .iter()
        .enumerate()
        .filter(|(i, r)| {
            r.arm.is_none() && !p.is_component_region(exact_plan::RegionsId(*i as u32))
        })
        .map(|(_, r)| (r.parent, r.order));
    let uses = p
        .component_uses
        .iter()
        .filter(|u| u.arm.is_none())
        .map(|u| (u.parent, u.order));
    exact_core::keyed::schedule::Interval::common(regions.chain(uses), |id| {
        let n = p.node(id);
        (n.parent, n.order)
    })
}

/// The layout parent of a declaration. An arm root contributes children
/// directly to the enclosing region's parent. For a node inside a compiled-once
/// component def carrier arm, returns the parent of the first use site (or `None`).
pub fn layout_parent(p: &Plan, n: &exact_plan::NodesRow) -> Option<NodesId> {
    let mut arm = n.arm;
    let mut parent = n.parent;
    while parent.is_none() {
        let arm_id = arm?;
        let region_id = p.arm(arm_id).region;
        if p.is_component_region(region_id) {
            let def_idx = p.component_defs.iter().position(|d| d.arm == arm_id)?;
            let u = p
                .component_uses
                .iter()
                .find(|u| u.def.0 as usize == def_idx)?;
            parent = u.parent;
            arm = u.arm;
            continue;
        }
        let region = p.region(region_id);
        parent = region.parent;
        arm = region.arm;
    }
    parent
}

impl Template {
    pub fn declared(
        p: &Plan,
        kind: impl Fn(&exact_plan::NodesRow) -> Option<LayoutKind>,
        field: impl Fn(&exact_plan::BindingsRow) -> Result<Option<Field>, &'static str>,
    ) -> Result<Self, &'static str> {
        let span = interval(p).ok_or("regions.container")?.map(|id| id.0);
        let root = p.node(NodesId(span.parent));
        use LayoutKind as K;
        const CONTAINERS: &[K] = &[
            K::Container,
            K::Scroll,
            K::ButtonBox,
            K::Link,
            K::Table,
            K::TableCaption,
            K::TableHead,
            K::TableBody,
            K::TableFoot,
            K::TableRow,
            K::TableCell,
            K::Popover,
            K::Canvas,
            K::Svg,
        ];
        if root.arm.is_some() || !kind(&root).is_some_and(|k| CONTAINERS.contains(&k)) {
            return Err("regions.container");
        }
        let places = p
            .nodes
            .iter()
            .map(|n| Place {
                arm: n.arm.map(|id| id.0),
                parent: n.parent.map(|id| id.0),
                order: n.order,
            })
            .collect::<Vec<_>>();
        let regions = p
            .regions
            .iter()
            .map(|r| Place {
                arm: r.arm.map(|id| id.0),
                parent: r.parent.map(|id| id.0),
                order: r.order,
            })
            .collect::<Vec<_>>();
        let skip_regions = (0..p.regions.len())
            .map(|i| p.is_component_region(exact_plan::RegionsId(i as u32)))
            .collect::<Vec<_>>();
        let uses = p
            .component_uses
            .iter()
            .map(|u| Place {
                arm: u.arm.map(|id| id.0),
                parent: u.parent.map(|id| id.0),
                order: u.order,
            })
            .collect::<Vec<_>>();
        let slots = p
            .component_slots
            .iter()
            .map(|sl| Place {
                arm: sl.arm.map(|id| id.0),
                parent: sl.parent.map(|id| id.0),
                order: sl.order,
            })
            .collect::<Vec<_>>();
        let tree = Topology::with_uses(span, &places, &regions, &uses, &slots, &skip_regions)?;
        if p.regions.iter().enumerate().any(|(i, r)| {
            !skip_regions[i]
                && !matches!(
                    (r.kind, r.arms.len),
                    (RegionKind::When, 1 | 2) | (RegionKind::Match, 2) | (RegionKind::Each, 1)
                )
        }) {
            return Err("regions.arm-shape");
        }
        let sites = tree.descendants_with_uses(
            |i| {
                let a = p.regions[i as usize].arms;
                a.start..a.start + a.len
            },
            |use_idx| {
                let Some(u) = p.component_uses.get(use_idx as usize) else {
                    return (None, None);
                };
                let def_arm = Some(p.component_def(u.def).arm.0);
                let slot_arm = p
                    .use_frame(exact_plan::ComponentUsesId(use_idx))
                    .and_then(|uf| uf.slot_arm.map(|a| a.0));
                (def_arm, slot_arm)
            },
        )?;
        let nodes = Declarations::new(sites, |id| {
            let n = p.node(NodesId(id));
            let kind = kind(&n).ok_or("regions.arm-shape")?;
            let mut fields = Vec::new();
            for b in n.bindings.iter() {
                if let Some(f) = field(&p.binding(b))? {
                    fields.push((f, b));
                }
            }
            Ok::<_, &'static str>((kind, fields))
        })?;
        Ok(Self { tree, nodes })
    }
    pub fn lower_forest(self, p: &Plan, lower: Lower) -> Result<Forest, String> {
        let nodes = self
            .nodes
            .compile(|id| lower(p.code(p.binding(id).expr)).map(|body| (id, body)))?;
        let regions = p
            .regions
            .iter()
            .map(|r| {
                // A settled slot or derive, read whole, holds no number that is not finite.
                let held = match *p.code(r.subject) {
                    [load, a, b, c, d, end] if end == Opcode::Return as u8 => {
                        let id = u32::from_le_bytes([a, b, c, d]);
                        load == Opcode::LoadSlot as u8
                            || (load == Opcode::LoadDerive as u8
                                && p.derives.get(id as usize).is_some_and(|d| !d.unsettled))
                    }
                    _ => false,
                };
                Ok(Region {
                    computed: !held,
                    subject: lower(p.code(r.subject))?,
                    key: (r.kind == RegionKind::Each)
                        .then(|| lower(p.code(r.key)))
                        .transpose()?,
                })
            })
            .collect::<Result<_, String>>()?;
        let mut initializers = vec![Vec::new(); p.arms.len()];
        for (i, s) in p.slots.iter().enumerate() {
            if let Some(arm) = s.owner {
                initializers[arm.0 as usize].push((SlotsId(i as u32), lower(p.code(s.init))?));
            }
        }
        let use_args = p
            .component_uses
            .iter()
            .map(|u| {
                u.args
                    .iter()
                    .map(|arg_id| lower(p.code(p.arg(arg_id).expr)))
                    .collect::<Result<Vec<_>, String>>()
            })
            .collect::<Result<Vec<_>, String>>()?;
        let scoped = initializers.iter().any(|v| !v.is_empty())
            || p.nodes
                .iter()
                .any(|n| n.arm.is_some() && !n.handlers.is_empty());
        Ok(Forest {
            tree: self.tree,
            nodes,
            regions,
            use_args,
            initializers,
            scoped,
        })
    }
}
impl Forest {
    pub fn render(
        &self,
        p: &Plan,
        scope: &mut dyn Scope,
        previous: &Instances<Value>,
        writes: &LocalWrites<Value>,
        hook: &mut Hook<'_>,
    ) -> Result<(Vec<Node<Value>>, Instances<Value>), Trap> {
        let mut live = Instances::default();
        let mut rows = Vec::new();
        let mut budget = Budget(0);
        self.append(
            self.tree.root,
            "",
            p,
            scope,
            &Context::default(),
            previous,
            writes,
            &mut live,
            &mut rows,
            &mut budget,
            hook,
            None,
            None,
        )?;
        Ok((rows, live))
    }
    /// One branch of a region at `path`, keyed `key`, in its frame: the arm's state and
    /// its nodes, appended to `rows`.
    #[allow(clippy::too_many_arguments)]
    fn arm(
        &self,
        at: Arm<'_>,
        p: &Plan,
        frame: &mut super::Item<'_>,
        context: &Context<Value>,
        previous: &Instances<Value>,
        writes: &LocalWrites<Value>,
        live: &mut Instances<Value>,
        rows: &mut Vec<Node<Value>>,
        budget: &mut Budget,
        hook: &mut Hook<'_>,
        chain: Option<&Link<'_>>,
        slot_chain: Option<&SlotLink<'_>>,
    ) -> Result<(), Trap> {
        frame.track_owned = hook.as_deref().is_some_and(Sole::tracks_owned);
        let i = at.region as usize;
        let Some(arm) = p.regions[i].arms.iter().nth(at.branch) else {
            return Ok(());
        };
        let prefix = address(at.path, at.key);
        budget.charge(prefix.len(), &self.regions[i].subject)?;
        if let Some(keep) = hook.as_deref_mut() {
            keep.charge_outer(p, prefix.len())?;
        }
        let next = arm.0 as usize;
        if self.scoped {
            frame.context = live.enter_in(
                previous,
                writes,
                context,
                prefix.clone(),
                frame.value.cloned(),
                frame.index,
                Some(at.region),
                || {
                    for (slot, body) in &self.initializers[next] {
                        let value = exact_core_eval::run(body, p, frame)?;
                        let ty = p.slot(*slot).ty;
                        if !value.conforms(p, ty) {
                            return Err(Trap::SlotValue {
                                slot: slot.0 as usize,
                                typed: value.typed(p, ty),
                            });
                        }
                        frame.initializing.insert(slot.0, value);
                    }
                    Ok(core::mem::take(&mut frame.initializing))
                },
            )?;
        }
        let context = frame.context.clone();
        // The enclosing frames are recorded only for a render that keeps nested regions.
        let link = hook.is_some().then(|| Link {
            frame: Enclosing {
                region: at.region,
                value: frame.value.cloned(),
                index: frame.index,
                context: context.clone(),
            },
            up: chain,
        });
        self.append(
            Group::Arm(arm.0),
            &prefix,
            p,
            frame,
            &context,
            previous,
            writes,
            live,
            rows,
            budget,
            hook,
            link.as_ref(),
            slot_chain,
        )
    }

    /// The root's keyed region when the root holds exactly that region: its rows can then
    /// be rendered and kept one occurrence at a time.
    pub fn rows_region(&self) -> Option<u32> {
        self.sole(self.tree.root)
    }
    /// The keyed region that is a group's only content.
    fn sole(&self, group: Group) -> Option<u32> {
        match self.tree.children(group) {
            [(_, Site::Branch(i))] if self.regions[*i as usize].key.is_some() => Some(*i),
            _ => None,
        }
    }

    /// The occurrences of the root's keyed region `region` in the current state: each
    /// item with its identity and the bytes its key charges, in order. The cells the
    /// subject reads are the scope's reads. `kept` names the identity an earlier render
    /// gave a key at an index, which spares typing and counting the keys while they recur,
    /// and the items whose keys stand.
    pub fn occurrences(
        &self,
        region: u32,
        p: &Plan,
        scope: &mut dyn Scope,
        kept: &dyn Kept,
    ) -> Result<Occurrences, Trap> {
        self.charged_occurrences(region, p, scope, kept, |_| Ok(()))
    }

    /// Key the suffix of a page turn that preserves every earlier item.
    /// A collision still needs the ordinary occurrence numbering pass.
    #[allow(clippy::too_many_arguments)]
    pub fn appended(
        &self,
        region: u32,
        p: &Plan,
        scope: &mut dyn Scope,
        kept: &dyn Kept,
        len: usize,
        bytes: usize,
        suffix: &[Value],
    ) -> Result<Option<Occurrences>, Trap> {
        let program = &self.regions[region as usize];
        let Some(key) = &program.key else {
            return Ok(None);
        };
        if !delivered::own(p.code(p.regions[region as usize].key)) {
            return Ok(None);
        }
        program
            .append_keys(
                suffix,
                key,
                p,
                scope,
                region,
                kept,
                len,
                Budget(bytes),
                &mut |_| Ok(()),
            )
            .map_err(|e| e.at(ReadSite::Region(region)))
    }

    /// [`Forest::occurrences`], each key's bytes passed to `charge` as the key is read,
    /// before the next key runs.
    pub(crate) fn charged_occurrences(
        &self,
        region: u32,
        p: &Plan,
        scope: &mut dyn Scope,
        kept: &dyn Kept,
        mut charge: impl FnMut(usize) -> Result<(), Trap>,
    ) -> Result<Occurrences, Trap> {
        self.regions[region as usize]
            .occurrences_with_runs(p, scope, region, kept, &mut charge)
            .map_err(|e| e.at(ReadSite::Region(region)))
    }

    /// Pre-validated leaf binding plan for a single declaration inside a keyed region.
    pub fn prepare_leaf_plan(
        &self,
        region: u32,
        declaration: u32,
        p: &Plan,
    ) -> Option<LeafBindingPlan> {
        if self.scoped || !self.tree.children(Group::Node(declaration)).is_empty() {
            return None;
        }
        let arm = p.regions.get(region as usize)?.arms.iter().next()?;
        let mut group = Group::Arm(arm.0);
        let mut branch_regions: Vec<u32> = Vec::new();
        loop {
            let kids = self.tree.children(group);
            if kids.len() != 1 {
                return None;
            }
            match kids[0].1 {
                Site::Node(id) => {
                    if id != declaration {
                        return None;
                    }
                    break;
                }
                Site::Branch(branch_region) => {
                    let r = &p.regions[branch_region as usize];
                    if r.kind != RegionKind::When || code_reads_external(p.code(r.subject)) {
                        return None;
                    }
                    let next_arm = r
                        .arms
                        .iter()
                        .find(|a| self.arm_contains_node(p, Group::Arm(a.0), declaration))?
                        .0;
                    branch_regions.push(branch_region);
                    group = Group::Arm(next_arm);
                }
                Site::Use(_) | Site::Slot(_) => return None,
            }
        }
        let fields = self.nodes.fields(declaration)?;
        let mut dynamic_indices = Vec::new();
        for (idx, (field, (bid, _))) in fields.iter().enumerate() {
            if is_literal_code(p.code(p.binding(*bid).expr)) {
                continue;
            }
            if !matches!(field, Field::HostStyle(_)) {
                return None;
            }
            dynamic_indices.push(idx);
        }
        Some(LeafBindingPlan {
            declaration,
            branch_regions,
            dynamic_indices,
        })
    }

    /// Execute a pre-validated [`LeafBindingPlan`] for one occurrence without re-checking
    /// tree topology or static bindings.
    #[allow(clippy::too_many_arguments)]
    pub fn run_leaf_plan(
        &self,
        region: u32,
        plan: &LeafBindingPlan,
        p: &Plan,
        scope: &mut dyn Scope,
        item: &Value,
        index: usize,
        mut emit: impl FnMut(Field, &Value) -> Result<(), Trap>,
    ) -> Result<(), Trap> {
        let fields = self.nodes.fields(plan.declaration).unwrap();
        fn eval_nested_when(
            branches: &[u32],
            indices: &[usize],
            fields: &[(Field, (BindingsId, Body))],
            p: &Plan,
            scope: &mut dyn Scope,
            emit: &mut impl FnMut(Field, &Value) -> Result<(), Trap>,
        ) -> Result<(), Trap> {
            if let Some((&branch_region, rest)) = branches.split_first() {
                let mut inner = super::Item {
                    region: Some(branch_region),
                    value: None,
                    index: None,
                    outer: scope,
                    context: Default::default(),
                    initializing: Default::default(),
                    track_owned: false,
                };
                return eval_nested_when(rest, indices, fields, p, &mut inner, emit);
            }
            let mut last_expr: Option<(exact_plan::Code, Value)> = None;
            for &idx in indices {
                let (field, (bid, body)) = &fields[idx];
                let expr = p.binding(*bid).expr;
                if let Some((e, val)) = &last_expr {
                    if *e == expr {
                        emit(*field, val)?;
                        continue;
                    }
                }
                let v = exact_core_eval::one_nan(
                    run(body, p, scope).map_err(|e| e.at(ReadSite::Binding(*bid)))?,
                );
                emit(*field, &v)?;
                last_expr = Some((expr, v));
            }
            Ok(())
        }
        let mut frame = super::Item {
            region: Some(region),
            value: Some(item),
            index: Some(index),
            outer: scope,
            context: Default::default(),
            initializing: Default::default(),
            track_owned: false,
        };
        eval_nested_when(
            &plan.branch_regions,
            &plan.dynamic_indices,
            fields,
            p,
            &mut frame,
            &mut emit,
        )
    }

    fn arm_contains_node(&self, p: &Plan, group: Group, target: u32) -> bool {
        for (_, site) in self.tree.children(group) {
            match *site {
                Site::Node(id) if id == target => return true,
                Site::Branch(branch_region) => {
                    if let Some(r) = p.regions.get(branch_region as usize) {
                        for a in r.arms.iter() {
                            if self.arm_contains_node(p, Group::Arm(a.0), target) {
                                return true;
                            }
                        }
                    }
                }
                _ => {}
            }
        }
        false
    }

    /// One occurrence of the keyed region `region` at `index`, the region's site at `path`
    /// in the enclosing `context`: its nodes at the region's parent, the cells it read and
    /// the bytes it charged. Its live frames and handler sites go into `live`; a keyed
    /// region that is a node's only content inside it renders through `hook`.
    #[allow(clippy::too_many_arguments)]
    pub fn occurrence(
        &self,
        region: u32,
        path: &str,
        context: &Context<Value>,
        p: &Plan,
        scope: &mut dyn Scope,
        previous: &Instances<Value>,
        writes: &LocalWrites<Value>,
        live: &mut Instances<Value>,
        keyed: &Keyed,
        index: usize,
        hook: &mut Hook<'_>,
    ) -> Result<Rendered, Trap> {
        let earlier = scope.reads().map(core::mem::take);
        let mut frame = super::Item {
            region: Some(region),
            value: Some(&keyed.item),
            index: Some(index),
            outer: scope,
            context: Default::default(),
            initializing: Default::default(),
            track_owned: false,
        };
        let mut rows = Vec::new();
        let mut budget = Budget(0);
        let at = Arm {
            region,
            branch: 0,
            path,
            key: &keyed.identity,
        };
        let result = (|| {
            if let Some(keep) = hook.as_deref_mut() {
                keep.charge_outer(p, keyed.bytes)?;
            }
            self.arm(
                at,
                p,
                &mut frame,
                context,
                previous,
                writes,
                live,
                &mut rows,
                &mut budget,
                hook,
                None,
                None,
            )
        })();
        let reads = match (scope.reads(), earlier) {
            (Some(now), Some(mut earlier)) => {
                let mine = core::mem::take(now);
                earlier.extend(mine.iter().copied());
                *now = earlier;
                mine
            }
            _ => Default::default(),
        };
        result.map_err(|e| e.at(ReadSite::Region(region)))?;
        Ok(Rendered {
            nodes: rows,
            reads,
            bytes: budget.0 + keyed.bytes,
        })
    }
    #[allow(clippy::too_many_arguments)]
    fn append(
        &self,
        at: Group,
        prefix: &str,
        p: &Plan,
        scope: &mut dyn Scope,
        context: &Context<Value>,
        previous: &Instances<Value>,
        writes: &LocalWrites<Value>,
        live: &mut Instances<Value>,
        rows: &mut Vec<Node<Value>>,
        budget: &mut Budget,
        hook: &mut Hook<'_>,
        chain: Option<&Link<'_>>,
        slot_chain: Option<&SlotLink<'_>>,
    ) -> Result<(), Trap> {
        for (position, (_, site)) in self.tree.children(at).iter().enumerate() {
            let mut path = String::with_capacity(prefix.len() + 4);
            path.push_str(prefix);
            path.push('/');
            push_decimal(&mut path, position);
            match site {
                Site::Node(id) => {
                    if !p.node(NodesId(*id)).handlers.is_empty() {
                        live.bind(path.clone(), *id, context);
                    }
                    budget.charge(path.len(), &[])?;
                    if let Some(keep) = hook.as_deref_mut() {
                        keep.charge_outer(p, path.len())?;
                    }
                    let mut last_expr: Option<(exact_plan::Code, Option<Value>)> = None;
                    let mut node =
                        self.nodes
                            .evaluate(*id, path.clone(), |field, (id, body)| {
                                let expr = p.binding(*id).expr;
                                let value = if !field.unsets_on_refusal()
                                    && last_expr.as_ref().is_some_and(|(e, _)| *e == expr)
                                {
                                    Ok(last_expr.as_ref().unwrap().1.clone())
                                } else if field.unsets_on_refusal() {
                                    super::text(body, p, scope, budget)
                                } else {
                                    // The row caches the field as it is published: its
                                    // NaNs are the one NaN (LLP 1190 C10).
                                    run(body, p, scope).and_then(|v| {
                                        budget.charge(v.text_len(), body)?;
                                        let v = Some(exact_core_eval::one_nan(v));
                                        last_expr = Some((expr, v.clone()));
                                        Ok(v)
                                    })
                                };
                                value
                                    .and_then(|value| {
                                        if let (Some(keep), Some(value)) =
                                            (hook.as_deref_mut(), &value)
                                        {
                                            keep.charge_outer(p, value.text_len())?;
                                        }
                                        Ok(value)
                                    })
                                    .map_err(|e| e.at(ReadSite::Binding(*id)))
                            })?;
                    let sole = hook.as_deref_mut().and_then(|h| {
                        let region = self.sole(Group::Node(*id))?;
                        h.keeps(p, region, false).then_some((region, h))
                    });
                    match sole {
                        Some((region, sole)) => {
                            let mut frames = Vec::new();
                            let mut at = chain;
                            while let Some(link) = at {
                                frames.push(link.frame.clone());
                                at = link.up;
                            }
                            frames.reverse();
                            let site = SoleSite {
                                region,
                                path: format!("{path}/0"),
                                node: path,
                                frames,
                                context: context.clone(),
                            };
                            let (children, bytes) =
                                sole.render(self, site, p, scope, writes, live)?;
                            budget
                                .charge(bytes, &[])
                                .map_err(|e| e.at(ReadSite::Region(region)))?;
                            node.children = children;
                        }
                        None => self.append(
                            Group::Node(*id),
                            &path,
                            p,
                            scope,
                            context,
                            previous,
                            writes,
                            live,
                            &mut node.children,
                            budget,
                            hook,
                            chain,
                            slot_chain,
                        )?,
                    }
                    rows.push(node);
                }
                Site::Branch(i) => self.regions[*i as usize]
                    .visit(
                        p,
                        scope,
                        *i,
                        budget,
                        hook,
                        |branch, key, frame, budget, hook| {
                            let at = Arm {
                                region: *i,
                                branch,
                                path: &path,
                                key: &key,
                            };
                            self.arm(
                                at, p, frame, context, previous, writes, live, rows, budget, hook,
                                chain, slot_chain,
                            )
                        },
                    )
                    .map_err(|e| e.at(ReadSite::Region(*i)))?,
                Site::Use(use_idx) => {
                    let u = &p.component_uses[*use_idx as usize];
                    let def = p.component_def(u.def);
                    let carrier_region = p.arm(def.arm).region.0;
                    let args = &self.use_args[*use_idx as usize];
                    let use_tag = format!("u{use_idx}");
                    let use_path = format!("{path}:{}:{use_tag}", use_tag.len());
                    let use_frame = p.use_frame(exact_plan::ComponentUsesId(*use_idx));
                    let def_frame = p.def_frame(u.def);
                    let framed = def_frame.is_some() || use_frame.is_some();
                    // For framed uses, eagerly evaluate value props so they can be captured on the
                    // `Context` frame for event/action dispatch and slot-fill restoration.
                    let (cache, prop_vals) = if framed {
                        let mut vals = Vec::with_capacity(args.len());
                        let mut cached = Vec::with_capacity(args.len());
                        for body in args {
                            let v = exact_core_eval::run(body, p, scope)?;
                            vals.push(v.clone());
                            cached.push(Some(v));
                        }
                        (cached, alloc::rc::Rc::<[Value]>::from(vals))
                    } else {
                        (
                            vec![None; args.len()],
                            alloc::rc::Rc::<[Value]>::from(&[][..]),
                        )
                    };
                    let mut frame = super::ComponentFrame {
                        carrier_region,
                        props_start: def.props.start,
                        args,
                        cache,
                        context: context.clone(),
                        initializing: alloc::collections::BTreeMap::new(),
                        outer: scope,
                    };
                    let next_context = if framed {
                        let initializers = &self.initializers[def.arm.0 as usize];
                        let entered = live.enter_component(
                            previous,
                            writes,
                            context,
                            use_path.clone(),
                            carrier_region,
                            *use_idx,
                            def.props.start,
                            prop_vals,
                            || {
                                for (slot, body) in initializers {
                                    let value = exact_core_eval::run(body, p, &mut frame)?;
                                    let ty = p.slot(*slot).ty;
                                    if !value.conforms(p, ty) {
                                        return Err(Trap::SlotValue {
                                            slot: slot.0 as usize,
                                            typed: value.typed(p, ty),
                                        });
                                    }
                                    frame.initializing.insert(slot.0, value);
                                }
                                Ok(core::mem::take(&mut frame.initializing))
                            },
                        )?;
                        frame.context = entered.clone();
                        entered
                    } else {
                        context.clone()
                    };
                    let next_slot = SlotLink {
                        def: u.def.0,
                        slot_arm: use_frame.and_then(|uf| uf.slot_arm.map(|a| a.0)),
                        caller_context: context.clone(),
                        up: slot_chain,
                    };
                    self.append(
                        Group::Arm(def.arm.0),
                        &use_path,
                        p,
                        &mut frame,
                        &next_context,
                        previous,
                        writes,
                        live,
                        rows,
                        budget,
                        hook,
                        chain,
                        Some(&next_slot),
                    )?;
                }
                Site::Slot(slot_idx) => {
                    let sl = &p.component_slots[*slot_idx as usize];
                    // Find the innermost enclosing `SlotLink` matching `sl.def`.
                    let mut cur = slot_chain;
                    let found = loop {
                        match cur {
                            Some(link) if link.def == sl.def.0 => break Some(link),
                            Some(link) => cur = link.up,
                            None => break None,
                        }
                    };
                    if let Some(link) = found {
                        if let Some(fill_arm) = link.slot_arm {
                            let slot_tag = format!("s{slot_idx}");
                            let slot_path = format!("{path}:{}:{slot_tag}", slot_tag.len());
                            let mut caller = CallerScope {
                                context: &link.caller_context,
                                base: scope,
                            };
                            self.append(
                                Group::Arm(fill_arm),
                                &slot_path,
                                p,
                                &mut caller,
                                &link.caller_context,
                                previous,
                                writes,
                                live,
                                rows,
                                budget,
                                hook,
                                chain,
                                link.up,
                            )?;
                        }
                    }
                }
            }
        }
        Ok(())
    }
}

fn is_literal_code(code: &[u8]) -> bool {
    let mut r = exact_plan::bytes::Reader::new(code);
    let Ok((op, _)) = exact_core_eval::instruction(&mut r) else {
        return false;
    };
    if !matches!(
        op,
        Opcode::Number | Opcode::Str | Opcode::Bool | Opcode::Unit | Opcode::None
    ) {
        return false;
    }
    matches!(
        exact_core_eval::instruction(&mut r),
        Ok((Opcode::Return, _))
    )
}

fn code_reads_external(code: &[u8]) -> bool {
    let mut r = exact_plan::bytes::Reader::new(code);
    while let Ok((op, _)) = exact_core_eval::instruction(&mut r) {
        if matches!(
            op,
            Opcode::LoadSlot
                | Opcode::LoadDerive
                | Opcode::LoadResource
                | Opcode::PendingResource
                | Opcode::FailedResource
                | Opcode::FailureResource
                | Opcode::CurrentResource
                | Opcode::HasMoreResource
                | Opcode::CappedResource
                | Opcode::PendingMoreResource
                | Opcode::FailedMoreResource
                | Opcode::FailureMoreResource
                | Opcode::PendingMutation
                | Opcode::FailedMutation
                | Opcode::FailureMutation
                | Opcode::Call
        ) {
            return true;
        }
        if op == Opcode::Return {
            break;
        }
    }
    false
}

/// The panel link's render through a gate; generic, so only a product with the link holds it.
#[path = "gated.rs"]
pub mod gated;

pub mod delivered;

#[cfg(test)]
mod tests {
    /// Seed: an address or a count written any other way than the formatter writes it
    /// names another frame.
    #[test]
    fn an_address_is_written_as_the_formatter_writes_it() {
        for (path, key) in [
            ("", ""),
            ("/0", "n:1"),
            ("/0:3:n:7/1", "s:a key of more than nine bytes"),
        ] {
            let formatted = format!("{path}:{}:{key}", key.len());
            assert_eq!(super::address(path, key), formatted);
        }
        for n in [0, 9, 10, 99, 100, 12_345, usize::MAX] {
            let mut written = String::new();
            super::push_decimal(&mut written, n);
            assert_eq!(written, n.to_string());
        }
    }
}
