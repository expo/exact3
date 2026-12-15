//! App-owned Swift views (LLP 1024) use an app-specific AppKit host.
use exact_plan::Plan;
use std::path::{Path, PathBuf};

pub(crate) fn sources(plan: &Plan, app: &Path) -> Result<Vec<PathBuf>, String> {
    if !exact_core_link::plan_uses_native_views(plan) {
        return Ok(Vec::new());
    }
    let files = exact_apple_tool::build::native_views::discover_swift_sources(app)?;
    if files.is_empty() {
        return Err("macOS native views require an implementation in `modules/apple/*.swift`. Define an `ExactModule` subclass and `let exactModule: ExactModule.Type = ...`.".into());
    }
    Ok(files)
}

pub(crate) fn emit(enabled: bool, swift: &mut String) {
    if enabled {
        swift.push_str(include_str!("../swift/NativeViews.swift"));
    } else {
        swift.push_str(
            r#"
@inline(__always) func macNativeView(_ kind: UInt32, _ old: NSView?) -> NSView? { nil }
@inline(__always) func placeNewMacNativeView(_ view: NSView, _ frame: CGRect, _ id: UInt32, _ snapshot: Snapshot) -> Bool { false }
@inline(__always) func configureMacNativeView(_ view: NSView, _ host: SessionView, _ node: ExactSceneNode, _ blocked: Bool) throws -> Bool { false }
@inline(__always) func retireMacNativeView(_ view: NSView) {}
@inline(__always) func closeMacNativeViews(_ host: SessionView) {}
"#,
        );
    }
}
