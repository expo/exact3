//! Incremental core session for Android products admitted whole by `exact-core-link`.
use exact_core_engine::HostInputs;
use exact_core_plan::StyleColumn;
use exact_engine_api::{StyledPlatform, Viewport};

const LINKS: exact_core_plan::Links = include!(env!("EXACT_CORE_LINKS"));

pub(crate) type CoreEngine = exact_core_engine::CoreEngine<
    { LINKS.data.is_some() },
    { exact_core_engine::edits(&LINKS) },
    { exact_core_engine::routes(&LINKS) },
    { LINKS.selection() },
>;

pub(crate) fn boot(
    bytes: &[u8],
    session_id: u64,
    platform: Box<dyn StyledPlatform>,
    viewport: Viewport,
) -> Result<CoreEngine, String> {
    let plan = exact_plan::Plan::decode(bytes).map_err(|e| e.to_string())?;
    let host = HostInputs {
        viewport,
        platform,
        column: StyleColumn::Web,
    };
    CoreEngine::product(plan, session_id, host, LINKS)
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
    let host = HostInputs {
        viewport,
        platform,
        column: StyleColumn::Web,
    };
    let mut engine = CoreEngine::product(app.plan().clone(), session_id, host, LINKS)?;
    engine.set_rooted(rooted);
    engine.attach_app(app, is_primary, wake);
    Ok(engine)
}
