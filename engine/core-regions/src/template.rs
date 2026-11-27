//! Document-ordered nodes and regions in the lexical frame that owns them.
use super::{Budget, Region};
use exact_core::keyed::{
    instances::{Context, Instances, LocalWrites},
    schedule::{Group, Place, Site, Topology},
    tree::{Declarations, Node},
};
use exact_core::{layout_seam::LayoutKind, scene_delta::Field};
use exact_core_eval::{run, Scope, Step, Trap};
use exact_plan::{BindingsId, NodesId, Plan, RegionKind, SlotsId, Value};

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
pub struct Forest {
    tree: Topology,
    nodes: Declarations<Body>,
    regions: Vec<Region>,
    initializers: Vec<Vec<(SlotsId, Body)>>,
    scoped: bool,
}
type Lower = fn(&[u8]) -> Result<Body, String>;
/// The single keyed collection occupies this interval among its parent's children.
pub fn interval(p: &Plan) -> Option<exact_core::keyed::schedule::Interval<NodesId>> {
    exact_core::keyed::schedule::Interval::common(
        p.regions
            .iter()
            .filter(|r| r.arm.is_none())
            .map(|r| (r.parent, r.order)),
        |id| {
            let n = p.node(id);
            (n.parent, n.order)
        },
    )
}

/// The layout parent of a declaration. An arm root contributes children
/// directly to the enclosing region's parent.
pub fn layout_parent(p: &Plan, n: &exact_plan::NodesRow) -> Option<NodesId> {
    let mut arm = n.arm;
    let mut parent = n.parent;
    while parent.is_none() {
        let region = p.region(p.arm(arm?).region);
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
        if root.arm.is_some() || kind(&root) != Some(LayoutKind::Container) {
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
        let tree = Topology::new(span, &places, &regions)?;
        if p.regions.iter().any(|r| {
            !matches!(
                (r.kind, r.arms.len),
                (RegionKind::When, 1 | 2) | (RegionKind::Each, 1)
            )
        }) {
            return Err("regions.arm-shape");
        }
        let sites = tree.descendants(|i| {
            let a = p.regions[i as usize].arms;
            a.start..a.start + a.len
        })?;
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
        let nodes = self.nodes.compile(|id| lower(p.code(p.binding(id).expr)))?;
        let regions = p
            .regions
            .iter()
            .map(|r| {
                Ok(Region {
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
        let scoped = initializers.iter().any(|v| !v.is_empty())
            || p.nodes
                .iter()
                .any(|n| n.arm.is_some() && !n.handlers.is_empty());
        Ok(Forest {
            tree: self.tree,
            nodes,
            regions,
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
    ) -> Result<(Vec<Node<Value>>, Instances<Value>), Trap> {
        let mut live = Instances::default();
        let mut rows = Vec::new();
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
            &mut Budget(0),
        )?;
        Ok((rows, live))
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
    ) -> Result<(), Trap> {
        for (position, (_, site)) in self.tree.children(at).iter().enumerate() {
            let path = format!("{prefix}/{position}");
            match site {
                Site::Node(id) => {
                    if !p.node(NodesId(*id)).handlers.is_empty() {
                        live.bind(path.clone(), *id, context);
                    }
                    budget.charge(path.len(), &[])?;
                    let mut node = self.nodes.evaluate(*id, path.clone(), |field, body| {
                        if field.unsets_on_refusal() {
                            super::text(body, p, scope, budget)
                        } else {
                            let v = run(body, p, scope)?;
                            budget.charge(v.text_len(), body)?;
                            Ok(Some(v))
                        }
                    })?;
                    self.append(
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
                    )?;
                    rows.push(node);
                }
                Site::Branch(i) => self.regions[*i as usize].visit(
                    p,
                    scope,
                    Some(*i as u32),
                    budget,
                    |branch, key, frame, budget| {
                        if let Some(arm) = p.regions[*i as usize].arms.iter().nth(branch) {
                            let prefix = format!("{path}:{}:{key}", key.len());
                            budget.charge(prefix.len(), &self.regions[*i as usize].subject)?;
                            let next = arm.0 as usize;
                            if self.scoped {
                                frame.context = live.enter_in(
                                    previous,
                                    writes,
                                    context,
                                    prefix.clone(),
                                    frame.value.cloned(),
                                    frame.index,
                                    Some(*i as u32),
                                    || {
                                        for (slot, body) in &self.initializers[next] {
                                            let value = exact_core_eval::run(body, p, frame)?;
                                            if !value.conforms(p, p.slot(*slot).ty) {
                                                return Err(Trap::TypeMismatch {
                                                    pc: 0,
                                                    op: exact_plan::Opcode::Return,
                                                });
                                            }
                                            frame.initializing.insert(slot.0, value);
                                        }
                                        Ok(std::mem::take(&mut frame.initializing))
                                    },
                                )?;
                            }
                            let context = frame.context.clone();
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
                            )?;
                        }
                        Ok(())
                    },
                )?,
            }
        }
        Ok(())
    }
}
