//! Clean Format-7-only Contract Slate compiler middle end (`LLP 1228.003` D1–D2).
//!
//! Three strict non-overlapping passes (`CST -> per-def typed HIR -> closed DefIr -> Format-7 Plan`)
//! with zero `thread_local!` mutable statics (`P12`), zero Format-6 flattener, compositional
//! `ComponentA11ySummary`, bounded `fragment` inlining (`<= 256` nodes with auto-promotion),
//! sequential-to-SSA `StoreLocal`/`AbortTurn` lowering, independent HIR-sourced Lean `LowerCheck`
//! oracle, and incremental per-def PIC caching.

#![forbid(unsafe_code)]

pub mod a11y;
mod ast_eq;
pub mod cst;
pub mod def_ir;
pub mod emit;
pub mod fmt;
pub mod hir;
pub mod hir_checks;
pub mod lean_oracle;
mod lexer;
mod parser;
mod parser_body;
mod parser_decls;
mod parser_expr;
mod parser_interp;
pub mod props_table;
pub mod session;
pub mod ssa;

pub use contract_hir_api as hir_api;
pub use cst::{
    parse_module, parse_module_recovering, ByteEdit, CstSink, SlateDiag, SlateFix,
    SlateFixApplicability, SlateModule,
};
pub use def_ir::{lower_hir_to_def_ir, DefIrProgram, MAX_FRAGMENT_INLINE_NODES};
pub use emit::emit_format7_plan;
pub use fmt::{format_slate, verify_formatted_ast, verify_token_equivalence};
pub use hir::{check_modules, check_no_holes, HirProgram};
pub use lean_oracle::{eval_hir_handler, print_lean_from_hir, verify_hir_vs_plan_turn};
pub use session::{BuildStats, CompilerSession};

use contract_hir_api::{DesignInput, ModuleId};
use exact_plan::Plan;
use std::collections::BTreeMap;

/// Returns true iff `source` selects Contract Slate v1 either via an explicit `// slate`
/// pragma or via canonical Slate v1 top-level syntax (`LLP 1229.001` D1/D2):
/// - a top-level block header (`component`, `routes`, `api`, `source`, `collection`, `style`,
///   `tokens`, `preview`, `test`, `assert`) ending in `:` (not `{`),
/// - a top-level `type Name = ...` or `enum Name = ...` binding, or
/// - a top-level `fn name(...) -> Ret = ...` signature.
///
/// Legacy `.contract` files never use trailing `:` on top-level headers, `type Name =`,
/// `enum Name =`, or `fn ... -> ... =`, so standalone `contract::compile(include_str!(...))`
/// dispatches canonical Slate sources automatically without requiring a pragma comment.
pub fn is_slate_source(source: &str) -> bool {
    let mut saw_first_non_blank = false;
    for raw_line in source.lines() {
        let trimmed = raw_line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if !saw_first_non_blank {
            saw_first_non_blank = true;
            if trimmed == "// slate" || trimmed.starts_with("// slate ") {
                return true;
            }
        }
        // Only inspect unindented top-level lines.
        if raw_line.starts_with(' ') || raw_line.starts_with('\t') || trimmed.starts_with("//") {
            continue;
        }
        let code = strip_line_comment(trimmed).trim_end();
        if code.is_empty() {
            continue;
        }
        let body = code.strip_prefix("export ").unwrap_or(code);
        if body.ends_with(':') {
            let head = body
                .split(|c: char| !c.is_ascii_alphanumeric() && c != '_')
                .next()
                .unwrap_or("");
            if matches!(
                head,
                "component"
                    | "routes"
                    | "api"
                    | "source"
                    | "collection"
                    | "style"
                    | "tokens"
                    | "preview"
                    | "test"
                    | "assert"
            ) {
                return true;
            }
        }
        if body.starts_with("type ") && body.contains('=') {
            return true;
        }
        if body.starts_with("fn ")
            && body.contains("->")
            && body.contains('=')
            && !body.ends_with('{')
        {
            return true;
        }
    }
    false
}

/// Strip a `//` line comment without splitting inside `"..."` or `` `...` `` string literals.
fn strip_line_comment(line: &str) -> &str {
    let bytes = line.as_bytes();
    let mut i = 0;
    let mut in_str: Option<u8> = None;
    while i < bytes.len() {
        let b = bytes[i];
        if let Some(q) = in_str {
            if b == b'\\' {
                i += 2;
                continue;
            }
            if b == q {
                in_str = None;
            }
        } else if b == b'"' || b == b'`' {
            in_str = Some(b);
        } else if b == b'/' && bytes.get(i + 1) == Some(&b'/') {
            return &line[..i];
        }
        i += 1;
    }
    line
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
