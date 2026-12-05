//! Direct lowering from bounded-TSX `contract_syntax::File` through Exact's real
//! `contract_types`, `contract_analyze` (`analyze-read-after-assign` Q9), and
//! `contract_lower` into `1210.002` Phase 1's shared `exact_plan::Plan` IR.

use crate::error::{CompileError, TsxError};
use contract_lower::{CaptureSites, Profile, Sites};
use contract_syntax::File;
use exact_plan::Plan;

/// Declarative presentation mode for a bounded-TSX route entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RoutePresentation {
    /// Standard stack push.
    Push,
    /// Modal sheet presentation.
    Sheet,
    /// Full-screen modal presentation.
    FullScreen,
}

/// Declarative route metadata parsed from bounded-TSX `routes` tables.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RouteMeta {
    /// Route name matching `RoutesDecl::rows`.
    pub name: String,
    /// Presentation mode (`Push`, `Sheet`, `FullScreen`).
    pub presentation: RoutePresentation,
    /// Whether unsaved changes guard back/dismiss navigation.
    pub back_guarded: bool,
    /// Optional declarative redirect target.
    pub redirect: Option<String>,
}

/// Result of parsing a bounded-TSX file into Exact's AST.
#[derive(Debug, Clone, PartialEq)]
pub struct ParsedTsx {
    /// Standard `contract_syntax::File` AST shared with Contract's compiler passes.
    pub file: File,
    /// Declarative route presentation/guard metadata.
    pub route_meta: Vec<RouteMeta>,
}

/// Result of compiling a bounded-TSX file to `exact_plan::Plan`.
#[derive(Debug, Clone)]
pub struct CompiledTsx {
    /// Lowered `1210.002` Phase 1 Plan IR.
    pub plan: Plan,
    /// Optional P19 site table when compiled with `CaptureSites::Mapped`.
    pub sites: Option<Sites>,
    /// Declarative route metadata from the bounded-TSX frontend.
    pub route_meta: Vec<RouteMeta>,
}

/// Parse bounded-TSX source directly into `contract_syntax::File` + `RouteMeta`.
pub fn parse_tsx(src: &str) -> Result<ParsedTsx, Vec<TsxError>> {
    crate::parser::parse(src)
}

/// Compile bounded-TSX source to `exact_plan::Plan` through Exact's shared compiler passes.
pub fn compile_tsx(src: &str) -> Result<Plan, Vec<CompileError>> {
    compile_tsx_with_sites(src, CaptureSites::None).map(|c| c.plan)
}

/// Compile bounded-TSX source returning both the `exact_plan::Plan` and route metadata.
pub fn compile_tsx_with_meta(src: &str) -> Result<CompiledTsx, Vec<CompileError>> {
    compile_tsx_with_sites(src, CaptureSites::None)
}

/// Compile bounded-TSX source with explicit P19 `CaptureSites` capture mode.
pub fn compile_tsx_with_sites(
    src: &str,
    capture: CaptureSites,
) -> Result<CompiledTsx, Vec<CompileError>> {
    let parsed = parse_tsx(src)
        .map_err(|errs| errs.into_iter().map(CompileError::from).collect::<Vec<_>>())?;
    let (plan, sites) = compile_file(&parsed.file, capture)?;
    Ok(CompiledTsx {
        plan,
        sites,
        route_meta: parsed.route_meta,
    })
}

/// Run Exact's shared `contract_types` -> `contract_analyze` -> `contract_lower` pipeline on a `File`.
pub fn compile_file(
    file: &File,
    capture: CaptureSites,
) -> Result<(Plan, Option<Sites>), Vec<CompileError>> {
    contract_analyze::check_routes_root(file, true).map_err(|e| vec![CompileError::from(e)])?;
    let checked =
        contract_types::check_all(file, capture.is_mapped(), contract_lower::tags::style, None)
            .map_err(|errs| errs.into_iter().map(CompileError::from).collect::<Vec<_>>())?;
    let analysis = contract_analyze::check_all(&checked)
        .map_err(|errs| errs.into_iter().map(CompileError::from).collect::<Vec<_>>())?;
    let (plan, sites) =
        contract_lower::lower_all(&checked, &analysis, None, capture, Profile::Web, None)
            .map_err(|errs| errs.into_iter().map(CompileError::from).collect::<Vec<_>>())?;
    let unused = contract_lower::lint_unused(file);
    if !unused.is_empty() {
        return Err(unused.into_iter().map(CompileError::from).collect());
    }
    Ok((plan, sites))
}

/// Encode `plan` with P19 line/column provenance spans (`def_span`, `call_site_span`) zeroed
/// so cross-syntax comparisons can verify 100% byte-for-byte semantic Plan IR identity even when
/// bounded-TSX and Contract place declarations on different line numbers.
pub fn canonical_plan_bytes(plan: &Plan) -> Vec<u8> {
    let mut normalized = plan.clone();
    for def in &mut normalized.component_defs {
        def.def_span = 0;
    }
    for u in &mut normalized.component_uses {
        u.call_site_span = 0;
    }
    normalized.encode()
}
