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
use exact_plan::{
    ArmsId, BindingsId, NodesId, Opcode, Plan, PlanView, RegionKind, RegionsId, SlotsId, Value,
};

type Body = Vec<Step>;
pub struct Template {
    tree: Topology,
    nodes: Declarations<BindingsId>,
    region_arms: Vec<Vec<ArmsId>>,
}
pub type Render = fn(
    &Forest,
    &Plan,
    &mut dyn Scope,
    &Instances<Value>,
    &LocalWrites<Value>,
) -> Result<(Vec<Node<Value>>, Instances<Value>), Trap>;
pub struct Forest {
    tree: Topology,
    nodes: Declarations<(BindingsId, Body)>,
    regions: Vec<Region>,
    pub(crate) region_arms: Vec<Vec<ArmsId>>,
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
    pub len: usize,
    pub keyed: Vec<(usize, Keyed)>,
    pub runs: Option<Vec<(usize, usize, usize)>>,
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
pub fn interval(p: &Plan) -> Option<exact_core::keyed::schedule::Interval<NodesId>> {
    let view = PlanView::new(p);
    interval_with(&view, p)
}

/// [`interval`] reusing an existing [`PlanView`].
pub fn interval_with(
    view: &PlanView,
    p: &Plan,
) -> Option<exact_core::keyed::schedule::Interval<NodesId>> {
    exact_core::keyed::schedule::Interval::common(
        (0..p.regions.len())
            .map(|i| RegionsId(i as u32))
            .filter(|&r| view.region_arm(r).is_none())
            .map(|r| (view.region_parent(r), view.region_order(r))),
        |id| (view.node_parent(id), view.node_order(id)),
    )
}

/// The layout parent of a declaration. An arm root contributes children
/// directly to the enclosing region's parent.
pub fn layout_parent(p: &Plan, node: NodesId) -> Option<NodesId> {
    PlanView::new(p).layout_parent(p, node)
}

/// [`layout_parent`] reusing an existing [`PlanView`].
pub fn layout_parent_with(view: &PlanView, p: &Plan, node: NodesId) -> Option<NodesId> {
    view.layout_parent(p, node)
}

impl Template {
    pub fn declared(
        p: &Plan,
        kind: impl Fn(&exact_plan::NodesRow) -> Option<LayoutKind>,
        field: impl Fn(&exact_plan::BindingsRow) -> Result<Option<Field>, &'static str>,
    ) -> Result<Self, &'static str> {
        let view = PlanView::new(p);
        let span = interval_with(&view, p)
            .ok_or("regions.container")?
            .map(|id| id.0);
        let root_id = NodesId(span.parent);
        let root = p.node(root_id);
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
        if view.node_arm(root_id).is_some() || !kind(&root).is_some_and(|k| CONTAINERS.contains(&k))
        {
            return Err("regions.container");
        }
        let places = (0..p.nodes.len())
            .map(|i| {
                let id = NodesId(i as u32);
                Place {
                    arm: view.node_arm(id).map(|id| id.0),
                    parent: view.node_parent(id).map(|id| id.0),
                    order: view.node_order(id),
                }
            })
            .collect::<Vec<_>>();
        let regions = (0..p.regions.len())
            .map(|i| {
                let id = RegionsId(i as u32);
                Place {
                    arm: view.region_arm(id).map(|id| id.0),
                    parent: view.region_parent(id).map(|id| id.0),
                    order: view.region_order(id),
                }
            })
            .collect::<Vec<_>>();
        let tree = Topology::new(span, &places, &regions)?;
        let region_arms: Vec<Vec<ArmsId>> = (0..p.regions.len())
            .map(|i| view.region_arms(RegionsId(i as u32)).to_vec())
            .collect();
        if p.regions.iter().enumerate().any(|(i, r)| {
            !matches!(
                (r.kind, region_arms[i].len()),
                (RegionKind::When, 1 | 2)
                    | (RegionKind::Match, 2)
                    | (
                        RegionKind::Each | RegionKind::CollectionEach | RegionKind::WithContext,
                        1
                    )
            )
        }) {
            return Err("regions.arm-shape");
        }
        let sites = tree.descendants(|i| region_arms[i as usize].iter().map(|a| a.0))?;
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
        Ok(Self {
            tree,
            nodes,
            region_arms,
        })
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
                    key: matches!(r.kind, RegionKind::Each | RegionKind::CollectionEach)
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
        let view = PlanView::new(p);
        let scoped = initializers.iter().any(|v| !v.is_empty())
            || p.nodes
                .iter()
                .enumerate()
                .any(|(i, n)| view.node_arm(NodesId(i as u32)).is_some() && !n.handlers.is_empty());
        Ok(Forest {
            tree: self.tree,
            nodes,
            regions,
            region_arms: self.region_arms,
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
        )?;
        Ok((rows, live))
    }
    /// One branch of a region at `path`, keyed `key`, in its frame: the arm's state and
    /// its nodes, appended to `rows`.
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
    ) -> Result<(), Trap> {
        frame.track_owned = hook.as_deref().is_some_and(Sole::tracks_owned);
        let i = at.region as usize;
        let Some(&arm) = self.region_arms[i].get(at.branch) else {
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
                    let mut node =
                        self.nodes
                            .evaluate(*id, path.clone(), |field, (id, body)| {
                                let value = if field.unsets_on_refusal() {
                                    super::text(body, p, scope, budget)
                                } else {
                                    // The row caches the field as it is published: its
                                    // NaNs are the one NaN (LLP 1190 C10).
                                    run(body, p, scope).and_then(|v| {
                                        budget.charge(v.text_len(), body)?;
                                        Ok(Some(exact_core_eval::one_nan(v)))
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
                                chain,
                            )
                        },
                    )
                    .map_err(|e| e.at(ReadSite::Region(*i)))?,
            }
        }
        Ok(())
    }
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
