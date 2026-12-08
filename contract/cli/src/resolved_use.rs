//! Development readers of the lowering tables share the mounted declaration and caller.
use crate::SourceMap;
use contract_syntax::Span;
use exact_kernel::PropId;
use exact_plan::*;
use exact_runner::vm::{self, Frame};
use std::{cell::OnceCell, collections::BTreeMap, path::Path};

mod evaluator;

/// Read-only development projection of a plan's mounted component declarations.
pub struct UseViews<'p> {
    plan: &'p Plan,
    view: PlanView,
    uses: OnceCell<BTreeMap<ArmsId, Vec<ComponentUsesId>>>,
    strings: OnceCell<vm::Strings>,
}

/// The conditions and row scopes from the caller to the node, in lexical order.
#[derive(Clone, Copy)]
pub struct EnclosingArm {
    /// The authored arm in the plan.
    pub id: ArmsId,
    /// The use that owns this shared arm, if it belongs to a shared body.
    pub use_id: Option<ComponentUsesId>,
}

/// A plan node in one caller, with the caller's enclosing scopes.
pub struct ResolvedNode<'a, 'p> {
    views: &'a UseViews<'p>,
    /// The node's declaration row.
    pub node: NodesId,
    /// The use that mounted this node, if its body is shared.
    pub use_id: Option<ComponentUsesId>,
    arms: Vec<EnclosingArm>,
}

impl<'p> UseViews<'p> {
    /// Borrow the plan and prepare its use and string indices on demand.
    pub fn new(plan: &'p Plan) -> Self {
        Self {
            plan,
            view: PlanView::new(plan),
            uses: OnceCell::new(),
            strings: OnceCell::new(),
        }
    }

    /// Join a node to its use, refusing a missing use or mismatched declaration.
    pub fn resolve(
        &self,
        node: NodesId,
        use_id: Option<ComponentUsesId>,
    ) -> Option<ResolvedNode<'_, 'p>> {
        let _row = self.plan.nodes.get(node.0 as usize)?;
        let mut arms = self.arms(self.view.node_parent(node), self.view.node_arm(node));
        let outer = arms.last().copied();
        if let Some(id) = use_id {
            let call = self.plan.component_uses.get(id.0 as usize)?;
            if outer != Some(self.plan.component_def(call.def).arm) {
                return None;
            }
            arms.pop();
            let mut caller = self.arms(
                self.view.component_use_parent(id),
                self.view.component_use_arm(id),
            );
            let joined = arms.drain(..).map(|id| EnclosingArm { id, use_id });
            let arms = caller
                .drain(..)
                .rev()
                .map(|id| EnclosingArm { id, use_id: None })
                .chain(joined.rev())
                .collect();
            Some(ResolvedNode {
                views: self,
                node,
                use_id,
                arms,
            })
        } else {
            let inline =
                outer.is_none_or(|a| !self.plan.is_component_region(self.plan.arm(a).region));
            inline.then(|| ResolvedNode {
                views: self,
                node,
                use_id,
                arms: arms
                    .into_iter()
                    .rev()
                    .map(|id| EnclosingArm { id, use_id: None })
                    .collect(),
            })
        }
    }

    /// Iterate over the inline nodes and each use of every shared node.
    pub fn nodes(&self) -> impl Iterator<Item = ResolvedNode<'_, 'p>> {
        let uses_by_arm = self.uses.get_or_init(|| {
            let mut uses = BTreeMap::<_, Vec<_>>::new();
            for (i, row) in self.plan.component_uses.iter().enumerate() {
                uses.entry(self.plan.component_def(row.def).arm)
                    .or_default()
                    .push(ComponentUsesId(i as u32));
            }
            uses
        });
        (0..self.plan.nodes.len()).flat_map(move |i| {
            let site = NodesId(i as u32);
            let outer = self
                .arms(self.view.node_parent(site), self.view.node_arm(site))
                .pop();
            let uses = outer.and_then(|arm| uses_by_arm.get(&arm));
            uses.into_iter()
                .flatten()
                .copied()
                .map(Some)
                .chain(uses.is_none().then_some(None))
                .filter_map(move |id| self.resolve(site, id))
        })
    }

    fn arms(&self, mut parent: Option<NodesId>, mut arm: Option<ArmsId>) -> Vec<ArmsId> {
        let mut out = Vec::new();
        loop {
            if let Some(id) = arm {
                out.push(id);
                let rid = self.plan.arm(id).region;
                (parent, arm) = (self.view.region_parent(rid), self.view.region_arm(rid));
            } else if let Some(id) = parent {
                (parent, arm) = (self.view.node_parent(id), self.view.node_arm(id));
            } else {
                return out;
            }
        }
    }
}

impl<'p> ResolvedNode<'_, 'p> {
    /// Caller arms followed by body arms, outermost first.
    pub fn arms(&self) -> &[EnclosingArm] {
        &self.arms
    }

    /// This use's authored path and full extent in the development source map.
    pub fn use_source<'m>(&self, map: &'m SourceMap) -> Option<(&'m Path, (Span, Span))> {
        map.component_use(self.use_id?)
    }

    /// The bindings authored on this declaration, to be read in this use.
    pub fn bindings(&self) -> impl Iterator<Item = BindingsRow> + use<'p> {
        let plan = self.views.plan;
        plan.node(self.node)
            .bindings
            .iter()
            .map(|id| plan.binding(id))
    }

    /// The declaration's test-id binding, when written.
    pub fn id_binding(&self) -> Option<BindingsRow> {
        self.bindings()
            .find(|b| b.kind == BindingKind::Prop && b.id == PropId::TestId as u16)
    }

    /// This use's test id when its binding can be proved without live state.
    pub fn test_id(&self) -> Option<String> {
        let value = self.literal_value(self.id_binding()?.expr)?;
        Some(value.as_str()?.to_owned())
    }

    /// The authored argument name and caller expression behind a prop derive.
    pub fn argument(&self, derive: u32) -> Option<(&'p str, Code)> {
        let plan = self.views.plan;
        let call = plan.component_use(self.use_id?);
        let (def, prop) = plan.component_prop(derive)?;
        if def != call.def {
            return None;
        }
        let raw = plan.str(plan.derive(DerivesId(derive)).name);
        let name = raw.rsplit_once("::").map_or(raw, |(_, p)| p);
        Some((name, plan.arg(ArgsId(call.args.start + prop)).expr))
    }

    /// An alias an edit can write back through, with its source argument and caller code.
    pub fn argument_alias(&self, code: Code) -> Option<(&'p str, Code)> {
        let arm = self
            .arms
            .iter()
            .rev()
            .find(|a| a.use_id.is_some())
            .map(|a| a.id);
        self.argument_alias_in(code, arm)
    }

    /// Resolve an expression relative to the arm that owns it.
    pub fn argument_alias_in(
        &self,
        mut code: Code,
        mut arm: Option<ArmsId>,
    ) -> Option<(&'p str, Code)> {
        let plan = self.views.plan;
        let mut constructors = Vec::new();
        for _ in 0..=320 {
            let mut ops = vm::instructions(plan.code(code))
                .collect::<Result<Vec<_>, _>>()
                .ok()?;
            if ops.pop()?.op != Opcode::Return {
                return None;
            }
            while let (Some(op), Some(&constructor)) = (ops.last(), constructors.last()) {
                if op.op != constructor || (constructor == Opcode::List && op.args[0] != 1) {
                    break;
                }
                ops.pop();
                constructors.pop();
            }
            let [op] = ops.as_slice() else {
                return None;
            };
            match op.op {
                Opcode::LoadDerive => {
                    let id = op.args[0] as u32;
                    if let Some(arg) = self.argument(id) {
                        return constructors.is_empty().then_some(arg);
                    }
                    let derive = plan.derive(DerivesId(id));
                    (code, arm) = (derive.body, derive.owner);
                }
                Opcode::LoadItem | Opcode::LoadBound => {
                    for depth in 0..=op.args[0] {
                        let rid = plan.arm(arm?).region;
                        let region = plan.region(rid);
                        arm = self
                            .views
                            .arms(
                                self.views.view.region_parent(rid),
                                self.views.view.region_arm(rid),
                            )
                            .first()
                            .copied();
                        if depth == op.args[0] {
                            constructors.push(match (op.op, region.kind) {
                                (Opcode::LoadItem, RegionKind::Each) => Opcode::List,
                                (Opcode::LoadBound, RegionKind::Match) => Opcode::Some,
                                _ => return None,
                            });
                            code = region.subject;
                        }
                    }
                }
                _ => return None,
            }
        }
        None
    }

    fn component_frame(&self) -> Option<Frame> {
        let plan = self.views.plan;
        let def = plan.component_def(plan.component_use(self.use_id?).def);
        Some(Frame {
            region: Some(plan.arm(def.arm).region.0),
            ..Frame::default()
        })
    }

    /// The caller's lexical frame prefix for a component argument.
    pub fn caller_frames<'f>(&self, frames: &'f [Frame]) -> Option<&'f [Frame]> {
        let region = self.component_frame()?.region;
        let at = frames.iter().rposition(|frame| frame.region == region)?;
        Some(&frames[..at])
    }
}
