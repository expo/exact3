use crate::{
    bundled, check_collection_port, lower_with_sites, origin::Origin, termination, theme, warnings,
    CaptureSites, LowerCtx, LowerError, Profile, Sites, MAX_REFUSALS,
};
use contract_analyze::Analysis;
use contract_types::Checked;
use exact_plan::{collection::CollectionPlan, Plan};
use std::path::Path;

/// Lower a checked file to a plan.
pub fn lower(
    checked: &Checked<'_>,
    analysis: &Analysis,
    asset_root: Option<&Path>,
) -> Result<Plan, LowerError> {
    lower_all(checked, analysis, asset_root, false, Profile::Web, None)
        .map(|(plan, _)| plan)
        .map_err(|mut all| all.swap_remove(0))
}

/// Lower with full inline component expansion (the behavioral oracle, LLP 1191 S4a).
pub fn lower_inline(
    checked: &Checked<'_>,
    analysis: &Analysis,
    asset_root: Option<&Path>,
) -> Result<Plan, LowerError> {
    lower_all_inline(checked, analysis, asset_root, false, Profile::Web, None)
        .map(|(plan, _)| plan)
        .map_err(|mut all| all.swap_remove(0))
}

fn check_no_typed_holes(file: &contract_syntax::File) -> Result<(), Vec<LowerError>> {
    let holes = file.typed_holes();
    if holes.is_empty() {
        return Ok(());
    }
    Err(holes
        .iter()
        .map(|&span| LowerError {
            id: "lower-typed-hole",
            message: "typed hole `?` cannot be lowered into a plan: replace `?` with a concrete expression before release build (`P13`)".into(),
            span,
        })
        .collect())
}

/// Lower, reporting every independent refusal: each element and each of its
/// attributes is lowered whatever its siblings' fate (at most
/// [`MAX_REFUSALS`]). `capture` selects the source sites to return;
/// `profile` is the surface the plan is for. `warned` collects diagnostics using
/// the same control appearance decisions as the plan.
pub fn lower_all(
    checked: &Checked<'_>,
    analysis: &Analysis,
    asset_root: Option<&Path>,
    capture: impl Into<CaptureSites>,
    profile: Profile,
    warned: Option<&mut Vec<LowerError>>,
) -> Result<(Plan, Option<Sites>), Vec<LowerError>> {
    let mut ctx = LowerCtx::default();
    lower_all_with_ctx(
        &mut ctx, checked, analysis, asset_root, capture, profile, warned,
    )
}

/// [`lower_all`] using a caller-owned [`LowerCtx`] (`P12`).
pub fn lower_all_with_ctx(
    ctx: &mut LowerCtx,
    checked: &Checked<'_>,
    _analysis: &Analysis,
    asset_root: Option<&Path>,
    capture: impl Into<CaptureSites>,
    profile: Profile,
    warned: Option<&mut Vec<LowerError>>,
) -> Result<(Plan, Option<Sites>), Vec<LowerError>> {
    check_no_typed_holes(checked.file)?;
    check_collection_port(checked.file).map_err(|error| vec![error])?;
    lower_for_port(
        ctx,
        checked,
        (asset_root, None),
        capture.into(),
        profile,
        warned,
        None,
        true,
    )
}

/// [`lower_all`] with full inline component expansion for targets not yet reading `component_defs`.
pub fn lower_all_inline(
    checked: &Checked<'_>,
    analysis: &Analysis,
    asset_root: Option<&Path>,
    capture: impl Into<CaptureSites>,
    profile: Profile,
    warned: Option<&mut Vec<LowerError>>,
) -> Result<(Plan, Option<Sites>), Vec<LowerError>> {
    let mut ctx = LowerCtx::default();
    lower_all_inline_with_ctx(
        &mut ctx, checked, analysis, asset_root, capture, profile, warned,
    )
}

/// [`lower_all_inline`] using a caller-owned [`LowerCtx`] (`P12`).
pub fn lower_all_inline_with_ctx(
    ctx: &mut LowerCtx,
    checked: &Checked<'_>,
    _analysis: &Analysis,
    asset_root: Option<&Path>,
    capture: impl Into<CaptureSites>,
    profile: Profile,
    warned: Option<&mut Vec<LowerError>>,
) -> Result<(Plan, Option<Sites>), Vec<LowerError>> {
    check_no_typed_holes(checked.file)?;
    check_collection_port(checked.file).map_err(|error| vec![error])?;
    lower_for_port(
        ctx,
        checked,
        (asset_root, None),
        capture.into(),
        profile,
        warned,
        None,
        false,
    )
}

/// Lower with the app manifest already read by the publication compiler.
#[allow(clippy::too_many_arguments)]
pub fn lower_admitted(
    checked: &Checked<'_>,
    assets: (&Path, &serde_json::Value),
    capture: CaptureSites,
    profile: Profile,
    port: bool,
    compile_components: bool,
    warned: Option<&mut Vec<LowerError>>,
    finalize_account: Option<&mut dyn FnMut(&mut Plan) -> Result<(), LowerError>>,
) -> Result<(LoweredPlan, Option<Sites>), Vec<LowerError>> {
    let mut ctx = LowerCtx::default();
    lower_admitted_with_ctx(
        &mut ctx,
        checked,
        assets,
        capture,
        profile,
        port,
        compile_components,
        warned,
        finalize_account,
    )
}

/// [`lower_admitted`] using a caller-owned [`LowerCtx`] (`P12`).
#[allow(clippy::too_many_arguments)]
pub fn lower_admitted_with_ctx(
    ctx: &mut LowerCtx,
    checked: &Checked<'_>,
    (root, manifest): (&Path, &serde_json::Value),
    capture: CaptureSites,
    profile: Profile,
    port: bool,
    compile_components: bool,
    warned: Option<&mut Vec<LowerError>>,
    finalize_account: Option<&mut dyn FnMut(&mut Plan) -> Result<(), LowerError>>,
) -> Result<(LoweredPlan, Option<Sites>), Vec<LowerError>> {
    check_no_typed_holes(checked.file)?;
    let assets = (Some(root), Some(manifest));
    if port && !checked.file.collections().is_empty() {
        return lower_admitted_port(
            ctx,
            checked,
            assets,
            capture,
            profile,
            compile_components,
            warned,
            finalize_account,
        );
    }
    check_collection_port(checked.file)?;
    lower_for_port(
        ctx,
        checked,
        assets,
        capture,
        profile,
        warned,
        None,
        compile_components,
    )
    .map(|(plan, sites)| (LoweredPlan::Ordinary(plan), sites))
}

#[allow(clippy::too_many_arguments)]
fn lower_admitted_port(
    ctx: &mut LowerCtx,
    checked: &Checked<'_>,
    assets: (Option<&Path>, Option<&serde_json::Value>),
    capture: CaptureSites,
    profile: Profile,
    compile_components: bool,
    warned: Option<&mut Vec<LowerError>>,
    finalize_account: Option<&mut dyn FnMut(&mut Plan) -> Result<(), LowerError>>,
) -> Result<(LoweredPlan, Option<Sites>), Vec<LowerError>> {
    let mut origin = Origin::new(checked.file)?;
    if let Some(origin) = origin.as_mut() {
        origin.finalize_account = finalize_account;
    }
    let (plan, sites) = lower_for_port(
        ctx,
        checked,
        assets,
        capture,
        profile,
        warned,
        origin.as_mut(),
        compile_components,
    )?;
    let plan = if let Some(mut origin) = origin {
        let (plan, bytes) = origin.encode(plan)?;
        LoweredPlan::Collection(plan, bytes)
    } else {
        LoweredPlan::Ordinary(plan)
    };
    Ok((plan, sites))
}

#[allow(clippy::too_many_arguments)]
fn lower_for_port(
    ctx: &mut LowerCtx,
    checked: &Checked<'_>,
    (asset_root, manifest): (Option<&Path>, Option<&serde_json::Value>),
    capture: CaptureSites,
    profile: Profile,
    warned: Option<&mut Vec<LowerError>>,
    origin: Option<&mut Origin>,
    compile_components: bool,
) -> Result<(Plan, Option<Sites>), Vec<LowerError>> {
    check_no_typed_holes(checked.file)?;
    if capture.is_mapped() && checked.expanded.instances.is_empty() {
        return Err(vec![LowerError {
            id: "lower-source-sites",
            message: "mapped lowering needs source provenance from `check_all(file, true)`".into(),
            span: checked.expanded.root.span,
        }]);
    }
    let needs_chrome = crate::chrome::needs_pass(checked.file);
    let needs_a11y = crate::a11y_merge::needs_pass(&checked.expanded.root.view);
    let transformed_checked: Option<Checked<'_>> = if needs_chrome || needs_a11y {
        let mut ex = checked.expanded.clone();
        if needs_chrome {
            crate::chrome::lower_chrome(&mut ex.root.view, checked.file)?;
        }
        if needs_a11y {
            crate::a11y_merge::lower_a11y_merge(&mut ex.root.view)?;
        }
        Some(Checked {
            file: checked.file,
            types: checked.types.clone(),
            expanded: ex,
        })
    } else {
        None
    };
    let checked = transformed_checked.as_ref().unwrap_or(checked);
    let targets = crate::icons::targets(asset_root, manifest);
    let (mut asset_errors, asset_warnings) = asset_root
        .filter(|_| !ctx.retention_only)
        .map(|root| {
            bundled::check(
                &checked.expanded.root.view,
                root,
                targets.iter().any(|target| target.name != "web"),
            )
        })
        .unwrap_or_default();
    let mut text_styles = warnings::TextStyles::new();
    let mut selective = if compile_components && origin.is_none() {
        crate::components::prepare(
            checked,
            capture != CaptureSites::Verification,
            #[cfg(test)]
            &mut crate::components::AdmissionWork::default(),
        )
    } else {
        None
    };
    if let Some((sel_ex, _, _)) = &mut selective {
        if needs_chrome {
            crate::chrome::lower_chrome(&mut sel_ex.root.view, checked.file)?;
        }
        if needs_a11y {
            crate::a11y_merge::lower_a11y_merge(&mut sel_ex.root.view)?;
        }
    }
    let result = lower_with_sites(
        ctx,
        checked,
        (asset_root, targets),
        capture,
        profile,
        warned.as_ref().map(|_| &mut text_styles),
        origin,
        selective.as_ref(),
        #[cfg(test)]
        None,
    );
    if let Some(out) = warned {
        out.extend(warnings::with_text_styles(
            ctx,
            checked,
            &text_styles,
            asset_warnings,
        ));
        termination::append_warnings(&result, checked, out);
    }
    // A control with no name (LLP 1172.024 V11) follows lowering's own refusals.
    let unnamed = warnings::refusals(checked);
    let result = match result {
        Ok(built) if asset_errors.is_empty() && unnamed.is_empty() => Ok(built),
        Ok(_) => Err(Vec::new()),
        Err(errors) => Err(errors),
    }
    .map_err(|errors| {
        asset_errors.extend(errors.into_iter().chain(unnamed));
        asset_errors.truncate(MAX_REFUSALS);
        asset_errors
    });
    result.map_err(|errors| theme::shown_errors(ctx, errors))
}
/// The output of compiling for a target with the origin collection port.
#[derive(Debug)]
pub enum LoweredPlan {
    /// Ordinary v6 plan, for a source with no collection declaration.
    Ordinary(Plan),
    /// Validated collection plan and its encoded selected envelope.
    Collection(CollectionPlan, Vec<u8>),
}

/// Lower a checked GUI source for a target with the origin collection port.
pub fn lower_with_collection_port(
    checked: &Checked<'_>,
    analysis: &Analysis,
    asset_root: Option<&Path>,
) -> Result<LoweredPlan, Vec<LowerError>> {
    let mut ctx = LowerCtx::default();
    lower_selected(&mut ctx, checked, analysis, asset_root, CaptureSites::None)
        .map(|(plan, _)| plan)
}

/// Lower for the collection port and retain development provenance beside the plan.
/// Call with source sites enabled in the type pass.
pub fn lower_with_collection_port_mapped(
    checked: &Checked<'_>,
    analysis: &Analysis,
    asset_root: Option<&Path>,
) -> Result<(LoweredPlan, Sites), Vec<LowerError>> {
    let capture = CaptureSites::WithOmissions;
    let (plan, sites) =
        lower_with_collection_port_captured(checked, analysis, asset_root, capture)?;
    Ok((plan, sites.expect("mapped lowering produces source sites")))
}

/// Lower for the collection port with `capture` selected as the ordinary entries select it:
/// a mapped compile records the style rows it omits.
pub fn lower_with_collection_port_captured(
    checked: &Checked<'_>,
    analysis: &Analysis,
    asset_root: Option<&Path>,
    capture: CaptureSites,
) -> Result<(LoweredPlan, Option<Sites>), Vec<LowerError>> {
    let mut ctx = LowerCtx::default();
    lower_selected(&mut ctx, checked, analysis, asset_root, capture)
}

/// [`lower_with_collection_port_captured`] using a caller-owned [`LowerCtx`] (`P12`).
pub fn lower_with_collection_port_captured_with_ctx(
    ctx: &mut LowerCtx,
    checked: &Checked<'_>,
    analysis: &Analysis,
    asset_root: Option<&Path>,
    capture: CaptureSites,
) -> Result<(LoweredPlan, Option<Sites>), Vec<LowerError>> {
    lower_selected(ctx, checked, analysis, asset_root, capture)
}

fn lower_selected(
    ctx: &mut LowerCtx,
    checked: &Checked<'_>,
    analysis: &Analysis,
    asset_root: Option<&Path>,
    capture: CaptureSites,
) -> Result<(LoweredPlan, Option<Sites>), Vec<LowerError>> {
    check_no_typed_holes(checked.file)?;
    let Some(mut origin) = Origin::new(checked.file)? else {
        return lower_all_with_ctx(
            ctx,
            checked,
            analysis,
            asset_root,
            capture,
            Profile::Web,
            None,
        )
        .map(|(plan, sites)| (LoweredPlan::Ordinary(plan), sites));
    };
    lower_origin(ctx, checked, asset_root, capture, &mut origin)
}

/// Lower a collection target, finalizing an account plan before it is encoded.
pub fn lower_with_collection_port_finalizing_account(
    checked: &Checked<'_>,
    analysis: &Analysis,
    asset_root: Option<&Path>,
    capture: CaptureSites,
    finalize_account: &mut dyn FnMut(&mut Plan) -> Result<(), LowerError>,
) -> Result<(LoweredPlan, Option<Sites>), Vec<LowerError>> {
    let mut ctx = LowerCtx::default();
    lower_with_collection_port_finalizing_account_with_ctx(
        &mut ctx,
        checked,
        analysis,
        asset_root,
        capture,
        finalize_account,
    )
}

/// [`lower_with_collection_port_finalizing_account`] using a caller-owned [`LowerCtx`] (`P12`).
pub fn lower_with_collection_port_finalizing_account_with_ctx(
    ctx: &mut LowerCtx,
    checked: &Checked<'_>,
    analysis: &Analysis,
    asset_root: Option<&Path>,
    capture: CaptureSites,
    finalize_account: &mut dyn FnMut(&mut Plan) -> Result<(), LowerError>,
) -> Result<(LoweredPlan, Option<Sites>), Vec<LowerError>> {
    check_no_typed_holes(checked.file)?;
    let Some(mut origin) = Origin::new(checked.file)? else {
        return lower_with_collection_port_captured_with_ctx(
            ctx, checked, analysis, asset_root, capture,
        );
    };
    origin.finalize_account = Some(finalize_account);
    lower_origin(ctx, checked, asset_root, capture, &mut origin)
}

pub(super) fn lower_origin(
    ctx: &mut LowerCtx,
    checked: &Checked<'_>,
    asset_root: Option<&Path>,
    capture: CaptureSites,
    origin: &mut Origin,
) -> Result<(LoweredPlan, Option<Sites>), Vec<LowerError>> {
    let (plan, sites) = lower_for_port(
        ctx,
        checked,
        (asset_root, None),
        capture,
        Profile::Web,
        None,
        Some(origin),
        false,
    )?;
    let (plan, bytes) = origin.encode(plan)?;
    Ok((LoweredPlan::Collection(plan, bytes), sites))
}
