//! Incremental core session for Android products and hostless tests.
use exact_core_engine::HostInputs;
use exact_core_plan::StyleColumn;
use exact_engine_api::{StyledPlatform, Viewport};

#[cfg(exact_core_product)]
const LINKS: exact_core_plan::Links = include!(env!("EXACT_CORE_LINKS"));

#[cfg(exact_core_product)]
pub(crate) type CoreEngine = exact_core_engine::CoreEngine<
    { LINKS.data.is_some() },
    { exact_core_engine::edits(&LINKS) },
    { exact_core_engine::routes(&LINKS) },
    { LINKS.selection() },
>;

#[cfg(not(exact_core_product))]
pub(crate) type CoreEngine = exact_core_engine::CoreEngine;

/// Non-product `android/hybrid` builds without `--cfg exact_canvas_images` compile out
/// `ImageSource`/`ImageStyle` wire projection (`src/lib.rs`), so fail closed (P13) when a
/// plan contains `node.Image` even though `exact_core_link::DYNAMIC` admits `IMAGES`.
#[cfg(all(not(exact_core_product), not(exact_canvas_images)))]
fn refuse_unlinked_images(plan: &exact_plan::Plan) -> Result<(), String> {
    let image = exact_core_plan::vocab::NodeType::Image as u8;
    if plan.nodes.iter().any(|n| n.node_type == image) {
        return Err(
            "plan uses node.Image, which requires --cfg exact_canvas_images on android/hybrid"
                .into(),
        );
    }
    Ok(())
}

/// Non-product `android/hybrid` builds without `--cfg exact_video` compile out video tail
/// wire projection, so fail closed (P13) when a plan contains `<video>`.
#[cfg(all(not(exact_core_product), not(exact_video)))]
fn refuse_unlinked_video(plan: &exact_plan::Plan) -> Result<(), String> {
    if exact_core_link::plan_uses_video(plan) {
        return Err(
            "plan uses node.Video, which requires --cfg exact_video on android/hybrid".into(),
        );
    }
    Ok(())
}

/// Non-product `android/hybrid` builds without `--cfg exact_dialogs` compile out native dialog
/// projection, so fail closed (P13) when a plan declares native dialogs or dialog commands.
#[cfg(all(not(exact_core_product), not(exact_dialogs)))]
fn refuse_unlinked_dialogs(plan: &exact_plan::Plan) -> Result<(), String> {
    if exact_core_link::plan_uses_dialogs(plan) {
        return Err(
            "plan uses native dialogs, which requires --cfg exact_native --cfg exact_dialogs on android/hybrid"
                .into(),
        );
    }
    Ok(())
}

/// Non-product `android/hybrid` builds without `--cfg exact_native_views` compile out
/// `NativeViewData` wire projection, so fail closed (P13) when a plan declares `NativeView` nodes.
#[cfg(all(not(exact_core_product), not(exact_native_views)))]
fn refuse_unlinked_native_views(plan: &exact_plan::Plan) -> Result<(), String> {
    if exact_core_link::plan_uses_native_views(plan) {
        return Err(
            "plan uses node.NativeView, which requires --cfg exact_native_views on android/hybrid"
                .into(),
        );
    }
    Ok(())
}

#[cfg(all(not(exact_core_product), exact_native_views))]
fn refuse_native_view_in_dialog(plan: &exact_plan::Plan) -> Result<(), String> {
    if exact_core_link::plan_has_native_view_in_dialog(plan) {
        return Err(
            "Kind::NativeView inside a <dialog>/popover sheet is not supported on Android; move the native view outside the dialog"
                .into(),
        );
    }
    Ok(())
}

pub(crate) fn boot_with_plan(
    bytes: &[u8],
    session_id: u64,
    platform: Box<dyn StyledPlatform>,
    viewport: Viewport,
) -> Result<(CoreEngine, exact_plan::Plan), String> {
    #[cfg(exact_core_product)]
    let plan = exact_plan::Plan::decode_admitted::<{ LINKS.admitted_tables_mask() }>(bytes)
        .map_err(|e| e.to_string())?;
    #[cfg(not(exact_core_product))]
    let plan = exact_plan::Plan::decode(bytes).map_err(|e| e.to_string())?;
    #[cfg(all(not(exact_core_product), not(exact_canvas_images)))]
    refuse_unlinked_images(&plan)?;
    #[cfg(all(not(exact_core_product), not(exact_video)))]
    refuse_unlinked_video(&plan)?;
    #[cfg(all(not(exact_core_product), not(exact_dialogs)))]
    refuse_unlinked_dialogs(&plan)?;
    #[cfg(all(not(exact_core_product), not(exact_native_views)))]
    refuse_unlinked_native_views(&plan)?;
    #[cfg(all(not(exact_core_product), exact_native_views))]
    refuse_native_view_in_dialog(&plan)?;
    let retained_plan = plan.clone();
    let host = HostInputs {
        viewport,
        platform,
        column: StyleColumn::Web,
    };
    #[cfg(exact_core_product)]
    let mut engine = CoreEngine::product(plan, session_id, host, LINKS)?;
    #[cfg(not(exact_core_product))]
    let mut engine = CoreEngine::new(plan, session_id, host)?;
    engine.set_portable_symbols(true);
    #[cfg(exact_native)]
    {
        engine.install_field_policy();
        engine.install_field_submit();
    }
    #[cfg(all(exact_native, exact_native_views))]
    {
        engine.install_key_receiver();
        engine.install_hover_receiver();
    }
    Ok((engine, retained_plan))
}

pub(crate) fn boot(
    bytes: &[u8],
    session_id: u64,
    platform: Box<dyn StyledPlatform>,
    viewport: Viewport,
) -> Result<CoreEngine, String> {
    boot_with_plan(bytes, session_id, platform, viewport).map(|(engine, _)| engine)
}

/// Share `app.plan()` across multiple Android Activities in one process (`LLP 1212.003` D3).
pub(crate) fn boot_in_app(
    app: std::sync::Arc<exact_core_engine::ExactApp>,
    session_id: u64,
    is_primary: bool,
    rooted: bool,
    platform: Box<dyn StyledPlatform>,
    viewport: Viewport,
    wake: impl Fn() + Send + Sync + 'static,
) -> Result<CoreEngine, String> {
    #[cfg(all(not(exact_core_product), not(exact_canvas_images)))]
    refuse_unlinked_images(app.plan())?;
    #[cfg(all(not(exact_core_product), not(exact_video)))]
    refuse_unlinked_video(app.plan())?;
    #[cfg(all(not(exact_core_product), not(exact_dialogs)))]
    refuse_unlinked_dialogs(app.plan())?;
    #[cfg(all(not(exact_core_product), not(exact_native_views)))]
    refuse_unlinked_native_views(app.plan())?;
    #[cfg(all(not(exact_core_product), exact_native_views))]
    refuse_native_view_in_dialog(app.plan())?;
    let host = HostInputs {
        viewport,
        platform,
        column: StyleColumn::Web,
    };
    #[cfg(exact_core_product)]
    let mut engine = CoreEngine::product(app.plan().clone(), session_id, host, LINKS)?;
    #[cfg(not(exact_core_product))]
    let mut engine = CoreEngine::new(app.plan().clone(), session_id, host)?;
    engine.set_portable_symbols(true);
    #[cfg(exact_native)]
    {
        engine.install_field_policy();
        engine.install_field_submit();
    }
    #[cfg(all(exact_native, exact_native_views))]
    {
        engine.install_key_receiver();
        engine.install_hover_receiver();
    }
    engine.set_rooted(rooted);
    engine.attach_app(app, is_primary, wake);
    Ok(engine)
}
