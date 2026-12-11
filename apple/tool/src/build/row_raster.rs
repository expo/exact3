use std::path::{Path, PathBuf};

/// Off-main `CoreEngine` worker C header declarations (`LLP 1250.001`, `P2`, `P9`).
pub(crate) const WORKER_ENGINE_C_HEADER: &str = "\
typedef void *(*ExactWorkerCtxCreate)(void);\n\
typedef void (*ExactWorkerCtxDrop)(void *);\n\
typedef void (*ExactWorkerStyledMeasure)(void *, const ExactSceneMeasureRun *, size_t, const ExactSceneMeasureParagraph *, const uint8_t *, size_t, float, ExactSceneMetrics *);\n\
void *exact_worker_create_styled_ctx_inputs(const uint8_t *, size_t, uint64_t, float, float, float, ExactWorkerCtxCreate, ExactWorkerCtxDrop, ExactWorkerStyledMeasure, void *);\n\
void exact_worker_set_wake(void *, void *, void (*)(void *), void (*)(void *));\n";

/// Off-main `CoreEngine` worker Swift lifecycle hooks (`LLP 1250.001`, `P9`).
pub(super) const WORKER_ENGINE_HOOKS: &str = "\
func attachWorkerHost(_ view: SessionView, _ session: UnsafeMutableRawPointer) { WorkerSessionHost.attach(to: view, session: session) }
func closeWorkerHost(_ view: SessionView) { WorkerSessionHost.detach(from: view) }
";

/// Returns whether a list app should run the off-main `CoreEngine` worker (`LLP 1250.001`).
///
/// Automatically enabled on release core-product virtualized list apps (`reports == true`,
/// keeping `apps/hello` at 0 B delta, `P9`), unless explicitly disabled via
/// `EXACT_APPLE_WORKER=0` or `/apple/workerEngine: false` in `app.json`, or when an
/// unsupported companion feature (`field`, `ibex_carrier`, `tier2`, or `worlds`) would cast
/// the session handle as `*mut Session<CoreEngine>` instead of `*mut WorkerSession` (`P13`).
#[allow(clippy::too_many_arguments)]
pub(crate) fn worker_engine_enabled(
    reports: bool,
    own_core: bool,
    text_styles: bool,
    navigation: bool,
    native_hints: bool,
    field: bool,
    ibex_carrier: bool,
    tier2: bool,
    worlds: bool,
    development: bool,
    simulator: bool,
    app_dir: &Path,
) -> bool {
    if !reports
        || !own_core
        || !text_styles
        || navigation
        || native_hints
        || field
        || ibex_carrier
        || tier2
        || worlds
    {
        return false;
    }
    if let Some(v) = std::env::var_os("EXACT_APPLE_WORKER") {
        return v == "1";
    }
    if let Some(flag) = std::fs::read_to_string(app_dir.join("app.json"))
        .ok()
        .and_then(|s| serde_json::from_str::<serde_json::Value>(&s).ok())
        .and_then(|v| v.pointer("/apple/workerEngine")?.as_bool())
    {
        return flag;
    }
    // Auto-enable on release device list builds; keep simulator/development acceptance harnesses
    // on synchronous main-thread drive unless explicitly opted in.
    !development && !simulator
}

/// Off-main list-row raster hooks for an opted-in list app (`LLP 1238.000` D4, P9).
/// They outrank `SessionView`'s private generic fallbacks without adding stored properties.
pub(super) const ROW_RASTER_HOOKS: &str = "\
func prepareRowRasterApply(_ view: SessionView, _ snapshot: Snapshot, _ touched: inout Set<UInt32>, _ gates: inout Set<UInt32>, _ geometry: inout [UInt32], _ replaced: inout [UInt32], _ reordered: inout [UInt32], _ moved: inout [UInt32], _ removed: [UInt32]) { RowRasterHost.prepareApply(view, snapshot: snapshot, touched: &touched, gates: &gates, geometry: &geometry, replaced: &replaced, reordered: &reordered, moved: &moved, removed: removed) }
func finishRowRasterApply(_ view: SessionView, _ snapshot: Snapshot) { RowRasterHost.finishApply(view, snapshot: snapshot) }
func setRowRasterScrolling(_ view: SessionView, _ scrolling: Bool) { RowRasterHost.setScrolling(view, scrolling: scrolling) }
func setRowRasterScrollerActive(_ view: SessionView, _ scrollId: UInt32, _ active: Bool) { RowRasterHost.setScrollerActive(view, scrollId: scrollId, active: active) }
func checkRowRasterPendingScroll(_ view: SessionView, _ scroll: UIScrollView) { RowRasterHost.materializeApproachingRows(view, scroll: scroll) }
func refreshRowRasterTraits(_ view: SessionView) { RowRasterHost.refreshTraits(view) }
func closeRowRasterHost(_ view: SessionView) { RowRasterHost.detach(from: view) }
";

/// Returns whether a list app should enable the off-main row raster shelf (`LLP 1238.000`, `LLP 1250.002`).
///
/// Automatically enabled for release device virtualized list builds (`reports == true`), keeping
/// `apps/hello` (`reports == false`) at 0 B (`P9`), unless explicitly disabled via
/// `EXACT_APPLE_ROW_RASTER=0` or `/apple/rowRaster: false` in `app.json`.
pub(super) fn row_raster_enabled(
    reports: bool,
    development: bool,
    simulator: bool,
    app_dir: &Path,
) -> bool {
    if !reports {
        return false;
    }
    if let Some(v) = std::env::var_os("EXACT_APPLE_ROW_RASTER") {
        return v == "1";
    }
    if let Some(flag) = std::fs::read_to_string(app_dir.join("app.json"))
        .ok()
        .and_then(|s| serde_json::from_str::<serde_json::Value>(&s).ok())
        .and_then(|v| v.pointer("/apple/rowRaster")?.as_bool())
    {
        return flag;
    }
    !development && !simulator
}

/// Appends the opt-in `apple/row-raster/*.swift` sources when enabled (`P9`).
pub(super) fn attach_row_raster_sources(
    reports: bool,
    development: bool,
    simulator: bool,
    app_dir: &Path,
    root: &Path,
    sources: &mut Vec<PathBuf>,
) -> bool {
    let enabled = row_raster_enabled(reports, development, simulator, app_dir);
    if enabled {
        sources.extend([
            root.join("apple/row-raster/RowRasterShelf.swift"),
            root.join("apple/row-raster/RowRasterPainter.swift"),
            root.join("apple/row-raster/RowRasterHost.swift"),
        ]);
    }
    enabled
}

/// Appends optional Swift bridge headers and sources for selected capabilities (`P9`).
pub(crate) fn attach_optional_bridges(
    app_dir: &Path,
    flags: (bool, bool, bool, bool),
    root: &Path,
    header: &mut String,
    sources: &mut Vec<PathBuf>,
) -> (bool, bool) {
    let (gestures, reports, development, simulator) = flags;
    let ibex_carrier = app_dir.join("app.ibc").is_file();
    if ibex_carrier {
        header.push_str(super::IBEX_CARRIER_C_HEADER);
        sources.push(root.join("apple/swift/IbexCarrier.swift"));
    }
    if gestures {
        header.push_str(super::GESTURE_BRIDGE_C_HEADER);
        sources.push(root.join("apple/swift/GestureBridge.swift"));
    }
    let row_raster =
        attach_row_raster_sources(reports, development, simulator, app_dir, root, sources);
    (ibex_carrier, row_raster)
}

/// Emit `Links.swift` for a list app with or without off-main row raster (`LLP 1238.000` D4).
pub fn emit_row_raster_list_links(row_raster: bool) -> String {
    let mut out = super::launch_hooks(false, false, false, false, false);
    out += "func appLinks(_ openAtCreation: Bool) -> UnsafeMutableRawPointer? { nil }\n";
    out += "func installAppInputs(_ session: UnsafeMutableRawPointer) -> Bool { true }\n";
    out += &super::create_app_session("exact_session_create", "measureText", false);
    super::SwiftHooks {
        row_recycle: true,
        row_raster,
        scroll: true,
        ..Default::default()
    }
    .emit(&mut out);
    out
}

#[cfg(test)]
mod tests {
    use super::super::SwiftHooks;

    #[test]
    fn row_raster_hooks_are_absent_unless_opted_in() {
        let mut default_list = String::new();
        SwiftHooks {
            row_recycle: true,
            ..SwiftHooks::default()
        }
        .emit(&mut default_list);
        assert!(
            !default_list.contains("RowRasterHost"),
            "default list apps stay off row raster until opted in (P9)"
        );

        let mut opted_in = String::new();
        SwiftHooks {
            row_recycle: true,
            row_raster: true,
            images: true,
            ..SwiftHooks::default()
        }
        .emit(&mut opted_in);
        assert!(opted_in.contains("RowRasterHost.prepareApply("));
        assert!(opted_in.contains("RowRasterHost.detach(from: view)"));
        assert!(opted_in.contains("coordinateImageDecodedBudget"));
        assert!(opted_in.contains("trimImageDecodedCache"));

        let mut typo = String::new();
        SwiftHooks {
            row_recycle: true,
            row_raster: true,
            typography: true,
            ..SwiftHooks::default()
        }
        .emit(&mut typo);
        assert!(typo.contains("row.family <= 2 || row.family == 5 || row.family == 6"));
        assert!(typo.contains("let mono = row.family == 5 || row.family == 6"));
        assert!(!typo.contains("row.family <= 4"));
        assert!(!typo.contains("monospace: row.family == 4"));
    }

    #[test]
    fn launch_hooks_use_transport_app_delegate_and_delivery_hooks_transfer_single_open_1240_002() {
        let release_transport = super::super::launch_hooks(false, false, true, false, false);
        assert!(release_transport.contains("typealias LaunchAppDelegate = TransportAppDelegate"));
        assert!(!release_transport.contains("class LaunchAppDelegate"));

        let release_plain = super::super::launch_hooks(false, false, false, false, false);
        assert!(release_plain.contains("typealias LaunchAppDelegate = UIResponder"));
        assert!(!release_plain.contains("TransportAppDelegate"));

        let mut deliv = String::new();
        SwiftHooks {
            delivery: super::super::DeliveryHooks::View,
            ..SwiftHooks::default()
        }
        .emit(&mut deliv);
        assert!(
            deliv.contains("func prepareScreenDeliveryPlan(_ screen: ScreenController) -> Data?")
        );
        assert!(deliv.contains("DeliveryHost.transfer(from: screen, to: view)"));
    }

    #[test]
    fn worker_engine_disqualifies_incompatible_companion_features() {
        let dir = std::path::Path::new(".");
        // Baseline eligible release device core virtualized list app enables worker engine.
        assert!(super::worker_engine_enabled(
            true, true, true, false, false, false, false, false, false, false, false, dir,
        ));
        // Each incompatible companion feature (`field`, `ibex_carrier`, `tier2`, `worlds`)
        // must fail-closed to false so `*mut WorkerSession` is never cast to `*mut Session`.
        assert!(!super::worker_engine_enabled(
            true, true, true, false, false, true, false, false, false, false, false, dir,
        ));
        assert!(!super::worker_engine_enabled(
            true, true, true, false, false, false, true, false, false, false, false, dir,
        ));
        assert!(!super::worker_engine_enabled(
            true, true, true, false, false, false, false, true, false, false, false, dir,
        ));
        assert!(!super::worker_engine_enabled(
            true, true, true, false, false, false, false, false, true, false, false, dir,
        ));
    }
}
