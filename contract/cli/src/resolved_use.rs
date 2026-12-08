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
        if !self.plan.pic_defs.is_empty() {
            // Position-independent Format-7 plan (`LLP 1229.004` D3.3): slice nodes and
            // component uses by `DefSlices` rather than legacy `component_defs.arm`.
            let owner_def = (0..self.plan.pic_defs.len() as u32).find(|&d| {
                exact_plan::pic::DefSlices::of(self.plan, d).is_some_and(|s| {
                    (node.0 as usize) >= s.nodes.0 && (node.0 as usize) < s.nodes.1
                })
            })?;
            let owner_slices = exact_plan::pic::DefSlices::of(self.plan, owner_def)?;
            if let Some(id) = use_id {
                let caller_def = (0..self.plan.pic_defs.len() as u32).find(|&d| {
                    exact_plan::pic::DefSlices::of(self.plan, d).is_some_and(|s| {
                        (id.0 as usize) >= s.component_uses.0
                            && (id.0 as usize) < s.component_uses.1
                    })
                })?;
                let target_def = self.pic_use_target_def(caller_def, id)?;
                if owner_def == 0 || target_def != owner_def {
                    return None;
                }
                let callee_view = PlanView::for_def(self.plan, owner_def);
                let callee_local = NodesId(node.0 - owner_slices.nodes.0 as u32);
                let arms = self.arms_in_pic(
                    &callee_view,
                    owner_slices.arms.0 as u32,
                    callee_view.node_parent(callee_local),
                    callee_view.node_arm(callee_local),
                );
                let caller_slices = exact_plan::pic::DefSlices::of(self.plan, caller_def)?;
                let caller_view = PlanView::for_def(self.plan, caller_def);
                let caller_use_local =
                    ComponentUsesId(id.0 - caller_slices.component_uses.0 as u32);
                let caller = self.arms_in_pic(
                    &caller_view,
                    caller_slices.arms.0 as u32,
                    caller_view.component_use_parent(caller_use_local),
                    caller_view.component_use_arm(caller_use_local),
                );
                let arms = caller
                    .into_iter()
                    .rev()
                    .map(|aid| EnclosingArm {
                        id: aid,
                        use_id: None,
                    })
                    .chain(
                        arms.into_iter()
                            .rev()
                            .map(|aid| EnclosingArm { id: aid, use_id }),
                    )
                    .collect();
                return Some(ResolvedNode {
                    views: self,
                    node,
                    use_id,
                    arms,
                });
            }
            if owner_def != 0 {
                return None;
            }
            let root_view = PlanView::for_def(self.plan, 0);
            let arms = self.arms_in_pic(
                &root_view,
                owner_slices.arms.0 as u32,
                root_view.node_parent(node),
                root_view.node_arm(node),
            );
            return Some(ResolvedNode {
                views: self,
                node,
                use_id: None,
                arms: arms
                    .into_iter()
                    .rev()
                    .map(|id| EnclosingArm { id, use_id: None })
                    .collect(),
            });
        }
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
            if !self.plan.pic_defs.is_empty() {
                for caller_def in 0..self.plan.pic_defs.len() as u32 {
                    let Some(slices) = exact_plan::pic::DefSlices::of(self.plan, caller_def) else {
                        continue;
                    };
                    for i in slices.component_uses.0..slices.component_uses.1 {
                        let uid = ComponentUsesId(i as u32);
                        if let Some(target_def) = self.pic_use_target_def(caller_def, uid) {
                            uses.entry(ArmsId(target_def)).or_default().push(uid);
                        }
                    }
                }
            } else {
                for (i, row) in self.plan.component_uses.iter().enumerate() {
                    uses.entry(self.plan.component_def(row.def).arm)
                        .or_default()
                        .push(ComponentUsesId(i as u32));
                }
            }
            uses
        });
        (0..self.plan.nodes.len()).flat_map(move |i| {
            let site = NodesId(i as u32);
            if !self.plan.pic_defs.is_empty() {
                let owner_def = (0..self.plan.pic_defs.len() as u32).find(|&d| {
                    exact_plan::pic::DefSlices::of(self.plan, d).is_some_and(|s| {
                        (site.0 as usize) >= s.nodes.0 && (site.0 as usize) < s.nodes.1
                    })
                });
                let uses = owner_def
                    .filter(|&d| d > 0)
                    .and_then(|d| uses_by_arm.get(&ArmsId(d)));
                let root_only = owner_def == Some(0);
                return uses
                    .into_iter()
                    .flatten()
                    .copied()
                    .map(Some)
                    .chain(root_only.then_some(None))
                    .filter_map(move |id| self.resolve(site, id))
                    .collect::<Vec<_>>();
            }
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
                .collect::<Vec<_>>()
        })
    }

    fn pic_use_target_def(&self, caller_def: u32, use_id: ComponentUsesId) -> Option<u32> {
        let call = self.plan.component_uses.get(use_id.0 as usize)?;
        if caller_def == 0 {
            Some(call.def.0)
        } else {
            let imports = exact_plan::pic::build_imports_index(self.plan).ok()?;
            imports
                .get(caller_def as usize)?
                .resolve(self.plan, ImportKind::Def, call.def.0)
        }
    }

    fn arms_in_pic(
        &self,
        view: &PlanView,
        arms_base: u32,
        mut parent: Option<NodesId>,
        mut arm: Option<ArmsId>,
    ) -> Vec<ArmsId> {
        let mut out = Vec::new();
        loop {
            if let Some(local_id) = arm {
                let global_id = ArmsId(arms_base + local_id.0);
                out.push(global_id);
                let rid = self.plan.arm(global_id).region;
                (parent, arm) = (view.region_parent(rid), view.region_arm(rid));
            } else if let Some(id) = parent {
                (parent, arm) = (view.node_parent(id), view.node_arm(id));
            } else {
                return out;
            }
        }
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
        let base = if !plan.pic_defs.is_empty() {
            (0..plan.pic_defs.len() as u32)
                .find_map(|d| {
                    let s = exact_plan::pic::DefSlices::of(plan, d)?;
                    ((self.node.0 as usize) >= s.nodes.0 && (self.node.0 as usize) < s.nodes.1)
                        .then_some(s.bindings.0 as u32)
                })
                .unwrap_or(0)
        } else {
            0
        };
        plan.node(self.node)
            .bindings
            .iter()
            .map(move |id| plan.binding(BindingsId(base + id.0)))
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

#[cfg(test)]
mod tests {
    use super::UseViews;
    use exact_plan::*;

    #[test]
    fn use_views_resolves_pic_def_nodes_and_refuses_unmounted_callee_node() {
        let src = "\
// slate
component App:
  view:
    column:
      Badge(title=\"ok\")

component Badge(title: string):
  view:
    if true:
      text = title
";
        let plan = contract_slate::compile_source(src).expect("compile PIC Slate plan");
        assert!(
            plan.pic_defs.len() >= 2,
            "expected multi-def PIC plan, got {} pic_defs",
            plan.pic_defs.len()
        );
        let root_slices = exact_plan::pic::DefSlices::of(&plan, 0).expect("root slices");
        let callee_slices = exact_plan::pic::DefSlices::of(&plan, 1).expect("callee slices");
        assert!(root_slices.nodes.1 > root_slices.nodes.0);
        assert!(callee_slices.nodes.1 > callee_slices.nodes.0);
        assert!(root_slices.component_uses.1 > root_slices.component_uses.0);

        let root_node = NodesId(root_slices.nodes.0 as u32);
        let callee_node = NodesId(callee_slices.nodes.0 as u32);
        let use_id = ComponentUsesId(root_slices.component_uses.0 as u32);

        let views = UseViews::new(&plan);
        // Root node resolves inline without a use_id.
        let root_resolved = views
            .resolve(root_node, None)
            .expect("root node must resolve inline");
        assert!(root_resolved.arms().is_empty());

        // Callee node MUST refuse inline resolution without a use_id.
        assert!(views.resolve(callee_node, None).is_none());

        // Callee node resolves through component_uses[0] with its enclosing arm and binding.
        let callee_resolved = views
            .resolve(callee_node, Some(use_id))
            .expect("callee node must resolve via PIC component use");
        assert_eq!(callee_resolved.arms().len(), 1);
        assert_eq!(callee_resolved.arms()[0].use_id, Some(use_id));
        assert!(callee_resolved.bindings().count() >= 1);

        // Iterating all nodes includes root inline and mounted callee node.
        let all: Vec<_> = views.nodes().map(|n| (n.node, n.use_id)).collect();
        assert!(all.contains(&(root_node, None)));
        assert!(all.contains(&(callee_node, Some(use_id))));
    }
}
