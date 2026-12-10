use std::path::{Path, PathBuf};

/// Off-main list-row raster hooks for an opted-in list app (`LLP 1238.000` D4, P9).
/// They outrank `SessionView`'s private generic fallbacks without adding stored properties.
pub(super) const ROW_RASTER_HOOKS: &str = "\
func prepareRowRasterApply(_ view: SessionView, _ snapshot: Snapshot, _ touched: Set<UInt32>, _ removed: [UInt32]) -> (Set<UInt32>, [UInt32]) { RowRasterHost.prepareApply(view, snapshot: snapshot, touched: touched, removed: removed) }
func finishRowRasterApply(_ view: SessionView, _ snapshot: Snapshot) { RowRasterHost.finishApply(view, snapshot: snapshot) }
func setRowRasterScrolling(_ view: SessionView, _ scrolling: Bool) { RowRasterHost.setScrolling(view, scrolling: scrolling) }
func closeRowRasterHost(_ view: SessionView) { RowRasterHost.detach(from: view) }
";

/// Returns whether a list app opted into the Slice 1 off-main row raster shelf (`LLP 1238.000`).
pub(super) fn row_raster_enabled(reports: bool, app_dir: &Path) -> bool {
    if !reports {
        return false;
    }
    if std::env::var_os("EXACT_APPLE_ROW_RASTER").is_some_and(|v| v == "1") {
        return true;
    }
    std::fs::read_to_string(app_dir.join("app.json"))
        .ok()
        .and_then(|s| serde_json::from_str::<serde_json::Value>(&s).ok())
        .and_then(|v| v.pointer("/apple/rowRaster")?.as_bool())
        == Some(true)
}

/// Appends the opt-in `apple/row-raster/*.swift` sources when enabled (`P9`).
pub(super) fn attach_row_raster_sources(
    reports: bool,
    app_dir: &Path,
    root: &Path,
    sources: &mut Vec<PathBuf>,
) -> bool {
    let enabled = row_raster_enabled(reports, app_dir);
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
    flags: (bool, bool),
    root: &Path,
    header: &mut String,
    sources: &mut Vec<PathBuf>,
) -> (bool, bool) {
    let (gestures, reports) = flags;
    let ibex_carrier = app_dir.join("app.ibc").is_file();
    if ibex_carrier {
        header.push_str(super::IBEX_CARRIER_C_HEADER);
        sources.push(root.join("apple/swift/IbexCarrier.swift"));
    }
    if gestures {
        header.push_str(super::GESTURE_BRIDGE_C_HEADER);
        sources.push(root.join("apple/swift/GestureBridge.swift"));
    }
    let row_raster = attach_row_raster_sources(reports, app_dir, root, sources);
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
}
