//! Three separated off-wire full SHA-256 digests for Format-7 PIC `ComponentDef`s
//! (`LLP 1228.002` D2.3 / D3.1).
//!
//! Never emitted on the release `Plan` wire and never compiled under
//! `cfg(exact_core_no_std)` (`0` `sha2` symbols in `apps/hello`).
//!
//! 1. [`artifact_sha256`]: Local def rows + local bytecode + local `view` +
//!    imported **interface** digests (for `Def` imports: [`interface_sha256`],
//!    NOT child private bodies!). Editing a leaf def's private body changes ONLY
//!    that leaf's `artifact_sha256` with zero ancestor cascade.
//! 2. [`mode1_sha256`]: Mode-1 exact-body PIC admission over
//!    `(code_bytes, code_owner_abi, resolved_region_wiring, baked_authority_bindings)`.
//!    Changing a baked region or `Send` source changes `mode1_sha256`; updating
//!    a dynamically read display-text `Str` import preserves it.
//! 3. [`closure_sha256`]: Transitive reachable private-def closure for SDUI
//!    `EnvelopeManifest` and OTA release bundles.

use crate::bytes::Reader;
use crate::pic::{build_imports_index, DefImportsTable, DefSlices};
use crate::{Code, ImportKind, Opcode, Operand, Plan, TypesId};
use alloc::collections::BTreeSet;
use alloc::vec::Vec;
use sha2::{Digest, Sha256};

const DOMAIN_INTERFACE: &[u8] = b"EXACT.PIC.INTERFACE.SHA256.V1\0";
const DOMAIN_ARTIFACT: &[u8] = b"EXACT.PIC.ARTIFACT.SHA256.V1\0";
const DOMAIN_MODE1: &[u8] = b"EXACT.PIC.MODE1.SHA256.V1\0";
const DOMAIN_CLOSURE: &[u8] = b"EXACT.PIC.CLOSURE.SHA256.V1\0";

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

fn resolve_str<'a>(plan: &'a Plan, def_id: u32, imp: &DefImportsTable, idx: u32) -> &'a str {
    let global = if def_id == 0 {
        idx
    } else {
        imp.resolve(plan, ImportKind::Str, idx).unwrap_or(0)
    };
    plan.strings.get(global as usize).unwrap_or("")
}

fn resolve_type(plan: &Plan, def_id: u32, imp: &DefImportsTable, idx: u32) -> Option<TypesId> {
    let global = if def_id == 0 {
        idx
    } else {
        imp.resolve(plan, ImportKind::Type, idx)?
    };
    ((global as usize) < plan.types.len()).then_some(TypesId(global))
}

fn hash_type_structural(h: &mut Sha256, plan: &Plan, ty: TypesId) {
    let Some(t) = plan.types.get(ty.0 as usize) else {
        put_u8(h, 0xff);
        return;
    };
    put_u8(h, t.kind as u8);
    put_str(h, plan.strings.get(t.name.0 as usize).unwrap_or(""));
    match t.elem {
        Some(elem) => {
            put_u8(h, 1);
            hash_type_structural(h, plan, elem);
        }
        None => put_u8(h, 0),
    }
    put_u32(h, t.fields.len);
    for fid in t.fields.iter() {
        if let Some(f) = plan.fields.get(fid.0 as usize) {
            put_str(h, plan.strings.get(f.name.0 as usize).unwrap_or(""));
            hash_type_structural(h, plan, f.ty);
        }
    }
}

/// Hash ONLY the public interface signature of `def_id` (props, contexts read,
/// events, slot outlets, exported flag — NEVER its private implementation body).
pub fn interface_sha256(plan: &Plan, def_id: u32) -> [u8; 32] {
    let imports = build_imports_index(plan).unwrap_or_default();
    let imp = imports.get(def_id as usize).cloned().unwrap_or_default();
    interface_sha256_with(plan, def_id, &imp)
}

fn interface_sha256_with(plan: &Plan, def_id: u32, imp: &DefImportsTable) -> [u8; 32] {
    let mut h = Sha256::new();
    h.update(DOMAIN_INTERFACE);
    let Some(s) = DefSlices::of(plan, def_id) else {
        return h.finalize().into();
    };
    if let Some(d) = plan.pic_defs.get(def_id as usize) {
        put_u8(&mut h, u8::from(d.exported));
        put_u32(&mut h, d.props_end);
        put_u32(&mut h, d.contexts_end - d.props_end);
        put_u32(&mut h, d.events_end);
        // Hash prop names & structural types.
        for row in &plan.derives[s.derives.0..s.derives.0 + d.props_end as usize] {
            put_str(&mut h, resolve_str(plan, def_id, imp, row.name.0));
            if let Some(ty) = resolve_type(plan, def_id, imp, row.ty.0) {
                hash_type_structural(&mut h, plan, ty);
            }
        }
        // Hash context reads names & structural types.
        for row in
            &plan.derives[s.derives.0 + d.props_end as usize..s.derives.0 + d.contexts_end as usize]
        {
            put_str(&mut h, resolve_str(plan, def_id, imp, row.name.0));
            if let Some(ty) = resolve_type(plan, def_id, imp, row.ty.0) {
                hash_type_structural(&mut h, plan, ty);
            }
        }
        // Hash declared event placeholders (name + param count + param types).
        for row in &plan.actions[s.actions.0..s.actions.0 + d.events_end as usize] {
            put_str(&mut h, resolve_str(plan, def_id, imp, row.name.0));
            put_u32(&mut h, row.params.len);
            for pid in row.params.iter() {
                if let Some(p) = plan.params.get(s.params.0 + pid.0 as usize) {
                    if let Some(ty) = resolve_type(plan, def_id, imp, p.ty.0) {
                        hash_type_structural(&mut h, plan, ty);
                    }
                }
            }
        }
    }
    // Hash declared slot outlets (ordinal + param arity).
    let outlets = &plan.slot_outlets[DefSlices::range(s.slot_outlets)];
    put_u32(&mut h, outlets.len() as u32);
    for o in outlets {
        put_u16(&mut h, o.outlet_ordinal);
        put_u32(&mut h, o.param_args.len);
    }
    h.finalize().into()
}

fn hash_local_def_payload(h: &mut Sha256, plan: &Plan, def_id: u32, s: &DefSlices) {
    if let Some(d) = plan.pic_defs.get(def_id as usize) {
        put_u8(h, u8::from(d.exported));
        put_u32(h, d.props_end);
        put_u32(h, d.contexts_end);
        put_u32(h, d.slot_params_end);
        put_u32(h, d.ordinary_derives_end);
        put_u32(h, d.events_end);
        put_u32(h, d.a11y_text_derive.map_or(u32::MAX, |v| v.0));
    }
    put_bytes(h, &plan.code[s.code.0..s.code.1]);

    put_u32(h, DefSlices::len(s.slots) as u32);
    for r in &plan.slots[DefSlices::range(s.slots)] {
        put_u32(h, r.name.0);
        put_u32(h, r.ty.0);
        put_u32(h, r.init.offset);
        put_u32(h, r.init.len);
        put_u32(h, r.owner.map_or(u32::MAX, |a| a.0));
        put_u8(h, u8::from(r.late));
        put_u8(h, u8::from(r.persist));
    }
    put_u32(h, DefSlices::len(s.derives) as u32);
    for r in &plan.derives[DefSlices::range(s.derives)] {
        put_u32(h, r.name.0);
        put_u32(h, r.ty.0);
        put_u32(h, r.body.offset);
        put_u32(h, r.body.len);
        put_u32(h, r.owner.map_or(u32::MAX, |a| a.0));
        put_u8(h, u8::from(r.unsettled));
        put_u8(h, r.kind as u8);
    }
    put_u32(h, DefSlices::len(s.resources) as u32);
    for r in &plan.resources[DefSlices::range(s.resources)] {
        put_u32(h, r.name.0);
        put_u32(h, r.source.0);
        put_u32(h, r.args.start);
        put_u32(h, r.args.len);
        put_u16(h, r.context);
        put_u32(h, r.ty.0);
        put_u32(h, r.initial.offset);
        put_u32(h, r.initial.len);
        put_u8(h, u8::from(r.reader));
        put_u32(h, r.placeholder.map_or(u32::MAX, |p| p.0));
        put_u32(h, r.each.start);
        put_u32(h, r.each.len);
        put_u8(h, u8::from(r.transient));
        put_u8(h, u8::from(r.keep));
        put_u32(h, r.gate.start);
        put_u32(h, r.gate.len);
    }
    put_u32(h, DefSlices::len(s.mutations) as u32);
    for r in &plan.mutations[DefSlices::range(s.mutations)] {
        put_u32(h, r.name.0);
        put_u32(h, r.slot.0);
        put_u32(h, r.ty.0);
        put_u32(h, r.refreshes.start);
        put_u32(h, r.refreshes.len);
        put_u32(h, r.then.map_or(u32::MAX, |a| a.0));
        put_u8(h, r.mode as u8);
    }
    put_u32(h, DefSlices::len(s.mutation_refreshes) as u32);
    for r in &plan.mutation_refreshes[DefSlices::range(s.mutation_refreshes)] {
        put_u32(h, r.resource.0);
    }
    put_u32(h, DefSlices::len(s.args) as u32);
    for r in &plan.args[DefSlices::range(s.args)] {
        put_u32(h, r.expr.offset);
        put_u32(h, r.expr.len);
    }
    put_u32(h, DefSlices::len(s.actions) as u32);
    for r in &plan.actions[DefSlices::range(s.actions)] {
        put_u32(h, r.name.0);
        put_u32(h, r.params.start);
        put_u32(h, r.params.len);
        put_u32(h, r.writes.start);
        put_u32(h, r.writes.len);
        put_u32(h, r.body.offset);
        put_u32(h, r.body.len);
    }
    put_u32(h, DefSlices::len(s.params) as u32);
    for r in &plan.params[DefSlices::range(s.params)] {
        put_u32(h, r.name.0);
        put_u32(h, r.ty.0);
    }
    put_u32(h, DefSlices::len(s.writes) as u32);
    for r in &plan.writes[DefSlices::range(s.writes)] {
        put_u32(h, r.slot.0);
    }
    put_u32(h, DefSlices::len(s.timers) as u32);
    for r in &plan.timers[DefSlices::range(s.timers)] {
        put_u8(h, u8::from(r.change));
        put_u8(h, r.wait);
        put_u32(h, r.max_ms);
        put_u32(h, r.tolerance_ms);
        put_u32(h, r.interval_ms);
        put_u32(h, r.action.0);
        put_u8(h, u8::from(r.once));
        put_u8(h, u8::from(r.frame));
        put_u32(h, r.name.0);
        put_u8(h, u8::from(r.gated));
        put_u32(h, r.gate.offset);
        put_u32(h, r.gate.len);
        put_u8(h, u8::from(r.keyed));
        put_u32(h, r.key.offset);
        put_u32(h, r.key.len);
    }
    put_u32(h, DefSlices::len(s.regions) as u32);
    for r in &plan.regions[DefSlices::range(s.regions)] {
        put_u8(h, r.kind as u8);
        put_u32(h, r.subject.offset);
        put_u32(h, r.subject.len);
        put_u32(h, r.key.offset);
        put_u32(h, r.key.len);
    }
    put_u32(h, DefSlices::len(s.arms) as u32);
    for r in &plan.arms[DefSlices::range(s.arms)] {
        put_u32(h, r.region.0);
    }
    put_u32(h, DefSlices::len(s.nodes) as u32);
    for i in DefSlices::range(s.nodes) {
        let r = plan.nodes.get(i).expect("in bounds");
        put_u8(h, r.node_type);
        put_u32(h, r.bindings.start);
        put_u32(h, r.bindings.len);
        put_u32(h, r.handlers.start);
        put_u32(h, r.handlers.len);
        put_u32(h, r.surface.map_or(u32::MAX, |s| s.0));
    }
    put_u32(h, DefSlices::len(s.view) as u32);
    for i in DefSlices::range(s.view) {
        let r = plan.view.get(i).expect("in bounds");
        put_u8(h, r.kind as u8);
        put_u32(h, r.payload);
        put_u32(h, r.subtree_end);
    }
    put_u32(h, DefSlices::len(s.bindings) as u32);
    for i in DefSlices::range(s.bindings) {
        let r = plan.bindings.get(i).expect("in bounds");
        put_u8(h, r.kind as u8);
        put_u16(h, r.id);
        put_u32(h, r.expr.offset);
        put_u32(h, r.expr.len);
        put_u8(h, u8::from(r.written));
    }
    put_u32(h, DefSlices::len(s.looks) as u32);
    for r in &plan.looks[DefSlices::range(s.looks)] {
        put_u32(h, r.node.0);
        put_u8(h, r.state);
        put_u32(h, r.bindings.start);
        put_u32(h, r.bindings.len);
    }
    put_u32(h, DefSlices::len(s.handlers) as u32);
    for r in &plan.handlers[DefSlices::range(s.handlers)] {
        put_u8(h, r.event as u8);
        put_u32(h, r.action.0);
        put_u32(h, r.args.start);
        put_u32(h, r.args.len);
    }
    put_u32(h, DefSlices::len(s.component_uses) as u32);
    for r in &plan.component_uses[DefSlices::range(s.component_uses)] {
        put_u32(h, r.def.0);
        put_u32(h, r.anchor_id);
        put_u32(h, r.capture_layout.start);
        put_u32(h, r.capture_layout.len);
        put_u32(h, r.args.start);
        put_u32(h, r.args.len);
        put_u32(h, r.event_bindings.start);
        put_u32(h, r.event_bindings.len);
        put_u32(h, r.slot_fills.start);
        put_u32(h, r.slot_fills.len);
    }
    put_u32(h, DefSlices::len(s.collection_set_fields) as u32);
    for r in &plan.collection_set_fields[DefSlices::range(s.collection_set_fields)] {
        put_u16(h, r.field_ordinal);
    }
    put_u32(h, DefSlices::len(s.collection_writes) as u32);
    for r in &plan.collection_writes[DefSlices::range(s.collection_writes)] {
        put_u32(h, r.collection.0);
        put_u16(h, r.site_group);
        put_u8(h, r.verb as u8);
        put_u32(h, r.arg_type.0);
        put_u32(h, r.set_fields.start);
        put_u32(h, r.set_fields.len);
    }
    put_u32(h, DefSlices::len(s.slot_outlets) as u32);
    for r in &plan.slot_outlets[DefSlices::range(s.slot_outlets)] {
        put_u16(h, r.outlet_ordinal);
        put_u32(h, r.param_args.start);
        put_u32(h, r.param_args.len);
    }
    put_u32(h, DefSlices::len(s.slot_fills) as u32);
    for r in &plan.slot_fills[DefSlices::range(s.slot_fills)] {
        put_u16(h, r.callee_outlet_ordinal);
        put_u32(h, r.param_binders.start);
        put_u32(h, r.param_binders.len);
    }
    put_u32(h, DefSlices::len(s.chrome_fills) as u32);
    for r in &plan.chrome_fills[DefSlices::range(s.chrome_fills)] {
        put_u16(h, r.chrome_outlet_id);
    }
    put_u32(h, DefSlices::len(s.event_param_maps) as u32);
    for r in &plan.event_param_maps[DefSlices::range(s.event_param_maps)] {
        put_u16(h, r.source_idx);
    }
    put_u32(h, DefSlices::len(s.component_event_bindings) as u32);
    for r in &plan.component_event_bindings[DefSlices::range(s.component_event_bindings)] {
        put_u8(h, r.kind as u8);
        put_u32(h, r.target_id);
        put_u32(h, r.bound_args.start);
        put_u32(h, r.bound_args.len);
        put_u32(h, r.param_map.start);
        put_u32(h, r.param_map.len);
        put_u8(h, u8::from(r.has_guard));
        put_u32(h, r.guard_expr.offset);
        put_u32(h, r.guard_expr.len);
    }
    put_u32(h, DefSlices::len(s.context_providers) as u32);
    for r in &plan.context_providers[DefSlices::range(s.context_providers)] {
        put_u32(h, r.region.0);
        put_u16(h, r.context_id);
        put_u32(h, r.value_derive.0);
    }
}

fn hash_import_semantic(
    h: &mut Sha256,
    plan: &Plan,
    imports: &[DefImportsTable],
    kind: ImportKind,
    target: u32,
) {
    put_u8(h, kind as u8);
    let t = target as usize;
    match kind {
        ImportKind::Str => put_str(h, plan.strings.get(t).unwrap_or("")),
        ImportKind::Data => {
            if t < plan.data.len() {
                put_bytes(h, &plan.data[t..]);
            }
        }
        ImportKind::Type => hash_type_structural(h, plan, TypesId(target)),
        // Crucial D3.1 property: hash ONLY the child's interface digest, NEVER its body!
        ImportKind::Def => {
            let child_imp = imports.get(t).cloned().unwrap_or_default();
            let iface = interface_sha256_with(plan, target, &child_imp);
            h.update(iface);
        }
        ImportKind::Collection => {
            if let Some(c) = plan.collections.get(t) {
                put_str(h, plan.strings.get(c.name.0 as usize).unwrap_or(""));
                put_u8(h, c.authority as u8);
                put_u64(h, c.schema_digest);
                put_u8(h, c.account_policy as u8);
                hash_type_structural(h, plan, c.row_type);
            }
        }
        ImportKind::Source => {
            if let Some(src) = plan.sources.get(t) {
                put_str(h, plan.strings.get(src.name.0 as usize).unwrap_or(""));
                hash_type_structural(h, plan, src.ty);
            }
        }
        ImportKind::Fetch => {
            if let Some(f) = plan.fetches.get(t) {
                put_str(h, plan.strings.get(f.method.0 as usize).unwrap_or(""));
                put_str(h, plan.strings.get(f.url.0 as usize).unwrap_or(""));
                put_str(h, plan.strings.get(f.origin.0 as usize).unwrap_or(""));
            }
        }
        ImportKind::Route => {
            if let Some(r) = plan.routes.get(t) {
                put_str(h, plan.strings.get(r.name.0 as usize).unwrap_or(""));
                put_str(h, plan.strings.get(r.pattern.0 as usize).unwrap_or(""));
            }
        }
        ImportKind::Context => put_u32(h, target),
        ImportKind::Stack => {
            if let Some(st) = plan.stacks.get(t) {
                put_u32(h, st.members.len);
                for mid in st.members.iter() {
                    if let Some(m) = plan.stack_members.get(mid.0 as usize) {
                        put_u8(h, m.kind as u8);
                        if let Some(fam) = m.family.and_then(|id| plan.families.get(id.0 as usize))
                        {
                            put_str(h, plan.strings.get(fam.name.0 as usize).unwrap_or(""));
                        }
                    }
                }
            }
        }
        ImportKind::ThemeToken => {
            if let Some(th) = plan.theme.get(t) {
                put_str(h, plan.strings.get(th.name.0 as usize).unwrap_or(""));
                put_str(h, plan.strings.get(th.value.0 as usize).unwrap_or(""));
                put_u8(h, th.kind);
            }
        }
        ImportKind::Icon => {
            if let Some(ic) = plan.icons.get(t) {
                put_str(h, plan.strings.get(ic.name.0 as usize).unwrap_or(""));
                put_str(h, plan.strings.get(ic.sf.0 as usize).unwrap_or(""));
            }
        }
        ImportKind::Keyframes => {
            if let Some(kf) = plan.keyframes.get(t) {
                put_str(h, plan.strings.get(kf.name.0 as usize).unwrap_or(""));
                put_str(h, plan.strings.get(kf.css.0 as usize).unwrap_or(""));
            }
        }
    }
}

/// Digest 1: Local def artifact digest (`LLP 1228.002` D3.1).
///
/// Hashes `def_id`'s local def-sliced rows, local `code`, local `view`, and
/// the resolved semantic content / child **interface** hash of every `def_imports`
/// entry. Private edits to a child def NEVER change a parent's `artifact_sha256`!
pub fn artifact_sha256(plan: &Plan, def_id: u32) -> [u8; 32] {
    let mut h = Sha256::new();
    h.update(DOMAIN_ARTIFACT);
    let Some(s) = DefSlices::of(plan, def_id) else {
        return h.finalize().into();
    };
    let imports = build_imports_index(plan).unwrap_or_default();
    hash_local_def_payload(&mut h, plan, def_id, &s);
    if let Some(def) = plan.pic_defs.get(def_id as usize) {
        let start = def.imports.start as usize;
        let end = (start + def.imports.len as usize).min(plan.def_imports.len());
        put_u32(&mut h, (end - start) as u32);
        for row in &plan.def_imports[start..end] {
            hash_import_semantic(&mut h, plan, &imports, row.kind, row.target);
        }
    }
    h.finalize().into()
}

fn scan_code_authority_bindings(
    h: &mut Sha256,
    plan: &Plan,
    def_id: u32,
    imp: &DefImportsTable,
    code: Code,
) {
    let bytes = plan.code_in_def(def_id, code);
    let mut r = Reader::new(bytes);
    while !r.is_empty() {
        let Ok(b) = r.u8() else { break };
        let Some(op) = Opcode::from_wire(b) else {
            break;
        };
        let mut args = [0u32; 3];
        for (slot, operand) in op.operands().iter().enumerate() {
            args[slot] = match operand {
                Operand::U8 | Operand::Enum(_) => r.u8().map(u32::from).unwrap_or(0),
                Operand::U16 => r.u16().map(u32::from).unwrap_or(0),
                Operand::U32 | Operand::Str | Operand::Idx(_) => r.u32().unwrap_or(0),
                Operand::F64 => {
                    let _ = r.f64();
                    0
                }
            };
        }
        match op {
            Opcode::Send => {
                put_u8(h, 0xA1);
                put_u32(h, args[0]);
                put_str(h, resolve_str(plan, def_id, imp, args[1]));
                put_u32(h, args[2]);
            }
            Opcode::Command => {
                put_u8(h, 0xA2);
                put_str(h, resolve_str(plan, def_id, imp, args[0]));
                put_u32(h, args[1]);
            }
            Opcode::CollectionWrite => {
                put_u8(h, 0xA3);
                put_u32(h, args[0]);
            }
            _ => {}
        }
    }
}

/// Digest 2: Mode-1 exact-body PIC admission digest (`LLP 1228.002` D2.3).
///
/// Hashes `(code_bytes, code_owner_abi, resolved_region_wiring, baked_authority_bindings)`:
/// - Changing a baked region kind/wiring or a `Send` source / `Command` name /
///   `Resource` source / `Collection` binding changes `mode1_sha256` and FAILS Mode-1 admission;
/// - Updating a dynamically read display-text `Str` import preserves `mode1_sha256`
///   so content-only OTAs pass Mode-1 admission cleanly!
pub fn mode1_sha256(plan: &Plan, def_id: u32) -> [u8; 32] {
    let mut h = Sha256::new();
    h.update(DOMAIN_MODE1);
    let Some(s) = DefSlices::of(plan, def_id) else {
        return h.finalize().into();
    };
    let imports = build_imports_index(plan).unwrap_or_default();
    let imp = imports.get(def_id as usize).cloned().unwrap_or_default();

    // 1. Exact local bytecode bytes.
    put_bytes(&mut h, &plan.code[s.code.0..s.code.1]);

    // 2. code_owner_abi (interface + def-local table dimensions & types).
    h.update(interface_sha256_with(plan, def_id, &imp));
    put_u32(&mut h, DefSlices::len(s.slots) as u32);
    put_u32(&mut h, DefSlices::len(s.derives) as u32);
    put_u32(&mut h, DefSlices::len(s.actions) as u32);
    put_u32(&mut h, DefSlices::len(s.resources) as u32);
    put_u32(&mut h, DefSlices::len(s.mutations) as u32);
    put_u32(&mut h, DefSlices::len(s.collection_writes) as u32);

    // 3. Resolved region wiring (`regions`, `view`, `slot_outlets`, `slot_fills`, `chrome_fills`, `context_providers`).
    put_u32(&mut h, DefSlices::len(s.regions) as u32);
    for r in &plan.regions[DefSlices::range(s.regions)] {
        put_u8(&mut h, r.kind as u8);
        put_u32(&mut h, r.subject.offset);
        put_u32(&mut h, r.subject.len);
        put_u32(&mut h, r.key.offset);
        put_u32(&mut h, r.key.len);
    }
    put_u32(&mut h, DefSlices::len(s.view) as u32);
    for i in DefSlices::range(s.view) {
        let v = plan.view.get(i).expect("in bounds");
        put_u8(&mut h, v.kind as u8);
        put_u32(&mut h, v.payload);
        put_u32(&mut h, v.subtree_end);
    }
    for r in &plan.context_providers[DefSlices::range(s.context_providers)] {
        put_u32(&mut h, r.region.0);
        put_u16(&mut h, r.context_id);
        put_u32(&mut h, r.value_derive.0);
    }
    for r in &plan.component_uses[DefSlices::range(s.component_uses)] {
        put_u32(&mut h, r.anchor_id);
        put_u32(&mut h, r.args.len);
        put_u32(&mut h, r.event_bindings.len);
        put_u32(&mut h, r.slot_fills.len);
        let callee = if def_id == 0 {
            r.def.0
        } else {
            imp.resolve(plan, ImportKind::Def, r.def.0).unwrap_or(0)
        };
        let cimp = imports.get(callee as usize).cloned().unwrap_or_default();
        h.update(interface_sha256_with(plan, callee, &cimp));
    }

    // 4. Baked authority bindings: Send sources, Commands, Resources, Fetches, Collections, Routes.
    // Explicitly DOES NOT hash arbitrary display-text ImportKind::Str imports!
    for act in &plan.actions[DefSlices::range(s.actions)] {
        scan_code_authority_bindings(&mut h, plan, def_id, &imp, act.body);
    }
    for res in &plan.resources[DefSlices::range(s.resources)] {
        put_str(&mut h, resolve_str(plan, def_id, &imp, res.source.0));
        put_u8(&mut h, u8::from(res.reader));
        put_u8(&mut h, u8::from(res.transient));
        put_u8(&mut h, u8::from(res.keep));
    }
    for m in &plan.mutations[DefSlices::range(s.mutations)] {
        put_u32(&mut h, m.slot.0);
        put_u8(&mut h, m.mode as u8);
        put_u32(&mut h, m.refreshes.len);
        for rr in m.refreshes.iter() {
            if let Some(rf) = plan
                .mutation_refreshes
                .get(s.mutation_refreshes.0 + rr.0 as usize)
            {
                put_u32(&mut h, rf.resource.0);
            }
        }
    }
    for cw in &plan.collection_writes[DefSlices::range(s.collection_writes)] {
        let col_global = if def_id == 0 {
            cw.collection.0
        } else {
            imp.resolve(plan, ImportKind::Collection, cw.collection.0)
                .unwrap_or(0)
        };
        if let Some(c) = plan.collections.get(col_global as usize) {
            put_str(&mut h, plan.strings.get(c.name.0 as usize).unwrap_or(""));
            put_u8(&mut h, c.authority as u8);
            put_u64(&mut h, c.schema_digest);
            put_u8(&mut h, c.account_policy as u8);
        }
        put_u16(&mut h, cw.site_group);
        put_u8(&mut h, cw.verb as u8);
    }
    if let Some(def) = plan.pic_defs.get(def_id as usize) {
        let start = def.imports.start as usize;
        let end = (start + def.imports.len as usize).min(plan.def_imports.len());
        for row in &plan.def_imports[start..end] {
            if matches!(
                row.kind,
                ImportKind::Collection | ImportKind::Source | ImportKind::Fetch | ImportKind::Route
            ) {
                hash_import_semantic(&mut h, plan, &imports, row.kind, row.target);
            }
        }
    }
    h.finalize().into()
}

/// Digest 3: Full transitive reachable private-def closure SHA-256 (`LLP 1228.002` D3.1).
///
/// Used by SDUI `EnvelopeManifest` and OTA bundles: hashes every reachable def's
/// local payload and all resolved imports deterministically.
pub fn closure_sha256(plan: &Plan, root_def_id: u32) -> [u8; 32] {
    let mut h = Sha256::new();
    h.update(DOMAIN_CLOSURE);
    let imports = build_imports_index(plan).unwrap_or_default();
    let mut visited = BTreeSet::new();
    let mut stack = Vec::new();
    stack.push(root_def_id);

    while let Some(def_id) = stack.pop() {
        if !visited.insert(def_id) {
            continue;
        }
        let Some(s) = DefSlices::of(plan, def_id) else {
            continue;
        };
        put_u32(&mut h, def_id);
        hash_local_def_payload(&mut h, plan, def_id, &s);
        let imp = imports.get(def_id as usize).cloned().unwrap_or_default();
        if let Some(def) = plan.pic_defs.get(def_id as usize) {
            let start = def.imports.start as usize;
            let end = (start + def.imports.len as usize).min(plan.def_imports.len());
            put_u32(&mut h, (end - start) as u32);
            for row in &plan.def_imports[start..end] {
                hash_import_semantic(&mut h, plan, &imports, row.kind, row.target);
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
    h.finalize().into()
}
