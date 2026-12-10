//! Explicit test entry for the retained snapshot semantics and historical trials.
//! Production compilation always enforces the read-after-write refusal.
use crate::CompileError;
use exact_plan::Plan;

/// Hostless exact-layout frame and solver helpers for test suites.
pub use crate::bake::layout::{compute_layout, compute_layout_with_text, Frame};

/// Compile a standalone semantics fixture with only the read-after-write
/// refusal disabled. All other checks and lowering are the compiler's own.
/// The refused reads are returned as warnings for the historical S arm.
pub fn compile_snapshot(src: &str) -> (Result<Plan, CompileError>, Vec<CompileError>) {
    compile_at(src, None)
}

/// The same semantics-only entry, with a fixture's strings and assets.
pub fn compile_snapshot_at(
    src: &str,
    path: &std::path::Path,
) -> (Result<Plan, CompileError>, Vec<CompileError>) {
    compile_at(src, Some(path))
}

fn compile_at(
    src: &str,
    path: Option<&std::path::Path>,
) -> (Result<Plan, CompileError>, Vec<CompileError>) {
    let mut warnings = Vec::new();
    let result = (|| {
        let mut file = contract_syntax::parse(src)?;
        contract_syntax::resolve_clock_timelines(&mut file)?;
        super::params(&mut file)?;
        warnings.extend(super::vars(&mut file)?);
        if !file.uses.is_empty() {
            return super::compile(src);
        }
        super::check_text_profile(&file)?;
        let root = path.and_then(|p| p.parent());
        let strings = match (root, path) {
            (Some(root), Some(path)) => super::strings::load(root, path).map_err(super::first)?,
            _ => None,
        };
        let checked = contract_types::check_all(&file, false, contract_lower::tags::style, strings)
            .map_err(|mut e| CompileError::from(e.remove(0)))?;
        contract_lower::check_collection_port(&file)?;
        let stale = contract_analyze::read_after_assign(&checked);
        warnings.extend(stale.into_iter().map(|e| CompileError {
            pass: "warning",
            ..e.into()
        }));
        if let Err(errors) = contract_analyze::check_all(&checked) {
            if let Some(e) = errors
                .into_iter()
                .find(|e| e.id != "analyze-read-after-assign")
            {
                return Err(e.into());
            }
        }
        let mut lower_warnings = Vec::new();
        let result = contract_lower::lower_all(
            &checked,
            &Default::default(),
            root,
            false,
            contract_lower::Profile::Web,
            Some(&mut lower_warnings),
        )
        .map(|(p, _)| p)
        .map_err(|mut e| CompileError::from(e.remove(0)));
        warnings.extend(lower_warnings.into_iter().map(CompileError::warning));
        result
    })();
    (result, warnings)
}
