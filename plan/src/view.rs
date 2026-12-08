//! Read-only downward view tree and simple-expression classification (`LLP 1228.002` D4.2).
//!
//! `PlanView` hides upward `(parent, arm, order)` storage behind a canonical downward
//! traversal seam so downstream consumers (`web/`, `sdui/server/`, tools) stay unchanged
//! when Format 7 switches storage to the pre-order `view` stream.

use crate::bytes::Reader;
use crate::{
    ArmsId, Code, ComponentDefsId, ComponentUsesId, DerivesId, NodesId, Opcode, Plan, RegionsId,
    SlotsId, StrId,
};
use alloc::{collections::BTreeMap, vec, vec::Vec};

/// One ordered child entry in a view container (`PlanView`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ViewChild {
    /// A static or reactive view node.
    Node(NodesId),
    /// A control-flow region (`When`, `Each`, etc.).
    Region(RegionsId),
    /// A compiled-once component instantiation site.
    ComponentUse(ComponentUsesId),
}

/// Classification of a simple single-instruction expression body (`LLP 1228.000` D2).
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum SimpleExpr<'a> {
    /// A single string literal (`Str; Return`).
    Str(&'a str),
    /// A single numeric literal (`Number; Return`).
    Number(f64),
    /// A single boolean literal (`Bool; Return`).
    Bool(bool),
    /// A single slot read (`LoadSlot; Return`).
    Slot(SlotsId),
    /// A single derive read (`LoadDerive; Return`).
    Derive(DerivesId),
    /// Any compound or multi-instruction expression.
    Complex,
}

/// Classify a bytecode body without raw consumer-side offset/length matching.
pub fn classify_simple_expr<'a>(plan: &'a Plan, code: Code) -> SimpleExpr<'a> {
    let bytes = plan.code(code);
    let mut r = Reader::new(bytes);
    let Ok(op_byte) = r.u8() else {
        return SimpleExpr::Complex;
    };
    let Some(op) = Opcode::from_wire(op_byte) else {
        return SimpleExpr::Complex;
    };
    let candidate = match op {
        Opcode::Str => match r.u32() {
            Ok(id) if (id as usize) < plan.strings.len() => SimpleExpr::Str(plan.str(StrId(id))),
            _ => return SimpleExpr::Complex,
        },
        Opcode::Number => match r.f64() {
            Ok(n) => SimpleExpr::Number(n),
            Err(_) => return SimpleExpr::Complex,
        },
        Opcode::Bool => match r.u8() {
            Ok(0) => SimpleExpr::Bool(false),
            Ok(1) => SimpleExpr::Bool(true),
            _ => return SimpleExpr::Complex,
        },
        Opcode::LoadSlot => match r.u32() {
            Ok(id) if (id as usize) < plan.slots.len() => SimpleExpr::Slot(SlotsId(id)),
            _ => return SimpleExpr::Complex,
        },
        Opcode::LoadDerive => match r.u32() {
            Ok(id) if (id as usize) < plan.derives.len() => SimpleExpr::Derive(DerivesId(id)),
            _ => return SimpleExpr::Complex,
        },
        _ => return SimpleExpr::Complex,
    };
    match r.u8() {
        Ok(end) if end == Opcode::Return as u8 && r.remaining() == 0 => candidate,
        _ => SimpleExpr::Complex,
    }
}

/// Ordered downward view projection over a read-only [`Plan`].
pub struct PlanView {
    children: BTreeMap<(Option<u32>, Option<u32>), Vec<ViewChild>>,
    node_buckets: BTreeMap<(Option<u32>, Option<u32>), (Vec<usize>, Vec<usize>)>,
    arm_owner_def: Vec<Option<ComponentDefsId>>,
}

impl PlanView {
    /// Build a downward read-only view index over `plan`.
    pub fn new(plan: &Plan) -> Self {
        let mut raw_children: BTreeMap<(Option<u32>, Option<u32>), Vec<(u32, u8, u32, ViewChild)>> =
            BTreeMap::new();
        let mut node_buckets: BTreeMap<(Option<u32>, Option<u32>), (Vec<usize>, Vec<usize>)> =
            BTreeMap::new();

        for (i, n) in plan.nodes.iter().enumerate() {
            let key = (n.parent.map(|p| p.0), n.arm.map(|a| a.0));
            node_buckets.entry(key).or_default().0.push(i);
            raw_children.entry(key).or_default().push((
                n.order,
                0,
                i as u32,
                ViewChild::Node(NodesId(i as u32)),
            ));
        }
        for (i, r) in plan.regions.iter().enumerate() {
            let key = (r.parent.map(|p| p.0), r.arm.map(|a| a.0));
            node_buckets.entry(key).or_default().1.push(i);
            raw_children.entry(key).or_default().push((
                r.order,
                1,
                i as u32,
                ViewChild::Region(RegionsId(i as u32)),
            ));
        }
        for (i, cu) in plan.component_uses.iter().enumerate() {
            let key = (cu.parent.map(|p| p.0), cu.arm.map(|a| a.0));
            raw_children.entry(key).or_default().push((
                cu.order,
                2,
                i as u32,
                ViewChild::ComponentUse(ComponentUsesId(i as u32)),
            ));
        }

        let mut children = BTreeMap::new();
        for (k, mut entries) in raw_children {
            entries.sort_by_key(|(order, kind, idx, _)| (*order, *kind, *idx));
            children.insert(k, entries.into_iter().map(|(_, _, _, c)| c).collect());
        }

        // Resolve owning `ComponentDefsId` transitively for every `Arm` so nested
        // conditional/loop arms inside a component definition are recognized cleanly.
        let mut arm_owner_def = vec![None; plan.arms.len()];
        if !plan.component_defs.is_empty() {
            let mut def_by_arm = BTreeMap::new();
            for (di, d) in plan.component_defs.iter().enumerate() {
                def_by_arm.insert(d.arm.0, ComponentDefsId(di as u32));
            }
            for ai in 0..plan.arms.len() {
                let mut cur_arm = Some(ArmsId(ai as u32));
                let mut cur_node: Option<NodesId> = None;
                let mut found = None;
                while found.is_none() {
                    if let Some(a) = cur_arm {
                        if let Some(&def) = def_by_arm.get(&a.0) {
                            found = Some(def);
                            break;
                        }
                        let reg = plan.region(plan.arm(a).region);
                        cur_node = reg.parent;
                        cur_arm = reg.arm;
                    } else if let Some(n) = cur_node {
                        let row = plan.node(n);
                        cur_node = row.parent;
                        cur_arm = row.arm;
                    } else {
                        break;
                    }
                }
                arm_owner_def[ai] = found;
            }
        }

        Self {
            children,
            node_buckets,
            arm_owner_def,
        }
    }

    /// Ordered top-level children of the root view forest.
    pub fn roots(&self) -> &[ViewChild] {
        self.children_at(None, None)
    }

    /// Ordered children of a component definition's view root.
    pub fn def_roots(&self, plan: &Plan, def: ComponentDefsId) -> &[ViewChild] {
        self.children_at(None, Some(plan.component_def(def).arm))
    }

    /// Ordered direct children attached to `(parent, arm)`.
    pub fn children_at(&self, parent: Option<NodesId>, arm: Option<ArmsId>) -> &[ViewChild] {
        self.children
            .get(&(parent.map(|p| p.0), arm.map(|a| a.0)))
            .map_or(&[], Vec::as_slice)
    }

    /// Ordered direct children attached to `node` in root scope (`arm == None`).
    pub fn root_node_children(&self, node: NodesId) -> &[ViewChild] {
        self.children_at(Some(node), None)
    }

    /// Node and region row-index slices attached to `(parent, arm)` in table order.
    pub fn node_and_region_indices(
        &self,
        parent: Option<NodesId>,
        arm: Option<ArmsId>,
    ) -> (&[usize], &[usize]) {
        self.node_buckets
            .get(&(parent.map(|p| p.0), arm.map(|a| a.0)))
            .map_or((&[][..], &[][..]), |(nodes, regions)| {
                (nodes.as_slice(), regions.as_slice())
            })
    }

    /// Return the owning [`ComponentDefsId`] if `arm` sits at or inside a compiled component def.
    pub fn arm_component_def(&self, arm: ArmsId) -> Option<ComponentDefsId> {
        self.arm_owner_def.get(arm.0 as usize).copied().flatten()
    }
}

#[cfg(all(test, not(exact_core_no_std)))]
mod tests {
    use super::*;
    use crate::{asm::Asm, builder::PlanBuilder, TypeKind};

    #[test]
    fn classify_simple_expr_decodes_literals_loads_and_compound_bodies() {
        let mut b = PlanBuilder::new(0, 1);
        let num_ty = b.primitive(TypeKind::Number);
        let mut z = Asm::new();
        z.number(0.0);
        let z_code = b.code(z);
        let slot = b.slot("x", num_ty, z_code);
        let drv = b.derive("d", num_ty, z_code);
        let s = b.str("hi");

        let mut a_str = Asm::new();
        a_str.str(s);
        let c_str = b.code(a_str);

        let mut a_num = Asm::new();
        a_num.number(42.5);
        let c_num = b.code(a_num);

        let mut a_bool = Asm::new();
        a_bool.bool(true);
        let c_bool = b.code(a_bool);

        let mut a_slot = Asm::new();
        a_slot.load_slot(slot);
        let c_slot = b.code(a_slot);

        let mut a_drv = Asm::new();
        a_drv.load_derive(drv);
        let c_drv = b.code(a_drv);

        let mut a_cmp = Asm::new();
        a_cmp.load_slot(slot).number(1.0).op(Opcode::Add, &[]);
        let c_cmp = b.code(a_cmp);

        let plan = b.finish().unwrap();
        assert_eq!(classify_simple_expr(&plan, c_str), SimpleExpr::Str("hi"));
        assert_eq!(classify_simple_expr(&plan, c_num), SimpleExpr::Number(42.5));
        assert_eq!(classify_simple_expr(&plan, c_bool), SimpleExpr::Bool(true));
        assert_eq!(classify_simple_expr(&plan, c_slot), SimpleExpr::Slot(slot));
        assert_eq!(classify_simple_expr(&plan, c_drv), SimpleExpr::Derive(drv));
        assert_eq!(classify_simple_expr(&plan, c_cmp), SimpleExpr::Complex);
    }
}
