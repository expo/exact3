//! Canonical Format-7 pre-order `view` stream validator, read-only downward
//! [`PlanView`] index, and simple-expression classification (`LLP 1228.002` D4).
//!
//! `plan.view` stores `(kind: ViewKind, payload: u32, subtree_end: u32)` in
//! canonical pre-order, eliminating upward `(parent, arm, order)` columns and
//! `RegionsRow.arms` from the wire format.

use crate::bytes::Reader;
use crate::{
    ArmsId, Code, ComponentDefsId, ComponentUsesId, DerivesId, NodesId, Opcode, Plan, PlanError,
    RegionKind, RegionsId, SlotsId, StrId, ViewKind, ViewRow, MAX_SITE_DEPTH,
};
use alloc::{collections::BTreeMap, vec, vec::Vec};

/// One ordered child entry in a view container ([`PlanView`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ViewChild {
    /// A static or reactive view node.
    Node(NodesId),
    /// A control-flow region (`When`, `Match`, `Each`, `CollectionEach`, `WithContext`).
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

struct Bitmap {
    words: Vec<u64>,
    len: usize,
    seen: usize,
}

impl Bitmap {
    fn new(len: usize) -> Self {
        Self {
            words: vec![0u64; len.div_ceil(64)],
            len,
            seen: 0,
        }
    }

    fn mark(&mut self, idx: u32) -> bool {
        let i = idx as usize;
        if i >= self.len {
            return false;
        }
        let word = &mut self.words[i / 64];
        let bit = 1u64 << (i % 64);
        if (*word & bit) != 0 {
            return false;
        }
        *word |= bit;
        self.seen += 1;
        true
    }

    fn all_seen(&self) -> bool {
        self.seen == self.len
    }

    fn first_missing(&self) -> Option<u32> {
        for i in 0..self.len {
            if (self.words[i / 64] & (1u64 << (i % 64))) == 0 {
                return Some(i as u32);
            }
        }
        None
    }
}

struct Frame {
    kind: ViewKind,
    payload: u32,
    subtree_end: u32,
    child_count: u32,
    is_component_region: bool,
}

fn check_popped_frame(plan: &Plan, frame: &Frame) -> Result<(), PlanError> {
    if frame.kind != ViewKind::Region {
        return Ok(());
    }
    let reg = &plan.regions[frame.payload as usize];
    let ok = match reg.kind {
        RegionKind::When => (1..=2).contains(&frame.child_count),
        RegionKind::Each | RegionKind::CollectionEach | RegionKind::WithContext => {
            frame.child_count == 1
        }
        RegionKind::Match => frame.child_count >= 1,
    };
    if !ok {
        return Err(PlanError::RegionArms {
            region: frame.payload,
            kind: reg.kind,
            arms: frame.child_count,
        });
    }
    Ok(())
}

/// Validate the canonical Format-7 pre-order `view` stream in ONE linear
/// `O(|view|)` stack pass + per-kind 1-bit ownership bitmap (`LLP 1228.002` D4.1).
///
/// Replaces `Plan::validate_site_depth` and upward parent-chasing in
/// `Plan::validate_components`.
pub fn validate_view(plan: &Plan) -> Result<(), PlanError> {
    let bad = |row: usize, field: &'static str| PlanError::BadReference {
        table: "view",
        row: row as u32,
        field,
    };
    let n_view = plan.view.len() as u32;
    let mut seen_nodes = Bitmap::new(plan.nodes.len());
    let mut seen_regions = Bitmap::new(plan.regions.len());
    let mut seen_arms = Bitmap::new(plan.arms.len());
    let mut seen_uses = Bitmap::new(plan.component_uses.len());
    let mut region_is_comp = vec![false; plan.regions.len()];
    let mut comp_def_of_region = vec![None::<u32>; plan.regions.len()];
    for (di, d) in plan.component_defs.iter().enumerate() {
        let r = plan.arm(d.arm).region.0 as usize;
        if r < region_is_comp.len() {
            region_is_comp[r] = true;
            comp_def_of_region[r] = Some(di as u32);
        }
    }

    let mut stack: Vec<Frame> = Vec::new();
    let mut site_depth: usize = 0;

    for (idx, row) in plan.view.iter().enumerate() {
        let i = idx as u32;
        while stack.last().is_some_and(|f| f.subtree_end <= i) {
            let popped = stack.pop().expect("non-empty stack");
            if matches!(popped.kind, ViewKind::Node | ViewKind::Region) {
                site_depth -= 1;
            }
            check_popped_frame(plan, &popped)?;
        }

        if row.subtree_end <= i || row.subtree_end > n_view {
            return Err(bad(idx, "subtree_end"));
        }
        if let Some(top) = stack.last() {
            if row.subtree_end > top.subtree_end {
                return Err(bad(idx, "subtree_end"));
            }
        }

        // Closed parent -> child grammar (`LLP 1228.002` D4.1).
        let allowed = match stack.last().map(|f| f.kind) {
            None => matches!(
                row.kind,
                ViewKind::Node
                    | ViewKind::Region
                    | ViewKind::ComponentUse
                    | ViewKind::SlotOutlet
                    | ViewKind::ChromeFill
            ),
            Some(ViewKind::Node | ViewKind::Arm | ViewKind::SlotFill | ViewKind::ChromeFill) => {
                matches!(
                    row.kind,
                    ViewKind::Node
                        | ViewKind::Region
                        | ViewKind::ComponentUse
                        | ViewKind::SlotOutlet
                )
            }
            Some(ViewKind::Region) => row.kind == ViewKind::Arm,
            Some(ViewKind::ComponentUse) => row.kind == ViewKind::SlotFill,
            Some(ViewKind::SlotOutlet) => matches!(
                row.kind,
                ViewKind::Node | ViewKind::Region | ViewKind::ComponentUse
            ),
        };
        if !allowed {
            return Err(bad(idx, "kind"));
        }

        if let Some(top) = stack.last_mut() {
            top.child_count += 1;
        }

        // Payload validation + exact 1:1 ownership bitmap + depth cap.
        let mut is_comp_reg = false;
        match row.kind {
            ViewKind::Node => {
                if !seen_nodes.mark(row.payload) {
                    return Err(bad(idx, "payload"));
                }
                if site_depth >= MAX_SITE_DEPTH {
                    return Err(PlanError::SiteTooDeep {
                        table: "nodes",
                        row: row.payload,
                    });
                }
                site_depth += 1;
            }
            ViewKind::Region => {
                if !seen_regions.mark(row.payload) {
                    return Err(bad(idx, "payload"));
                }
                if site_depth >= MAX_SITE_DEPTH {
                    return Err(PlanError::SiteTooDeep {
                        table: "regions",
                        row: row.payload,
                    });
                }
                if region_is_comp[row.payload as usize] {
                    if !stack.is_empty() {
                        return Err(PlanError::BadReference {
                            table: "component_defs",
                            row: comp_def_of_region[row.payload as usize].unwrap_or(0),
                            field: "arm",
                        });
                    }
                    is_comp_reg = true;
                }
                site_depth += 1;
            }
            ViewKind::Arm => {
                if !seen_arms.mark(row.payload) {
                    return Err(bad(idx, "payload"));
                }
                let parent_region = stack
                    .last()
                    .filter(|f| f.kind == ViewKind::Region)
                    .map(|f| f.payload)
                    .ok_or_else(|| bad(idx, "kind"))?;
                if plan.arm(ArmsId(row.payload)).region.0 != parent_region {
                    return Err(PlanError::ArmOwner { arm: row.payload });
                }
            }
            ViewKind::ComponentUse => {
                if !seen_uses.mark(row.payload) {
                    return Err(bad(idx, "payload"));
                }
                if stack.iter().any(|f| f.is_component_region) {
                    return Err(PlanError::BadReference {
                        table: "component_uses",
                        row: row.payload,
                        field: "arm",
                    });
                }
            }
            ViewKind::SlotOutlet | ViewKind::SlotFill | ViewKind::ChromeFill => {
                // Slot/chrome tables land in LLP 1228.002 S2; refuse until declared.
                return Err(bad(idx, "payload"));
            }
        }

        stack.push(Frame {
            kind: row.kind,
            payload: row.payload,
            subtree_end: row.subtree_end,
            child_count: 0,
            is_component_region: is_comp_reg,
        });
    }

    while let Some(popped) = stack.pop() {
        check_popped_frame(plan, &popped)?;
    }

    if !seen_nodes.all_seen() {
        return Err(PlanError::BadReference {
            table: "nodes",
            row: seen_nodes.first_missing().unwrap_or(0),
            field: "view",
        });
    }
    if !seen_regions.all_seen() {
        return Err(PlanError::BadReference {
            table: "regions",
            row: seen_regions.first_missing().unwrap_or(0),
            field: "view",
        });
    }
    if !seen_arms.all_seen() {
        return Err(PlanError::BadReference {
            table: "arms",
            row: seen_arms.first_missing().unwrap_or(0),
            field: "view",
        });
    }
    if !seen_uses.all_seen() {
        return Err(PlanError::BadReference {
            table: "component_uses",
            row: seen_uses.first_missing().unwrap_or(0),
            field: "view",
        });
    }
    Ok(())
}

/// Explicit container key inside a def's pre-order `view` stream (`LLP 1229.003` D4.3).
///
/// Separates `SlotFill`, `SlotOutlet`, and `ChromeFill` subtrees from `Root` / `Node` / `Arm`
/// containers so fill/outlet children never leak into `PlanView::roots()`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum ViewContainer {
    Root,
    Node(u32, Option<u32>),
    Arm(u32),
    SlotFill(u32),
    SlotOutlet(u32),
    ChromeFill(u32),
}

impl ViewContainer {
    #[inline]
    fn from_parent_arm(parent: Option<NodesId>, arm: Option<ArmsId>) -> Self {
        match (parent, arm) {
            (Some(p), a) => Self::Node(p.0, a.map(|id| id.0)),
            (None, Some(a)) => Self::Arm(a.0),
            (None, None) => Self::Root,
        }
    }
}

/// Ordered downward view projection and O(1) parent/arm/region-arms lookup built
/// in ONE linear `O(|view|)` scan over Format 7's `plan.view`.
#[derive(Clone, Debug)]
pub struct PlanView {
    children: BTreeMap<ViewContainer, Vec<ViewChild>>,
    node_buckets: BTreeMap<ViewContainer, (Vec<usize>, Vec<usize>)>,
    region_arms: Vec<Vec<ArmsId>>,
    node_parent: Vec<Option<NodesId>>,
    node_arm: Vec<Option<ArmsId>>,
    node_order: Vec<u32>,
    region_parent: Vec<Option<NodesId>>,
    region_arm: Vec<Option<ArmsId>>,
    region_order: Vec<u32>,
    use_parent: Vec<Option<NodesId>>,
    use_arm: Vec<Option<ArmsId>>,
    use_order: Vec<u32>,
    arm_owner_def: Vec<Option<ComponentDefsId>>,
}

impl PlanView {
    /// Build a downward read-only view index for `Root` (`def_id == 0`) directly from `plan.view` in `O(|view|)`.
    pub fn new(plan: &Plan) -> Self {
        Self::for_def(plan, 0)
    }

    /// Build a downward read-only view index for a specific PIC `def_id` (`0` = Root, `>= 1` = PIC def)
    /// directly from its 0-based def-relative `view` slice (`LLP 1228.002` D4).
    pub fn for_def(plan: &Plan, def_id: u32) -> Self {
        let Some(slices) = crate::pic::DefSlices::of(plan, def_id) else {
            return Self {
                children: BTreeMap::new(),
                node_buckets: BTreeMap::new(),
                region_arms: Vec::new(),
                node_parent: Vec::new(),
                node_arm: Vec::new(),
                node_order: Vec::new(),
                region_parent: Vec::new(),
                region_arm: Vec::new(),
                region_order: Vec::new(),
                use_parent: Vec::new(),
                use_arm: Vec::new(),
                use_order: Vec::new(),
                arm_owner_def: Vec::new(),
            };
        };
        let n_nodes = crate::pic::DefSlices::len(slices.nodes);
        let n_regions = crate::pic::DefSlices::len(slices.regions);
        let n_arms = crate::pic::DefSlices::len(slices.arms);
        let n_uses = crate::pic::DefSlices::len(slices.component_uses);
        let mut children: BTreeMap<ViewContainer, Vec<ViewChild>> = BTreeMap::new();
        let mut node_buckets: BTreeMap<ViewContainer, (Vec<usize>, Vec<usize>)> = BTreeMap::new();
        let mut region_arms = vec![Vec::new(); n_regions];
        let mut node_parent = vec![None; n_nodes];
        let mut node_arm = vec![None; n_nodes];
        let mut node_order = vec![0u32; n_nodes];
        let mut region_parent = vec![None; n_regions];
        let mut region_arm = vec![None; n_regions];
        let mut region_order = vec![0u32; n_regions];
        let mut use_parent = vec![None; n_uses];
        let mut use_arm = vec![None; n_uses];
        let mut use_order = vec![0u32; n_uses];
        let mut arm_owner_def = vec![None; n_arms];

        let mut def_by_arm = BTreeMap::new();
        if def_id == 0 {
            for (di, d) in plan.component_defs.iter().enumerate() {
                def_by_arm.insert(d.arm.0, ComponentDefsId(di as u32));
            }
        }

        // Stack entry: (kind, payload, subtree_end, enclosing_arm, enclosing_def, sibling_order)
        struct ScanFrame {
            kind: ViewKind,
            payload: u32,
            subtree_end: u32,
            enclosing_arm: Option<ArmsId>,
            enclosing_def: Option<ComponentDefsId>,
            next_child_order: u32,
        }
        let mut stack: Vec<ScanFrame> = Vec::new();
        let mut root_order: u32 = 0;

        for (idx, view_global) in (slices.view.0..slices.view.1).enumerate() {
            let row = plan.view.get(view_global).unwrap();
            let i = idx as u32;
            while stack.last().is_some_and(|f| f.subtree_end <= i) {
                stack.pop();
            }
            let (container, parent_node, parent_arm, parent_def, order) = match stack.last_mut() {
                None => {
                    let ord = root_order;
                    root_order += 1;
                    (Some(ViewContainer::Root), None, None, None, ord)
                }
                Some(top) => {
                    let ord = top.next_child_order;
                    top.next_child_order += 1;
                    match top.kind {
                        ViewKind::Node => (
                            Some(ViewContainer::Node(
                                top.payload,
                                top.enclosing_arm.map(|a| a.0),
                            )),
                            Some(NodesId(top.payload)),
                            top.enclosing_arm,
                            top.enclosing_def,
                            ord,
                        ),
                        ViewKind::Arm => (
                            Some(ViewContainer::Arm(top.payload)),
                            None,
                            Some(ArmsId(top.payload)),
                            top.enclosing_def,
                            ord,
                        ),
                        ViewKind::SlotFill => (
                            Some(ViewContainer::SlotFill(top.payload)),
                            None,
                            top.enclosing_arm,
                            top.enclosing_def,
                            ord,
                        ),
                        ViewKind::SlotOutlet => (
                            Some(ViewContainer::SlotOutlet(top.payload)),
                            None,
                            top.enclosing_arm,
                            top.enclosing_def,
                            ord,
                        ),
                        ViewKind::ChromeFill => (
                            Some(ViewContainer::ChromeFill(top.payload)),
                            None,
                            top.enclosing_arm,
                            top.enclosing_def,
                            ord,
                        ),
                        ViewKind::Region | ViewKind::ComponentUse => {
                            (None, None, top.enclosing_arm, top.enclosing_def, ord)
                        }
                    }
                }
            };

            let mut next_arm = parent_arm;
            let mut next_def = parent_def;

            match row.kind {
                ViewKind::Node => {
                    let id = row.payload as usize;
                    if id < node_parent.len() {
                        node_parent[id] = parent_node;
                        node_arm[id] = parent_arm;
                        node_order[id] = order;
                        if let Some(key) = container {
                            node_buckets.entry(key).or_default().0.push(id);
                            children
                                .entry(key)
                                .or_default()
                                .push(ViewChild::Node(NodesId(row.payload)));
                        }
                    }
                }
                ViewKind::Region => {
                    let id = row.payload as usize;
                    if id < region_parent.len() {
                        region_parent[id] = parent_node;
                        region_arm[id] = parent_arm;
                        region_order[id] = order;
                        if let Some(key) = container {
                            node_buckets.entry(key).or_default().1.push(id);
                            children
                                .entry(key)
                                .or_default()
                                .push(ViewChild::Region(RegionsId(row.payload)));
                        }
                    }
                }
                ViewKind::Arm => {
                    let arm_id = ArmsId(row.payload);
                    if let Some(top) = stack.last() {
                        if top.kind == ViewKind::Region
                            && (top.payload as usize) < region_arms.len()
                        {
                            region_arms[top.payload as usize].push(arm_id);
                        }
                    }
                    next_arm = Some(arm_id);
                    if let Some(&d) = def_by_arm.get(&row.payload) {
                        next_def = Some(d);
                    }
                    if (row.payload as usize) < arm_owner_def.len() {
                        arm_owner_def[row.payload as usize] = next_def;
                    }
                }
                ViewKind::ComponentUse => {
                    let id = row.payload as usize;
                    if id < use_parent.len() {
                        use_parent[id] = parent_node;
                        use_arm[id] = parent_arm;
                        use_order[id] = order;
                        if let Some(key) = container {
                            children
                                .entry(key)
                                .or_default()
                                .push(ViewChild::ComponentUse(ComponentUsesId(row.payload)));
                        }
                    }
                }
                ViewKind::SlotOutlet | ViewKind::SlotFill | ViewKind::ChromeFill => {}
            }

            stack.push(ScanFrame {
                kind: row.kind,
                payload: row.payload,
                subtree_end: row.subtree_end,
                enclosing_arm: next_arm,
                enclosing_def: next_def,
                next_child_order: 0,
            });
        }

        Self {
            children,
            node_buckets,
            region_arms,
            node_parent,
            node_arm,
            node_order,
            region_parent,
            region_arm,
            region_order,
            use_parent,
            use_arm,
            use_order,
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
            .get(&ViewContainer::from_parent_arm(parent, arm))
            .map_or(&[], Vec::as_slice)
    }

    /// Ordered direct children inside `SlotFill(fill)` (`LLP 1229.003` D4.3).
    pub fn slot_fill_children(&self, fill: u32) -> &[ViewChild] {
        self.children
            .get(&ViewContainer::SlotFill(fill))
            .map_or(&[], Vec::as_slice)
    }

    /// Ordered direct fallback children inside `SlotOutlet(outlet)` (`LLP 1229.003` D4.3).
    pub fn slot_outlet_children(&self, outlet: u32) -> &[ViewChild] {
        self.children
            .get(&ViewContainer::SlotOutlet(outlet))
            .map_or(&[], Vec::as_slice)
    }

    /// Ordered direct children inside `ChromeFill(fill)` (`LLP 1229.003` D4.3).
    pub fn chrome_fill_children(&self, fill: u32) -> &[ViewChild] {
        self.children
            .get(&ViewContainer::ChromeFill(fill))
            .map_or(&[], Vec::as_slice)
    }

    /// Ordered direct children attached to `node` in root scope (`arm == None`).
    pub fn root_node_children(&self, node: NodesId) -> &[ViewChild] {
        self.children_at(Some(node), None)
    }

    /// Node and region row-index slices attached to `(parent, arm)` in pre-order.
    pub fn node_and_region_indices(
        &self,
        parent: Option<NodesId>,
        arm: Option<ArmsId>,
    ) -> (&[usize], &[usize]) {
        self.node_buckets
            .get(&ViewContainer::from_parent_arm(parent, arm))
            .map_or((&[][..], &[][..]), |(nodes, regions)| {
                (nodes.as_slice(), regions.as_slice())
            })
    }

    /// Ordered [`ArmsId`] children owned by `region`.
    pub fn region_arms(&self, region: RegionsId) -> &[ArmsId] {
        self.region_arms
            .get(region.0 as usize)
            .map_or(&[], Vec::as_slice)
    }

    /// Direct parent node of `node`, if any.
    pub fn node_parent(&self, node: NodesId) -> Option<NodesId> {
        self.node_parent.get(node.0 as usize).copied().flatten()
    }

    /// Enclosing region arm of `node`, if any.
    pub fn node_arm(&self, node: NodesId) -> Option<ArmsId> {
        self.node_arm.get(node.0 as usize).copied().flatten()
    }

    /// Sibling order of `node` among its parent's direct children.
    pub fn node_order(&self, node: NodesId) -> u32 {
        self.node_order.get(node.0 as usize).copied().unwrap_or(0)
    }

    /// Direct parent node of `region`, if any.
    pub fn region_parent(&self, region: RegionsId) -> Option<NodesId> {
        self.region_parent.get(region.0 as usize).copied().flatten()
    }

    /// Enclosing region arm of `region`, if any.
    pub fn region_arm(&self, region: RegionsId) -> Option<ArmsId> {
        self.region_arm.get(region.0 as usize).copied().flatten()
    }

    /// Sibling order of `region` among its parent's direct children.
    pub fn region_order(&self, region: RegionsId) -> u32 {
        self.region_order
            .get(region.0 as usize)
            .copied()
            .unwrap_or(0)
    }

    /// Direct parent node of `component_use`, if any.
    pub fn component_use_parent(&self, cu: ComponentUsesId) -> Option<NodesId> {
        self.use_parent.get(cu.0 as usize).copied().flatten()
    }

    /// Enclosing region arm of `component_use`, if any.
    pub fn component_use_arm(&self, cu: ComponentUsesId) -> Option<ArmsId> {
        self.use_arm.get(cu.0 as usize).copied().flatten()
    }

    /// Sibling order of `component_use` among its parent's direct children.
    pub fn component_use_order(&self, cu: ComponentUsesId) -> u32 {
        self.use_order.get(cu.0 as usize).copied().unwrap_or(0)
    }

    /// Return the owning [`ComponentDefsId`] if `arm` sits at or inside a compiled component def.
    pub fn arm_component_def(&self, arm: ArmsId) -> Option<ComponentDefsId> {
        self.arm_owner_def.get(arm.0 as usize).copied().flatten()
    }

    /// Frames removed when a reader inside `reader` calls a row owned by enclosing `owner`.
    pub fn frame_cut(
        &self,
        plan: &Plan,
        mut reader: Option<ArmsId>,
        owner: Option<ArmsId>,
    ) -> Option<u32> {
        let mut cut = 0;
        while reader != owner {
            let r = plan.arm(reader?).region;
            reader = self.region_arm(r);
            cut += 1;
        }
        Some(cut)
    }

    /// Layout parent of `node`: an arm root contributes children directly to
    /// its enclosing region's parent node.
    pub fn layout_parent(&self, plan: &Plan, node: NodesId) -> Option<NodesId> {
        let mut parent = self.node_parent(node);
        let mut arm = self.node_arm(node);
        while parent.is_none() {
            let region = plan.arm(arm?).region;
            parent = self.region_parent(region);
            arm = self.region_arm(region);
        }
        parent
    }
}

/// Return direct child node ids of `parent` at root scope (`arm == None`)
/// directly from `Root`'s `view` slice (`DefSlices::of(plan, 0).view`) without
/// allocating a full [`PlanView`] (`LLP 1229.003` D4.3).
pub(crate) fn direct_root_node_children(plan: &Plan, parent: NodesId) -> Vec<u32> {
    let mut out = Vec::new();
    let Some(slices) = crate::pic::DefSlices::of(plan, 0) else {
        return out;
    };
    let mut stack: Vec<(ViewKind, u32, u32)> = Vec::new();
    for (idx, view_global) in crate::pic::DefSlices::range(slices.view).enumerate() {
        let Some(row) = plan.view.get(view_global) else {
            break;
        };
        let i = idx as u32;
        while stack.last().is_some_and(|&(_, _, end)| end <= i) {
            stack.pop();
        }
        if row.kind == ViewKind::Node
            && stack
                .last()
                .is_some_and(|&(k, p, _)| k == ViewKind::Node && p == parent.0)
            && !stack.iter().any(|&(k, _, _)| {
                matches!(
                    k,
                    ViewKind::Arm
                        | ViewKind::SlotFill
                        | ViewKind::SlotOutlet
                        | ViewKind::ChromeFill
                )
            })
        {
            out.push(row.payload);
        }
        stack.push((row.kind, row.payload, row.subtree_end));
    }
    out
}

/// In-memory upward site placement used by `PlanBuilder` and web overlays to
/// synthesize a canonical Format-7 pre-order `view` stream.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SitePlacement {
    /// Parent node, if any.
    pub parent: Option<NodesId>,
    /// Enclosing arm, if any.
    pub arm: Option<ArmsId>,
    /// Authored sibling sort key.
    pub order: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum ContainerKey {
    Root,
    Node(u32),
    Arm(u32),
}

impl ContainerKey {
    fn from_placement(p: SitePlacement) -> Self {
        match (p.parent, p.arm) {
            (Some(n), _) => Self::Node(n.0),
            (None, Some(a)) => Self::Arm(a.0),
            (None, None) => Self::Root,
        }
    }
}

/// Build a canonical pre-order `Vec<ViewRow>` iteratively from in-memory upward
/// placements and per-region arm lists.
pub fn build_view_from_upward(
    nodes: &[SitePlacement],
    regions: &[(SitePlacement, Vec<ArmsId>)],
    component_uses: &[SitePlacement],
) -> Vec<ViewRow> {
    let mut by_key: BTreeMap<ContainerKey, Vec<(u32, u8, u32, ViewChild)>> = BTreeMap::new();
    for (i, &p) in nodes.iter().enumerate() {
        by_key
            .entry(ContainerKey::from_placement(p))
            .or_default()
            .push((p.order, 0, i as u32, ViewChild::Node(NodesId(i as u32))));
    }
    for (i, &(p, _)) in regions.iter().enumerate() {
        by_key
            .entry(ContainerKey::from_placement(p))
            .or_default()
            .push((p.order, 1, i as u32, ViewChild::Region(RegionsId(i as u32))));
    }
    for (i, &p) in component_uses.iter().enumerate() {
        by_key
            .entry(ContainerKey::from_placement(p))
            .or_default()
            .push((
                p.order,
                2,
                i as u32,
                ViewChild::ComponentUse(ComponentUsesId(i as u32)),
            ));
    }
    for list in by_key.values_mut() {
        list.sort_by_key(|&(order, kind, idx, _)| (order, kind, idx));
    }

    let mut out: Vec<ViewRow> = Vec::new();
    let mut emitted_nodes = vec![false; nodes.len()];
    let mut emitted_regions = vec![false; regions.len()];
    let mut emitted_uses = vec![false; component_uses.len()];

    enum FrameWork {
        Children { key: ContainerKey, next: usize },
        Arms { region: usize, next_arm: usize },
        Close(usize),
    }
    let mut stack = vec![FrameWork::Children {
        key: ContainerKey::Root,
        next: 0,
    }];
    while let Some(step) = stack.pop() {
        match step {
            FrameWork::Close(start) => {
                out[start].subtree_end = out.len() as u32;
            }
            FrameWork::Arms { region, next_arm } => {
                let arms = &regions[region].1;
                if next_arm >= arms.len() {
                    continue;
                }
                let arm = arms[next_arm];
                if next_arm + 1 < arms.len() {
                    stack.push(FrameWork::Arms {
                        region,
                        next_arm: next_arm + 1,
                    });
                }
                let arm_start = out.len();
                out.push(ViewRow {
                    kind: ViewKind::Arm,
                    payload: arm.0,
                    subtree_end: 0,
                });
                stack.push(FrameWork::Close(arm_start));
                stack.push(FrameWork::Children {
                    key: ContainerKey::Arm(arm.0),
                    next: 0,
                });
            }
            FrameWork::Children { key, next } => {
                let Some(children) = by_key.get(&key) else {
                    continue;
                };
                if next >= children.len() {
                    continue;
                }
                if next + 1 < children.len() {
                    stack.push(FrameWork::Children {
                        key,
                        next: next + 1,
                    });
                }
                let (_, _, _, child) = children[next];
                let start = out.len();
                match child {
                    ViewChild::Node(n) => {
                        if emitted_nodes[n.0 as usize] {
                            continue;
                        }
                        emitted_nodes[n.0 as usize] = true;
                        out.push(ViewRow {
                            kind: ViewKind::Node,
                            payload: n.0,
                            subtree_end: 0,
                        });
                        stack.push(FrameWork::Close(start));
                        stack.push(FrameWork::Children {
                            key: ContainerKey::Node(n.0),
                            next: 0,
                        });
                    }
                    ViewChild::Region(r) => {
                        if emitted_regions[r.0 as usize] {
                            continue;
                        }
                        emitted_regions[r.0 as usize] = true;
                        out.push(ViewRow {
                            kind: ViewKind::Region,
                            payload: r.0,
                            subtree_end: 0,
                        });
                        stack.push(FrameWork::Close(start));
                        stack.push(FrameWork::Arms {
                            region: r.0 as usize,
                            next_arm: 0,
                        });
                    }
                    ViewChild::ComponentUse(cu) => {
                        if emitted_uses[cu.0 as usize] {
                            continue;
                        }
                        emitted_uses[cu.0 as usize] = true;
                        out.push(ViewRow {
                            kind: ViewKind::ComponentUse,
                            payload: cu.0,
                            subtree_end: (start + 1) as u32,
                        });
                    }
                }
            }
        }
    }
    out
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
        a_cmp.number(1.0).number(2.0).simple(Opcode::Add);
        let c_cmp = b.code(a_cmp);

        let plan = b.finish().expect("plan");
        assert_eq!(classify_simple_expr(&plan, c_str), SimpleExpr::Str("hi"));
        assert_eq!(classify_simple_expr(&plan, c_num), SimpleExpr::Number(42.5));
        assert_eq!(classify_simple_expr(&plan, c_bool), SimpleExpr::Bool(true));
        assert_eq!(classify_simple_expr(&plan, c_slot), SimpleExpr::Slot(slot));
        assert_eq!(classify_simple_expr(&plan, c_drv), SimpleExpr::Derive(drv));
        assert_eq!(classify_simple_expr(&plan, c_cmp), SimpleExpr::Complex);
    }
}
