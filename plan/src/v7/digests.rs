//! Off-wire full SHA-256 digests and Mode-1 display-string relocation for Format-7
//! plans and PIC `ComponentDef`s (`LLP 1228.002` D2.3 / D3.1, `LLP 1229.003` D2.4).
//!
//! Never emitted on the release `Plan` wire and never compiled under
//! `cfg(exact_core_no_std)` (`0` `sha2` symbols in `apps/hello`).
//!
//! 1. [`artifact_sha256`]: Local def rows + local bytecode + local `view` +
//!    imported **interface** digests (for `Def` imports: [`interface_sha256`],
//!    NOT child private bodies!). Editing a leaf def's private body changes ONLY
//!    that leaf's `artifact_sha256` with zero ancestor cascade.
//! 2. [`mode1_sha256`]: Fail-closed Mode-1 exact-body admission over every
//!    executable table, `(table, row, field, body_kind)` reference site, and
//!    display-sink-whitelisted normalized bytecode (`DisplayRelocatedBody`, shared
//!    with `engine/core-link` so pure display-copy edits — including splits and
//!    merges — preserve both admission and dispatch identity).
//! 3. [`closure_sha256`]: Transitive reachable private-def closure for SDUI
//!    `EnvelopeManifest` and OTA release bundles using traversal-relative ordinals.

use crate::pic::{build_imports_index, DefImportsTable, DefSlices};
use crate::{BodyKind, ImportKind, Plan, PlanError, TypesId};
use alloc::collections::{BTreeMap, BTreeSet};
use alloc::{vec, vec::Vec};
use sha2::{Digest, Sha256};

const DOMAIN_INTERFACE: &[u8] = b"EXACT.PIC.INTERFACE.SHA256.V2\0";
const DOMAIN_ARTIFACT: &[u8] = b"EXACT.PIC.ARTIFACT.SHA256.V2\0";
const DOMAIN_MODE1: &[u8] = b"EXACT.PIC.MODE1.SHA256.V2\0";
const DOMAIN_CLOSURE: &[u8] = b"EXACT.PIC.CLOSURE.SHA256.V2\0";

#[path = "display_sinks.rs"]
mod display_sinks;
pub use display_sinks::{
    analyze_display_sinks, display_only_str_pcs_for_site, normalize_site_for_mode1,
    DisplayRelocatedBody, DisplaySinkAnalysis,
};

fn put_u8(h: &mut Sha256, v: u8) {
    h.update([v]);
}
fn put_u16(h: &mut Sha256, v: u16) {
    h.update(v.to_le_bytes());
}
fn put_u32(h: &mut Sha256, v: u32) {
    h.update(v.to_le_bytes());
}
fn put_u64(h: &mut Sha256, v: u64) {
    h.update(v.to_le_bytes());
}
fn put_bytes(h: &mut Sha256, b: &[u8]) {
    put_u32(h, b.len() as u32);
    h.update(b);
}
fn put_str(h: &mut Sha256, s: &str) {
    put_bytes(h, s.as_bytes());
}

fn bad_def(def_id: u32) -> PlanError {
    PlanError::BadReference {
        table: "pic_defs",
        row: def_id,
        field: "def_id",
    }
}

fn load_imports(plan: &Plan) -> Result<Vec<DefImportsTable>, PlanError> {
    if plan.pic_defs.is_empty() {
        Ok(vec![DefImportsTable::default()])
    } else {
        build_imports_index(plan)
    }
}

fn resolve_str_idx(
    plan: &Plan,
    def_id: u32,
    imp: &DefImportsTable,
    idx: u32,
    table: &'static str,
    row: u32,
    field: &'static str,
) -> Result<u32, PlanError> {
    let global = if def_id == 0 {
        idx
    } else {
        imp.resolve(plan, ImportKind::Str, idx)
            .ok_or(PlanError::BadReference { table, row, field })?
    };
    if (global as usize) >= plan.strings.len() {
        return Err(PlanError::BadReference { table, row, field });
    }
    Ok(global)
}

fn resolve_str<'a>(
    plan: &'a Plan,
    def_id: u32,
    imp: &DefImportsTable,
    idx: u32,
    table: &'static str,
    row: u32,
    field: &'static str,
) -> Result<&'a str, PlanError> {
    let g = resolve_str_idx(plan, def_id, imp, idx, table, row, field)?;
    plan.strings
        .get(g as usize)
        .ok_or(PlanError::BadReference { table, row, field })
}

fn resolve_type(
    plan: &Plan,
    def_id: u32,
    imp: &DefImportsTable,
    idx: u32,
    table: &'static str,
    row: u32,
    field: &'static str,
) -> Result<TypesId, PlanError> {
    let global = if def_id == 0 {
        idx
    } else {
        imp.resolve(plan, ImportKind::Type, idx)
            .ok_or(PlanError::BadReference { table, row, field })?
    };
    if (global as usize) >= plan.types.len() {
        return Err(PlanError::BadReference { table, row, field });
    }
    Ok(TypesId(global))
}

fn hash_type_structural(
    h: &mut Sha256,
    plan: &Plan,
    ty: TypesId,
    active: &mut BTreeSet<u32>,
) -> Result<(), PlanError> {
    if !active.insert(ty.0) {
        return Err(PlanError::TypeCycle { ty: ty.0 });
    }
    let Some(t) = plan.types.get(ty.0 as usize) else {
        active.remove(&ty.0);
        return Err(PlanError::BadReference {
            table: "types",
            row: ty.0,
            field: "ty",
        });
    };
    put_u8(h, t.kind as u8);
    let name = plan
        .strings
        .get(t.name.0 as usize)
        .ok_or(PlanError::BadReference {
            table: "types",
            row: ty.0,
            field: "name",
        })?;
    put_str(h, name);
    match t.elem {
        Some(elem) => {
            put_u8(h, 1);
            hash_type_structural(h, plan, elem, active)?;
        }
        None => put_u8(h, 0),
    }
    put_u32(h, t.fields.len);
    for fid in t.fields.iter() {
        let f = plan
            .fields
            .get(fid.0 as usize)
            .ok_or(PlanError::BadReference {
                table: "fields",
                row: fid.0,
                field: "fields",
            })?;
        let fname = plan
            .strings
            .get(f.name.0 as usize)
            .ok_or(PlanError::BadReference {
                table: "fields",
                row: fid.0,
                field: "name",
            })?;
        put_str(h, fname);
        hash_type_structural(h, plan, f.ty, active)?;
    }
    active.remove(&ty.0);
    Ok(())
}

/// Hash ONLY the public interface signature of `def_id` (props, contexts read,
/// events, typed slot outlets + `outlet_multi_mount`, exported flag — NEVER its
/// private implementation body).
pub fn interface_sha256(plan: &Plan, def_id: u32) -> Result<[u8; 32], PlanError> {
    let imports = load_imports(plan)?;
    let imp = imports
        .get(def_id as usize)
        .ok_or_else(|| bad_def(def_id))?;
    interface_sha256_with(plan, def_id, imp)
}

fn interface_sha256_with(
    plan: &Plan,
    def_id: u32,
    imp: &DefImportsTable,
) -> Result<[u8; 32], PlanError> {
    let mut h = Sha256::new();
    h.update(DOMAIN_INTERFACE);
    let s = DefSlices::of(plan, def_id).ok_or_else(|| bad_def(def_id))?;
    let mut active = BTreeSet::new();
    if let Some(d) = plan.pic_defs.get(def_id as usize) {
        put_u8(&mut h, u8::from(d.exported));
        put_u32(&mut h, d.props_end);
        put_u32(&mut h, d.contexts_end.saturating_sub(d.props_end));
        put_u32(&mut h, d.events_end);
        // Hash prop names & structural types.
        for (i, row) in plan.derives[s.derives.0..s.derives.0 + d.props_end as usize]
            .iter()
            .enumerate()
        {
            let abs = (s.derives.0 + i) as u32;
            put_str(
                &mut h,
                resolve_str(plan, def_id, imp, row.name.0, "derives", abs, "name")?,
            );
            let ty = resolve_type(plan, def_id, imp, row.ty.0, "derives", abs, "ty")?;
            hash_type_structural(&mut h, plan, ty, &mut active)?;
        }
        // Hash context read names & structural types.
        for (i, row) in plan.derives
            [s.derives.0 + d.props_end as usize..s.derives.0 + d.contexts_end as usize]
            .iter()
            .enumerate()
        {
            let abs = (s.derives.0 + d.props_end as usize + i) as u32;
            put_str(
                &mut h,
                resolve_str(plan, def_id, imp, row.name.0, "derives", abs, "name")?,
            );
            let ty = resolve_type(plan, def_id, imp, row.ty.0, "derives", abs, "ty")?;
            hash_type_structural(&mut h, plan, ty, &mut active)?;
        }
        // Hash declared event placeholders (name + param count + param types).
        for (i, row) in plan.actions[s.actions.0..s.actions.0 + d.events_end as usize]
            .iter()
            .enumerate()
        {
            let abs = (s.actions.0 + i) as u32;
            put_str(
                &mut h,
                resolve_str(plan, def_id, imp, row.name.0, "actions", abs, "name")?,
            );
            put_u32(&mut h, row.params.len);
            for pid in row.params.iter() {
                let p_abs = s.params.0 + pid.0 as usize;
                let p = plan.params.get(p_abs).ok_or(PlanError::BadReference {
                    table: "actions",
                    row: abs,
                    field: "params",
                })?;
                let ty = resolve_type(plan, def_id, imp, p.ty.0, "params", p_abs as u32, "ty")?;
                hash_type_structural(&mut h, plan, ty, &mut active)?;
            }
        }
    }
    // Hash declared slot outlets (ordinal + param arity + outlet_multi_mount).
    let outlets = &plan.slot_outlets[DefSlices::range(s.slot_outlets)];
    put_u32(&mut h, outlets.len() as u32);
    for o in outlets {
        put_u16(&mut h, o.outlet_ordinal);
        put_u32(&mut h, o.param_args.len);
        put_u8(&mut h, u8::from(o.outlet_multi_mount));
    }
    Ok(h.finalize().into())
}

fn collect_def_data_slices(plan: &Plan, def_id: u32, s: &DefSlices) -> BTreeMap<u32, Vec<u32>> {
    let mut by_import: BTreeMap<u32, Vec<u32>> = BTreeMap::new();
    if def_id == 0 {
        return by_import;
    }
    for r in &plan.resources[DefSlices::range(s.resources)] {
        for b in [r.initial, r.initial_args, r.placeholder_value] {
            if b.len != 0 {
                by_import.entry(b.offset).or_default().push(b.len);
            }
        }
    }
    for lens in by_import.values_mut() {
        lens.sort_unstable();
        lens.dedup();
    }
    by_import
}

#[allow(clippy::too_many_arguments)]
fn hash_import_semantic(
    h: &mut Sha256,
    plan: &Plan,
    imports: &[DefImportsTable],
    kind: ImportKind,
    kind_local_idx: u32,
    target: u32,
    data_slices: &BTreeMap<u32, Vec<u32>>,
    include_theme_value: bool,
) -> Result<(), PlanError> {
    put_u8(h, kind as u8);
    let t = target as usize;
    let mut active = BTreeSet::new();
    match kind {
        ImportKind::Str => {
            let s = plan.strings.get(t).ok_or(PlanError::BadReference {
                table: "def_imports",
                row: target,
                field: "target",
            })?;
            put_str(h, s);
        }
        ImportKind::Data => {
            // Hash exact referenced `(offset, len)` slices rather than the tail of `plan.data` (`LLP 1229.003` D2.4).
            if let Some(lens) = data_slices.get(&kind_local_idx) {
                put_u32(h, lens.len() as u32);
                for &len in lens {
                    let end = t
                        .checked_add(len as usize)
                        .filter(|&e| e <= plan.data.len())
                        .ok_or(PlanError::BadReference {
                            table: "def_imports",
                            row: target,
                            field: "target",
                        })?;
                    put_bytes(h, &plan.data[t..end]);
                }
            } else {
                if t >= plan.data.len() {
                    return Err(PlanError::BadReference {
                        table: "def_imports",
                        row: target,
                        field: "target",
                    });
                }
                put_u32(h, 0);
            }
        }
        ImportKind::Type => hash_type_structural(h, plan, TypesId(target), &mut active)?,
        // Crucial D3.1 property: hash ONLY the child's interface digest, NEVER its body!
        ImportKind::Def => {
            let child_imp = imports.get(t).ok_or_else(|| bad_def(target))?;
            let iface = interface_sha256_with(plan, target, child_imp)?;
            h.update(iface);
        }
        ImportKind::Collection => {
            let c = plan.collections.get(t).ok_or(PlanError::BadReference {
                table: "def_imports",
                row: target,
                field: "target",
            })?;
            put_str(h, plan.str(c.name));
            put_u8(h, c.authority as u8);
            put_u64(h, c.schema_digest);
            put_u8(h, c.account_policy as u8);
            hash_type_structural(h, plan, c.row_type, &mut active)?;
        }
        ImportKind::Source => {
            let src = plan.sources.get(t).ok_or(PlanError::BadReference {
                table: "def_imports",
                row: target,
                field: "target",
            })?;
            put_str(h, plan.str(src.name));
            hash_type_structural(h, plan, src.ty, &mut active)?;
        }
        ImportKind::Fetch => {
            let f = plan.fetches.get(t).ok_or(PlanError::BadReference {
                table: "def_imports",
                row: target,
                field: "target",
            })?;
            put_str(h, plan.str(f.method));
            put_str(h, plan.str(f.url));
            put_str(h, plan.str(f.origin));
        }
        ImportKind::Route => {
            let r = plan.routes.get(t).ok_or(PlanError::BadReference {
                table: "def_imports",
                row: target,
                field: "target",
            })?;
            put_str(h, plan.str(r.name));
            put_str(h, plan.str(r.pattern));
        }
        ImportKind::Context => put_u32(h, target),
        ImportKind::Stack => {
            let st = plan.stacks.get(t).ok_or(PlanError::BadReference {
                table: "def_imports",
                row: target,
                field: "target",
            })?;
            put_u32(h, st.members.len);
            for mid in st.members.iter() {
                let m = plan
                    .stack_members
                    .get(mid.0 as usize)
                    .ok_or(PlanError::BadReference {
                        table: "stack_members",
                        row: mid.0,
                        field: "members",
                    })?;
                put_u8(h, m.kind as u8);
                if let Some(fam) = m.family.and_then(|id| plan.families.get(id.0 as usize)) {
                    put_str(h, plan.str(fam.name));
                }
            }
        }
        ImportKind::ThemeToken => {
            let th = plan.theme.get(t).ok_or(PlanError::BadReference {
                table: "def_imports",
                row: target,
                field: "target",
            })?;
            put_str(h, plan.str(th.name));
            put_u8(h, th.kind);
            if include_theme_value {
                put_str(h, plan.str(th.value));
            }
        }
        ImportKind::Icon => {
            let ic = plan.icons.get(t).ok_or(PlanError::BadReference {
                table: "def_imports",
                row: target,
                field: "target",
            })?;
            put_str(h, plan.str(ic.name));
            put_str(h, plan.str(ic.sf));
        }
        ImportKind::Keyframes => {
            let kf = plan.keyframes.get(t).ok_or(PlanError::BadReference {
                table: "def_imports",
                row: target,
                field: "target",
            })?;
            put_str(h, plan.str(kf.name));
            put_str(h, plan.str(kf.css));
        }
        ImportKind::SessionSlot => {
            let root_slots_end = plan
                .pic_defs
                .first()
                .map_or(plan.slots.len(), |d| d.slots_end as usize);
            if t >= root_slots_end {
                return Err(PlanError::BadReference {
                    table: "def_imports",
                    row: target,
                    field: "target",
                });
            }
            let slot = &plan.slots[t];
            put_str(h, plan.str(slot.name));
            hash_type_structural(h, plan, slot.ty, &mut active)?;
        }
    }
    Ok(())
}

/// Digest 1: Local def artifact digest (`LLP 1228.002` D3.1, `LLP 1229.003` D1.3/D2.4).
///
/// Hashes `def_id`'s generated def-sliced payload (`P15`), local `code`, local `view`,
/// and the resolved semantic content / child **interface** hash of every `def_imports`
/// entry. Private edits to a child def NEVER change a parent's `artifact_sha256`!
pub fn artifact_sha256(plan: &Plan, def_id: u32) -> Result<[u8; 32], PlanError> {
    let mut h = Sha256::new();
    h.update(DOMAIN_ARTIFACT);
    let s = DefSlices::of(plan, def_id).ok_or_else(|| bad_def(def_id))?;
    let imports = load_imports(plan)?;
    plan.hash_local_def_payload_bytes(def_id, &s, &mut |b| h.update(b));
    let data_slices = collect_def_data_slices(plan, def_id, &s);
    if let Some(def) = plan.pic_defs.get(def_id as usize) {
        let start = def.imports.start as usize;
        let end = start + def.imports.len as usize;
        if end > plan.def_imports.len() {
            return Err(PlanError::BadReference {
                table: "pic_defs",
                row: def_id,
                field: "imports",
            });
        }
        put_u32(&mut h, def.imports.len);
        let mut kind_counts = [0u32; crate::pic::IMPORT_KIND_COUNT];
        for row in &plan.def_imports[start..end] {
            let k_idx = kind_counts[row.kind as usize];
            kind_counts[row.kind as usize] += 1;
            hash_import_semantic(
                &mut h,
                plan,
                &imports,
                row.kind,
                k_idx,
                row.target,
                &data_slices,
                true,
            )?;
        }
    }
    Ok(h.finalize().into())
}

/// Digest 2: Fail-closed Mode-1 exact-body admission digest (`LLP 1229.003` D2.4).
///
/// Hashes:
/// 1. `def_id`'s public interface and every executable table row in `def_id`
///    (`slots`, `derives`, `resources`, `mutations`, `mutation_refreshes`, `actions`,
///    `params`, `writes`, `timers`, `regions`, `arms`, `nodes`, `view`, `bindings`,
///    `looks`, `handlers`, `component_uses`, `collection_set_fields`, `collection_writes`,
///    `slot_outlets`, `slot_fills`, `chrome_fills`, `event_param_maps`,
///    `component_event_bindings`, `context_providers`) — independent of raw `Code` offsets
///    and ephemeral display string pool indices;
/// 2. Every `(table, row, field, body_kind, param_arity, result_arity, owner_slot, writes)`
///    `CodeSite` via generated `each_code_site_in_def`, paired with its
///    [`DisplayRelocatedBody::normalized_bytes`] (display-sink whitelisted!);
/// 3. Resolved authority imports (`Collection`, `Source`, `Fetch`, `Route`, `SessionSlot`)
///    and name-sorted `ThemeToken` names (ignoring color values so paint-only edits pass).
pub fn mode1_sha256(plan: &Plan, def_id: u32) -> Result<[u8; 32], PlanError> {
    let mut h = Sha256::new();
    h.update(DOMAIN_MODE1);
    let s = DefSlices::of(plan, def_id).ok_or_else(|| bad_def(def_id))?;
    let imports = load_imports(plan)?;
    let imp = imports
        .get(def_id as usize)
        .ok_or_else(|| bad_def(def_id))?;
    let analysis = analyze_display_sinks(plan)?;
    let mut active = BTreeSet::new();

    // 1. Public interface ABI.
    h.update(interface_sha256_with(plan, def_id, imp)?);

    // 2. Structural & executable tables in `def_id` (all behavioral fields; Code bodies hashed below).
    put_u32(&mut h, DefSlices::len(s.slots) as u32);
    for (li, r) in plan.slots[DefSlices::range(s.slots)].iter().enumerate() {
        let abs = (s.slots.0 + li) as u32;
        let ty = resolve_type(plan, def_id, imp, r.ty.0, "slots", abs, "ty")?;
        hash_type_structural(&mut h, plan, ty, &mut active)?;
        put_u32(&mut h, r.owner.map_or(u32::MAX, |a| a.0));
        put_u8(&mut h, u8::from(r.late));
        put_u8(&mut h, u8::from(r.persist));
    }
    put_u32(&mut h, DefSlices::len(s.derives) as u32);
    for (li, r) in plan.derives[DefSlices::range(s.derives)].iter().enumerate() {
        let abs = (s.derives.0 + li) as u32;
        let ty = resolve_type(plan, def_id, imp, r.ty.0, "derives", abs, "ty")?;
        hash_type_structural(&mut h, plan, ty, &mut active)?;
        put_u32(&mut h, r.owner.map_or(u32::MAX, |a| a.0));
        put_u8(&mut h, u8::from(r.unsettled));
        put_u8(&mut h, r.kind as u8);
    }
    put_u32(&mut h, DefSlices::len(s.resources) as u32);
    for (li, r) in plan.resources[DefSlices::range(s.resources)]
        .iter()
        .enumerate()
    {
        let abs = (s.resources.0 + li) as u32;
        put_str(
            &mut h,
            resolve_str(plan, def_id, imp, r.source.0, "resources", abs, "source")?,
        );
        put_u32(&mut h, r.args.start);
        put_u32(&mut h, r.args.len);
        put_u16(&mut h, r.context);
        let ty = resolve_type(plan, def_id, imp, r.ty.0, "resources", abs, "ty")?;
        hash_type_structural(&mut h, plan, ty, &mut active)?;
        put_u8(&mut h, u8::from(r.reader));
        put_u32(&mut h, r.placeholder.map_or(u32::MAX, |p| p.0));
        put_u32(&mut h, r.each.start);
        put_u32(&mut h, r.each.len);
        put_u8(&mut h, u8::from(r.transient));
        put_u8(&mut h, u8::from(r.keep));
        put_u32(&mut h, r.gate.start);
        put_u32(&mut h, r.gate.len);
    }
    put_u32(&mut h, DefSlices::len(s.mutations) as u32);
    for (li, r) in plan.mutations[DefSlices::range(s.mutations)]
        .iter()
        .enumerate()
    {
        let abs = (s.mutations.0 + li) as u32;
        put_u32(&mut h, r.slot.0);
        let ty = resolve_type(plan, def_id, imp, r.ty.0, "mutations", abs, "ty")?;
        hash_type_structural(&mut h, plan, ty, &mut active)?;
        put_u32(&mut h, r.refreshes.start);
        put_u32(&mut h, r.refreshes.len);
        put_u32(&mut h, r.then.map_or(u32::MAX, |a| a.0));
        put_u8(&mut h, r.mode as u8);
    }
    put_u32(&mut h, DefSlices::len(s.mutation_refreshes) as u32);
    for r in &plan.mutation_refreshes[DefSlices::range(s.mutation_refreshes)] {
        put_u32(&mut h, r.resource.0);
    }
    put_u32(&mut h, DefSlices::len(s.actions) as u32);
    for r in &plan.actions[DefSlices::range(s.actions)] {
        put_u32(&mut h, r.params.start);
        put_u32(&mut h, r.params.len);
        put_u32(&mut h, r.writes.start);
        put_u32(&mut h, r.writes.len);
    }
    put_u32(&mut h, DefSlices::len(s.params) as u32);
    for (li, r) in plan.params[DefSlices::range(s.params)].iter().enumerate() {
        let abs = (s.params.0 + li) as u32;
        let ty = resolve_type(plan, def_id, imp, r.ty.0, "params", abs, "ty")?;
        hash_type_structural(&mut h, plan, ty, &mut active)?;
    }
    put_u32(&mut h, DefSlices::len(s.writes) as u32);
    for r in &plan.writes[DefSlices::range(s.writes)] {
        put_u32(&mut h, r.slot.0);
    }
    put_u32(&mut h, DefSlices::len(s.timers) as u32);
    for r in &plan.timers[DefSlices::range(s.timers)] {
        put_u8(&mut h, u8::from(r.change));
        put_u8(&mut h, r.wait);
        put_u32(&mut h, r.max_ms);
        put_u32(&mut h, r.tolerance_ms);
        put_u32(&mut h, r.interval_ms);
        put_u32(&mut h, r.action.0);
        put_u8(&mut h, u8::from(r.once));
        put_u8(&mut h, u8::from(r.frame));
        put_u8(&mut h, u8::from(r.gated));
        put_u8(&mut h, u8::from(r.keyed));
    }
    put_u32(&mut h, DefSlices::len(s.regions) as u32);
    for r in &plan.regions[DefSlices::range(s.regions)] {
        put_u8(&mut h, r.kind as u8);
    }
    put_u32(&mut h, DefSlices::len(s.arms) as u32);
    for r in &plan.arms[DefSlices::range(s.arms)] {
        put_u32(&mut h, r.region.0);
    }
    put_u32(&mut h, DefSlices::len(s.nodes) as u32);
    for i in DefSlices::range(s.nodes) {
        let r = plan.nodes.get(i).expect("in bounds");
        put_u8(&mut h, r.node_type);
        put_u32(&mut h, r.bindings.start);
        put_u32(&mut h, r.bindings.len);
        put_u32(&mut h, r.handlers.start);
        put_u32(&mut h, r.handlers.len);
        put_u32(&mut h, r.surface.map_or(u32::MAX, |sv| sv.0));
    }
    put_u32(&mut h, DefSlices::len(s.view) as u32);
    for i in DefSlices::range(s.view) {
        let v = plan.view.get(i).expect("in bounds");
        put_u8(&mut h, v.kind as u8);
        put_u32(&mut h, v.payload);
        put_u32(&mut h, v.subtree_end);
    }
    put_u32(&mut h, DefSlices::len(s.bindings) as u32);
    for i in DefSlices::range(s.bindings) {
        let r = plan.bindings.get(i).expect("in bounds");
        put_u8(&mut h, r.kind as u8);
        put_u16(&mut h, r.id);
        put_u8(&mut h, u8::from(r.written));
    }
    put_u32(&mut h, DefSlices::len(s.looks) as u32);
    for r in &plan.looks[DefSlices::range(s.looks)] {
        put_u32(&mut h, r.node.0);
        put_u8(&mut h, r.state);
        put_u32(&mut h, r.bindings.start);
        put_u32(&mut h, r.bindings.len);
    }
    put_u32(&mut h, DefSlices::len(s.handlers) as u32);
    for r in &plan.handlers[DefSlices::range(s.handlers)] {
        put_u8(&mut h, r.event as u8);
        put_u32(&mut h, r.action.0);
        put_u32(&mut h, r.args.start);
        put_u32(&mut h, r.args.len);
    }
    put_u32(&mut h, DefSlices::len(s.component_uses) as u32);
    for (li, r) in plan.component_uses[DefSlices::range(s.component_uses)]
        .iter()
        .enumerate()
    {
        let abs = (s.component_uses.0 + li) as u32;
        put_u32(&mut h, r.anchor_id);
        put_u32(&mut h, r.capture_layout.start);
        put_u32(&mut h, r.capture_layout.len);
        put_u32(&mut h, r.args.start);
        put_u32(&mut h, r.args.len);
        put_u32(&mut h, r.event_bindings.start);
        put_u32(&mut h, r.event_bindings.len);
        put_u32(&mut h, r.slot_fills.start);
        put_u32(&mut h, r.slot_fills.len);
        let callee = if def_id == 0 {
            r.def.0
        } else {
            imp.resolve(plan, ImportKind::Def, r.def.0)
                .ok_or(PlanError::BadReference {
                    table: "component_uses",
                    row: abs,
                    field: "def",
                })?
        };
        let cimp = imports
            .get(callee as usize)
            .ok_or_else(|| bad_def(callee))?;
        h.update(interface_sha256_with(plan, callee, cimp)?);
    }
    put_u32(&mut h, DefSlices::len(s.collection_set_fields) as u32);
    for r in &plan.collection_set_fields[DefSlices::range(s.collection_set_fields)] {
        put_u16(&mut h, r.field_ordinal);
    }
    put_u32(&mut h, DefSlices::len(s.collection_writes) as u32);
    for (li, cw) in plan.collection_writes[DefSlices::range(s.collection_writes)]
        .iter()
        .enumerate()
    {
        let abs = (s.collection_writes.0 + li) as u32;
        let col_global = if def_id == 0 {
            cw.collection.0
        } else {
            imp.resolve(plan, ImportKind::Collection, cw.collection.0)
                .ok_or(PlanError::BadReference {
                    table: "collection_writes",
                    row: abs,
                    field: "collection",
                })?
        };
        let c = plan
            .collections
            .get(col_global as usize)
            .ok_or(PlanError::BadReference {
                table: "collection_writes",
                row: abs,
                field: "collection",
            })?;
        put_str(&mut h, plan.str(c.name));
        put_u8(&mut h, c.authority as u8);
        put_u64(&mut h, c.schema_digest);
        put_u8(&mut h, c.account_policy as u8);
        put_u16(&mut h, cw.site_group);
        put_u8(&mut h, cw.verb as u8);
        let arg_ty = resolve_type(
            plan,
            def_id,
            imp,
            cw.arg_type.0,
            "collection_writes",
            abs,
            "arg_type",
        )?;
        hash_type_structural(&mut h, plan, arg_ty, &mut active)?;
        put_u32(&mut h, cw.set_fields.start);
        put_u32(&mut h, cw.set_fields.len);
    }
    put_u32(&mut h, DefSlices::len(s.slot_outlets) as u32);
    for r in &plan.slot_outlets[DefSlices::range(s.slot_outlets)] {
        put_u16(&mut h, r.outlet_ordinal);
        put_u32(&mut h, r.param_args.start);
        put_u32(&mut h, r.param_args.len);
        put_u8(&mut h, u8::from(r.outlet_multi_mount));
    }
    put_u32(&mut h, DefSlices::len(s.slot_fills) as u32);
    for r in &plan.slot_fills[DefSlices::range(s.slot_fills)] {
        put_u16(&mut h, r.callee_outlet_ordinal);
        put_u32(&mut h, r.param_binders.start);
        put_u32(&mut h, r.param_binders.len);
    }
    put_u32(&mut h, DefSlices::len(s.chrome_fills) as u32);
    for r in &plan.chrome_fills[DefSlices::range(s.chrome_fills)] {
        put_u16(&mut h, r.chrome_outlet_id);
    }
    put_u32(&mut h, DefSlices::len(s.event_param_maps) as u32);
    for r in &plan.event_param_maps[DefSlices::range(s.event_param_maps)] {
        put_u16(&mut h, r.source_idx);
    }
    put_u32(&mut h, DefSlices::len(s.component_event_bindings) as u32);
    for r in &plan.component_event_bindings[DefSlices::range(s.component_event_bindings)] {
        put_u8(&mut h, r.kind as u8);
        put_u32(&mut h, r.target_id);
        put_u32(&mut h, r.bound_args.start);
        put_u32(&mut h, r.bound_args.len);
        put_u32(&mut h, r.param_map.start);
        put_u32(&mut h, r.param_map.len);
        put_u8(&mut h, u8::from(r.has_guard));
    }
    put_u32(&mut h, DefSlices::len(s.context_providers) as u32);
    for r in &plan.context_providers[DefSlices::range(s.context_providers)] {
        put_u32(&mut h, r.region.0);
        put_u16(&mut h, r.context_id);
        put_u32(&mut h, r.value_derive.0);
    }

    // 3. Every `CodeSite` in `def_id` with full def-relative reference-site context and display-relocated bytecode!
    let local_row_of = |table: &str, abs_row: u32| -> u32 {
        let base = match table {
            "slots" => s.slots.0,
            "derives" => s.derives.0,
            "args" => s.args.0,
            "actions" => s.actions.0,
            "timers" => s.timers.0,
            "regions" => s.regions.0,
            "bindings" => s.bindings.0,
            "component_event_bindings" => s.component_event_bindings.0,
            _ => 0,
        };
        abs_row.saturating_sub(base as u32)
    };
    let mut site_err: Option<PlanError> = None;
    let mut site_count = 0u32;
    plan.each_code_site_in_def(def_id, &s, &mut |site| {
        if site_err.is_some() {
            return;
        }
        site_count += 1;
        put_str(&mut h, site.table);
        put_u32(&mut h, local_row_of(site.table, site.row));
        put_str(&mut h, site.field);
        put_u8(
            &mut h,
            match site.kind {
                BodyKind::Expr => 0,
                BodyKind::Turn => 1,
                BodyKind::Optimistic => 2,
                BodyKind::Init => 3,
            },
        );
        put_u32(&mut h, site.param_arity);
        put_u8(&mut h, site.result_arity as u8);
        put_u32(&mut h, site.owner_slot.unwrap_or(u32::MAX));
        put_u32(&mut h, site.writes.map_or(u32::MAX, |w| w.start));
        put_u32(&mut h, site.writes.map_or(0, |w| w.len));
        match normalize_site_for_mode1(plan, def_id, &s, imp, site, &analysis) {
            Ok(reloc) => put_bytes(&mut h, &reloc.normalized_bytes),
            Err(e) => site_err = Some(e),
        }
    });
    if let Some(e) = site_err {
        return Err(e);
    }
    put_u32(&mut h, site_count);

    // 4. Resolved authority imports + name-sorted ThemeToken names (excluding color values).
    let data_slices = collect_def_data_slices(plan, def_id, &s);
    if let Some(def) = plan.pic_defs.get(def_id as usize) {
        let start = def.imports.start as usize;
        let end = start + def.imports.len as usize;
        if end > plan.def_imports.len() {
            return Err(PlanError::BadReference {
                table: "pic_defs",
                row: def_id,
                field: "imports",
            });
        }
        let mut kind_counts = [0u32; crate::pic::IMPORT_KIND_COUNT];
        let mut theme_names: Vec<(&str, u8)> = Vec::new();
        for row in &plan.def_imports[start..end] {
            let k_idx = kind_counts[row.kind as usize];
            kind_counts[row.kind as usize] += 1;
            match row.kind {
                ImportKind::Collection
                | ImportKind::Source
                | ImportKind::Fetch
                | ImportKind::Route
                | ImportKind::SessionSlot => {
                    hash_import_semantic(
                        &mut h,
                        plan,
                        &imports,
                        row.kind,
                        k_idx,
                        row.target,
                        &data_slices,
                        false,
                    )?;
                }
                ImportKind::ThemeToken => {
                    let th =
                        plan.theme
                            .get(row.target as usize)
                            .ok_or(PlanError::BadReference {
                                table: "def_imports",
                                row: row.target,
                                field: "target",
                            })?;
                    theme_names.push((plan.str(th.name), th.kind));
                }
                _ => {}
            }
        }
        theme_names.sort_unstable();
        put_u32(&mut h, theme_names.len() as u32);
        for (name, kind) in theme_names {
            put_str(&mut h, name);
            put_u8(&mut h, kind);
        }
    }
    Ok(h.finalize().into())
}

/// Digest 3: Full transitive reachable private-def closure SHA-256 (`LLP 1228.002` D3.1, `LLP 1229.003` D2.4).
///
/// Uses canonical traversal-relative ordinals (`0, 1, 2, ...`, NEVER raw `def_id`s)
/// so global def re-numbering preserves identical closure digests!
pub fn closure_sha256(plan: &Plan, root_def_id: u32) -> Result<[u8; 32], PlanError> {
    if (root_def_id as usize) >= (plan.def_count() as usize) {
        return Err(bad_def(root_def_id));
    }
    let mut h = Sha256::new();
    h.update(DOMAIN_CLOSURE);
    let imports = load_imports(plan)?;
    let mut visited = BTreeSet::new();
    let mut stack = Vec::new();
    let mut traversal_ordinal = 0u32;
    stack.push(root_def_id);

    while let Some(def_id) = stack.pop() {
        if !visited.insert(def_id) {
            continue;
        }
        let s = DefSlices::of(plan, def_id).ok_or_else(|| bad_def(def_id))?;
        let imp = imports
            .get(def_id as usize)
            .ok_or_else(|| bad_def(def_id))?;
        put_u32(&mut h, traversal_ordinal);
        traversal_ordinal += 1;
        plan.hash_local_def_payload_bytes(def_id, &s, &mut |b| h.update(b));
        let data_slices = collect_def_data_slices(plan, def_id, &s);
        if let Some(def) = plan.pic_defs.get(def_id as usize) {
            let start = def.imports.start as usize;
            let end = start + def.imports.len as usize;
            if end > plan.def_imports.len() {
                return Err(PlanError::BadReference {
                    table: "pic_defs",
                    row: def_id,
                    field: "imports",
                });
            }
            put_u32(&mut h, def.imports.len);
            let mut kind_counts = [0u32; crate::pic::IMPORT_KIND_COUNT];
            for row in &plan.def_imports[start..end] {
                let k_idx = kind_counts[row.kind as usize];
                kind_counts[row.kind as usize] += 1;
                hash_import_semantic(
                    &mut h,
                    plan,
                    &imports,
                    row.kind,
                    k_idx,
                    row.target,
                    &data_slices,
                    true,
                )?;
                if row.kind == ImportKind::Def && !visited.contains(&row.target) {
                    stack.push(row.target);
                }
            }
        }
        if def_id == 0 {
            for u in &plan.component_uses[DefSlices::range(s.component_uses)] {
                if !visited.contains(&u.def.0) {
                    stack.push(u.def.0);
                }
            }
        } else {
            for u in &plan.component_uses[DefSlices::range(s.component_uses)] {
                if let Some(target) = imp.resolve(plan, ImportKind::Def, u.def.0) {
                    if !visited.contains(&target) {
                        stack.push(target);
                    }
                }
            }
        }
    }
    Ok(h.finalize().into())
}
