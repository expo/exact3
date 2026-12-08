//! Strict position-independent def-local `ComponentDef` ABI (`pic_defs`),
//! `def_imports` resolution, per-def pre-order `view` validation, and Kahn
//! longest-path DAG enforcement (`LLP 1228.002` D1 / D2.1 / D4.1).
//!
//! `def_id == 0` (`Root`, implicit when `pic_defs` is absent) always addresses
//! global pools directly (`0 B` in `apps/hello`). Every `def_id >= 1` addresses
//! strictly via 0-based def-local slices and kind-partitioned `def_imports`.

use crate::bytes::Reader;
use crate::{
    Code, CodeError, DeriveKind, EnvKey, ImportKind, Opcode, Operand, Plan, PlanError, Stdlib,
};
use alloc::collections::BTreeSet;
use alloc::vec::Vec;
mod validate;
pub use crate::generated::DefSlices;
pub use validate::validate_view_in_def;
use validate::{validate_def_rows, validate_pic_uses_and_dag, validate_sdui_exports};

/// Maximum static `ComponentDef` DAG call depth (`LLP 1227.003` D1.5 / `LLP 1228.002` D2.1).
pub const MAX_DEF_DEPTH: usize = 16;

/// Number of [`ImportKind`] variants.
pub const IMPORT_KIND_COUNT: usize = ImportKind::ALL.len();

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
        let mut seen_targets: BTreeSet<u32> = BTreeSet::new();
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
                if k != pk {
                    seen_targets.clear();
                }
            }
            if !seen_targets.insert(row.target) {
                return Err(PlanError::BadReference {
                    table: "def_imports",
                    row: abs,
                    field: "target",
                });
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
        }
        out.push(tbl);
    }
    Ok(out)
}

fn import_target_valid(plan: &Plan, kind: ImportKind, target: u32) -> bool {
    let t = target as usize;
    match kind {
        ImportKind::Str => t < plan.strings.len(),
        ImportKind::Data => t < plan.data.len(),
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
        ImportKind::SessionSlot => {
            t < plan
                .pic_defs
                .first()
                .map_or(plan.slots.len(), |d| d.slots_end as usize)
        }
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
    DefSlices::validate_monotonic(plan)?;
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
    plan.validate_base_globals_for_pic::<ADMITTED>()?;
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
        // In PIC defs, non-empty data references index `ImportKind::Data` via `offset`
        // and must stay within `plan.data` for the full slice length (`LLP 1229.003` D2.3).
        let Some(data_offset) = imp.resolve(plan, ImportKind::Data, b.offset) else {
            return Err(PlanError::BadReference {
                table,
                row: row as u32,
                field,
            });
        };
        if (data_offset as u64) + (b.len as u64) > plan.data.len() as u64 {
            return Err(PlanError::BadReference {
                table,
                row: row as u32,
                field,
            });
        }
    } else if b.offset != 0 {
        return Err(PlanError::BadReference {
            table,
            row: row as u32,
            field,
        });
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
    let mut jumps: Vec<(usize, usize, u32)> = Vec::new();
    let mut bodies: Vec<(usize, usize, u32)> = Vec::new();

    while !r.is_empty() {
        let inst_idx = boundaries.len();
        let pc = r.position();
        boundaries.push(pc);
        let b = r.u8().map_err(|_| CodeError::Truncated { pc })?;
        let op = Opcode::from_wire(b).ok_or(CodeError::UnknownOpcode { pc, byte: b })?;
        for operand in op.operands() {
            match operand {
                Operand::U8 => {
                    let v = r.u8().map_err(|_| CodeError::Truncated { pc })?;
                    if let Some((name, max)) = match op {
                        Opcode::FloatToInt => Some(("FloatToIntMode", 2)),
                        Opcode::ResourcePhase => Some(("ResourcePhase", 7)),
                        Opcode::MutationPhase => Some(("MutationPhase", 5)),
                        Opcode::MutationPhaseKeyed => Some(("MutationPhaseKeyed", 2)),
                        Opcode::StringScalarCompare => Some(("StringScalarCompare", 3)),
                        _ => None,
                    } {
                        if v > max {
                            return Err(CodeError::BadEnum { pc, name, value: v });
                        }
                    }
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
                    if op == Opcode::Emit {
                        let events_cap = plan
                            .pic_defs
                            .get(def_id as usize)
                            .map_or(DefSlices::len(s.actions) as u32, |d| d.events_end);
                        if u32::from(v) >= events_cap {
                            return Err(CodeError::BadIndex {
                                pc,
                                table: "actions",
                                index: u32::from(v),
                            });
                        }
                    }
                }
                Operand::U32 => {
                    let v = r.u32().map_err(|_| CodeError::Truncated { pc })?;
                    if matches!(op, Opcode::Jump | Opcode::JumpIfFalse | Opcode::JumpIfNone) {
                        jumps.push((inst_idx, pc, v));
                    }
                    if matches!(op, Opcode::Map | Opcode::Filter) {
                        bodies.push((inst_idx, pc, v));
                    }
                    if matches!(op, Opcode::LoadSessionSlot | Opcode::StoreSessionSlot) {
                        let cap = if def_id == 0 {
                            plan.pic_defs
                                .first()
                                .map_or(plan.slots.len(), |d| d.slots_end as usize)
                        } else {
                            imp.count(ImportKind::SessionSlot)
                        };
                        if (v as usize) >= cap {
                            return Err(CodeError::BadIndex {
                                pc,
                                table: "slots",
                                index: v,
                            });
                        }
                    }
                }
                Operand::F64 => {
                    let v = r.f64().map_err(|_| CodeError::Truncated { pc })?;
                    if !v.is_finite() {
                        return Err(CodeError::NonFinite { pc });
                    }
                    if op == Opcode::Int
                        && (crate::numeric::trunc_f64(v) != v
                            || v < crate::numeric::I53_MIN as f64
                            || v > crate::numeric::I53_MAX as f64)
                    {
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
    crate::check_jumps_and_callbacks(&boundaries, &jumps, &bodies)?;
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
