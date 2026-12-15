use contract::SourceMap;
use exact_js_ts_build::{build_with_hoisted_packages, compile_to_ibc, BuildMode, BuildRequest};
use exact_plan::Plan;
use std::{fs, path::Path};

/// Select one byte stream for both the delivery manifest and the installed carrier.
pub(super) fn resolve(
    dir: &Path,
    plan: &Plan,
    map: &SourceMap,
    development: bool,
    resident: bool,
    origin: bool,
) -> Result<Option<Vec<u8>>, String> {
    let sidecar = dir.join("app.ibc");
    let sources = exact_core_plan::app_sources(plan);
    let authored = !resident && dir.join("app.ts").is_file();
    if origin && (sidecar.is_file() || (authored && !sources.is_empty())) {
        return Err("iOS origin and account-origin products do not carry `app.ibc` yet; build without an origin collection to use app sources.".into());
    }
    if authored && !sources.is_empty() {
        let declarations = map
            .publication_declarations(plan, true, false)?
            .ok_or("missing TypeScript declarations for app.ts")?;
        let app = dir.canonicalize().map_err(|e| e.to_string())?;
        let expected =
            exact_core_plan::app_sources(declarations.widget_sources.as_ref().unwrap_or(plan));
        let request = BuildRequest {
            app_dir: &app,
            entry_file: "app.ts",
            contract_dts: &declarations.text,
            expected_sources: &expected,
            dep_root: None,
            grants: Default::default(),
            mode: if development {
                BuildMode::Development {
                    skip_typecheck: false,
                }
            } else {
                BuildMode::Release
            },
        };
        return build_with_hoisted_packages(&request)
            .and_then(|bundle| compile_to_ibc(&bundle))
            .map(Some)
            .map_err(|e| format!("app.ts [{}]: {e}", e.code()));
    }
    if !authored && sidecar.is_file() {
        return fs::read(&sidecar)
            .map(Some)
            .map_err(|e| format!("read {}: {e}", sidecar.display()));
    }
    if !sources.is_empty() && !(development && resident) {
        let flavor = if development {
            "standalone development"
        } else {
            "release"
        };
        return Err(format!("iOS {flavor} cannot answer app-source calls from {}. Supply app.ts or precompiled app.ibc beside app.contract.", sources.join(", ")));
    }
    Ok(None)
}

#[cfg(test)]
#[path = "app_bytecode_tests.rs"]
mod tests;
