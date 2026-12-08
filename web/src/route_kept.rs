use crate::{expr::Scope, plan::Plan, route_scroll::entry_tabs, visit_writes};
use exact_plan::{ArmsId, Opcode, RegionKind, RegionsId, SlotsId, StrId, TypesId};
use exact_runner::vm::instructions;
use serde_json::json;
use sha2::{Digest, Sha256};
use std::{collections::BTreeMap, path::Path};

type SlotKey<'p> = (Vec<&'p str>, &'p str, [u8; 32]);
type OwnSlot<'p> = (usize, SlotKey<'p>);

fn frame(plan: &Plan, slot: SlotsId) -> Option<RegionsId> {
    let mut arm = plan.slot(slot).owner?;
    loop {
        let id = plan.arm(arm).region;
        let region = plan.region(id);
        if region.kind == RegionKind::Each {
            let tabs = entry_tabs(plan, id)?;
            let mut allowed = tabs;
            let mut parent = plan.region_arm(id);
            while let Some(arm) = parent {
                let id = plan.arm(arm).region;
                let ancestor = plan.region(id);
                if ancestor.kind == RegionKind::Each && allowed.take() != Some(id) {
                    return None;
                }
                parent = plan.region_arm(id);
            }
            return Some(id);
        }
        arm = plan.region_arm(id)?;
    }
}

fn route_guard<'p>(plan: &'p Plan, arm: ArmsId, stack: RegionsId) -> Option<(&'p str, bool)> {
    let rid = plan.arm(arm).region;
    let region = plan.region(rid);
    if region.kind != RegionKind::When {
        return None;
    }
    let code = instructions(plan.code(region.subject))
        .collect::<Result<Vec<_>, _>>()
        .ok()?;
    let [first, second, third, compare, end] = code.as_slice() else {
        return None;
    };
    let (item, field, name) = if first.op == Opcode::Str {
        (second, third, first)
    } else {
        (first, second, third)
    };
    let scope = Scope::at_arm(plan, plan.region_arm(rid)?);
    (item.op == Opcode::LoadItem
        && scope.frame_region(item.args[0]) == Some(stack)
        && field.op == Opcode::Field
        && field.args[0] == 1
        && name.op == Opcode::Str
        && matches!(compare.op, Opcode::Eq | Opcode::Ne)
        && end.op == Opcode::Return)
        .then(|| {
            let yes = plan.region_arms(rid).first() == Some(&arm);
            (
                plan.str(StrId(name.args[0] as u32)),
                yes == (compare.op == Opcode::Eq),
            )
        })
}

fn owning_routes<'p>(plan: &'p Plan, mut arm: Option<ArmsId>, stack: RegionsId) -> Vec<&'p str> {
    let mut routes: Vec<_> = plan.routes.iter().map(|r| plan.str(r.name)).collect();
    while let Some(owner) = arm {
        let region = plan.arm(owner).region;
        if region == stack {
            break;
        }
        if let Some((name, equal)) = route_guard(plan, owner, stack) {
            routes.retain(|&route| (route == name) == equal);
        }
        arm = plan.region_arm(region);
    }
    routes.sort_unstable();
    routes
}

fn type_key(
    plan: &Plan,
    id: TypesId,
    depth: usize,
    seen: &mut BTreeMap<u32, [u8; 32]>,
) -> Result<[u8; 32], String> {
    if let Some(key) = seen.get(&id.0) {
        return Ok(*key);
    }
    if depth > 64 {
        return Err("kept state type exceeds 64 levels; simplify the state type".into());
    }
    let ty = plan.type_(id);
    let element = ty
        .elem
        .map(|id| type_key(plan, id, depth + 1, seen))
        .transpose()?;
    let fields = ty
        .fields
        .iter()
        .map(|id| {
            let field = plan.field(id);
            Ok((
                plan.str(field.name),
                type_key(plan, field.ty, depth + 1, seen)?,
            ))
        })
        .collect::<Result<Vec<_>, String>>()?;
    let key = Sha256::digest(
        json!([
            ty.kind as u8,
            plan.str(ty.name),
            plan.list_maximum(id),
            element,
            fields
        ])
        .to_string(),
    )
    .into();
    seen.insert(id.0, key);
    Ok(key)
}

fn eligible<'p>(plan: &'p Plan, check_sensitive: bool) -> Result<Vec<OwnSlot<'p>>, String> {
    if plan.router.is_none() {
        return Ok(Vec::new());
    }
    let reached = crate::resource::slots(plan);
    let slots: Vec<_> = reached
        .iter()
        .enumerate()
        .filter_map(|(i, &id)| frame(plan, SlotsId(id)).map(|stack| (i, SlotsId(id), stack)))
        .collect();
    if slots.is_empty() || check_sensitive && visit_writes::first_sensitive_field(plan).is_some() {
        return Ok(Vec::new());
    }
    let mut keys = BTreeMap::new();
    let mut types = BTreeMap::new();
    for (index, id, stack) in slots {
        let slot = plan.slot(id);
        let name = plan.str(slot.name);
        // Lifted states append the expansion number to the authored identifier.
        let name = name.split_once('#').map_or(name, |(name, _)| name);
        let key = (
            owning_routes(plan, slot.owner, stack),
            name,
            type_key(plan, slot.ty, 0, &mut types)?,
        );
        // Equal declarations on disjoint routes remain distinct. Ambiguous
        // declarations within a route retain their instance keys.
        keys.entry(key)
            .and_modify(|index| *index = None)
            .or_insert(Some(index));
    }
    Ok(keys
        .into_iter()
        .filter_map(|(key, index)| Some((index?, key)))
        .collect())
}

pub(crate) fn build_note(
    plan: &Plan,
    map: &contract::SourceMap,
    app: &Path,
) -> Option<exact_diag::Diagnostic> {
    if plan.router.is_none() || !plan.slots.iter().any(|slot| slot.owner.is_some()) {
        return None;
    }
    let site = visit_writes::first_sensitive_field(plan)?;
    if eligible(plan, false).ok()?.is_empty() {
        return None;
    }
    let id = exact_diag::Id {
        name: "web.kept-values-disabled",
        class: exact_diag::Class::Finding,
        severity: exact_diag::Severity::Warning,
        title: "Kept values are off",
    };
    let mut message = String::from(
        "Kept values are off for this publication because it contains a sensitive field (LLP 1172.007.000 D1).",
    );
    if crate::route_scroll::path_rules(plan).is_some() {
        message.push_str(" A focus or scroll path is kept only for the document's life when an enclosing repetition belongs to neither the router's stack nor its tabs.");
    }
    let mut note = exact_diag::Diagnostic::new(id, message);
    note.range = crate::provenance::range(map, site, app).ok();
    note.doc = "llp/1172.007.000-the-web-route-session.spec.md#9-decisions".into();
    Some(note)
}

fn restore_bounds(plan: &Plan, slots: &[OwnSlot<'_>]) -> String {
    let reached = crate::resource::slots(plan);
    slots
        .iter()
        .enumerate()
        .filter_map(|(position, slot)| {
            let ty = plan.slot(SlotsId(reached[slot.0])).ty;
            if !crate::list_maximum::contains(plan, ty) {
                return None;
            }
            let value = format!("row[{position}]");
            let check = crate::list_maximum::admit(plan, ty, value.clone(), "kept value");
            Some(format!(
                "if({position} in row)try{{{check};}}catch{{delete {value};}}"
            ))
        })
        .collect()
}

pub(super) fn session(
    plan: &Plan,
    source: &str,
    mut key: serde_json::Value,
    dev: bool,
) -> Result<String, String> {
    let slots = eligible(plan, true)?;
    let own = !slots.is_empty();
    if own {
        key.as_array_mut()
            .expect("route scope key")
            .push(json!(slots.iter().map(|(_, key)| key).collect::<Vec<_>>()));
    }
    let fingerprint = format!("{:x}", Sha256::digest(key.to_string()));
    let source = super::select_template(source, "kept-prune", dev && own);
    let source = super::select_template(&source, "owner-kept", own);
    let app_key = crate::route_window::app_id_hash(plan, plan.facts.app_id.as_deref());
    let source = source.replace("/*app.key*/", &app_key);
    Ok(format!(
        "const scopeKey=\"{}\";{}",
        &fingerprint[..16],
        super::select_template(&source, "kept-work", dev && own)
    ))
}

#[derive(Default)]
pub(crate) struct InstanceSlots<'p> {
    kept: Vec<OwnSlot<'p>>,
    pub(crate) ordinary: bool,
}

impl<'p> InstanceSlots<'p> {
    pub(crate) fn select(plan: &'p Plan, dev: bool, instances: bool) -> Result<Self, String> {
        if !instances || plan.facts.cold_region.is_some() {
            return Ok(Self::default());
        }
        let kept = if dev || super::enabled(plan) {
            eligible(plan, true)?
        } else {
            Vec::new()
        };
        let owned = crate::resource::slots(plan)
            .iter()
            .filter(|&&id| plan.slots[id as usize].owner.is_some())
            .count();
        let ordinary = owned != kept.len();
        Ok(Self { kept, ordinary })
    }

    pub(crate) fn keeps(&self) -> bool {
        !self.kept.is_empty()
    }
}

pub(super) fn instances(
    plan: &Plan,
    dev: bool,
    delayed: bool,
    startup: bool,
    slots: &InstanceSlots<'_>,
) -> String {
    let positions = slots
        .kept
        .iter()
        .enumerate()
        .map(|(position, slot)| (slot.0, position))
        .collect::<BTreeMap<_, _>>();
    let source = super::select_template(
        include_str!("route-instances.js"),
        "mixed-kept",
        slots.ordinary,
    );
    let source = super::select_template(&source, "owner-kept", slots.keeps());
    if !slots.keeps() {
        return source;
    }
    let runtime = super::select_template(include_str!("route-kept.js"), "kept-work", dev);
    let runtime = super::select_template(&runtime, "startup", startup);
    let runtime = super::select_template(&runtime, "kept-initializer", delayed);
    let runtime = super::select_template(&runtime, "kept-bindings", plan.facts.binding_graph.get());
    let bounds = restore_bounds(plan, &slots.kept);
    let runtime = super::select_template(&runtime, "kept-bounds", !bounds.is_empty());
    let bounds = if bounds.is_empty() {
        String::new()
    } else {
        format!("function keptBounds(row){{{bounds}return row;}}")
    };
    format!(
        "{}const routeOwn={},keptWidth={};{bounds}{}",
        source.lines().map(str::trim).collect::<String>(),
        serde_json::json!(positions),
        slots.kept.len(),
        runtime.lines().map(str::trim).collect::<String>()
    )
}

pub(super) fn wire(tail: String, commit: &str, own: bool) -> Result<String, String> {
    let (save, undo, finish) = if own {
        (
            "kept:keptBegin(),",
            "keptFinish(saved.kept,true);",
            "keptFinish();",
        )
    } else {
        ("", "", "")
    };
    super::checked_route_hooks(
        tail,
        &[
            (
                "waiting:[...m.waiting]})),sequence};",
                &format!(
                    "waiting:[...m.waiting]}})),sequence,{save}instances:structuredClone(routeLocals)}};"
                ),
            ),
            (
                "sequence=saved.sequence;",
                &format!("sequence=saved.sequence;routeLocals=saved.instances;{undo}"),
            ),
            (
                commit,
                &format!(
                    "{commit}{finish}for(const key of routeLocals.keys())if(!routeSeen.has(key))routeLocals.delete(key);"
                ),
            ),
        ],
    )
}
