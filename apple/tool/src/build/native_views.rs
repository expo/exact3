//! App-owned Apple Swift native module/view discovery (`modules/apple/*.swift`, `LLP 1024`).
//! Confines every discovered source file inside `app_dir/modules/apple/` and never leaks
//! native-view symbols into apps that declare no `NativeView` nodes (`P9`, `P12`).
use std::fs;
use std::path::{Path, PathBuf};

/// Generated `Links.swift` hooks bridging `SessionView` call sites to `NativeViewHost.swift`.
pub const NATIVE_VIEW_HOOKS: &str = "\
@MainActor @inline(__always) func nativeViewType(_ view: SessionView) -> UIView.Type? { SceneNativeViewContainer.self }\n\
@MainActor @inline(__always) func nativeViewFace(_ view: SessionView, _ id: UInt32) { view.syncNativeViewFace(id, moduleType: exactModule) }\n\
@MainActor @inline(__always) func clipNativeViewCornersHook(_ view: SessionView, _ id: UInt32, _ layer: CALayer?) { view.clipNativeViewCorners(id, layer) }\n\
@MainActor @inline(__always) func isNativeViewHook(_ view: SessionView, _ child: UIView) -> Bool { child is SceneNativeViewContainer }\n\
@MainActor @inline(__always) func retireNativeView(_ view: SessionView, _ child: UIView) { view.retireNativeViewChild(child) }\n\
@MainActor @inline(__always) func disposeNativeViews(_ view: SessionView) { view.disposeAllNativeViews() }\n\
@MainActor @inline(__always) func resetRecycledNativeView(_ view: SessionView, _ child: UIView) { view.resetRecycledNativeViewChild(child) }\n";

/// Return sorted canonical paths to `modules/apple/*.swift` confined inside `app_dir/modules/apple`.
pub(crate) fn discover_swift_sources(app_dir: &Path) -> Result<Vec<PathBuf>, String> {
    let mod_dir = app_dir.join("modules/apple");
    if !mod_dir.exists() {
        return Ok(Vec::new());
    }
    let app_canon = app_dir
        .canonicalize()
        .map_err(|e| format!("cannot canonicalize app dir {}: {e}", app_dir.display()))?;
    let base = mod_dir
        .canonicalize()
        .map_err(|e| format!("cannot open modules/apple: {e}"))?;
    if !base.starts_with(&app_canon) {
        return Err("modules/apple escapes the app directory".into());
    }
    if !base.is_dir() {
        return Err("modules/apple must be a directory".into());
    }
    let mut out = Vec::new();
    walk_swift(&base, &base, &mut out)?;
    out.sort();
    Ok(out)
}

fn walk_swift(base: &Path, dir: &Path, out: &mut Vec<PathBuf>) -> Result<(), String> {
    let entries = fs::read_dir(dir)
        .map_err(|e| format!("cannot read {}: {e}", dir.display()))?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| format!("cannot read directory entry: {e}"))?;
    for entry in entries {
        let name = entry.file_name();
        if name.to_string_lossy().starts_with('.') {
            continue;
        }
        let path = entry.path();
        let canon = path
            .canonicalize()
            .map_err(|e| format!("cannot resolve {}: {e}", path.display()))?;
        if !canon.starts_with(base) {
            return Err(format!(
                "modules/apple file {} escapes modules/apple",
                path.display()
            ));
        }
        if canon.is_dir() {
            walk_swift(base, &canon, out)?;
        } else if canon.is_file() && canon.extension().is_some_and(|e| e == "swift") {
            out.push(canon);
        }
    }
    Ok(())
}

/// Discover and validate app-owned Apple native view Swift sources for `plan`.
/// Returns `(native_views_enabled, extra_swift_sources)`.
pub(crate) fn select(
    plan: &exact_plan::Plan,
    app_dir: &Path,
    canvas: bool,
    resident: bool,
) -> Result<(bool, Vec<PathBuf>), String> {
    let uses_native_views = exact_core_link::plan_uses_native_views(plan);
    let swift_files = discover_swift_sources(app_dir)?;
    if !uses_native_views {
        return Ok((false, Vec::new()));
    }
    if canvas {
        return Err(
            "plans combining Canvas and app-owned native views are not yet supported on Apple"
                .into(),
        );
    }
    if resident {
        return Err("resident iOS sessions cannot link app-owned Swift native views; build a standalone iOS app instead".into());
    }
    if swift_files.is_empty() {
        return Err("app places a native view tag on iOS, but no `modules/apple/*.swift` implementation was found (define `ExactModule` and `let exactModule: ExactModule.Type = ...`)".into());
    }
    Ok((true, swift_files))
}
