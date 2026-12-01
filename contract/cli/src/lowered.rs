//! The one path a source takes from its loaded file to its plan, for every target: the
//! ordinary compile, and the development session's, whose target carries the origin
//! collection port. Both run every check; they differ only in the lowering call and in the
//! shape of the result ([`LoweredPlan`]).

use super::*;
use contract_lower::LoweredPlan;
use exact_plan::collection::{Admission, CollectionPlan, Declaration};

pub(crate) fn compile_path_warned(
    path: &Path,
    src: &str,
    capture: CaptureSites,
    surfaces: bool,
    profile: contract_lower::Profile,
    warned: Option<&mut Vec<CompileError>>,
) -> Result<(Plan, Option<SourceMap>), Vec<CompileError>> {
    let port = false;
    compile_path_lowered(path, src, capture, surfaces, profile, warned, port).map(ordinary)
}

/// [`compile_path_warned`] for a target that carries the collection port when `port`.
pub(crate) fn compile_path_lowered(
    path: &Path,
    src: &str,
    capture: CaptureSites,
    surfaces: bool,
    profile: contract_lower::Profile,
    warned: Option<&mut Vec<CompileError>>,
    port: bool,
) -> Result<(LoweredPlan, Option<SourceMap>), Vec<CompileError>> {
    let app_root = app_root(path)?;
    // A file's syntax refusals do not stop the passes after it: they check
    // what parsed, and the refusals lead what they report (`Refused::join`).
    let mut refused = sources::Refused::default();
    let loaded = sources::load_partial(path, src, &app_root, &mut refused);
    let mut own = Vec::new();
    let compiled = loaded.and_then(|(file, sources)| {
        let warned = warned.is_some().then_some(&mut own);
        let target = (capture, surfaces, profile, port);
        compile_loaded_lowered(path, &app_root, file, sources, target, warned)
    });
    // A warning about a program some of which was refused may be about what
    // is missing: none is said until the syntax is whole.
    if let Some(warned) = warned.filter(|_| refused.errors.is_empty()) {
        warned.extend(own);
    }
    refused.join(compiled)
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn compile_loaded(
    path: &Path,
    app_root: &Path,
    file: File,
    sources: sources::Sources,
    capture: CaptureSites,
    surfaces: bool,
    profile: contract_lower::Profile,
    warned: Option<&mut Vec<CompileError>>,
) -> Result<(Plan, Option<SourceMap>), Vec<CompileError>> {
    let target = (capture, surfaces, profile, false);
    compile_loaded_lowered(path, app_root, file, sources, target, warned).map(ordinary)
}

/// What a compile is for: its sites' capture, whether surface arguments are checked, its
/// profile, and whether its target carries the collection port.
type Target = (CaptureSites, bool, contract_lower::Profile, bool);

fn compile_loaded_lowered(
    path: &Path,
    app_root: &Path,
    file: File,
    sources: sources::Sources,
    (capture, surfaces, profile, port): Target,
    warned: Option<&mut Vec<CompileError>>,
) -> Result<(LoweredPlan, Option<SourceMap>), Vec<CompileError>> {
    // A target without the port refuses a collection: what it reports first is the
    // types' refusals, then the port's.
    if !port && !file.collections().is_empty() {
        retained::keep_paths(sources.paths());
        let strings = strings::load(app_root, path)?;
        let (plan, sites) =
            compile_file_once(&file, Some(app_root), strings, capture, profile, None).map_err(
                |all| {
                    all.into_iter()
                        .map(|e| sources.resolve(e))
                        .collect::<Vec<_>>()
                },
            )?;
        let map = sites.map(|sites| SourceMap::new(sites, sources));
        return Ok((LoweredPlan::Ordinary(plan), map));
    }
    let app_root = app_root.to_path_buf();
    let views = native::check(&file, &app_root).map_err(|all| {
        all.into_iter()
            .map(|e| sources.resolve(e))
            .collect::<Vec<_>>()
    })?;
    let _declared = contract_lower::DeclaredViews::set(
        (views.iter())
            .map(|v| (v.tag.clone(), v.declared.clone()))
            .collect(),
    );
    picker::check(&file, Some(&app_root))
        .and(orientationlock::check(&file, Some(&app_root)))
        .map_err(|all| {
            all.into_iter()
                .map(|e| sources.resolve(e))
                .collect::<Vec<_>>()
        })?;
    // Surface findings join the compile's own refusals; neither hides the other.
    let surface: Vec<CompileError> = match surfaces.then(|| surface::arguments(&app_root)) {
        Some(declared) => match declared.map_err(|e| vec![e])? {
            Some(declared) => contract_analyze::check_surface_arguments(&file, &declared)
                .err()
                .unwrap_or_default()
                .into_iter()
                .map(|e| sources.resolve(e.into()))
                .collect(),
            None => Vec::new(),
        },
        None => Vec::new(),
    };
    let joined = |mut all: Vec<CompileError>| {
        all.extend(surface.iter().cloned());
        cap_diagnostics(all)
    };
    retained::keep_paths(sources.paths());
    let strings = strings::load(&app_root, path).map_err(joined)?;
    let compiled = match warned {
        Some(warned) => {
            let mut own = grants::check(&file, &app_root, strings.as_deref());
            own.extend(shortcut_warnings(&file, &app_root));
            let fallbacks = contract_lower::var_tokens::fallback_warning(&sources.var_fallbacks);
            own.extend(fallbacks.map(CompileError::warning));
            let compiled =
                compile_file_warned(&file, Some(&app_root), strings, capture, profile, &mut own);
            warned.extend(own.into_iter().map(|e| sources.resolve(e)));
            compiled.map(|(plan, sites)| (LoweredPlan::Ordinary(plan), sites))
        }
        None => {
            let target = (capture, profile, port);
            compile_file_lowered(&file, Some(&app_root), strings, target, None)
        }
    };
    let (lowered, sites) = compiled.map_err(|all| {
        joined(
            all.into_iter()
                .map(|e| sources.resolve(e))
                .collect::<Vec<_>>(),
        )
    })?;
    if !surface.is_empty() {
        return Err(surface);
    }
    let finish = |plan: &mut Plan| -> Result<(), Vec<CompileError>> {
        let placed = package_views::placed(plan);
        for v in views.iter().filter(|v| placed.contains(&v.tag)) {
            let binds: Vec<&str> = v.binds.iter().map(String::as_str).collect();
            plan.add_view(
                &v.tag,
                (&v.extension, &v.package),
                v.displayed,
                &binds,
                &v.agent,
            );
        }
        native::implementation_imports(path, &app_root, plan)?;
        reach::from_manifest(path, &app_root, &file, plan)
    };
    let lowered = match lowered {
        LoweredPlan::Ordinary(mut plan) => {
            finish(&mut plan)?;
            LoweredPlan::Ordinary(plan)
        }
        LoweredPlan::Collection(collection, envelope) => {
            let mut plan = collection.plan().clone();
            finish(&mut plan)?;
            match plan == *collection.plan() {
                true => LoweredPlan::Collection(collection, envelope),
                false => enveloped(path, &plan, collection.declaration())?,
            }
        }
    };
    Ok((lowered, sites.map(|sites| SourceMap::new(sites, sources))))
}

/// The collection envelope of `plan`, which the checks after lowering changed.
fn enveloped(
    path: &Path,
    plan: &Plan,
    declaration: &Declaration,
) -> Result<LoweredPlan, Vec<CompileError>> {
    let refused = |e: exact_plan::collection::Error| CompileError {
        pass: "lower",
        id: "lower-collection-envelope".into(),
        message: format!("{e:?}"),
        span: Span::default(),
        file: Some(path.into()),
        related: Box::new([]),
    };
    let declarations = std::slice::from_ref(declaration);
    let envelope = CollectionPlan::encode(plan, declarations).map_err(refused)?;
    let collection = CollectionPlan::decode(&envelope, Admission::Open).map_err(refused)?;
    Ok(LoweredPlan::Collection(collection, envelope))
}

/// The plan of a compile whose target has no collection port: such a compile refuses a
/// collection before lowering.
fn ordinary<T>((lowered, rest): (LoweredPlan, T)) -> (Plan, T) {
    match lowered {
        LoweredPlan::Ordinary(plan) => (plan, rest),
        LoweredPlan::Collection(..) => unreachable!("a target without the port lowered one"),
    }
}

/// [`compile_file_output`], adding to `warned`, when given, the warnings of
/// a file the type checker accepts (LLP 1116 D6). After analysis succeeds,
/// warnings use lowering's typography and control decisions, even if lowering
/// refuses. An analysis failure uses the checked tree alone. A compile nobody
/// reads warnings from does not look for them.
pub(crate) fn compile_file_once(
    file: &File,
    asset_root: Option<&Path>,
    strings: Option<std::sync::Arc<contract_types::strings::Strings>>,
    capture: CaptureSites,
    profile: contract_lower::Profile,
    warned: Option<&mut Vec<CompileError>>,
) -> Result<(Plan, Option<contract_lower::Sites>), Vec<CompileError>> {
    let target = (capture, profile, false);
    compile_file_lowered(file, asset_root, strings, target, warned).map(ordinary)
}

/// [`compile_file_once`] for a target that carries the collection port when `port`: the
/// lowering call is the port's, and nothing else differs.
fn compile_file_lowered(
    file: &File,
    asset_root: Option<&Path>,
    strings: Option<std::sync::Arc<contract_types::strings::Strings>>,
    (capture, profile, port): (CaptureSites, contract_lower::Profile, bool),
    warned: Option<&mut Vec<CompileError>>,
) -> Result<(LoweredPlan, Option<contract_lower::Sites>), Vec<CompileError>> {
    let mapped = capture.is_mapped();
    // Each pass runs on what the one before it accepted, and reports all of
    // its own refusals.
    fn each<E: Into<CompileError>>(
        all: Vec<E>,
        hint: impl Fn(CompileError) -> CompileError,
    ) -> Vec<CompileError> {
        cap_diagnostics(all.into_iter().map(|e| hint(e.into())).collect())
    }
    let hint = |error| symbols::authored_action_hint(file, error);
    // Lowering needs what types and analysis establish; when either refuses,
    // what it would find without them (tags, attribute names, literal values)
    // is reported in the same run.
    let with_lint = |mut all: Vec<CompileError>| {
        all.extend(
            contract_lower::lint(file)
                .into_iter()
                .map(CompileError::from),
        );
        cap_diagnostics(all)
    };
    contract_analyze::check_routes_root(file, true).map_err(CompileError::from)?;
    // The design server's retention build reuses the last types and
    // expansion when the program is what they were checked from
    // (`retained`); any other build checks them.
    let held = strings.clone();
    let checked = match retained::reuse(file, &held, mapped) {
        Some((types, expanded)) if !retained::verifying() => contract_types::Checked {
            file,
            types,
            expanded,
        },
        reused => {
            let fresh =
                contract_types::check_all(file, mapped, contract_lower::tags::style, strings)
                    .map_err(|all| {
                        // Reused types where checking again refuses: stale.
                        if reused.is_some() {
                            retained::refused_fresh();
                        }
                        with_lint(each(all, hint))
                    })?;
            if let Some((types, expanded)) = &reused {
                retained::verify((&fresh.types, &fresh.expanded), (types, expanded));
            }
            fresh
        }
    };
    if !port {
        contract_lower::check_collection_port(file).map_err(CompileError::from)?;
    }
    let analysis = contract_analyze::check_all(&checked);
    let mut lower_warnings = Vec::new();
    let result = match analysis {
        Ok(analysis) => match port {
            true => contract_lower::lower_with_collection_port_captured(
                &checked, &analysis, asset_root, capture,
            ),
            false => contract_lower::lower_all(
                &checked,
                &analysis,
                asset_root,
                capture,
                profile,
                warned.as_ref().map(|_| &mut lower_warnings),
            )
            .map(|(plan, sites)| (LoweredPlan::Ordinary(plan), sites)),
        }
        .map_err(|all| each(all, |e| e))
        .and_then(|built| {
            // A component nothing uses is not lowered; its literal values
            // are checked as the lint checks them (LLP 1156.005 D3).
            let unused = contract_lower::lint_unused(file);
            match unused.is_empty() {
                true => Ok(built),
                false => Err(each(unused, |e| e)),
            }
        }),
        Err(all) => {
            if warned.is_some() {
                lower_warnings = contract_lower::warnings(&checked);
            }
            Err(with_lint(each(all, hint)))
        }
    };
    if let Some(warned) = warned {
        warned.extend(lower_warnings.into_iter().map(CompileError::warning));
    }
    retained::keep(file, &held, mapped, checked);
    result
}
