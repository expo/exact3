//! Strict position-independent def-local `ComponentDef` ABI (`pic_defs`),
//! `def_imports` resolution, per-def pre-order `view` validation, and Kahn
//! longest-path DAG enforcement (`LLP 1228.002` D1 / D2.1 / D4.1).
//!
//! `def_id == 0` (`Root`, implicit when `pic_defs` is absent) always addresses
//! global pools directly (`0 B` in `apps/hello`). Every `def_id >= 1` addresses
//! strictly via 0-based def-local slices and kind-partitioned `def_imports`.

use crate::bytes::Reader;
use crate::{
    table_id, Code, CodeError, DeriveKind, EnvKey, ImportKind, Opcode, Operand, PicDefsRow, Plan,
    PlanError, Stdlib,
};
use alloc::vec::Vec;
mod validate;
use core::ops::Range;
pub use validate::validate_view_in_def;
use validate::{validate_def_rows, validate_pic_uses_and_dag, validate_sdui_exports};

/// Maximum static `ComponentDef` DAG call depth (`LLP 1227.003` D1.5 / `LLP 1228.002` D2.1).
pub const MAX_DEF_DEPTH: usize = 16;

/// Number of [`ImportKind`] variants.
pub const IMPORT_KIND_COUNT: usize = ImportKind::ALL.len();

/// Resolved slice bounds for one definition (`def_id == 0` is `Root`, `def_id >= 1` is a PIC def).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DefSlices {
    /// Owning definition id (`0` = `Root`).
    pub def_id: u32,
    /// Byte slice inside `plan.code`.
    pub code: (usize, usize),
    /// Slice inside `plan.slots`.
    pub slots: (usize, usize),
    /// Slice inside `plan.derives`.
    pub derives: (usize, usize),
    /// Slice inside `plan.resources`.
    pub resources: (usize, usize),
    /// Slice inside `plan.mutations`.
    pub mutations: (usize, usize),
    /// Slice inside `plan.mutation_refreshes`.
    pub mutation_refreshes: (usize, usize),
    /// Slice inside `plan.args`.
    pub args: (usize, usize),
    /// Slice inside `plan.actions`.
    pub actions: (usize, usize),
    /// Slice inside `plan.params`.
    pub params: (usize, usize),
    /// Slice inside `plan.writes`.
    pub writes: (usize, usize),
    /// Slice inside `plan.timers`.
    pub timers: (usize, usize),
    /// Slice inside `plan.regions`.
    pub regions: (usize, usize),
    /// Slice inside `plan.arms`.
    pub arms: (usize, usize),
    /// Slice inside `plan.nodes`.
    pub nodes: (usize, usize),
    /// Slice inside `plan.view`.
    pub view: (usize, usize),
    /// Slice inside `plan.bindings`.
    pub bindings: (usize, usize),
    /// Slice inside `plan.looks`.
    pub looks: (usize, usize),
    /// Slice inside `plan.handlers`.
    pub handlers: (usize, usize),
    /// Slice inside `plan.component_uses`.
    pub component_uses: (usize, usize),
    /// Slice inside `plan.collection_set_fields`.
    pub collection_set_fields: (usize, usize),
    /// Slice inside `plan.collection_writes`.
    pub collection_writes: (usize, usize),
    /// Slice inside `plan.slot_outlets`.
    pub slot_outlets: (usize, usize),
    /// Slice inside `plan.slot_fills`.
    pub slot_fills: (usize, usize),
    /// Slice inside `plan.chrome_fills`.
    pub chrome_fills: (usize, usize),
    /// Slice inside `plan.event_param_maps`.
    pub event_param_maps: (usize, usize),
    /// Slice inside `plan.component_event_bindings`.
    pub component_event_bindings: (usize, usize),
    /// Slice inside `plan.context_providers`.
    pub context_providers: (usize, usize),
}

impl DefSlices {
    /// Convert a `(start, end)` pair into a `Range<usize>`.
    #[inline]
    pub const fn range(bounds: (usize, usize)) -> Range<usize> {
        bounds.0..bounds.1
    }

    /// Length of a `(start, end)` slice.
    #[inline]
    pub const fn len(bounds: (usize, usize)) -> usize {
        bounds.1.saturating_sub(bounds.0)
    }

    /// Compute the slice bounds of `def_id` in `plan`.
    pub fn of(plan: &Plan, def_id: u32) -> Option<Self> {
        if plan.pic_defs.is_empty() {
            if def_id != 0 {
                return None;
            }
            return Some(Self {
                def_id: 0,
                code: (0, plan.code.len()),
                slots: (0, plan.slots.len()),
                derives: (0, plan.derives.len()),
                resources: (0, plan.resources.len()),
                mutations: (0, plan.mutations.len()),
                mutation_refreshes: (0, plan.mutation_refreshes.len()),
                args: (0, plan.args.len()),
                actions: (0, plan.actions.len()),
                params: (0, plan.params.len()),
                writes: (0, plan.writes.len()),
                timers: (0, plan.timers.len()),
                regions: (0, plan.regions.len()),
                arms: (0, plan.arms.len()),
                nodes: (0, plan.nodes.len()),
                view: (0, plan.view.len()),
                bindings: (0, plan.bindings.len()),
                looks: (0, plan.looks.len()),
                handlers: (0, plan.handlers.len()),
                component_uses: (0, plan.component_uses.len()),
                collection_set_fields: (0, plan.collection_set_fields.len()),
                collection_writes: (0, plan.collection_writes.len()),
                slot_outlets: (0, plan.slot_outlets.len()),
                slot_fills: (0, plan.slot_fills.len()),
                chrome_fills: (0, plan.chrome_fills.len()),
                event_param_maps: (0, plan.event_param_maps.len()),
                component_event_bindings: (0, plan.component_event_bindings.len()),
                context_providers: (0, plan.context_providers.len()),
            });
        }
        let d = def_id as usize;
        let cur = plan.pic_defs.get(d)?;
        let prev = d.checked_sub(1).and_then(|p| plan.pic_defs.get(p));
        let pair = |f: fn(&PicDefsRow) -> u32| -> (usize, usize) {
            (prev.map_or(0, f) as usize, f(cur) as usize)
        };
        Some(Self {
            def_id,
            code: pair(|r| r.code_end),
            slots: pair(|r| r.slots_end),
            derives: pair(|r| r.derives_end),
            resources: pair(|r| r.resources_end),
            mutations: pair(|r| r.mutations_end),
            mutation_refreshes: pair(|r| r.mutation_refreshes_end),
            args: pair(|r| r.args_end),
            actions: pair(|r| r.actions_end),
            params: pair(|r| r.params_end),
            writes: pair(|r| r.writes_end),
            timers: pair(|r| r.timers_end),
            regions: pair(|r| r.regions_end),
            arms: pair(|r| r.arms_end),
            nodes: pair(|r| r.nodes_end),
            view: pair(|r| r.view_end),
            bindings: pair(|r| r.bindings_end),
            looks: pair(|r| r.looks_end),
            handlers: pair(|r| r.handlers_end),
            component_uses: pair(|r| r.component_uses_end),
            collection_set_fields: pair(|r| r.collection_set_fields_end),
            collection_writes: pair(|r| r.collection_writes_end),
            slot_outlets: pair(|r| r.slot_outlets_end),
            slot_fills: pair(|r| r.slot_fills_end),
            chrome_fills: pair(|r| r.chrome_fills_end),
            event_param_maps: pair(|r| r.event_param_maps_end),
            component_event_bindings: pair(|r| r.component_event_bindings_end),
            context_providers: pair(|r| r.context_providers_end),
        })
    }
}

/// Kind-partitioned O(1) import lookup table for one PIC definition (`def_id >= 1`).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct DefImportsTable {
    /// Start/len ranges inside `plan.def_imports` indexed by `ImportKind as usize`.
    pub ranges: [(u32, u32); IMPORT_KIND_COUNT],
}

impl DefImportsTable {
    /// Count of imports of `kind` for this definition.
    #[inline]
    pub const fn count(&self, kind: ImportKind) -> usize {
        self.ranges[kind as usize].1 as usize
    }

    /// Resolve a 0-based kind-local `index` to its global target id in `plan.def_imports`.
    #[inline]
    pub fn resolve(&self, plan: &Plan, kind: ImportKind, index: u32) -> Option<u32> {
        let (start, len) = self.ranges[kind as usize];
        if index >= len {
            return None;
        }
        plan.def_imports
            .get((start + index) as usize)
            .map(|r| r.target)
    }

    /// Slice of global target rows for `kind`.
    #[inline]
    pub fn slice<'a>(&self, plan: &'a Plan, kind: ImportKind) -> &'a [crate::DefImportsRow] {
        let (start, len) = self.ranges[kind as usize];
        let s = start as usize;
        let e = s + len as usize;
        &plan.def_imports[s..e]
    }
}

/// Build the per-def kind-partitioned import index for every def in `plan`.
pub fn build_imports_index(plan: &Plan) -> Result<Vec<DefImportsTable>, PlanError> {
    let mut out = Vec::with_capacity(plan.pic_defs.len());
    for (di, def) in plan.pic_defs.iter().enumerate() {
        let mut tbl = DefImportsTable::default();
        if di == 0 {
            if !def.imports.is_empty() {
                return Err(PlanError::BadReference {
                    table: "pic_defs",
                    row: 0,
                    field: "imports",
                });
            }
            out.push(tbl);
            continue;
        }
        let start = def.imports.start as usize;
        let end = start + def.imports.len as usize;
        if end > plan.def_imports.len() {
            return Err(PlanError::BadReference {
                table: "pic_defs",
                row: di as u32,
                field: "imports",
            });
        }
        let mut prev_kind: Option<u8> = None;
        let mut prev_target: Option<u32> = None;
        for (offset, row) in plan.def_imports[start..end].iter().enumerate() {
            let k = row.kind as u8;
            let abs = (start + offset) as u32;
            if let Some(pk) = prev_kind {
                if k < pk {
                    return Err(PlanError::BadReference {
                        table: "def_imports",
                        row: abs,
                        field: "kind",
                    });
                }
                if k == pk {
                    if let Some(pt) = prev_target {
                        if row.target == pt {
                            return Err(PlanError::BadReference {
                                table: "def_imports",
                                row: abs,
                                field: "target",
                            });
                        }
                    }
                }
            }
            if !import_target_valid(plan, row.kind, row.target) {
                return Err(PlanError::BadReference {
                    table: "def_imports",
                    row: abs,
                    field: "target",
                });
            }
            let slot = &mut tbl.ranges[k as usize];
            if slot.1 == 0 {
                slot.0 = abs;
            }
            slot.1 += 1;
            prev_kind = Some(k);
            prev_target = Some(row.target);
        }
        out.push(tbl);
    }
    Ok(out)
}

fn import_target_valid(plan: &Plan, kind: ImportKind, target: u32) -> bool {
    let t = target as usize;
    match kind {
        ImportKind::Str => t < plan.strings.len(),
        ImportKind::Data => t <= plan.data.len(),
        ImportKind::Type => t < plan.types.len(),
        ImportKind::Def => t >= 1 && t < plan.pic_defs.len(),
        ImportKind::Collection => t < plan.collections.len(),
        ImportKind::Source => t < plan.sources.len(),
        ImportKind::Fetch => t < plan.fetches.len(),
        ImportKind::Route => t < plan.routes.len(),
        ImportKind::Context => target <= u16::MAX as u32,
        ImportKind::Stack => t < plan.stacks.len(),
        ImportKind::ThemeToken => t < plan.theme.len(),
        ImportKind::Icon => t < plan.icons.len(),
        ImportKind::Keyframes => t < plan.keyframes.len(),
    }
}

impl Plan {
    /// Total definition count (`1` when `pic_defs` is absent, else `pic_defs.len()`).
    #[inline]
    pub fn def_count(&self) -> u32 {
        if self.pic_defs.is_empty() {
            1
        } else {
            self.pic_defs.len() as u32
        }
    }

    /// Borrow the code byte pool slice belonging to `def_id`.
    #[inline]
    pub fn def_code_slice(&self, def_id: u32) -> &[u8] {
        let Some(slices) = DefSlices::of(self, def_id) else {
            return &[];
        };
        &self.code[slices.code.0..slices.code.1]
    }

    /// Borrow one def-relative [`Code`] body inside `def_id`.
    #[inline]
    pub fn code_in_def(&self, def_id: u32, code: Code) -> &[u8] {
        let pool = self.def_code_slice(def_id);
        let s = code.offset as usize;
        let e = s + code.len as usize;
        &pool[s..e]
    }
}

/// Validate a Format-7 PIC plan (`!plan.pic_defs.is_empty()`), enforcing:
/// 1. Canonical absence (`pic_defs.len() >= 2`; legacy `component_defs` empty);
/// 2. Monotonic exhaustive prefix-sum slicing over `code` and every `def_sliced` table;
/// 3. Strict 0-based def-local addressing + kind-partitioned `def_imports` on `def_id >= 1`;
/// 4. Per-def linear pre-order `view` stream validation (`SlotOutlet`, `SlotFill`, `ChromeFill`);
/// 5. Kahn topological longest-path DAG check (`<= MAX_DEF_DEPTH = 16`) from `Root` and every `exported` def.
pub(crate) fn validate_pic_admitted<const ADMITTED: u128, const STRICT: bool>(
    plan: &Plan,
) -> Result<(), PlanError> {
    if !plan.component_defs.is_empty() {
        return Err(PlanError::BadReference {
            table: "component_defs",
            row: 0,
            field: "pic_defs_conflict",
        });
    }
    if plan.pic_defs.len() < 2 {
        return Err(PlanError::BadReference {
            table: "pic_defs",
            row: 0,
            field: "count",
        });
    }
    plan.validate_root_global_admitted::<ADMITTED, STRICT>()?;
    validate_slice_monotonicity(plan)?;
    let imports = build_imports_index(plan)?;

    for di in 0..plan.pic_defs.len() {
        let def_id = di as u32;
        let s = DefSlices::of(plan, def_id).expect("valid def_id");
        let imp = &imports[di];
        validate_def_header(plan, def_id, &s)?;
        validate_def_rows(plan, def_id, &s, imp)?;
        validate_view_in_def(plan, def_id, &s)?;
    }

    validate_pic_uses_and_dag(plan, &imports)?;
    validate_sdui_exports(plan)?;
    if (ADMITTED & (1u128 << table_id::TYPES)) != 0 {
        plan.validate_base_globals_for_pic::<ADMITTED>()?;
    }
    Ok(())
}

fn check_mono(
    plan: &Plan,
    field: &'static str,
    total: usize,
    get: fn(&PicDefsRow) -> u32,
) -> Result<(), PlanError> {
    let mut prev = 0u32;
    for (i, row) in plan.pic_defs.iter().enumerate() {
        let cur = get(row);
        if cur < prev || cur as usize > total {
            return Err(PlanError::BadReference {
                table: "pic_defs",
                row: i as u32,
                field,
            });
        }
        prev = cur;
    }
    if prev as usize != total {
        return Err(PlanError::BadReference {
            table: "pic_defs",
            row: (plan.pic_defs.len() - 1) as u32,
            field,
        });
    }
    Ok(())
}

fn validate_slice_monotonicity(plan: &Plan) -> Result<(), PlanError> {
    check_mono(plan, "code_end", plan.code.len(), |r| r.code_end)?;
    check_mono(plan, "slots_end", plan.slots.len(), |r| r.slots_end)?;
    check_mono(plan, "derives_end", plan.derives.len(), |r| r.derives_end)?;
    check_mono(plan, "resources_end", plan.resources.len(), |r| {
        r.resources_end
    })?;
    check_mono(plan, "mutations_end", plan.mutations.len(), |r| {
        r.mutations_end
    })?;
    check_mono(
        plan,
        "mutation_refreshes_end",
        plan.mutation_refreshes.len(),
        |r| r.mutation_refreshes_end,
    )?;
    check_mono(plan, "args_end", plan.args.len(), |r| r.args_end)?;
    check_mono(plan, "actions_end", plan.actions.len(), |r| r.actions_end)?;
    check_mono(plan, "params_end", plan.params.len(), |r| r.params_end)?;
    check_mono(plan, "writes_end", plan.writes.len(), |r| r.writes_end)?;
    check_mono(plan, "timers_end", plan.timers.len(), |r| r.timers_end)?;
    check_mono(plan, "regions_end", plan.regions.len(), |r| r.regions_end)?;
    check_mono(plan, "arms_end", plan.arms.len(), |r| r.arms_end)?;
    check_mono(plan, "nodes_end", plan.nodes.len(), |r| r.nodes_end)?;
    check_mono(plan, "view_end", plan.view.len(), |r| r.view_end)?;
    check_mono(plan, "bindings_end", plan.bindings.len(), |r| {
        r.bindings_end
    })?;
    check_mono(plan, "looks_end", plan.looks.len(), |r| r.looks_end)?;
    check_mono(plan, "handlers_end", plan.handlers.len(), |r| {
        r.handlers_end
    })?;
    check_mono(plan, "component_uses_end", plan.component_uses.len(), |r| {
        r.component_uses_end
    })?;
    check_mono(
        plan,
        "collection_set_fields_end",
        plan.collection_set_fields.len(),
        |r| r.collection_set_fields_end,
    )?;
    check_mono(
        plan,
        "collection_writes_end",
        plan.collection_writes.len(),
        |r| r.collection_writes_end,
    )?;
    check_mono(plan, "slot_outlets_end", plan.slot_outlets.len(), |r| {
        r.slot_outlets_end
    })?;
    check_mono(plan, "slot_fills_end", plan.slot_fills.len(), |r| {
        r.slot_fills_end
    })?;
    check_mono(plan, "chrome_fills_end", plan.chrome_fills.len(), |r| {
        r.chrome_fills_end
    })?;
    check_mono(
        plan,
        "event_param_maps_end",
        plan.event_param_maps.len(),
        |r| r.event_param_maps_end,
    )?;
    check_mono(
        plan,
        "component_event_bindings_end",
        plan.component_event_bindings.len(),
        |r| r.component_event_bindings_end,
    )?;
    check_mono(
        plan,
        "context_providers_end",
        plan.context_providers.len(),
        |r| r.context_providers_end,
    )?;
    Ok(())
}

fn validate_def_header(plan: &Plan, def_id: u32, s: &DefSlices) -> Result<(), PlanError> {
    let d = &plan.pic_defs[def_id as usize];
    let bad = |field: &'static str| PlanError::BadReference {
        table: "pic_defs",
        row: def_id,
        field,
    };
    let n_derives = DefSlices::len(s.derives) as u32;
    let n_actions = DefSlices::len(s.actions) as u32;
    if d.props_end > d.contexts_end
        || d.contexts_end > d.slot_params_end
        || d.slot_params_end > d.ordinary_derives_end
        || d.ordinary_derives_end > n_derives
    {
        return Err(bad("ordinary_derives_end"));
    }
    if d.events_end > n_actions {
        return Err(bad("events_end"));
    }
    if let Some(a11y) = d.a11y_text_derive {
        if a11y.0 >= n_derives {
            return Err(bad("a11y_text_derive"));
        }
    }
    // Check DeriveKind matches the contiguous partition boundaries.
    for (local_i, row) in plan.derives[DefSlices::range(s.derives)].iter().enumerate() {
        let i = local_i as u32;
        let ok = if i < d.props_end {
            row.kind == DeriveKind::Prop
        } else if i < d.contexts_end {
            row.kind == DeriveKind::Context
        } else if i < d.slot_params_end {
            row.kind == DeriveKind::SlotParam
        } else if i < d.ordinary_derives_end {
            matches!(row.kind, DeriveKind::Ordinary | DeriveKind::SharingThunk)
        } else {
            row.kind == DeriveKind::EventGuard
        };
        if !ok {
            return Err(PlanError::BadReference {
                table: "derives",
                row: (s.derives.0 + local_i) as u32,
                field: "kind",
            });
        }
    }
    Ok(())
}

#[inline]
pub(super) fn check_local_idx(
    idx: u32,
    len: usize,
    table: &'static str,
    row: usize,
    field: &'static str,
) -> Result<(), PlanError> {
    if (idx as usize) >= len {
        return Err(PlanError::BadReference {
            table,
            row: row as u32,
            field,
        });
    }
    Ok(())
}

#[inline]
pub(super) fn check_local_range(
    start: u32,
    len: u32,
    cap: usize,
    table: &'static str,
    row: usize,
    field: &'static str,
) -> Result<(), PlanError> {
    if (start as u64) + (len as u64) > cap as u64 {
        return Err(PlanError::BadReference {
            table,
            row: row as u32,
            field,
        });
    }
    Ok(())
}

#[inline]
pub(super) fn check_str_ref(
    plan: &Plan,
    def_id: u32,
    imp: &DefImportsTable,
    idx: u32,
    table: &'static str,
    row: usize,
    field: &'static str,
) -> Result<(), PlanError> {
    let cap = if def_id == 0 {
        plan.strings.len()
    } else {
        imp.count(ImportKind::Str)
    };
    check_local_idx(idx, cap, table, row, field)
}

#[inline]
pub(super) fn check_type_ref(
    plan: &Plan,
    def_id: u32,
    imp: &DefImportsTable,
    idx: u32,
    table: &'static str,
    row: usize,
    field: &'static str,
) -> Result<(), PlanError> {
    let cap = if def_id == 0 {
        plan.types.len()
    } else {
        imp.count(ImportKind::Type)
    };
    check_local_idx(idx, cap, table, row, field)
}

#[inline]
pub(super) fn check_data_ref(
    plan: &Plan,
    def_id: u32,
    imp: &DefImportsTable,
    b: crate::Bytes,
    table: &'static str,
    row: usize,
    field: &'static str,
) -> Result<(), PlanError> {
    if def_id == 0 {
        if (b.offset as u64) + (b.len as u64) > plan.data.len() as u64 {
            return Err(PlanError::BadReference {
                table,
                row: row as u32,
                field,
            });
        }
    } else if b.len != 0 {
        // In PIC defs, non-empty data references index `ImportKind::Data` via `offset`.
        check_local_idx(b.offset, imp.count(ImportKind::Data), table, row, field)?;
    }
    Ok(())
}

/// Validate one def-relative [`Code`] range inside `def_id` (`0` = Root, `>= 1` = PIC def).
pub fn check_code_in_def(
    plan: &Plan,
    def_id: u32,
    s: &DefSlices,
    imp: &DefImportsTable,
    c: Code,
) -> Result<(), CodeError> {
    let pool = &plan.code[s.code.0..s.code.1];
    let start = c.offset as usize;
    let end = start
        .checked_add(c.len as usize)
        .filter(|&e| e <= pool.len())
        .ok_or(CodeError::Truncated { pc: 0 })?;
    let bytes = &pool[start..end];
    if bytes.is_empty() {
        return Err(CodeError::Empty);
    }
    let mut r = Reader::new(bytes);
    let mut last = None;
    let mut boundaries: Vec<usize> = Vec::new();
    let mut jumps: Vec<(usize, u32)> = Vec::new();
    let mut bodies: Vec<(usize, usize)> = Vec::new();

    while !r.is_empty() {
        let pc = r.position();
        boundaries.push(pc);
        let b = r.u8().map_err(|_| CodeError::Truncated { pc })?;
        let op = Opcode::from_wire(b).ok_or(CodeError::UnknownOpcode { pc, byte: b })?;
        for operand in op.operands() {
            match operand {
                Operand::U8 => {
                    r.u8().map_err(|_| CodeError::Truncated { pc })?;
                }
                Operand::U16 => {
                    let v = r.u16().map_err(|_| CodeError::Truncated { pc })?;
                    if op == Opcode::CollectionWrite
                        && (v as usize) >= DefSlices::len(s.collection_writes)
                    {
                        return Err(CodeError::BadIndex {
                            pc,
                            table: "collection_writes",
                            index: u32::from(v),
                        });
                    }
                }
                Operand::U32 => {
                    let v = r.u32().map_err(|_| CodeError::Truncated { pc })?;
                    if matches!(
                        op,
                        Opcode::Jump
                            | Opcode::JumpIfFalse
                            | Opcode::JumpIfNone
                            | Opcode::Map
                            | Opcode::Filter
                    ) {
                        jumps.push((pc, v));
                    }
                    if matches!(op, Opcode::Map | Opcode::Filter) {
                        bodies.push((pc, v as usize));
                    }
                }
                Operand::F64 => {
                    let v = r.f64().map_err(|_| CodeError::Truncated { pc })?;
                    if !v.is_finite() {
                        return Err(CodeError::NonFinite { pc });
                    }
                }
                Operand::Str => {
                    let v = r.u32().map_err(|_| CodeError::Truncated { pc })?;
                    let cap = if def_id == 0 {
                        plan.strings.len()
                    } else {
                        imp.count(ImportKind::Str)
                    };
                    if (v as usize) >= cap {
                        return Err(CodeError::BadIndex {
                            pc,
                            table: "strings",
                            index: v,
                        });
                    }
                }
                Operand::Enum(name) => {
                    let v = r.u8().map_err(|_| CodeError::Truncated { pc })?;
                    let ok = match *name {
                        "Stdlib" => Stdlib::from_wire(v).is_some(),
                        "EnvKey" => EnvKey::from_wire(v).is_some(),
                        _ => false,
                    };
                    if !ok {
                        return Err(CodeError::BadEnum { pc, name, value: v });
                    }
                }
                Operand::Idx(table) => {
                    let v = r.u32().map_err(|_| CodeError::Truncated { pc })?;
                    let cap = match *table {
                        "slots" => DefSlices::len(s.slots),
                        "derives" => DefSlices::len(s.derives),
                        "resources" => DefSlices::len(s.resources),
                        "mutations" => DefSlices::len(s.mutations),
                        "types" => {
                            if def_id == 0 {
                                plan.types.len()
                            } else {
                                imp.count(ImportKind::Type)
                            }
                        }
                        _ => 0,
                    };
                    if (v as usize) >= cap {
                        return Err(CodeError::BadIndex {
                            pc,
                            table,
                            index: v,
                        });
                    }
                }
            }
        }
        last = Some(op);
    }
    if last != Some(Opcode::Return) {
        return Err(CodeError::NoReturn);
    }
    boundaries.push(bytes.len());
    for &(pc, target) in &jumps {
        let t = target as usize;
        if t <= pc || boundaries.binary_search(&t).is_err() {
            return Err(CodeError::BadJump { pc, target });
        }
    }
    for &(b, bend) in &bodies {
        for &(pc, target) in &jumps {
            let t = target as usize;
            let inside = b < pc && pc < bend;
            if (inside && t > bend) || (!inside && b < t && t < bend) {
                return Err(CodeError::BadJump { pc, target });
            }
        }
    }
    Ok(())
}

pub(super) fn check_code_field(
    plan: &Plan,
    def_id: u32,
    s: &DefSlices,
    imp: &DefImportsTable,
    c: Code,
    table: &'static str,
    row: usize,
    field: &'static str,
) -> Result<(), PlanError> {
    let pool_len = DefSlices::len(s.code) as u64;
    if (c.offset as u64) + (c.len as u64) > pool_len {
        return Err(PlanError::BadReference {
            table,
            row: row as u32,
            field,
        });
    }
    check_code_in_def(plan, def_id, s, imp, c).map_err(|e| e.at(table, row as u32, field))
}
