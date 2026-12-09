//! Pass 3c: Direct Format-7 `Plan` and PIC `PicDefArtifact` emitter + `link_plan`
//! (`LLP 1228.002` D1, `LLP 1228.003` D1–D2).
//!
//! - Single-component root-only apps (like `apps/hello`) emit a base-only Format-7 `Plan`
//!   with `0` `pic_defs`, `0` `def_imports`, and `0` `component_uses` (`apps/hello <= 300 B`,
//!   exact `250 B` matching the Format-7 golden!).
//! - Multi-component apps compile each component ONCE into a 100% PIC `PicDefArtifact`
//!   (0-based def-local tables, def-relative `Code` & pre-order `view`, canonically sorted
//!   kind-partitioned `def_imports`, explicit `SduiExportSpec`) and link via
//!   `exact_plan::pic_builder::link_pic_plan` with zero bytecode relocation!

use crate::cst::SlateDiag;
use crate::def_ir::{
    inherited_style_context_id, DefAttr, DefExpr, DefIrComponent, DefIrProgram, DefViewNode,
};
use crate::props_table::{lookup_event_kind, lookup_node_type, lookup_prop_id, lookup_style_id};
use crate::ssa::{emit_handler_body, emit_pure_expr, CodeSymbols};
use contract_hir_api::{Span, Ty};
use exact_kernel::PropId;
use exact_plan::asm::Asm;
use exact_plan::builder::PlanBuilder;
use exact_plan::pic_builder::{link_pic_plan, PicDefArtifact, PicImport, SduiExportSpec};
use exact_plan::{
    ActionsId, ActionsRow, ArgsRange, ArgsRow, ArmsRow, BindingKind, BindingsRange, BindingsRow,
    Code, ComponentDefsId, ComponentEventBindingsRange, ComponentEventBindingsRow,
    ComponentUsesRow, ContextProvidersRow, DeriveKind, DerivesId, DerivesRange, DerivesRow,
    EventBindingKind, EventParamMapsRange, FieldsRange, HandlersRange, HandlersRow, ImportKind,
    LooksRow, NodesRow, Opcode, ParamsRange, ParamsRow, Plan, RegionKind, RegionsId, RegionsRow,
    SlotFillsRange, SlotFillsRow, SlotOutletsRow, SlotsId, SlotsRow, StrId, TypeKind, TypesId,
    TypesRow, ViewKind, ViewRow, WritesRange, WritesRow,
};
use std::borrow::Cow;
use std::collections::BTreeMap;

/// Emit a closed [`DefIrProgram`] directly to a validated Format-7 [`Plan`].
pub fn emit_format7_plan(ir: &DefIrProgram) -> Result<Plan, Vec<SlateDiag>> {
    if ir.components.is_empty() {
        return Err(vec![SlateDiag::new(
            "E001",
            "cannot emit empty DefIrProgram",
            Span::default(),
        )]);
    }
    if ir.components.len() == 1 {
        return emit_root_only_plan(&ir.components[0]);
    }
    emit_pic_multi_component_plan(ir)
}

/// Emit a single-component root-only app directly to a base-only Format-7 `Plan`
/// (`0 B` component overhead -> `apps/hello.plan == 250 B <= 300 B`!).
fn emit_root_only_plan(comp: &DefIrComponent) -> Result<Plan, Vec<SlateDiag>> {
    let mut plan = base_plan_skeleton();
    let mut str_map = BTreeMap::<String, StrId>::new();
    let mut ty_map = BTreeMap::<Ty, TypesId>::new();
    let mut code_pool = Vec::<u8>::new();

    let (mut root, _, _) = emit_single_def(
        comp,
        0,
        &BTreeMap::new(),
        &mut plan,
        &mut str_map,
        &mut ty_map,
        &mut code_pool,
        false,
    );

    plan.code = Cow::Owned(code_pool);
    plan.slots = root.slots;
    plan.derives = root.derives;
    plan.actions = root.actions;
    plan.params = root.params;
    plan.writes = root.writes;
    plan.args = root.args;
    plan.regions = root.regions;
    plan.arms = root.arms;
    plan.nodes = exact_plan::Rows::from(root.nodes);
    plan.bindings = exact_plan::Rows::from(root.bindings);
    plan.looks = root.looks;
    plan.handlers = root.handlers;
    plan.view = exact_plan::Rows::from(std::mem::take(&mut root.view));

    plan.validate().map_err(|e| {
        vec![SlateDiag::new(
            "E002",
            format!("emitted root-only Format-7 Plan failed validation: {e:?}"),
            Span::default(),
        )]
    })?;
    Ok(plan)
}

/// Emit a multi-component Slate app directly to a Format-7 PIC `Plan` (each component compiled
/// ONCE into a 0-based `PicDefArtifact`, concatenated with zero bytecode relocation).
fn emit_pic_multi_component_plan(ir: &DefIrProgram) -> Result<Plan, Vec<SlateDiag>> {
    let mut plan = base_plan_skeleton();
    let mut str_map = BTreeMap::<String, StrId>::new();
    let mut ty_map = BTreeMap::<Ty, TypesId>::new();

    let def_index_by_name: BTreeMap<String, u32> = ir
        .components
        .iter()
        .enumerate()
        .map(|(i, c)| (c.name.clone(), i as u32))
        .collect();

    let mut root_code = Vec::new();
    let (mut root, _, _) = emit_single_def(
        &ir.components[0],
        0,
        &def_index_by_name,
        &mut plan,
        &mut str_map,
        &mut ty_map,
        &mut root_code,
        true,
    );
    root.code = root_code;

    let mut child_defs = Vec::with_capacity(ir.components.len() - 1);
    for (i, comp) in ir.components.iter().enumerate().skip(1) {
        let mut def_code = Vec::new();
        let (mut art, _, _) = emit_single_def(
            comp,
            i as u32,
            &def_index_by_name,
            &mut plan,
            &mut str_map,
            &mut ty_map,
            &mut def_code,
            true,
        );
        art.code = def_code;
        child_defs.push(art);
    }

    link_pic_plan(plan, root, child_defs).map_err(|e| {
        vec![SlateDiag::new(
            "E002",
            format!("PIC Format-7 link failed: {e:?}"),
            Span::default(),
        )]
    })
}

/// Recorded global pool intern event for byte-identical incremental cache replay.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum InternEvent {
    Str(String),
    Ty(Ty),
}

/// Symbolic target for one PIC `def_imports` entry (`O(|imports|)` target refresh on cache hit).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SymbolicImport {
    Str(String),
    Ty(Ty),
    Def(String),
    Context(u16),
}

/// One emitted PIC def together with its deterministic replay metadata.
#[derive(Clone, Debug)]
pub struct EmittedPicDef {
    pub artifact: PicDefArtifact,
    pub intern_log: Vec<InternEvent>,
    pub import_targets: Vec<SymbolicImport>,
}

/// Emit one isolated `DefIrComponent` into a reusable [`EmittedPicDef`] (used by `CompilerSession`
/// for `O(|changed def|)` incremental re-lowering with zero re-lowering of cached defs!).
pub fn emit_cached_pic_def(
    comp: &DefIrComponent,
    def_id: u32,
    def_index_by_name: &BTreeMap<String, u32>,
    plan: &mut Plan,
    str_map: &mut BTreeMap<String, StrId>,
    ty_map: &mut BTreeMap<Ty, TypesId>,
) -> EmittedPicDef {
    let mut code = Vec::new();
    let (mut art, intern_log, import_targets) = emit_single_def(
        comp,
        def_id,
        def_index_by_name,
        plan,
        str_map,
        ty_map,
        &mut code,
        true,
    );
    art.code = code;
    EmittedPicDef {
        artifact: art,
        intern_log,
        import_targets,
    }
}

/// Replay a cached def's global intern events and refresh its PIC `imports` global targets
/// in `O(|imports|)` WITHOUT re-lowering or touching local bytecode!
pub fn replay_cached_pic_def(
    cached: &EmittedPicDef,
    def_index_by_name: &BTreeMap<String, u32>,
    plan: &mut Plan,
    str_map: &mut BTreeMap<String, StrId>,
    ty_map: &mut BTreeMap<Ty, TypesId>,
) -> PicDefArtifact {
    for ev in &cached.intern_log {
        match ev {
            InternEvent::Str(s) => {
                intern_global_str(plan, str_map, s);
            }
            InternEvent::Ty(t) => {
                intern_global_ty(plan, str_map, ty_map, t);
            }
        }
    }
    let mut reused = cached.artifact.clone();
    for (imp, sym) in reused.imports.iter_mut().zip(&cached.import_targets) {
        imp.global_target = match sym {
            SymbolicImport::Str(s) => intern_global_str(plan, str_map, s).0,
            SymbolicImport::Ty(t) => intern_global_ty(plan, str_map, ty_map, t).0,
            SymbolicImport::Def(name) => def_index_by_name.get(name).copied().unwrap_or(0),
            SymbolicImport::Context(cid) => *cid as u32,
        };
    }
    reused
}

pub fn base_plan_skeleton() -> Plan {
    // Use PlanBuilder::new to populate exact_kernel::SCHEMA_DIGEST and the 8 canonical stacks.
    let b = PlanBuilder::new(exact_kernel::SCHEMA_DIGEST, 0);
    b.finish().expect("empty base Plan skeleton")
}

pub fn intern_global_str(plan: &mut Plan, str_map: &mut BTreeMap<String, StrId>, s: &str) -> StrId {
    if let Some(&id) = str_map.get(s) {
        return id;
    }
    let id = StrId(plan.strings.len() as u32);
    plan.strings.push(s);
    str_map.insert(s.to_string(), id);
    id
}

pub fn intern_global_ty(
    plan: &mut Plan,
    str_map: &mut BTreeMap<String, StrId>,
    ty_map: &mut BTreeMap<Ty, TypesId>,
    ty: &Ty,
) -> TypesId {
    if let Some(&id) = ty_map.get(ty) {
        return id;
    }
    let (kind, elem, fields, name_str) = match ty {
        Ty::Int => (TypeKind::Int, None, FieldsRange::default(), "int"),
        Ty::Float => (TypeKind::Float, None, FieldsRange::default(), "float"),
        Ty::Bool => (TypeKind::Bool, None, FieldsRange::default(), "bool"),
        Ty::Id(s) if s.ends_with(":int") => (TypeKind::Int, None, FieldsRange::default(), "int"),
        Ty::Str | Ty::Color | Ty::Style | Ty::Url | Ty::Id(_) => {
            (TypeKind::String, None, FieldsRange::default(), "string")
        }
        Ty::Option(inner) => {
            let e = intern_global_ty(plan, str_map, ty_map, inner);
            (TypeKind::Option, Some(e), FieldsRange::default(), "")
        }
        Ty::List(inner) => {
            let e = intern_global_ty(plan, str_map, ty_map, inner);
            (TypeKind::List, Some(e), FieldsRange::default(), "")
        }
        Ty::Record(flds) => {
            let mut field_tys = Vec::with_capacity(flds.len());
            for (fnm, fty) in flds {
                let ft = intern_global_ty(plan, str_map, ty_map, fty);
                let fn_id = intern_global_str(plan, str_map, fnm);
                field_tys.push((fn_id, ft));
            }
            let start = plan.fields.len() as u32;
            for (name, ty) in field_tys {
                plan.fields.push(exact_plan::FieldsRow { name, ty });
            }
            let len = plan.fields.len() as u32 - start;
            (TypeKind::Record, None, FieldsRange { start, len }, "record")
        }
        _ => (TypeKind::Unit, None, FieldsRange::default(), "unit"),
    };
    let name = if name_str.is_empty() {
        intern_global_str(plan, str_map, "")
    } else {
        intern_global_str(plan, str_map, name_str)
    };
    let id = TypesId(plan.types.len() as u32);
    plan.types.push(TypesRow {
        kind,
        elem,
        fields,
        name,
    });
    ty_map.insert(ty.clone(), id);
    id
}

struct DefEmitter<'a> {
    def_id: u32,
    plan: &'a mut Plan,
    str_map: &'a mut BTreeMap<String, StrId>,
    ty_map: &'a mut BTreeMap<Ty, TypesId>,
    def_index_by_name: &'a BTreeMap<String, u32>,
    art: PicDefArtifact,
    code: &'a mut Vec<u8>,
    code_dedup: BTreeMap<Vec<u8>, Code>,
    /// Symbolic import collector for `def_id >= 1`: maps `(ImportKind, global_target) -> local ordinal`.
    import_ordinals: BTreeMap<(ImportKind, u32), u32>,
    import_counts: [u32; exact_plan::pic::IMPORT_KIND_COUNT],
    import_targets: Vec<SymbolicImport>,
    intern_log: Vec<InternEvent>,
    seen_intern_strs: std::collections::BTreeSet<String>,
    seen_intern_tys: std::collections::BTreeSet<Ty>,
    slot_indices: BTreeMap<String, u32>,
    prop_derive_indices: BTreeMap<String, u32>,
    derive_indices: BTreeMap<String, u32>,
    derive_exprs: BTreeMap<String, DefExpr>,
    action_indices: BTreeMap<String, u32>,
    event_indices: BTreeMap<String, u16>,
    guard_derive_indices: BTreeMap<String, u32>,
    style_context_derives: Vec<(String, u32)>,
    with_style_provider_derives: Vec<Vec<(u16, u32)>>,
    with_style_cursor: usize,
    active_params: BTreeMap<String, u16>,
    item_stack: Vec<(String, Option<String>)>,
    pending_writes: Vec<u32>,
}

impl<'a> DefEmitter<'a> {
    fn push_code_bytes(&mut self, bytes: Vec<u8>) -> Code {
        if let Some(&c) = self.code_dedup.get(&bytes) {
            return c;
        }
        let offset = self.code.len() as u32;
        let len = bytes.len() as u32;
        self.code.extend_from_slice(&bytes);
        let c = Code { offset, len };
        self.code_dedup.insert(bytes, c);
        c
    }

    fn push_asm(&mut self, asm: Asm) -> Code {
        self.push_code_bytes(asm.finish())
    }

    fn ref_str(&mut self, s: &str) -> StrId {
        if self.seen_intern_strs.insert(s.to_string()) {
            self.intern_log.push(InternEvent::Str(s.to_string()));
        }
        let global = intern_global_str(self.plan, self.str_map, s);
        if self.def_id == 0 {
            global
        } else {
            StrId(self.add_import(
                ImportKind::Str,
                format!("str:{s}"),
                global.0,
                SymbolicImport::Str(s.to_string()),
            ))
        }
    }

    fn ref_ty(&mut self, ty: &Ty) -> TypesId {
        if self.seen_intern_tys.insert(ty.clone()) {
            self.intern_log.push(InternEvent::Ty(ty.clone()));
        }
        let global = intern_global_ty(self.plan, self.str_map, self.ty_map, ty);
        if self.def_id == 0 {
            global
        } else {
            TypesId(self.add_import(
                ImportKind::Type,
                format!("ty:{ty:?}"),
                global.0,
                SymbolicImport::Ty(ty.clone()),
            ))
        }
    }

    fn ref_def(&mut self, target_name: &str) -> u32 {
        let target_global = self
            .def_index_by_name
            .get(target_name)
            .copied()
            .unwrap_or(0);
        if self.def_id == 0 {
            target_global
        } else {
            self.add_import(
                ImportKind::Def,
                format!("def:{target_global:04}"),
                target_global,
                SymbolicImport::Def(target_name.to_string()),
            )
        }
    }

    fn add_import(
        &mut self,
        kind: ImportKind,
        canonical_key: String,
        global_target: u32,
        symbolic: SymbolicImport,
    ) -> u32 {
        if let Some(&ord) = self.import_ordinals.get(&(kind, global_target)) {
            return ord;
        }
        let ord = self.import_counts[kind as usize];
        self.import_counts[kind as usize] += 1;
        self.import_ordinals.insert((kind, global_target), ord);
        self.art.imports.push(PicImport {
            kind,
            canonical_key,
            global_target,
        });
        self.import_targets.push(symbolic);
        ord
    }
}

impl CodeSymbols for DefEmitter<'_> {
    fn intern_str(&mut self, s: &str) -> StrId {
        self.ref_str(s)
    }

    fn intern_ty(&mut self, ty: &Ty) -> TypesId {
        self.ref_ty(ty)
    }

    fn event_index(&self, name: &str) -> Option<u16> {
        self.event_indices.get(name).copied()
    }

    fn slot_index(&self, name: &str) -> Option<u32> {
        self.slot_indices.get(name).copied()
    }

    fn derive_index(&self, name: &str) -> Option<u32> {
        self.derive_indices
            .get(name)
            .or_else(|| self.guard_derive_indices.get(name))
            .copied()
    }

    fn derive_expr(&self, name: &str) -> Option<&DefExpr> {
        self.derive_exprs.get(name)
    }

    fn prop_derive_index(&self, name: &str) -> Option<u32> {
        self.prop_derive_indices.get(name).copied()
    }

    fn param_index(&self, name: &str) -> Option<u16> {
        self.active_params.get(name).copied()
    }

    fn item_depth(&self, name: &str) -> Option<u16> {
        self.item_stack
            .iter()
            .rev()
            .enumerate()
            .find_map(|(depth, (item, _))| (item == name).then_some(depth as u16))
    }

    fn index_depth(&self, name: &str) -> Option<u16> {
        self.item_stack
            .iter()
            .rev()
            .enumerate()
            .find_map(|(depth, (_, index))| {
                (index.as_deref() == Some(name)).then_some(depth as u16)
            })
    }

    fn send_index(&self, _name: &str) -> Option<(u32, String)> {
        None
    }

    fn record_write(&mut self, slot: u32) {
        if !self.pending_writes.contains(&slot) {
            self.pending_writes.push(slot);
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn emit_single_def(
    comp: &DefIrComponent,
    def_id: u32,
    def_index_by_name: &BTreeMap<String, u32>,
    plan: &mut Plan,
    str_map: &mut BTreeMap<String, StrId>,
    ty_map: &mut BTreeMap<Ty, TypesId>,
    code: &mut Vec<u8>,
    is_pic: bool,
) -> (PicDefArtifact, Vec<InternEvent>, Vec<SymbolicImport>) {
    let mut em = DefEmitter {
        def_id,
        plan,
        str_map,
        ty_map,
        def_index_by_name,
        art: PicDefArtifact {
            exported: is_pic && def_id > 0 && comp.exported,
            events_end: comp.events.len() as u32,
            sdui_export: (is_pic && def_id > 0 && comp.exported).then(|| SduiExportSpec {
                name: comp.name.clone(),
                prop_names: comp.props.iter().map(|(pn, _)| pn.clone()).collect(),
                action_names: comp.defs.iter().map(|d| d.name.clone()).collect(),
            }),
            ..Default::default()
        },
        code,
        code_dedup: BTreeMap::new(),
        import_ordinals: BTreeMap::new(),
        import_counts: [0; exact_plan::pic::IMPORT_KIND_COUNT],
        import_targets: Vec::new(),
        intern_log: Vec::new(),
        seen_intern_strs: std::collections::BTreeSet::new(),
        seen_intern_tys: std::collections::BTreeSet::new(),
        slot_indices: BTreeMap::new(),
        prop_derive_indices: BTreeMap::new(),
        derive_indices: BTreeMap::new(),
        derive_exprs: BTreeMap::new(),
        action_indices: BTreeMap::new(),
        event_indices: comp
            .events
            .iter()
            .enumerate()
            .map(|(i, (en, _))| (en.clone(), i as u16))
            .collect(),
        guard_derive_indices: BTreeMap::new(),
        style_context_derives: Vec::new(),
        with_style_provider_derives: Vec::new(),
        with_style_cursor: 0,
        active_params: BTreeMap::new(),
        item_stack: Vec::new(),
        pending_writes: Vec::new(),
    };

    // 1. Pre-register state slots.
    for (i, (st, _, _)) in comp.states.iter().enumerate() {
        em.slot_indices.insert(st.name.clone(), i as u32);
    }

    // 2. Emit slots.
    let empty_locals = BTreeMap::new();
    let empty_dirty = BTreeMap::new();
    for (st, ty, init_expr) in &comp.states {
        let name = em.ref_str(&st.name);
        let ty_id = em.ref_ty(ty);
        let mut asm = Asm::new();
        emit_pure_expr(init_expr, &mut em, &empty_locals, &empty_dirty, &mut asm);
        let init = em.push_asm(asm);
        em.art.slots.push(SlotsRow {
            name,
            ty: ty_id,
            init,
            owner: None,
            late: false,
            persist: st.persist,
        });
    }

    // 3. Emit derives in strict Format-7 PIC partition order:
    //    `[props | contexts | slot_params | ordinary | event_guards]`!
    let mut unit_asm = Asm::new();
    unit_asm.simple(Opcode::Unit);
    let unit_code = if comp.props.is_empty() && comp.view.is_empty() {
        Code { offset: 0, len: 0 }
    } else {
        em.push_asm(unit_asm)
    };

    for (pn, pty) in &comp.props {
        let did = em.art.derives.len() as u32;
        let name = em.ref_str(pn);
        let ty_id = em.ref_ty(pty);
        em.art.derives.push(DerivesRow {
            name,
            ty: ty_id,
            body: unit_code,
            owner: None,
            unsettled: true,
            kind: DeriveKind::Prop,
        });
        em.prop_derive_indices.insert(pn.clone(), did);
    }
    em.art.props_end = em.art.derives.len() as u32;
    if is_pic && def_id > 0 && !comp.used_style_contexts.is_empty() {
        let mut none_asm = Asm::new();
        none_asm.simple(Opcode::None);
        let none_code = em.push_asm(none_asm);
        let opt_str_ty = em.ref_ty(&Ty::Option(Box::new(Ty::Str)));
        for prop_name in &comp.used_style_contexts {
            if let Some(cid) = inherited_style_context_id(prop_name) {
                em.add_import(
                    ImportKind::Context,
                    format!("ctx:{cid:04}"),
                    cid as u32,
                    SymbolicImport::Context(cid),
                );
                let did = em.art.derives.len() as u32;
                let dname = em.ref_str(&format!("__style_ctx_{prop_name}"));
                em.art.derives.push(DerivesRow {
                    name: dname,
                    ty: opt_str_ty,
                    body: none_code,
                    owner: None,
                    unsettled: false,
                    kind: DeriveKind::Context,
                });
                em.style_context_derives.push((prop_name.clone(), did));
            }
        }
    }
    em.art.contexts_end = em.art.derives.len() as u32;
    em.art.slot_params_end = em.art.derives.len() as u32;

    for (drv, ty, expr) in &comp.derives {
        let did = em.art.derives.len() as u32;
        let name = em.ref_str(&drv.name);
        let ty_id = em.ref_ty(ty);
        let mut asm = Asm::new();
        emit_pure_expr(expr, &mut em, &empty_locals, &empty_dirty, &mut asm);
        let body = em.push_asm(asm);
        em.art.derives.push(DerivesRow {
            name,
            ty: ty_id,
            body,
            owner: None,
            unsettled: false,
            kind: DeriveKind::Ordinary,
        });
        em.derive_indices.insert(drv.name.clone(), did);
        em.derive_exprs.insert(drv.name.clone(), expr.clone());
    }
    // Pre-allocate `DeriveKind::Ordinary` value derives for any `WithStyleContext` regions
    // before freezing `ordinary_derives_end` (`LLP 1229.005` D4.2; `0 B` when unused!).
    collect_with_style_provider_derives(&comp.view, &mut em);
    em.art.ordinary_derives_end = em.art.derives.len() as u32;

    // Emit guard-derived `!guard` derives for `when`-guarded `def` handlers (`LLP 1225.000` D3).
    for def in &comp.defs {
        if let Some(guard) = &def.when_guard {
            let did = em.art.derives.len() as u32;
            let gname = format!("__guard_disabled_{}", def.name);
            let name = em.ref_str(&gname);
            let ty_id = em.ref_ty(&Ty::Bool);
            let mut asm = Asm::new();
            emit_pure_expr(guard, &mut em, &empty_locals, &empty_dirty, &mut asm);
            asm.simple(Opcode::Not);
            let body = em.push_asm(asm);
            em.art.derives.push(DerivesRow {
                name,
                ty: ty_id,
                body,
                owner: None,
                unsettled: false,
                kind: DeriveKind::EventGuard,
            });
            em.guard_derive_indices.insert(gname, did);
        }
    }

    // 4. Emit actions (def handlers) using Format-7 SSA lowering (`ssa.rs`).
    for (ai, def) in comp.defs.iter().enumerate() {
        em.action_indices.insert(def.name.clone(), ai as u32);
    }
    for def in &comp.defs {
        let name = em.ref_str(&def.name);
        let p_start = em.art.params.len() as u32;
        em.active_params.clear();
        for (pi, (pn, pty)) in def.params.iter().enumerate() {
            let pname = em.ref_str(pn);
            let pty_id = em.ref_ty(pty);
            em.art.params.push(ParamsRow {
                name: pname,
                ty: pty_id,
            });
            em.active_params.insert(pn.clone(), pi as u16);
        }
        let p_len = em.art.params.len() as u32 - p_start;
        em.pending_writes.clear();
        let body_asm = emit_handler_body(&def.body, &mut em);
        let body = em.push_asm(body_asm);
        let w_start = em.art.writes.len() as u32;
        let writes: Vec<u32> = std::mem::take(&mut em.pending_writes);
        for slot in writes {
            em.art.writes.push(WritesRow {
                slot: SlotsId(slot),
            });
        }
        let w_len = em.art.writes.len() as u32 - w_start;
        em.art.actions.push(ActionsRow {
            name,
            params: ParamsRange {
                start: p_start,
                len: p_len,
            },
            body,
            writes: WritesRange {
                start: w_start,
                len: w_len,
            },
        });
    }
    em.active_params.clear();

    // 5. Emit pre-order `view` stream + nodes + regions + component_uses + slot_outlets/fills!
    for node in &comp.view {
        emit_view_node(node, &mut em, true);
    }

    // Sort `(imports, import_targets)` stably by `kind` so `build_imports_index` sees
    // monotonically partitioned kinds while preserving every kind's 0..k ordinal assignment!
    if em.def_id > 0 {
        let mut paired: Vec<_> = em.art.imports.into_iter().zip(em.import_targets).collect();
        paired.sort_by_key(|(imp, _)| imp.kind as u8);
        let (imports, targets): (Vec<_>, Vec<_>) = paired.into_iter().unzip();
        em.art.imports = imports;
        em.import_targets = targets;
    }

    (em.art, em.intern_log, em.import_targets)
}

fn collect_with_style_provider_derives(nodes: &[DefViewNode], em: &mut DefEmitter<'_>) {
    let empty_locals = BTreeMap::new();
    let empty_dirty = BTreeMap::new();
    for node in nodes {
        match node {
            DefViewNode::WithStyleContext { styles, body } => {
                let mut pairs = Vec::with_capacity(styles.len());
                let str_ty = em.ref_ty(&Ty::Str);
                for (prop_name, expr) in styles {
                    if let Some(cid) = inherited_style_context_id(prop_name) {
                        let did = em.art.derives.len() as u32;
                        let dname = em.ref_str(&format!("__with_style_{prop_name}_{did}"));
                        let mut asm = Asm::new();
                        emit_pure_expr(expr, em, &empty_locals, &empty_dirty, &mut asm);
                        let body_code = em.push_asm(asm);
                        em.art.derives.push(DerivesRow {
                            name: dname,
                            ty: str_ty,
                            body: body_code,
                            owner: None,
                            unsettled: false,
                            kind: DeriveKind::Ordinary,
                        });
                        pairs.push((cid, did));
                    }
                }
                em.with_style_provider_derives.push(pairs);
                collect_with_style_provider_derives(body, em);
            }
            DefViewNode::Element { children, .. }
            | DefViewNode::SlotOutlet {
                fallback: children, ..
            } => collect_with_style_provider_derives(children, em),
            DefViewNode::ComponentUse { slot_fills, .. } => {
                for (_, fill) in slot_fills {
                    collect_with_style_provider_derives(fill, em);
                }
            }
            DefViewNode::When {
                then_children,
                else_children,
                ..
            } => {
                collect_with_style_provider_derives(then_children, em);
                collect_with_style_provider_derives(else_children, em);
            }
            DefViewNode::Each { body, empty, .. } => {
                collect_with_style_provider_derives(body, em);
                collect_with_style_provider_derives(empty, em);
            }
        }
    }
}

fn emit_view_node(node: &DefViewNode, em: &mut DefEmitter<'_>, is_root_elem: bool) {
    let empty_locals = BTreeMap::new();
    let empty_dirty = BTreeMap::new();
    match node {
        DefViewNode::Element {
            tag,
            anchor,
            attrs,
            inline_text,
            looks,
            children,
        } => {
            let b_start = em.art.bindings.len() as u32;
            let h_start = em.art.handlers.len() as u32;

            if let Some(id) = anchor {
                let mut a = Asm::new();
                let sid = em.ref_str(id);
                a.str(sid);
                let expr = em.push_asm(a);
                em.art.bindings.push(BindingsRow {
                    kind: BindingKind::Prop,
                    id: PropId::Id as u16,
                    expr,
                    written: false,
                });
            }
            if let Some(txt) = inline_text {
                let mut a = Asm::new();
                emit_pure_expr(txt, em, &empty_locals, &empty_dirty, &mut a);
                let expr = em.push_asm(a);
                let positional_prop = match tag.as_str() {
                    "image" | "img" => PropId::ImageSource,
                    "iframe" | "video" => PropId::Src,
                    _ => PropId::Text,
                };
                em.art.bindings.push(BindingsRow {
                    kind: BindingKind::Prop,
                    id: positional_prop as u16,
                    expr,
                    written: false,
                });
            }
            let mut authored_props = std::collections::BTreeSet::<u16>::new();
            let mut authored_styles = std::collections::BTreeSet::<u16>::new();
            for DefAttr { name, value } in attrs {
                if let Some(ev) = lookup_event_kind(name) {
                    match value {
                        DefExpr::Ident(hname) => {
                            if let Some(&aid) = em.action_indices.get(hname) {
                                em.art.handlers.push(HandlersRow {
                                    event: ev,
                                    action: ActionsId(aid),
                                    args: ArgsRange { start: 0, len: 0 },
                                });
                                continue;
                            }
                        }
                        DefExpr::Call(callee, args) => {
                            if let Some(&aid) = em.action_indices.get(callee) {
                                let a_start = em.art.args.len() as u32;
                                for arg in args {
                                    let mut a = Asm::new();
                                    emit_pure_expr(arg, em, &empty_locals, &empty_dirty, &mut a);
                                    let expr = em.push_asm(a);
                                    em.art.args.push(ArgsRow { expr });
                                }
                                let a_len = em.art.args.len() as u32 - a_start;
                                em.art.handlers.push(HandlersRow {
                                    event: ev,
                                    action: ActionsId(aid),
                                    args: ArgsRange {
                                        start: a_start,
                                        len: a_len,
                                    },
                                });
                                continue;
                            }
                        }
                        _ => {}
                    }
                }
                if let Some(pid) = lookup_prop_id(name) {
                    authored_props.insert(pid as u16);
                    let mut a = Asm::new();
                    emit_pure_expr(value, em, &empty_locals, &empty_dirty, &mut a);
                    let expr = em.push_asm(a);
                    em.art.bindings.push(BindingsRow {
                        kind: BindingKind::Prop,
                        id: pid as u16,
                        expr,
                        written: false,
                    });
                } else if let Some(sid) = lookup_style_id(name) {
                    authored_styles.insert(sid as u16);
                    let mut a = Asm::new();
                    emit_pure_expr(value, em, &empty_locals, &empty_dirty, &mut a);
                    let expr = em.push_asm(a);
                    em.art.bindings.push(BindingsRow {
                        kind: BindingKind::Style,
                        id: sid as u16,
                        expr,
                        written: false,
                    });
                }
            }
            let fixed_props: &[(PropId, &str)] = match tag.as_str() {
                "main" | "header" | "nav" | "section" | "footer" | "article" | "aside"
                | "dialog" | "hr" | "time" | "textarea" => &[(PropId::SemanticTag, tag.as_str())],
                "ul" | "ol" => &[
                    (PropId::SemanticTag, tag.as_str()),
                    (PropId::AccessibilityRole, "list"),
                ],
                "li" => &[
                    (PropId::SemanticTag, "li"),
                    (PropId::AccessibilityRole, "listitem"),
                ],
                "strong" => &[(PropId::SemanticTag, "strong")],
                "em" => &[(PropId::SemanticTag, "em")],
                "p" => &[(PropId::AccessibilityRole, "paragraph")],
                "h1" => &[
                    (PropId::AccessibilityRole, "heading"),
                    (PropId::AccessibilityHeadingLevel, "1"),
                ],
                "h2" => &[
                    (PropId::AccessibilityRole, "heading"),
                    (PropId::AccessibilityHeadingLevel, "2"),
                ],
                "h3" => &[
                    (PropId::AccessibilityRole, "heading"),
                    (PropId::AccessibilityHeadingLevel, "3"),
                ],
                "h4" => &[
                    (PropId::AccessibilityRole, "heading"),
                    (PropId::AccessibilityHeadingLevel, "4"),
                ],
                "h5" => &[
                    (PropId::AccessibilityRole, "heading"),
                    (PropId::AccessibilityHeadingLevel, "5"),
                ],
                "h6" => &[
                    (PropId::AccessibilityRole, "heading"),
                    (PropId::AccessibilityHeadingLevel, "6"),
                ],
                "button" => &[
                    (PropId::AccessibilityRole, "button"),
                    (PropId::Type, "button"),
                ],
                "select" => &[
                    (PropId::Type, "select"),
                    (PropId::AccessibilityRole, "combobox"),
                ],
                "progress" => &[
                    (PropId::Type, "progress"),
                    (PropId::AccessibilityRole, "progressbar"),
                ],
                "link" => &[(PropId::AccessibilityRole, "link")],
                _ => &[],
            };
            for &(pid, val) in fixed_props {
                if !authored_props.contains(&(pid as u16)) {
                    let mut a = Asm::new();
                    if pid == PropId::AccessibilityHeadingLevel {
                        a.number(val.parse::<f64>().unwrap_or(1.0));
                    } else {
                        let sid = em.ref_str(val);
                        a.str(sid);
                    }
                    let expr = em.push_asm(a);
                    em.art.bindings.push(BindingsRow {
                        kind: BindingKind::Prop,
                        id: pid as u16,
                        expr,
                        written: false,
                    });
                }
            }
            let fixed_styles: &[(exact_kernel::StyleId, &str)] = match tag.as_str() {
                "column" => &[
                    (exact_kernel::StyleId::Display, "flex"),
                    (exact_kernel::StyleId::FlexDirection, "column"),
                ],
                "row" => &[
                    (exact_kernel::StyleId::Display, "flex"),
                    (exact_kernel::StyleId::FlexDirection, "row"),
                ],
                "button" => &[
                    (exact_kernel::StyleId::Appearance, "auto"),
                    (exact_kernel::StyleId::Display, "flex"),
                    (exact_kernel::StyleId::BoxSizing, "border-box"),
                ],
                "strong" => &[(exact_kernel::StyleId::FontWeight, "700")],
                "em" => &[(exact_kernel::StyleId::FontStyle, "italic")],
                _ => &[],
            };
            for &(sid, val) in fixed_styles {
                if !authored_styles.contains(&(sid as u16)) {
                    let mut a = Asm::new();
                    let str_id = em.ref_str(val);
                    a.str(str_id);
                    let expr = em.push_asm(a);
                    em.art.bindings.push(BindingsRow {
                        kind: BindingKind::Style,
                        id: sid as u16,
                        expr,
                        written: false,
                    });
                }
            }
            if is_root_elem && !em.style_context_derives.is_empty() {
                let ctx_derives = em.style_context_derives.clone();
                for (prop_name, ctx_did) in ctx_derives {
                    if let Some(sid) = lookup_style_id(&prop_name) {
                        if !authored_styles.contains(&(sid as u16)) {
                            let mut a = Asm::new();
                            a.load_derive(DerivesId(ctx_did));
                            let expr = em.push_asm(a);
                            em.art.bindings.push(BindingsRow {
                                kind: BindingKind::Style,
                                id: sid as u16,
                                expr,
                                written: false,
                            });
                        }
                    }
                }
            }
            let b_len = em.art.bindings.len() as u32 - b_start;
            let h_len = em.art.handlers.len() as u32 - h_start;

            let nid = em.art.nodes.len() as u32;
            em.art.nodes.push(NodesRow {
                node_type: lookup_node_type(tag) as u8,
                bindings: BindingsRange {
                    start: b_start,
                    len: b_len,
                },
                handlers: HandlersRange {
                    start: h_start,
                    len: h_len,
                },
                surface: None,
            });

            // Emit Format-7 `plan.looks` (`1=hover, 2=focus, 3=pressed, 4=disabled`, `0 B` when unused!).
            for (&state_code, props) in looks {
                let lb_start = em.art.bindings.len() as u32;
                for (sname, sval) in props {
                    if let Some(sid) = lookup_style_id(sname) {
                        let mut a = Asm::new();
                        emit_pure_expr(sval, em, &empty_locals, &empty_dirty, &mut a);
                        let expr = em.push_asm(a);
                        em.art.bindings.push(BindingsRow {
                            kind: BindingKind::Style,
                            id: sid as u16,
                            expr,
                            written: false,
                        });
                    }
                }
                let lb_len = em.art.bindings.len() as u32 - lb_start;
                if lb_len > 0 {
                    em.art.looks.push(LooksRow {
                        node: exact_plan::NodesId(nid),
                        state: state_code,
                        bindings: BindingsRange {
                            start: lb_start,
                            len: lb_len,
                        },
                    });
                }
            }

            let view_pos = em.art.view.len();
            em.art.view.push(ViewRow {
                kind: ViewKind::Node,
                payload: nid,
                subtree_end: 0,
            });
            for ch in children {
                emit_view_node(ch, em, false);
            }
            em.art.view[view_pos].subtree_end = em.art.view.len() as u32;
        }
        DefViewNode::ComponentUse {
            target_def_name,
            anchor_id,
            args,
            event_bindings,
            slot_fills,
        } => {
            let def_ref = em.ref_def(target_def_name);
            let a_start = em.art.args.len() as u32;
            for (_, val) in args {
                let mut a = Asm::new();
                emit_pure_expr(val, em, &empty_locals, &empty_dirty, &mut a);
                let expr = em.push_asm(a);
                em.art.args.push(ArgsRow { expr });
            }
            let a_len = em.art.args.len() as u32 - a_start;
            let eb_start = em.art.component_event_bindings.len() as u32;
            for (_, hname) in event_bindings {
                if let Some(&aid) = em.action_indices.get(hname) {
                    em.art
                        .component_event_bindings
                        .push(ComponentEventBindingsRow {
                            kind: EventBindingKind::Action,
                            target_id: aid,
                            bound_args: ArgsRange { start: 0, len: 0 },
                            param_map: EventParamMapsRange { start: 0, len: 0 },
                            has_guard: false,
                            guard_expr: Code { offset: 0, len: 0 },
                        });
                }
            }
            let eb_len = em.art.component_event_bindings.len() as u32 - eb_start;
            let sf_start = em.art.slot_fills.len() as u32;
            let mut fill_ids = Vec::with_capacity(slot_fills.len());
            for (ord, _) in slot_fills {
                let sfid = em.art.slot_fills.len() as u32;
                em.art.slot_fills.push(SlotFillsRow {
                    callee_outlet_ordinal: *ord,
                    param_binders: DerivesRange { start: 0, len: 0 },
                });
                fill_ids.push(sfid);
            }
            let sf_len = em.art.slot_fills.len() as u32 - sf_start;
            let uid = em.art.component_uses.len() as u32;
            em.art.component_uses.push(ComponentUsesRow {
                def: ComponentDefsId(def_ref),
                args: ArgsRange {
                    start: a_start,
                    len: a_len,
                },
                anchor_id: *anchor_id,
                capture_layout: ArgsRange { start: 0, len: 0 },
                event_bindings: ComponentEventBindingsRange {
                    start: eb_start,
                    len: eb_len,
                },
                slot_fills: SlotFillsRange {
                    start: sf_start,
                    len: sf_len,
                },
            });
            let view_pos = em.art.view.len();
            em.art.view.push(ViewRow {
                kind: ViewKind::ComponentUse,
                payload: uid,
                subtree_end: 0,
            });
            for (sfid, (_, fill_body)) in fill_ids.into_iter().zip(slot_fills) {
                let fpos = em.art.view.len();
                em.art.view.push(ViewRow {
                    kind: ViewKind::SlotFill,
                    payload: sfid,
                    subtree_end: 0,
                });
                for ch in fill_body {
                    emit_view_node(ch, em, is_root_elem);
                }
                em.art.view[fpos].subtree_end = em.art.view.len() as u32;
            }
            em.art.view[view_pos].subtree_end = em.art.view.len() as u32;
        }
        DefViewNode::When {
            cond,
            then_children,
            else_children,
        } => {
            let mut subj_asm = Asm::new();
            emit_pure_expr(cond, em, &empty_locals, &empty_dirty, &mut subj_asm);
            let subject = em.push_asm(subj_asm);
            let mut unit_asm = Asm::new();
            unit_asm.simple(Opcode::Unit);
            let unit = em.push_asm(unit_asm);
            let rid = em.art.regions.len() as u32;
            em.art.regions.push(RegionsRow {
                kind: RegionKind::When,
                subject,
                key: unit,
            });
            let rpos = em.art.view.len();
            em.art.view.push(ViewRow {
                kind: ViewKind::Region,
                payload: rid,
                subtree_end: 0,
            });
            em.item_stack.push((String::new(), None));
            let arm0 = em.art.arms.len() as u32;
            em.art.arms.push(ArmsRow {
                region: RegionsId(rid),
            });
            let a0pos = em.art.view.len();
            em.art.view.push(ViewRow {
                kind: ViewKind::Arm,
                payload: arm0,
                subtree_end: 0,
            });
            for ch in then_children {
                emit_view_node(ch, em, is_root_elem);
            }
            em.art.view[a0pos].subtree_end = em.art.view.len() as u32;

            let arm1 = em.art.arms.len() as u32;
            em.art.arms.push(ArmsRow {
                region: RegionsId(rid),
            });
            let a1pos = em.art.view.len();
            em.art.view.push(ViewRow {
                kind: ViewKind::Arm,
                payload: arm1,
                subtree_end: 0,
            });
            for ch in else_children {
                emit_view_node(ch, em, is_root_elem);
            }
            em.item_stack.pop();
            em.art.view[a1pos].subtree_end = em.art.view.len() as u32;
            em.art.view[rpos].subtree_end = em.art.view.len() as u32;
        }
        DefViewNode::Each {
            item,
            index,
            list,
            key,
            body,
            ..
        } => {
            let mut list_asm = Asm::new();
            emit_pure_expr(list, em, &empty_locals, &empty_dirty, &mut list_asm);
            let subject = em.push_asm(list_asm);
            em.item_stack.push((item.clone(), index.clone()));
            let mut key_asm = Asm::new();
            emit_pure_expr(key, em, &empty_locals, &empty_dirty, &mut key_asm);
            let key_code = em.push_asm(key_asm);
            let rid = em.art.regions.len() as u32;
            em.art.regions.push(RegionsRow {
                kind: RegionKind::Each,
                subject,
                key: key_code,
            });
            let rpos = em.art.view.len();
            em.art.view.push(ViewRow {
                kind: ViewKind::Region,
                payload: rid,
                subtree_end: 0,
            });
            let arm0 = em.art.arms.len() as u32;
            em.art.arms.push(ArmsRow {
                region: RegionsId(rid),
            });
            let a0pos = em.art.view.len();
            em.art.view.push(ViewRow {
                kind: ViewKind::Arm,
                payload: arm0,
                subtree_end: 0,
            });
            for ch in body {
                emit_view_node(ch, em, is_root_elem);
            }
            em.item_stack.pop();
            em.art.view[a0pos].subtree_end = em.art.view.len() as u32;
            em.art.view[rpos].subtree_end = em.art.view.len() as u32;
        }
        DefViewNode::SlotOutlet {
            ordinal,
            params,
            fallback,
        } => {
            let p_start = em.art.args.len() as u32;
            for (_, pe) in params {
                let mut a = Asm::new();
                emit_pure_expr(pe, em, &empty_locals, &empty_dirty, &mut a);
                let expr = em.push_asm(a);
                em.art.args.push(ArgsRow { expr });
            }
            let p_len = em.art.args.len() as u32 - p_start;
            let soid = em.art.slot_outlets.len() as u32;
            em.art.slot_outlets.push(SlotOutletsRow {
                outlet_ordinal: *ordinal,
                param_args: ArgsRange {
                    start: p_start,
                    len: p_len,
                },
                outlet_multi_mount: false,
            });
            let pos = em.art.view.len();
            em.art.view.push(ViewRow {
                kind: ViewKind::SlotOutlet,
                payload: soid,
                subtree_end: 0,
            });
            for fb in fallback {
                emit_view_node(fb, em, is_root_elem);
            }
            em.art.view[pos].subtree_end = em.art.view.len() as u32;
        }
        DefViewNode::WithStyleContext { body, .. } => {
            let mut unit_asm = Asm::new();
            unit_asm.simple(Opcode::Unit);
            let unit = em.push_asm(unit_asm);
            let rid = em.art.regions.len() as u32;
            em.art.regions.push(RegionsRow {
                kind: RegionKind::WithContext,
                subject: unit,
                key: unit,
            });
            let cursor = em.with_style_cursor;
            em.with_style_cursor += 1;
            if let Some(pairs) = em.with_style_provider_derives.get(cursor).cloned() {
                for (cid, did) in pairs {
                    em.art.context_providers.push(ContextProvidersRow {
                        region: RegionsId(rid),
                        context_id: cid,
                        value_derive: DerivesId(did),
                    });
                }
            }
            let rpos = em.art.view.len();
            em.art.view.push(ViewRow {
                kind: ViewKind::Region,
                payload: rid,
                subtree_end: 0,
            });
            let arm0 = em.art.arms.len() as u32;
            em.art.arms.push(ArmsRow {
                region: RegionsId(rid),
            });
            let a0pos = em.art.view.len();
            em.art.view.push(ViewRow {
                kind: ViewKind::Arm,
                payload: arm0,
                subtree_end: 0,
            });
            for ch in body {
                emit_view_node(ch, em, is_root_elem);
            }
            em.art.view[a0pos].subtree_end = em.art.view.len() as u32;
            em.art.view[rpos].subtree_end = em.art.view.len() as u32;
        }
    }
}
