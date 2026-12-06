use crate::{sources::Sources, CompileError, Manifest, SourceMap};
use contract_lower::{
    termination::{Check, Coverage},
    Bound, CaptureSites, Site, Sites, LIST_STEP_LIMIT,
};
use exact_plan::{Plan, RegionKind};
use std::path::Path;

/// The compiler's termination evidence for an admitted app plan.
#[derive(Default)]
pub struct Termination {
    /// Visits by kind compared to the plan's own body tables.
    pub coverage: Coverage,
    /// Sites with list-step work.
    pub list_sites: usize,
    /// Distinct bytecode sites where a list may be iterated.
    pub list_loops: usize,
    /// Keyed render loops checked.
    pub render_loops: usize,
    /// Largest per-evaluation step bound among the checked sites.
    pub max_list_steps: u64,
    /// Largest per-render row bound across the checked loops.
    pub max_render_rows: u64,
    /// Distinct list types declaring a maximum in the plan.
    pub declared_maxima: usize,
    /// Advisory warnings that keep the fact open.
    pub warnings: Vec<CompileError>,
}

/// Termination evidence for the live app and its manifest entries.
pub struct AppTermination {
    /// The main and each successfully compiled auxiliary entry.
    pub entries: Vec<EntryTermination>,
    /// A manifest, entry or warning placement that could not be checked.
    pub refused: Vec<String>,
}

/// The checked report identified by the manifest entry it belongs to.
pub struct EntryTermination {
    /// Category such as main, widget, activity or watch.
    pub kind: &'static str,
    /// The manifest entry's identifier.
    pub name: String,
    /// The entry source relative to the app directory.
    pub source: String,
    /// Bounds and named findings from this plan.
    pub report: Termination,
}

/// Check the running plan and the same auxiliary entries the manifest build admits.
pub fn check_app_termination(plan: &Plan, app: &Path) -> AppTermination {
    check_app(plan, app, true, CaptureSites::Verification)
}

/// Seed the body coverage check with a pass that skips the render bindings.
#[doc(hidden)]
pub fn check_app_termination_omitting_bindings(plan: &Plan, app: &Path) -> AppTermination {
    check_app(plan, app, false, CaptureSites::Verification)
}

/// Seed an auxiliary entry compile that does not return a source map.
#[doc(hidden)]
pub fn check_app_termination_without_entry_maps(plan: &Plan, app: &Path) -> AppTermination {
    check_app(plan, app, true, CaptureSites::None)
}

fn check_app(
    plan: &Plan,
    app: &Path,
    render_bindings: bool,
    capture: CaptureSites,
) -> AppTermination {
    let source = "app.contract";
    let (report, unplaced) = check_plan(
        plan,
        &app.join(source),
        Check::with_render_bindings(plan, render_bindings),
    );
    let mut entries = vec![EntryTermination {
        kind: "main",
        name: "app".into(),
        source: source.into(),
        report,
    }];
    let mut refused = Vec::new();
    if let Some(error) = unplaced {
        refused.push(format!(
            "Cannot place termination warnings for main entry `app` ({source}): {error}"
        ));
    }
    let errors: Vec<String> = match Manifest::read(app) {
        Ok(manifest) => crate::snapshot::inspect_entries(
            app,
            &manifest,
            capture,
            None,
            None,
            |name, entry, mapped| {
                let check = Check::with_render_bindings(&entry.plan, render_bindings);
                let mut report = summarize(&entry.plan, &check);
                if check.has_warnings() {
                    if let Some(mapped) = mapped {
                        report.warnings = warnings(check, mapped);
                    } else {
                        let kind = entry.declaration.kind();
                        refused.push(format!(
                            "Cannot place termination warnings for {kind} `{name}`: the compiler returned no source map. Run exact verify again."
                        ));
                    }
                }
                entries.push(EntryTermination {
                    kind: entry.declaration.kind(),
                    name: name.into(),
                    source: entry.declaration.source().into(),
                    report,
                });
            },
        )
        .err()
        .into_iter()
        .flatten()
        .map(|error| error.to_string())
        .collect(),
        Err(error) => vec![error],
    };
    refused.extend(errors);
    AppTermination { entries, refused }
}

/// Check the built plan once. The walked plan's source map is needed only to place warnings.
pub fn check_termination(plan: &Plan, path: &Path) -> Result<Termination, String> {
    let (report, unplaced) = check_plan(plan, path, Check::new(plan));
    unplaced.map_or(Ok(report), Err)
}

fn check_plan(plan: &Plan, path: &Path, check: Check<'_>) -> (Termination, Option<String>) {
    let mut report = summarize(plan, &check);
    if check.has_warnings() {
        let map = match source_map(path, plan) {
            Ok(map) => map,
            Err(error) => return (report, Some(error)),
        };
        report.warnings = warnings(check, map.parts());
    }
    (report, None)
}

fn summarize(plan: &Plan, check: &Check<'_>) -> Termination {
    let mut report = Termination {
        coverage: check.coverage(),
        list_loops: check.iteration_sites(),
        ..Termination::default()
    };
    for bound in check.bounds() {
        if bound.steps != Bound::AtMost(0) {
            report.list_sites += 1;
        }
        if let Bound::AtMost(n) = bound.steps {
            if n <= LIST_STEP_LIMIT {
                report.max_list_steps = report.max_list_steps.max(n);
            }
        }
        if matches!(bound.site, Site::RenderRegion(id) if plan.region(id).kind == RegionKind::Each)
        {
            report.render_loops += 1;
            if let Bound::AtMost(n) = bound.instances {
                report.max_render_rows = report.max_render_rows.max(n);
            }
        }
    }
    report.declared_maxima = plan
        .list_maxima
        .iter()
        .filter(|row| row.maximum > 0)
        .count();
    report
}

fn warnings(check: Check<'_>, (sites, sources): (&Sites, &Sources)) -> Vec<CompileError> {
    let mut warnings = Vec::new();
    check.warnings(sites, |_, warning| {
        warnings.push(sources.resolve(CompileError::warning(warning)));
    });
    warnings
}

fn source_map(path: &Path, plan: &Plan) -> Result<SourceMap, String> {
    let (mapped, map) = crate::compile_path_for_verification(path).map_err(|error| {
        format!(
            "The mapped compile failed. Resolve the diagnostic and run exact verify again. {error}"
        )
    })?;
    if mapped.encode() != plan.encode() {
        return Err(
            "the app changed while locating termination warnings. Run exact verify again.".into(),
        );
    }
    Ok(map)
}

/// Request a source map if an unmapped list-step diagnostic fell back to
/// the component declaration.
pub(super) fn compile_file_warned(
    file: &contract_syntax::File,
    asset_root: Option<&Path>,
    strings: Option<std::sync::Arc<contract_types::strings::Strings>>,
    capture: CaptureSites,
    profile: contract_lower::Profile,
    out: &mut Vec<CompileError>,
) -> Result<(Plan, Option<Sites>), Vec<CompileError>> {
    if capture.is_mapped() {
        return crate::compile_file_once(file, asset_root, strings, capture, profile, Some(out));
    }
    let first = out.len();
    let result = crate::compile_file_once(
        file,
        asset_root,
        strings.clone(),
        capture,
        profile,
        Some(out),
    );
    if let Ok(_compiled) = &result {
        let root = file.components.first().map(|root| root.span);
        let termination = |warning: &CompileError| warning.id == "lower-termination-bound";
        let needs_map = out[first..]
            .iter()
            .any(|warning| termination(warning) && Some(warning.span) == root);
        if needs_map {
            let mut mapped = Vec::new();
            if let Ok((mapped_plan, _sites)) = crate::compile_file_once(
                file,
                asset_root,
                strings,
                CaptureSites::Mapped,
                profile,
                Some(&mut mapped),
            ) {
                #[cfg(test)]
                {
                    let sites = _sites.expect("termination retry requests a map");
                    assert_eq!(
                        sites.arm_program.len(),
                        0,
                        "the termination retry constructed an arm program"
                    );
                    assert_eq!(mapped_plan.encode(), _compiled.0.encode());
                }
                #[cfg(not(test))]
                let _ = mapped_plan;
                let mut index = 0;
                out.retain(|warning| {
                    let keep = index < first || !termination(warning);
                    index += 1;
                    keep
                });
                out.extend(mapped.into_iter().filter(termination));
            }
        }
    }
    result
}

#[cfg(test)]
mod tests {
    #[test]
    fn warning_placement_retries_without_attribute_programs() {
        let source = r#"component App
  state n = 2
  state flag = true
  view
    column gap=(flag ? 1 : 2)
      text `${range(n).map(i => range(n).map(j => i + j).length).length}`
"#;
        let file = contract_syntax::parse(source).unwrap();
        let mut initial = Vec::new();
        crate::compile_file_once(
            &file,
            None,
            None,
            super::CaptureSites::None,
            contract_lower::Profile::Web,
            Some(&mut initial),
        )
        .unwrap();
        assert!(initial
            .iter()
            .any(|warning| warning.id == "lower-termination-bound"
                && warning.span == file.components[0].span));
        let (plan, warnings) = crate::compile_warned(source);
        plan.unwrap();
        let warning = warnings
            .iter()
            .find(|w| w.id == "lower-termination-bound")
            .unwrap();
        assert!(
            warning.span.line == 6,
            "the warning must be placed at the operation"
        );
    }
}
