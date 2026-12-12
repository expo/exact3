//! Engine selected by a product whose plan the incremental core admits whole (LLP 1190
//! C8): the core, with the links the tool generated for that plan, in place of the current
//! engine. The tool states the choice when it builds the product's archive.
#[cfg(exact_core_no_std)]
use alloc::{
    boxed::Box,
    string::{String, ToString},
};
use exact_core_engine::HostInputs;
use exact_core_plan::StyleColumn as Column;
use exact_engine_api::{Metrics, Platform, Viewport};
use exact_scene::text::{AxisOffer, Measurement, StyledPlatform};

/// The links the tool generated for this product's plan, or dynamic core links
/// when building the stampable `dev-device` host (LLP 1242 D2.2) or world/non-product builds.
#[cfg(all(exact_core_product, not(exact_apple_world), not(exact_core_dynamic)))]
const LINKS: exact_core_plan::Links = include!(env!("EXACT_CORE_LINKS"));
#[cfg(all(
    exact_core_product,
    not(exact_apple_world),
    exact_core_dynamic,
    not(exact_canvas_images)
))]
const LINKS: exact_core_plan::Links = exact_core_link::dynamic(COLUMN);
#[cfg(all(
    exact_core_product,
    not(exact_apple_world),
    exact_core_dynamic,
    exact_canvas_images
))]
const LINKS: exact_core_plan::Links = exact_core_link::dynamic_images(COLUMN);
#[cfg(any(not(exact_core_product), exact_apple_world))]
const LINKS: exact_core_plan::Links = exact_core_link::dynamic_images(COLUMN);

/// The session's engine: the core, with what this plan's links select and nothing else.
#[cfg(all(exact_core_product, not(exact_apple_world)))]
pub(super) type Interim = exact_core_engine::CoreEngine<
    { LINKS.data.is_some() },
    { exact_core_engine::edits(&LINKS) },
    { exact_core_engine::routes(&LINKS) },
    { LINKS.selection() },
>;
#[cfg(any(not(exact_core_product), exact_apple_world))]
pub(super) type Interim = exact_core_engine::CoreEngine;

/// The column this host's sessions show. The host says none to the current engine, which
/// then reads the `web` column; each core session is given the same one as its own input,
/// so the two engines lay a plan out alike here and no session reads a process's switch.
pub(super) const COLUMN: Column = Column::Web;

/// The platform's plain measurer answering the core's styled request as the current
/// engine's plain constructors have it answered: the runs' text at the first run's size.
struct Plain(Box<dyn Platform>);
impl StyledPlatform for Plain {
    fn measure(&self, request: &Measurement<'_>) -> Metrics {
        let text: String = request
            .runs
            .iter()
            .map(|run| AsRef::<str>::as_ref(&run.text))
            .collect();
        let width = match request.width {
            AxisOffer::Definite(width) => width,
            AxisOffer::MinContent => 0.,
            AxisOffer::MaxContent => f32::INFINITY,
        };
        self.0
            .measure(&text, request.runs[0].style.font_size, width)
    }
}

#[cfg(all(exact_core_product, not(exact_apple_world)))]
fn maybe_enable_row_pairs(engine: &mut Interim, plan: &exact_plan::Plan) {
    #[cfg(not(exact_core_dynamic))]
    {
        let _ = plan;
        if const { LINKS.selection() & exact_core_plan::WINDOWS != 0 } {
            engine.set_row_pairs(Some(crate::default_row_pairs()));
        }
    }
    #[cfg(exact_core_dynamic)]
    {
        if crate::plan_has_list(plan) {
            engine.set_row_pairs(Some(crate::default_row_pairs()));
        }
    }
}

/// The core for the plan bytes the session was lent: it owns the plan it decodes.
pub(super) fn engine(
    bytes: &[u8],
    id: u64,
    measure: Box<dyn Platform>,
    viewport: Viewport,
    column: Column,
) -> Result<Interim, String> {
    #[cfg(not(exact_core_dynamic))]
    let plan = exact_plan::Plan::decode_admitted::<{ LINKS.admitted_tables_mask() }>(bytes)
        .map_err(|e| e.to_string())?;
    #[cfg(exact_core_dynamic)]
    let plan = exact_plan::Plan::decode(bytes).map_err(|e| e.to_string())?;
    let host = HostInputs {
        viewport,
        platform: Box::new(Plain(measure)),
        column,
    };
    #[cfg(any(
        all(exact_core_product, not(exact_apple_world)),
        all(feature = "tier2-text", exact_tier2_text)
    ))]
    let has_plan = plan.clone();
    #[allow(unused_mut)]
    let mut engine = Interim::product(plan, id, host, LINKS)?;
    #[cfg(all(feature = "ibex-carrier", unix))]
    supply_launch_time(&mut engine)?;
    #[cfg(exact_host_appkit)]
    engine.set_native_button_sizing(true);
    #[cfg(all(exact_core_product, not(exact_apple_world)))]
    maybe_enable_row_pairs(&mut engine, &has_plan);
    #[cfg(all(feature = "tier2-text", exact_tier2_text))]
    crate::tier2_text::install(&mut engine, &has_plan);
    Ok(engine)
}

/// Share `app.plan()` across multiple windows in one process (`LLP 1212.000` D1).
#[cfg(all(exact_core_product, not(exact_core_no_std)))]
pub(super) fn engine_in_app(
    app: alloc::sync::Arc<exact_core_engine::ExactApp>,
    id: u64,
    measure: Box<dyn Platform>,
    viewport: Viewport,
    column: Column,
) -> Result<Interim, String> {
    let host = HostInputs {
        viewport,
        platform: Box::new(Plain(measure)),
        column,
    };
    #[allow(unused_mut)]
    let mut engine = Interim::product(app.plan().clone(), id, host, LINKS)?;
    #[cfg(all(feature = "ibex-carrier", unix))]
    supply_launch_time(&mut engine)?;
    #[cfg(exact_host_appkit)]
    engine.set_native_button_sizing(true);
    #[cfg(not(exact_apple_world))]
    maybe_enable_row_pairs(&mut engine, app.plan());
    #[cfg(all(feature = "tier2-text", exact_tier2_text))]
    crate::tier2_text::install(&mut engine, app.plan());
    Ok(engine)
}

/// Share `app.plan()` across styled multi-window sessions (`LLP 1212.000` D1).
#[cfg(all(exact_core_product, not(exact_core_no_std)))]
pub(super) fn engine_styled_in_app(
    app: alloc::sync::Arc<exact_core_engine::ExactApp>,
    id: u64,
    platform: Box<dyn StyledPlatform>,
    viewport: Viewport,
    column: Column,
) -> Result<Interim, String> {
    let host = HostInputs {
        viewport,
        platform,
        column,
    };
    #[allow(unused_mut)]
    let mut engine = Interim::product(app.plan().clone(), id, host, LINKS)?;
    #[cfg(all(feature = "ibex-carrier", unix))]
    supply_launch_time(&mut engine)?;
    #[cfg(exact_host_appkit)]
    engine.set_native_button_sizing(true);
    #[cfg(not(exact_apple_world))]
    maybe_enable_row_pairs(&mut engine, app.plan());
    #[cfg(all(feature = "tier2-text", exact_tier2_text))]
    crate::tier2_text::install(&mut engine, app.plan());
    Ok(engine)
}

/// The core for a styled session: passes the platform's styled measurer directly.
#[cfg(not(exact_core_no_std))]
pub(super) fn engine_styled(
    bytes: &[u8],
    id: u64,
    platform: Box<dyn StyledPlatform>,
    viewport: Viewport,
    column: Column,
) -> Result<Interim, String> {
    let plan = exact_plan::Plan::decode(bytes).map_err(|e| e.to_string())?;
    let host = HostInputs {
        viewport,
        platform,
        column,
    };
    #[cfg(any(
        all(exact_core_product, not(exact_apple_world)),
        all(feature = "tier2-text", exact_tier2_text)
    ))]
    let has_plan = plan.clone();
    #[allow(unused_mut)]
    let mut engine = Interim::product(plan, id, host, LINKS)?;
    #[cfg(all(feature = "ibex-carrier", unix))]
    supply_launch_time(&mut engine)?;
    #[cfg(exact_host_appkit)]
    engine.set_native_button_sizing(true);
    #[cfg(all(exact_core_product, not(exact_apple_world)))]
    maybe_enable_row_pairs(&mut engine, &has_plan);
    #[cfg(all(feature = "tier2-text", exact_tier2_text))]
    crate::tier2_text::install(&mut engine, &has_plan);
    Ok(engine)
}

// Sample at construction so the first source request and subsequent clock ticks share an epoch
#[cfg(all(feature = "ibex-carrier", unix))]
fn supply_launch_time(engine: &mut Interim) -> Result<(), String> {
    use std::time::{SystemTime, UNIX_EPOCH};
    let epoch = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| "The system clock predates 1970. Correct the date and reopen the app.")?;
    let seconds = libc::time_t::try_from(epoch.as_secs()).map_err(|_| {
        "The system date is outside the supported range. Correct it and reopen the app."
    })?;
    let mut local = std::mem::MaybeUninit::<libc::tm>::uninit();
    // localtime_r initializes the supplied record on success
    let offset = unsafe {
        if libc::localtime_r(&seconds, local.as_mut_ptr()).is_null() {
            return Err(
                "Local time is unavailable. Check the time zone and reopen the app.".into(),
            );
        }
        local.assume_init().tm_gmtoff as f64 / 60.
    };
    if engine.set_time(epoch.as_secs_f64() * 1000., offset) != exact_engine_api::Verdict::Accepted {
        return Err(
            "The app rejected the launch time. Check the system date and time zone.".into(),
        );
    }
    Ok(())
}
