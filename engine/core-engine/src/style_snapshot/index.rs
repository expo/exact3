//! Immutable per-plan index shared across route/document snapshot projections (`LLP 1243.001` D3).
//!
//! Pre-sorts parent/arm children adjacency lists, indexes owned slots, caches decoded
//! `exact-core-eval` `Step` sequences per `Code` slice, and builds a pure primary-key
//! lookup index for immutable static-data `List<Record>` derives (e.g., `articles.find(a => a.slug == slug)`).

use exact_core_eval::Step;
use exact_plan::bytecode::instructions;
use exact_plan::{
    ArmsId, Code, ComponentSlotsId, ComponentUsesId, NodesId, Opcode, Plan, RegionKind, RegionsId,
    SlotsId, Stdlib, Value,
};
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;

#[derive(Clone, Copy)]
pub(super) enum ChildItem {
    Node(NodesId),
    Region(RegionsId),
    Use(ComponentUsesId),
    Slot(ComponentSlotsId),
}

/// Recognized `immutable_list_derive.find(a => a.<field> == <key>)` fast-path descriptor.
#[derive(Clone)]
pub(super) struct PkFind {
    pub(super) list_derive_id: u32,
    pub(super) field_idx: u32,
    pub(super) key_steps: Rc<[Step]>,
}

/// Shared immutable index over one compiled [`Plan`] for O(1) snapshot traversal and evaluation.
pub struct PlanIndex {
    pub(super) plan: Arc<Plan>,
    pub(super) root_children: Vec<ChildItem>,
    pub(super) children_by_parent: Vec<Vec<ChildItem>>,
    pub(super) children_by_arm: Vec<Vec<ChildItem>>,
    pub(super) each_by_parent: Vec<Option<RegionsId>>,
    pub(super) slots_by_owner: HashMap<ArmsId, Vec<SlotsId>>,
    pub(super) derives: Vec<Option<Rc<[Step]>>>,
    pub(super) steps_by_code: HashMap<(u32, u32), Rc<[Step]>>,
    /// Immutable root derives (read no slots, resources, mutations, frames, or clock).
    pub(super) is_const_derive: Vec<bool>,
    /// Precomputed constant root derive values (populated lazily on first eval).
    pub(super) const_derives: RefCell<Vec<Option<Value>>>,
    /// Recognized `articles.find(a => a.slug == <key>)` patterns keyed by `(code.offset, code.len)`.
    pub(super) pk_finds: HashMap<(u32, u32), PkFind>,
    /// Lazy primary-key lookup index for immutable `List<Record>` derives:
    /// `(derive_id, field_idx) -> HashMap<string_key, first_matching_record>`.
    pub(super) pk_indices: RefCell<HashMap<(u32, u32), Option<HashMap<String, Value>>>>,
}

impl PlanIndex {
    pub fn new(plan: Arc<Plan>) -> Self {
        let mut root_items: Vec<(u32, ChildItem)> = Vec::new();
        let mut by_parent: Vec<Vec<(u32, ChildItem)>> = vec![Vec::new(); plan.nodes.len()];
        let mut by_arm: Vec<Vec<(u32, ChildItem)>> = vec![Vec::new(); plan.arms.len()];
        let mut each_by_parent: Vec<Option<RegionsId>> = vec![None; plan.nodes.len()];

        for (i, n) in plan.nodes.iter().enumerate() {
            let item = (n.order, ChildItem::Node(NodesId(i as u32)));
            if let Some(p) = n.parent {
                by_parent[p.0 as usize].push(item);
            } else if let Some(a) = n.arm {
                by_arm[a.0 as usize].push(item);
            } else {
                root_items.push(item);
            }
        }
        for (i, r) in plan.regions.iter().enumerate() {
            let rid = RegionsId(i as u32);
            if plan.is_component_region(rid) {
                continue;
            }
            if r.kind == RegionKind::Each {
                if let Some(p) = r.parent {
                    if each_by_parent[p.0 as usize].is_none() {
                        each_by_parent[p.0 as usize] = Some(rid);
                    }
                }
            }
            let item = (r.order, ChildItem::Region(rid));
            if let Some(p) = r.parent {
                by_parent[p.0 as usize].push(item);
            } else if let Some(a) = r.arm {
                by_arm[a.0 as usize].push(item);
            } else {
                root_items.push(item);
            }
        }
        for (i, u) in plan.component_uses.iter().enumerate() {
            let item = (u.order, ChildItem::Use(ComponentUsesId(i as u32)));
            if let Some(p) = u.parent {
                by_parent[p.0 as usize].push(item);
            } else if let Some(a) = u.arm {
                by_arm[a.0 as usize].push(item);
            } else {
                root_items.push(item);
            }
        }
        for (i, sl) in plan.component_slots.iter().enumerate() {
            let item = (sl.order, ChildItem::Slot(ComponentSlotsId(i as u32)));
            if let Some(p) = sl.parent {
                by_parent[p.0 as usize].push(item);
            } else if let Some(a) = sl.arm {
                by_arm[a.0 as usize].push(item);
            } else {
                root_items.push(item);
            }
        }

        let finish = |mut items: Vec<(u32, ChildItem)>| -> Vec<ChildItem> {
            items.sort_by_key(|(order, _)| *order);
            items.into_iter().map(|(_, item)| item).collect()
        };
        let root_children = finish(root_items);
        let children_by_parent = by_parent.into_iter().map(finish).collect();
        let children_by_arm = by_arm.into_iter().map(finish).collect();

        let mut slots_by_owner: HashMap<ArmsId, Vec<SlotsId>> = HashMap::new();
        for (i, s) in plan.slots.iter().enumerate() {
            if let Some(owner) = s.owner {
                if s.init.len > 0 {
                    slots_by_owner
                        .entry(owner)
                        .or_default()
                        .push(SlotsId(i as u32));
                }
            }
        }

        let mut steps_by_code: HashMap<(u32, u32), Rc<[Step]>> = HashMap::new();
        let mut cache_code = |code: Code| -> Option<Rc<[Step]>> {
            if code.len == 0 {
                return None;
            }
            let key = (code.offset, code.len);
            if let Some(existing) = steps_by_code.get(&key) {
                return Some(existing.clone());
            }
            let lowered: Rc<[Step]> = exact_core_eval::lower(plan.code(code)).ok()?.into();
            steps_by_code.insert(key, lowered.clone());
            Some(lowered)
        };

        let derives: Vec<Option<Rc<[Step]>>> = plan
            .derives
            .iter()
            .map(|row| cache_code(row.body))
            .collect();
        for s in &plan.slots {
            cache_code(s.init);
        }
        for r in &plan.regions {
            cache_code(r.subject);
            cache_code(r.key);
        }
        for b in plan.bindings.iter() {
            cache_code(b.expr);
        }
        for a in &plan.args {
            cache_code(a.expr);
        }

        let n = plan.derives.len();
        let mut is_const_derive = vec![false; n];
        let mut visit_state = vec![0u8; n];
        for i in 0..n {
            compute_const_derive(&plan, i, &mut is_const_derive, &mut visit_state);
        }
        let mut pk_finds = HashMap::new();
        for d in &plan.derives {
            if let Some(pk) = detect_pk_find(&plan, d.body, &is_const_derive) {
                pk_finds.insert((d.body.offset, d.body.len), pk);
            }
        }
        for b in plan.bindings.iter() {
            if let Some(pk) = detect_pk_find(&plan, b.expr, &is_const_derive) {
                pk_finds.insert((b.expr.offset, b.expr.len), pk);
            }
        }
        for r in &plan.regions {
            if let Some(pk) = detect_pk_find(&plan, r.subject, &is_const_derive) {
                pk_finds.insert((r.subject.offset, r.subject.len), pk);
            }
        }
        let const_derives = RefCell::new(vec![None; n]);
        Self {
            plan,
            root_children,
            children_by_parent,
            children_by_arm,
            each_by_parent,
            slots_by_owner,
            derives,
            steps_by_code,
            is_const_derive,
            const_derives,
            pk_finds,
            pk_indices: RefCell::new(HashMap::new()),
        }
    }

    pub(super) fn children(&self, parent: Option<NodesId>, arm: Option<ArmsId>) -> &[ChildItem] {
        if let Some(p) = parent {
            self.children_by_parent
                .get(p.0 as usize)
                .map_or(&[], Vec::as_slice)
        } else if let Some(a) = arm {
            self.children_by_arm
                .get(a.0 as usize)
                .map_or(&[], Vec::as_slice)
        } else {
            &self.root_children
        }
    }

    pub(super) fn steps(&self, code: Code) -> Result<Rc<[Step]>, String> {
        if let Some(steps) = self.steps_by_code.get(&(code.offset, code.len)) {
            return Ok(steps.clone());
        }
        Ok(exact_core_eval::lower(self.plan.code(code))?.into())
    }

    /// Match the exact bytecode shape `filter(LoadDerive(id), item => item.field == key)[0]`
    /// (compiled from `articles.find(a => a.slug == slug)` / `first(filter(...))`) and
    /// answer it in O(1) using an immutable primary-key map over `list_val` (`LLP 1243.001` D3).
    pub(super) fn try_pk_lookup(
        &self,
        derive_id: u32,
        field_idx: u32,
        list_val: &Value,
        key: &str,
    ) -> Option<Value> {
        let mut cache = self.pk_indices.borrow_mut();
        let entry = cache.entry((derive_id, field_idx)).or_insert_with(|| {
            let Value::List(items) = list_val else {
                return None;
            };
            let mut map = HashMap::with_capacity(items.len());
            for item in items.iter() {
                let Value::Record(fields) = item else {
                    return None;
                };
                let Some(field) = fields.get(field_idx as usize) else {
                    return None;
                };
                let Some(s) = field.as_str() else {
                    return None;
                };
                // First match wins, matching linear `.find()` semantics on duplicates.
                map.entry(s.to_owned()).or_insert_with(|| item.clone());
            }
            Some(map)
        });
        let map = entry.as_ref()?;
        Some(match map.get(key) {
            Some(found) => Value::some(found.clone()),
            None => Value::NONE,
        })
    }
}

fn compute_const_derive(plan: &Plan, id: usize, memo: &mut [bool], state: &mut [u8]) -> bool {
    if state[id] == 2 {
        return memo[id];
    }
    if state[id] == 1 {
        return false;
    }
    state[id] = 1;
    let d = &plan.derives[id];
    if d.owner.is_some() {
        memo[id] = false;
        state[id] = 2;
        return false;
    }
    let mut is_const = true;
    for op in instructions(plan.code(d.body)) {
        let Ok(inst) = op else {
            is_const = false;
            break;
        };
        match inst.op {
            Opcode::LoadSlot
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
            | Opcode::LoadItem
            | Opcode::LoadIndex
            | Opcode::LoadBound
            | Opcode::LoadParam
            | Opcode::Command
            | Opcode::NativeProps => {
                is_const = false;
                break;
            }
            Opcode::Call if inst.args[0] as u32 == Stdlib::PerformanceNow as u32 => {
                is_const = false;
                break;
            }
            Opcode::LoadDerive => {
                let child = inst.args[0] as usize;
                if child >= memo.len() || !compute_const_derive(plan, child, memo, state) {
                    is_const = false;
                    break;
                }
            }
            _ => {}
        }
    }
    memo[id] = is_const;
    state[id] = 2;
    is_const
}

/// Detect the compiled bytecode shape of `const_list_derive.find(a => a.<field> == <key>)`
/// (`LoadDerive(id); Filter(end); LoadLocal(0); Field(f); <key_ops>; Eq; Return; Call(First); Return`)
/// (or `<key_ops>; LoadLocal(0); Field(f); Eq`).
fn detect_pk_find(plan: &Plan, code: Code, is_const_derive: &[bool]) -> Option<PkFind> {
    let raw = plan.code(code);
    let ops: Vec<_> = instructions(raw).collect::<Result<Vec<_>, _>>().ok()?;
    if ops.len() < 7 {
        return None;
    }
    if ops[0].op != Opcode::LoadDerive || ops[1].op != Opcode::Filter {
        return None;
    }
    let list_derive_id = ops[0].args[0] as u32;
    if !is_const_derive
        .get(list_derive_id as usize)
        .copied()
        .unwrap_or(false)
    {
        return None;
    }
    let filter_end_pc = ops[1].args[0] as usize;
    let body_end_idx = ops.iter().position(|o| o.pc == filter_end_pc)?;
    // After the Filter body must be `Call(First)` followed by `Return` (or end).
    if ops.get(body_end_idx)?.op != Opcode::Call
        || ops[body_end_idx].args[0] as u32 != Stdlib::First as u32
    {
        return None;
    }
    let tail = &ops[body_end_idx + 1..];
    if !tail.is_empty() && !(tail.len() == 1 && tail[0].op == Opcode::Return) {
        return None;
    }
    let filter_body = &ops[2..body_end_idx];
    // Filter body ends with `Eq` (and optional `Return` if present, though Filter usually ends at Eq).
    let eq_idx = if filter_body.last()?.op == Opcode::Eq {
        filter_body.len() - 1
    } else if filter_body.len() >= 2
        && filter_body.last()?.op == Opcode::Return
        && filter_body[filter_body.len() - 2].op == Opcode::Eq
    {
        filter_body.len() - 2
    } else {
        return None;
    };
    let cmp_ops = &filter_body[..eq_idx];
    if cmp_ops.len() < 3 {
        return None;
    }
    // Form A: `LoadLocal(0); Field(f); <key_ops>`
    // Form B: `<key_ops>; LoadLocal(0); Field(f)`
    let (field_idx, key_start_idx, key_end_idx) = if cmp_ops[0].op == Opcode::LoadLocal
        && cmp_ops[0].args[0] == 0
        && cmp_ops[1].op == Opcode::Field
    {
        (cmp_ops[1].args[0] as u32, 2 + 2, 2 + cmp_ops.len())
    } else if cmp_ops[cmp_ops.len() - 2].op == Opcode::LoadLocal
        && cmp_ops[cmp_ops.len() - 2].args[0] == 0
        && cmp_ops[cmp_ops.len() - 1].op == Opcode::Field
    {
        (
            cmp_ops[cmp_ops.len() - 1].args[0] as u32,
            2,
            2 + cmp_ops.len() - 2,
        )
    } else {
        return None;
    };
    let key_slice = &ops[key_start_idx..key_end_idx];
    if key_slice.is_empty() {
        return None;
    }
    // Key expression must not reference the filter callback's local variables or jumps.
    if key_slice.iter().any(|o| {
        matches!(
            o.op,
            Opcode::LoadLocal
                | Opcode::BindLocal
                | Opcode::DropLocal
                | Opcode::Jump
                | Opcode::JumpIfFalse
                | Opcode::JumpIfNone
                | Opcode::Map
                | Opcode::Filter
                | Opcode::Return
        )
    }) {
        return None;
    }
    let start_pc = ops[key_start_idx].pc;
    let end_pc = ops.get(key_end_idx)?.pc;
    let mut key_bytes = raw[start_pc..end_pc].to_vec();
    key_bytes.push(Opcode::Return as u8);
    let key_steps: Rc<[Step]> = exact_core_eval::lower(&key_bytes).ok()?.into();
    Some(PkFind {
        list_derive_id,
        field_idx,
        key_steps,
    })
}
