//! Pure static row-body dependency scanner (`Input` and `RowDependencies`)
//! shared by the JavaScript list emitter and native row invalidation.

use exact_plan::{Code, Opcode, Plan, RegionsId, Stdlib, bytecode::instructions};
use std::collections::BTreeSet;

/// One input a settlement body reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Input {
    /// A root or row-owned state slot.
    Slot(usize),
    /// A settled derive value.
    Derive(usize),
    /// A resource's settled value.
    Resource(usize),
    /// A resource's pending flag.
    PendingResource(usize),
    /// A mutation's pending flag and failure state.
    PendingMutation(usize),
    /// A resource's failure state.
    FailedResource(usize),
    /// The evaluation clock.
    Clock,
}

/// A region body's dependencies outside its own row item and position.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct RowDependencies {
    /// Plan inputs read anywhere in the row's subtree.
    pub inputs: Vec<Input>,
    /// Enclosing frames, excluding the row itself (bit 63 includes every greater depth).
    pub outer_frames: u64,
    /// Reads whose inputs cannot be represented by the dependency table.
    pub opaque: bool,
}

fn out_of(mask: u64, shift: u32) -> u64 {
    if shift == 0 {
        return mask;
    }
    let far = (mask >> 63) != 0;
    let shifted = if shift >= 64 { 0 } else { mask >> shift };
    if far {
        let top = 63u32.saturating_sub(shift);
        shifted | (!0u64 << top)
    } else {
        shifted
    }
}

/// Scan every expression inside `region`'s first arm (its row subtree) and
/// return all external inputs and enclosing frame depths read.
pub fn row_dependencies(plan: &Plan, region: RegionsId) -> RowDependencies {
    let mut inputs = BTreeSet::new();
    let mut frames: u64 = 0;
    let mut opaque = false;

    let mut scan_code = |code: Code, depth: u32| {
        let mut bodies = vec![code];
        let mut seen_derives = BTreeSet::new();
        while let Some(c) = bodies.pop() {
            for inst in instructions(plan.read_code(plan.code(c)).0) {
                let Ok(inst) = inst else {
                    opaque = true;
                    continue;
                };
                let idx = inst.args[0] as usize;
                match inst.op {
                    Opcode::LoadSlot => {
                        inputs.insert(Input::Slot(idx));
                    }
                    Opcode::LoadDerive => {
                        if plan.unsettled_body(idx as u32).is_some() {
                            if seen_derives.insert(idx) {
                                bodies.push(plan.derives[idx].body);
                            }
                        } else {
                            inputs.insert(Input::Derive(idx));
                        }
                    }
                    Opcode::LoadResource | Opcode::CurrentResource => {
                        inputs.insert(Input::Resource(idx));
                    }
                    Opcode::PendingResource => {
                        inputs.insert(Input::PendingResource(idx));
                    }
                    Opcode::FailedResource | Opcode::FailureResource => {
                        inputs.insert(Input::FailedResource(idx));
                    }
                    // A tail can change without changing the head or the page list.
                    Opcode::HasMoreResource
                    | Opcode::CappedResource
                    | Opcode::PendingMoreResource
                    | Opcode::FailedMoreResource
                    | Opcode::FailureMoreResource => opaque = true,
                    Opcode::PendingMutation | Opcode::FailedMutation | Opcode::FailureMutation => {
                        inputs.insert(Input::PendingMutation(idx));
                    }
                    Opcode::LoadItem | Opcode::LoadIndex | Opcode::LoadBound => {
                        let bit = (idx as u32).min(63);
                        frames |= out_of(1u64 << bit, depth);
                    }
                    Opcode::Call => {
                        if matches!(Stdlib::from_wire(idx as u8), Some(Stdlib::PerformanceNow)) {
                            inputs.insert(Input::Clock);
                        }
                    }
                    _ => {}
                }
            }
        }
    };

    let row = plan.region(region);
    let mut arm_queue: Vec<(exact_plan::ArmsId, u32)> =
        row.arms.iter().map(|arm| (arm, 0)).collect();
    let mut node_queue: Vec<(exact_plan::NodesId, u32)> = Vec::new();

    while !arm_queue.is_empty() || !node_queue.is_empty() {
        while let Some((arm, depth)) = arm_queue.pop() {
            for (i, n) in plan.nodes.iter().enumerate() {
                if n.arm == Some(arm) && n.parent.is_none() {
                    node_queue.push((exact_plan::NodesId(i as u32), depth));
                }
            }
            for r in plan.regions.iter() {
                if r.arm == Some(arm) && r.parent.is_none() {
                    scan_code(r.subject, depth);
                    if r.key.len > 0 {
                        scan_code(r.key, depth);
                    }
                    let next_depth = depth
                        + u32::from(matches!(
                            r.kind,
                            exact_plan::RegionKind::Each | exact_plan::RegionKind::Match
                        ));
                    for sub_arm in r.arms.iter() {
                        arm_queue.push((sub_arm, next_depth));
                    }
                }
            }
        }
        while let Some((node_id, depth)) = node_queue.pop() {
            let node = plan.node(node_id);
            for b in node.bindings.iter() {
                scan_code(plan.binding(b).expr, depth);
            }
            if let Some(surface) = node.surface {
                for a in plan.surface(surface).args.iter() {
                    scan_code(plan.surface_arg(a).expr, depth);
                }
            }
            for (i, child) in plan.nodes.iter().enumerate() {
                if child.parent == Some(node_id) {
                    node_queue.push((exact_plan::NodesId(i as u32), depth));
                }
            }
            for r in plan.regions.iter() {
                if r.parent == Some(node_id) {
                    scan_code(r.subject, depth);
                    if r.key.len > 0 {
                        scan_code(r.key, depth);
                    }
                    let next_depth = depth
                        + u32::from(matches!(
                            r.kind,
                            exact_plan::RegionKind::Each | exact_plan::RegionKind::Match
                        ));
                    for sub_arm in r.arms.iter() {
                        arm_queue.push((sub_arm, next_depth));
                    }
                }
            }
        }
    }

    RowDependencies {
        inputs: inputs.into_iter().collect(),
        outer_frames: out_of(frames, 1),
        opaque,
    }
}
