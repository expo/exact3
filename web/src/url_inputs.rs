use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
};

use crate::plan::Plan;
use exact_diag::Diagnostic;
use exact_plan::{bytes::Reader, ArmsId, Code, NodesId, Opcode, Operand, RegionKind, Stdlib};

use crate::{
    diagnostic::{refusal, STATIC},
    provenance,
};

pub(crate) fn admit(
    plan: &Plan,
    map: &contract::SourceMap,
    app: &Path,
    query_snapshot: bool,
) -> Result<(), Box<Diagnostic>> {
    for (site, node) in plan.nodes.iter().enumerate() {
        for binding in node.bindings.iter() {
            if let Some(input) = reads(plan, plan.binding(binding).expr, query_snapshot) {
                return Err(reject(input, Some(site), map, app).into());
            }
        }
    }
    for (index, region) in plan.regions.iter().enumerate() {
        for code in [region.subject, region.key] {
            if let Some(input) = reads(plan, code, query_snapshot) {
                let dependent = (0..plan.nodes.len()).position(|ni| {
                    plan.node_arm(exact_plan::NodesId(ni as u32))
                        .is_some_and(|arm| plan.arms[arm.0 as usize].region.0 as usize == index)
                });
                return Err(reject(input, dependent, map, app).into());
            }
        }
    }
    Ok(())
}

fn reject(input: &str, site: Option<usize>, map: &contract::SourceMap, app: &Path) -> Diagnostic {
    let owner = site.map_or_else(|| "A region".into(), |site| format!("Node {site}"));
    let mut d = refusal(
        STATIC,
        format!("{owner} needs URL {input} binding lowering"),
        "Remove the URL-dependent binding, or use an emitter with query and fragment lowering",
    );
    if let Some(site) = site {
        match provenance::range(map, site, app) {
            Ok(range) => d.range = Some(range),
            Err(e) => d.message.push_str(&format!("; {e}")),
        }
    }
    d
}

pub(crate) fn reads(plan: &Plan, code: Code, query_snapshot: bool) -> Option<&'static str> {
    let mut pending = vec![code];
    let mut visited = BTreeSet::new();
    let entry_types: BTreeSet<u32> = plan
        .types
        .iter()
        .enumerate()
        .filter(|(_, ty)| plan.str(ty.name) == "Entry")
        .map(|(index, _)| index as u32)
        .collect();
    let mut location_fields = BTreeMap::new();
    for ty in plan.types.iter().filter(|ty| plan.str(ty.name) == "Entry") {
        for (index, field) in ty.fields.iter().enumerate() {
            match plan.str(plan.fields[field.0 as usize].name) {
                "fragment" => {
                    location_fields.insert(index as u16, "fragment");
                }
                "url" if !query_snapshot => {
                    location_fields.insert(index as u16, "url");
                }
                _ => {}
            }
        }
    }
    let mut location_field = false;
    while let Some(code) = pending.pop() {
        if !visited.insert((code.offset, code.len)) {
            continue;
        }
        let mut reader = Reader::new(plan.code(code));
        let mut prev_entry = false;
        // The compiler validates code; operand boundaries come from the plan table.
        while !reader.is_empty() {
            let op =
                Opcode::from_wire(reader.u8().expect("Validated opcode")).expect("Known opcode");
            let mut next_entry = false;
            for operand in op.operands() {
                match operand {
                    Operand::U8 | Operand::Enum(_) => {
                        let value = reader.u8().expect("Validated byte operand");
                        if op == Opcode::Call {
                            match Stdlib::from_wire(value) {
                                Some(Stdlib::SearchParam) if !query_snapshot => {
                                    return Some("query")
                                }
                                Some(Stdlib::Fragment) => return Some("fragment"),
                                Some(Stdlib::Top) => next_entry = true,
                                _ => {}
                            }
                        }
                    }
                    Operand::U16 => {
                        let value = reader.u16().expect("Validated short operand");
                        if op == Opcode::Field {
                            if let Some(&field) = location_fields.get(&value) {
                                if plan.router.is_some() && prev_entry {
                                    return Some(field);
                                }
                                location_field = true;
                            }
                        }
                    }
                    Operand::F64 => {
                        reader.f64().expect("Validated number operand");
                    }
                    Operand::U32 | Operand::Str | Operand::Idx(_) => {
                        let value = reader.u32().expect("Validated index operand");
                        match op {
                            Opcode::LoadDerive => {
                                let derive = &plan.derives[value as usize];
                                pending.push(derive.body);
                                next_entry = entry_types.contains(&derive.ty.0);
                            }
                            Opcode::LoadSlot => {
                                next_entry = entry_types.contains(&plan.slots[value as usize].ty.0);
                            }
                            _ => {}
                        }
                    }
                }
            }
            prev_entry = next_entry;
        }
    }
    // Field operands carry positions rather than record identities. In a routed
    // plan, these positions may expose URL inputs through an alias or list item.
    (plan.router.is_some() && location_field).then_some("query or fragment")
}

pub(crate) fn needed(plan: &Plan) -> bool {
    plan.bindings
        .iter()
        .any(|b| reads(plan, b.expr, false).is_some())
        || plan.regions.iter().any(|r| {
            [r.subject, r.key]
                .into_iter()
                .any(|c| reads(plan, c, false).is_some())
        })
}

/// A cold shared shell cannot expose a href based on its sample URL.
pub(crate) fn shared_hrefs(plan: &Plan) -> BTreeSet<exact_plan::NodesId> {
    use crate::projection::props;
    plan.view_nodes()
        .filter_map(|(site, _)| {
            let href = props::binding(plan, site, exact_kernel::PropId::Href)?;
            let site = NodesId(site as u32);
            shared_href(
                plan,
                href.expr,
                crate::projection::enclosing_arm(plan, site),
            )
            .then_some(site)
        })
        .collect()
}

fn shared_href(plan: &Plan, expression: Code, arm: Option<ArmsId>) -> bool {
    use crate::projection::enclosing_region_arm;
    let mut pending = vec![(expression, arm)];
    let mut visited = BTreeSet::new();
    while let Some((code, arm)) = pending.pop() {
        if !visited.insert((code.offset, code.len, arm)) {
            continue;
        }
        for op in exact_runner::vm::instructions(plan.code(code)).map(Result::unwrap) {
            let id = op.args[0];
            match op.op {
                Opcode::LoadSlot if plan.router.is_some_and(|slot| u64::from(slot.0) == id) => {
                    return true;
                }
                Opcode::LoadItem | Opcode::LoadIndex => {
                    let mut row = arm;
                    for _ in 0..id {
                        row = row.and_then(|arm| enclosing_region_arm(plan, plan.arm(arm).region));
                    }
                    let Some(rid) = row
                        .map(|arm| plan.arm(arm).region)
                        .filter(|&rid| plan.region(rid).kind == RegionKind::Each)
                    else {
                        return true;
                    };
                    let region = plan.region(rid);
                    pending.push((region.subject, enclosing_region_arm(plan, rid)));
                }
                Opcode::LoadDerive => {
                    let derive = &plan.derives[id as usize];
                    pending.push((derive.body, derive.owner));
                }
                Opcode::LoadParam | Opcode::LoadBound => return true,
                Opcode::Call
                    if matches!(
                        Stdlib::from_wire(id as u8),
                        Some(Stdlib::SearchParam | Stdlib::Fragment)
                    ) =>
                {
                    return true;
                }
                _ => {}
            }
            for (operand, id) in op.op.operands().iter().zip(op.args) {
                if matches!(operand, Operand::Idx("resources")) {
                    pending.extend(
                        crate::active::resource_inputs(plan, &plan.resources[id as usize])
                            .map(|code| (code, None)),
                    );
                }
            }
        }
    }
    false
}
