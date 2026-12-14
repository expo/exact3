/// Extracts the shared animation timing and transition-gating helpers (`modalRetryDelay`,
/// `withAnimationsEnabled`, `shouldAnimateTransition`) directly from `apple/swift/Applier.swift`
/// so standalone Swift probes stay in lockstep with production code.
#[allow(dead_code)]
pub fn extract_applier_animation_helpers(applier_swift: &str) -> String {
    let start_marker = "#if NAVIGATION || ALERTS\n";
    let start = applier_swift
        .find(start_marker)
        .expect("#if NAVIGATION || ALERTS animation helper block in Applier.swift")
        + start_marker.len();
    let rest = &applier_swift[start..];
    let end = rest
        .find("\n#endif\nfinal class SessionView:")
        .expect("closing #endif before SessionView in Applier.swift");
    format!("import UIKit\n\n{}\n", &rest[..end])
}

/// Extracts `SessionView`'s departing-layer helper methods (`clearDepartingLayers`,
/// `retireNavigationView`, `keepsDepartingAttachment`, `leavesWithPop`) from `Applier.swift`.
#[allow(dead_code)]
pub fn extract_applier_departing_methods(applier_swift: &str) -> String {
    let start = applier_swift
        .find("    func clearDepartingLayers() {")
        .expect("clearDepartingLayers in Applier.swift");
    let rest = &applier_swift[start..];
    let end = rest
        .find("\n  #else\n    @inline(__always) func clearDepartingLayers()")
        .expect("end of NAVIGATION || ALERTS departing methods in Applier.swift");
    format!(
        "import UIKit\n\nextension SessionView {{\n{}\n}}\n",
        &rest[..end]
    )
}

/// Extracts `SceneContent` from `apple/swift/App.swift`.
#[allow(dead_code)]
pub fn extract_scene_content(app_swift: &str) -> String {
    let start = app_swift
        .find("  final class SceneContent: UIView {")
        .expect("SceneContent in App.swift");
    let rest = &app_swift[start..];
    let end = rest
        .find("\n#endif")
        .expect("closing #endif for SceneContent");
    format!(
        "import UIKit\nfunc bindLinkDestination(_: SessionView, _: UIView) {{}}\n{}\n",
        &rest[..end]
    )
}
