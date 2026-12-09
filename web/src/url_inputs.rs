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
        let arm = crate::projection::enclosing_arm(plan, NodesId(site as u32));
        for binding in node.bindings.iter() {
            if let Some(input) = reads_in(plan, plan.binding(binding).expr, arm, query_snapshot) {
                return Err(reject(input, Some(site), map, app).into());
            }
        }
    }
    for (index, region) in plan.regions.iter().enumerate() {
        let arm = crate::projection::enclosing_region_arm(plan, region);
        for code in [region.subject, region.key] {
            if let Some(input) = reads_in(plan, code, arm, query_snapshot) {
                let dependent = plan.nodes.iter().position(|node| {
                    node.arm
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

/// Whether `code` (evaluated inside enclosing arm `arm`, if any) reads a URL query or
/// fragment input. Uses the enclosing region subject when `LoadBound` / `LoadItem` is
/// followed by `Field` so reading field 2 of a non-`Entry` record (like `article.summary`
/// in `match currentArticle { case some(a) ... }`) is never mistaken for `Entry.url`!
pub(crate) fn reads_in(
    plan: &Plan,
    code: Code,
    arm: Option<ArmsId>,
    query_snapshot: bool,
) -> Option<&'static str> {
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
        let mut prev_non_entry = false;
        // The compiler validates code; operand boundaries come from the plan table.
        while !reader.is_empty() {
            let op =
                Opcode::from_wire(reader.u8().expect("Validated opcode")).expect("Known opcode");
            let mut next_entry = false;
            let mut next_non_entry = false;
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
                                Some(Stdlib::First | Stdlib::At) => {
                                    // `First`/`At` on a list of non-Entry records yields a non-Entry value.
                                    next_non_entry = prev_non_entry;
                                }
                                _ => {}
                            }
                        }
                    }
                    Operand::U16 => {
                        let value = reader.u16().expect("Validated short operand");
                        match op {
                            Opcode::LoadBound | Opcode::LoadItem => {
                                if let Some(is_entry) =
                                    bound_is_entry(plan, arm, value, &entry_types)
                                {
                                    next_entry = is_entry;
                                    next_non_entry = !is_entry;
                                }
                            }
                            Opcode::Field => {
                                if let Some(&field) = location_fields.get(&value) {
                                    if plan.router.is_some() && prev_entry {
                                        return Some(field);
                                    }
                                    if !prev_non_entry {
                                        location_field = true;
                                    }
                                }
                            }
                            _ => {}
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
                                // Avoid re-traversing `@data_*` constant derives: they only construct
                                // literal static data and never read URL query/fragment fields.
                                if !plan.str(derive.name).starts_with("@data_") {
                                    pending.push(derive.body);
                                }
                                next_entry = entry_types.contains(&derive.ty.0);
                                next_non_entry = !next_entry;
                            }
                            Opcode::LoadSlot => {
                                next_entry = entry_types.contains(&plan.slots[value as usize].ty.0);
                                next_non_entry =
                                    !next_entry && plan.router.is_none_or(|r| r.0 != value);
                            }
                            _ => {}
                        }
                    }
                }
            }
            prev_entry = next_entry;
            prev_non_entry = next_non_entry;
        }
    }
    // Field operands carry positions rather than record identities. In a routed
    // plan, these positions may expose URL inputs through an alias or list item.
    (plan.router.is_some() && location_field).then_some("query or fragment")
}

/// Determine whether the region frame at `depth` from `arm` binds an `Entry` value (`Some(true)`)
/// or a provably non-`Entry` record/scalar (`Some(false)`), or `None` if unknown.
fn bound_is_entry(
    plan: &Plan,
    mut arm: Option<ArmsId>,
    depth: u16,
    entry_types: &BTreeSet<u32>,
) -> Option<bool> {
    for _ in 0..depth {
        let region = plan.region(plan.arm(arm?).region);
        arm = crate::projection::enclosing_region_arm(plan, region);
    }
    let region = plan.region(plan.arm(arm?).region);
    let subject_ty = subject_type(plan, region.subject)?;
    let row = plan.type_(subject_ty);
    let elem = match (region.kind, row.elem) {
        (RegionKind::Match | RegionKind::Each, Some(elem)) => elem,
        _ => return None,
    };
    Some(entry_types.contains(&elem.0))
}

fn subject_type(plan: &Plan, code: Code) -> Option<exact_plan::TypesId> {
    let ops: Vec<_> = exact_plan::bytecode::instructions(plan.code(code))
        .collect::<Result<Vec<_>, _>>()
        .ok()?;
    let [first, end] = ops.as_slice() else {
        // Also recognize `articles.find(...)` / `list.filter(...).first()` where a
        // `Call(First)` operates on a list of non-`Entry` records loaded by `LoadDerive` /
        // `LoadSlot` / `LoadResource` (e.g. `derive article = articles.find(...)`).
        if let Some(last) = ops.iter().rev().nth(1) {
            if last.op == Opcode::Call && last.args[0] == Stdlib::First as u64 {
                if let Some(first) = ops.first() {
                    if let Some(list_ty) = match first.op {
                        Opcode::LoadDerive => Some(plan.derives[first.args[0] as usize].ty),
                        Opcode::LoadSlot => Some(plan.slots[first.args[0] as usize].ty),
                        Opcode::LoadResource => Some(plan.resources[first.args[0] as usize].ty),
                        _ => None,
                    } {
                        if let Some(elem) = plan.type_(list_ty).elem {
                            // `First(List<T>)` produces `Option<T>`. Return `list_ty` since
                            // `bound_is_entry` inspects `row.elem` for `Match | Each`.
                            let _ = elem;
                            return Some(list_ty);
                        }
                    }
                }
            }
        }
        return None;
    };
    if end.op != Opcode::Return {
        return None;
    }
    match first.op {
        Opcode::LoadDerive => Some(plan.derives[first.args[0] as usize].ty),
        Opcode::LoadSlot => Some(plan.slots[first.args[0] as usize].ty),
        Opcode::LoadResource => Some(plan.resources[first.args[0] as usize].ty),
        _ => None,
    }
}

pub(crate) fn reads(plan: &Plan, code: Code, query_snapshot: bool) -> Option<&'static str> {
    reads_in(plan, code, None, query_snapshot)
}

pub(crate) fn needed(plan: &Plan) -> bool {
    plan.nodes.iter().enumerate().any(|(site, node)| {
        let arm = crate::projection::enclosing_arm(plan, NodesId(site as u32));
        node.bindings
            .iter()
            .any(|id| reads_in(plan, plan.binding(id).expr, arm, false).is_some())
    }) || plan.regions.iter().any(|r| {
        let arm = crate::projection::enclosing_region_arm(plan, r);
        [r.subject, r.key]
            .into_iter()
            .any(|c| reads_in(plan, c, arm, false).is_some())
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
        for op in exact_plan::bytecode::instructions(plan.code(code)).map(Result::unwrap) {
            let id = op.args[0];
            match op.op {
                Opcode::LoadSlot if plan.router.is_some_and(|slot| u64::from(slot.0) == id) => {
                    return true;
                }
                Opcode::LoadItem | Opcode::LoadIndex => {
                    let mut row = arm;
                    for _ in 0..id {
                        row = row.and_then(|arm| {
                            enclosing_region_arm(plan, plan.region(plan.arm(arm).region))
                        });
                    }
                    let Some(region) = row
                        .map(|arm| plan.region(plan.arm(arm).region))
                        .filter(|region| region.kind == RegionKind::Each)
                    else {
                        return true;
                    };
                    pending.push((region.subject, enclosing_region_arm(plan, region)));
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
