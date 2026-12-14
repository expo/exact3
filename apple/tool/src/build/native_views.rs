//! App-owned Apple Swift native module/view discovery (`modules/apple/*.swift`, `LLP 1024`).
//! Confines every discovered source file inside `app_dir/modules/apple/` and never leaks
//! native-view symbols into apps that declare no `NativeView` nodes (`P9`, `P12`).
use std::fs;
use std::path::{Path, PathBuf};

/// Generated `Links.swift` hooks bridging `SessionView` call sites to `NativeViewHost.swift`.
pub const NATIVE_VIEW_HOOKS: &str = "\
@MainActor func appDidFinishLaunching(_ app: AppDelegate) { exactModule.didFinishLaunching() }\n\
@MainActor func appLocation(_ scene: SceneDelegate, _ url: URL) -> String { exactModule.location(for: url) }\n\
@MainActor @inline(__always) func nativeViewType(_ view: SessionView) -> UIView.Type? { SceneNativeViewContainer.self }\n\
@MainActor @inline(__always) func nativeViewFace(_ view: SessionView, _ id: UInt32) { view.syncNativeViewFace(id, moduleType: exactModule) }\n\
@MainActor @inline(__always) func clipNativeViewCornersHook(_ view: SessionView, _ id: UInt32, _ layer: CALayer?) { view.clipNativeViewCorners(id, layer) }\n\
@MainActor @inline(__always) func isNativeViewHook(_ view: SessionView, _ child: UIView) -> Bool { child is SceneNativeViewContainer }\n\
@MainActor @inline(__always) func retireNativeView(_ view: SessionView, _ child: UIView) { view.retireNativeViewChild(child) }\n\
@MainActor @inline(__always) func disposeNativeViews(_ view: SessionView) { view.disposeAllNativeViews() }\n\
@MainActor @inline(__always) func resetRecycledNativeView(_ view: SessionView, _ child: UIView) { view.resetRecycledNativeViewChild(child) }\n";

/// Link static framework slices supplied alongside app-owned Swift views.
pub(super) fn link_frameworks(
    app_dir: &Path,
    sdk: &str,
    bundle: &Path,
    args: &mut Vec<String>,
) -> Result<(), String> {
    let module_dir = app_dir
        .join("modules/apple")
        .canonicalize()
        .map_err(|err| err.to_string())?;
    let sdk_dir = module_dir.join("Frameworks").join(sdk);
    if !sdk_dir.try_exists().map_err(|e| e.to_string())? {
        return Ok(());
    }
    let sdk_dir = sdk_dir.canonicalize().map_err(|err| err.to_string())?;
    if !sdk_dir.starts_with(&module_dir) {
        return Err("native framework directory escapes modules/apple".into());
    }
    let mut frameworks = Vec::new();
    let mut bundles = std::collections::BTreeMap::new();
    for entry in fs::read_dir(&sdk_dir).map_err(|err| err.to_string())? {
        let path = entry.map_err(|err| err.to_string())?.path();
        if path
            .extension()
            .is_none_or(|extension| extension != "framework")
        {
            continue;
        }
        if !path
            .canonicalize()
            .map_err(|err| err.to_string())?
            .starts_with(&sdk_dir)
        {
            return Err(format!(
                "{} escapes the native framework directory",
                path.display()
            ));
        }
        let name = path
            .file_stem()
            .and_then(|stem| stem.to_str())
            .ok_or("native framework name must be UTF-8")?;
        // A static framework has no runtime framework directory. Its resource
        // bundles must be discoverable in the main app before code signing.
        for resource in fs::read_dir(&path).map_err(|e| e.to_string())? {
            let resource = resource.map_err(|e| e.to_string())?;
            if resource
                .path()
                .extension()
                .is_some_and(|ext| ext == "bundle")
                && resource.file_type().map_err(|e| e.to_string())?.is_dir()
            {
                if bundles
                    .insert(resource.file_name(), resource.path())
                    .is_some()
                {
                    return Err(format!(
                        "duplicate resource bundle {}",
                        resource.path().display()
                    ));
                }
            }
        }
        frameworks.push(name.to_owned());
    }
    for (name, source) in bundles {
        let destination = bundle.join(name);
        if destination.is_symlink() {
            return Err("resource bundle destination is a symlink".into());
        }
        if destination.is_dir() {
            fs::remove_dir_all(&destination).map_err(|e| e.to_string())?;
        }
        super::resident::copy_dir(&source, &destination, false)?;
    }
    if !frameworks.is_empty() {
        args.extend([
            "-F".into(),
            sdk_dir.display().to_string(),
            "-Xlinker".into(),
            "-ObjC".into(),
        ]);
        frameworks.sort();
        for name in frameworks {
            args.extend(["-framework".into(), name]);
        }
    }
    Ok(())
}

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
        if canon.is_dir() && !(dir == base && name == "Frameworks") {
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
    if !uses_native_views && (plan.hatches.is_empty() || swift_files.is_empty()) {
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

#[cfg(test)]
mod framework_tests {
    use super::*;

    #[test]
    fn only_link_the_selected_sdk_and_copy_its_resources() {
        let app = tempfile::tempdir().unwrap();
        let bundle = tempfile::tempdir().unwrap();
        let base = app.path().join("modules/apple/Frameworks");
        for sdk in ["iphoneos", "iphonesimulator"] {
            let dir = base.join(sdk).join("Tiles.framework");
            fs::create_dir_all(dir.join("Tiles.bundle")).unwrap();
            fs::write(dir.join("Tiles.bundle/icon"), sdk).unwrap();
            fs::write(dir.join("internal.swift"), "").unwrap();
        }
        assert!(discover_swift_sources(app.path()).unwrap().is_empty());
        let mut args = vec![];
        link_frameworks(app.path(), "iphonesimulator", bundle.path(), &mut args).unwrap();
        assert!(args.ends_with(&["-framework".into(), "Tiles".into()]));
        assert_eq!(
            fs::read_to_string(bundle.path().join("Tiles.bundle/icon")).unwrap(),
            "iphonesimulator"
        );
        let duplicate = base.join("iphonesimulator/Other.framework/Tiles.bundle");
        fs::create_dir_all(duplicate).unwrap();
        assert!(link_frameworks(app.path(), "iphonesimulator", bundle.path(), &mut args).is_err());
    }
}
