//! Clean Format-7-only Contract Slate compiler middle end (`LLP 1228.003` D1–D2).
//!
//! Three strict non-overlapping passes (`CST -> per-def typed HIR -> closed DefIr -> Format-7 Plan`)
//! with zero `thread_local!` mutable statics (`P12`), zero Format-6 flattener, compositional
//! `ComponentA11ySummary`, bounded `fragment` inlining (`<= 256` nodes with auto-promotion),
//! sequential-to-SSA `StoreLocal`/`AbortTurn` lowering, independent HIR-sourced Lean `LowerCheck`
//! oracle, and incremental per-def PIC caching.

#![forbid(unsafe_code)]

pub mod a11y;
pub mod cst;
pub mod def_ir;
pub mod emit;
pub mod hir;
pub mod lean_oracle;
mod lexer;
mod parser;
mod parser_body;
pub mod session;
pub mod ssa;

pub use contract_hir_api as hir_api;
pub use cst::{parse_module, CstSink, SlateDiag, SlateModule};
pub use def_ir::{lower_hir_to_def_ir, DefIrProgram, MAX_FRAGMENT_INLINE_NODES};
pub use emit::emit_format7_plan;
pub use hir::{check_modules, check_no_holes, HirProgram};
pub use lean_oracle::{eval_hir_handler, print_lean_from_hir, verify_hir_vs_plan_turn};
pub use session::{BuildStats, CompilerSession};

use contract_hir_api::{DesignInput, ModuleId};
use exact_plan::Plan;
use std::collections::BTreeMap;

/// Returns true iff `source` declares the transitional Contract Slate dialect header
/// (`// slate` on the first non-blank line) during staged cutover (`LLP 1228.003` D1.2).
pub fn is_slate_source(source: &str) -> bool {
    for line in source.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        return trimmed == "// slate" || trimmed.starts_with("// slate ");
    }
    false
}

/// Typecheck a single Contract Slate module (recording any `?` holes without failing `check`).
pub fn check_source(source: &str) -> Result<HirProgram, Vec<SlateDiag>> {
    let m = parse_module(ModuleId(0), source, None)?;
    let mut map = BTreeMap::new();
    map.insert("app.contract".to_string(), m);
    check_modules(&map, "app.contract", &DesignInput::default())
}

/// Compile a single Contract Slate module directly into a validated Format-7 [`Plan`].
pub fn compile_source(source: &str) -> Result<Plan, Vec<SlateDiag>> {
    let hir = check_source(source)?;
    let ir = lower_hir_to_def_ir(&hir, &DesignInput::default())?;
    emit_format7_plan(&ir)
}

/// Compile a single Contract Slate module AND return both its Format-7 [`Plan`] and
/// its independent HIR-sourced Lean 4 oracle text in one compilation pass (`LLP 1228.003` D2).
pub fn compile_with_oracle(source: &str) -> Result<(HirProgram, Plan, String), Vec<SlateDiag>> {
    let hir = check_source(source)?;
    let lean = print_lean_from_hir(&hir);
    let ir = lower_hir_to_def_ir(&hir, &DesignInput::default())?;
    let plan = emit_format7_plan(&ir)?;
    Ok((hir, plan, lean))
}
