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

fn open(
    plan: impl exact_core_plan::IntoPlan,
    id: u64,
    platform: Box<dyn StyledPlatform>,
    viewport: Viewport,
) -> Result<CoreEngine, String> {
    let host = HostInputs {
        viewport,
        platform,
        column: StyleColumn::Web,
    };
    #[cfg(exact_core_product)]
    let mut engine = CoreEngine::product(plan, id, host, LINKS)?;
    #[cfg(not(exact_core_product))]
    let mut engine = CoreEngine::new_with_mask(plan, id, host, IMAGE_MASK)?;
    engine.set_portable_symbols(true);
    Ok(engine)
}

#[cfg(all(not(exact_core_product), exact_canvas_images))]
const IMAGE_MASK: u32 = !0;
#[cfg(all(not(exact_core_product), not(exact_canvas_images)))]
const IMAGE_MASK: u32 = !exact_core_plan::IMAGES;

pub(crate) fn boot(
    bytes: &[u8],
    id: u64,
    platform: Box<dyn StyledPlatform>,
    viewport: Viewport,
) -> Result<CoreEngine, String> {
    open(
        exact_plan::Plan::decode(bytes).map_err(|e| e.to_string())?,
        id,
        platform,
        viewport,
    )
}

/// Share `app.plan()` across multiple Android Activities in one process (`LLP 1212.003` D3).
pub(crate) fn boot_in_app(
    app: std::sync::Arc<exact_core_engine::ExactApp>,
    id: u64,
    is_primary: bool,
    rooted: bool,
    platform: Box<dyn StyledPlatform>,
    viewport: Viewport,
    wake: impl Fn() + Send + Sync + 'static,
) -> Result<CoreEngine, String> {
    let mut engine = open(app.plan().clone(), id, platform, viewport)?;
    engine.set_rooted(rooted);
    engine.attach_app(app, is_primary, wake);
    Ok(engine)
}
