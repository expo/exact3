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
mod tests {
    use super::*;
    use exact_plan::Value;

    #[test]
    fn packages_the_authored_import_and_never_rescues_a_failed_edit() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path();
        let source = dir.join("app.contract");
        fs::write(&source, "type Status = { label: string }\ncomponent App:\n  resource reading = readStatus() as shape Status else empty()\n  view:\n    text reading.label\n").unwrap();
        let (plan, map) = contract::compile_path_mapped(&source).unwrap();
        let resolve_here = || resolve(dir, &plan, &map, false, false, false);
        assert!(resolve_here().is_err());
        fs::write(dir.join("app.ibc"), b"legacy").unwrap();
        assert_eq!(resolve_here().unwrap().unwrap(), b"legacy");
        fs::remove_file(dir.join("app.ibc")).unwrap();
        fs::write(
            dir.join("app.ts"),
            "import { label } from './status'; export function readStatus() { return { label }; }",
        )
        .unwrap();
        let product = tempfile::tempdir().unwrap();
        for value in ["first", "second"] {
            fs::write(
                dir.join("status.ts"),
                format!("export const label = '{value}';"),
            )
            .unwrap();
            if exact_js_ts_build::Tools::resolve().is_err() {
                assert!(resolve_here().unwrap_err().contains("EXACT_TS_TOOLS_DIR"));
                return;
            }
            let bytecode = resolve_here().unwrap().unwrap();
            super::super::delivery::stage_bundle_assets(
                product.path(),
                Some(b"{}"),
                None,
                &plan.encode(),
                Some(&bytecode),
            )
            .unwrap();
            let installed = fs::read(product.path().join("app.ibc")).unwrap();
            let assets: std::collections::BTreeMap<String, exact_delivery::Blob> =
                serde_json::from_slice(
                    &fs::read(product.path().join("delivery-assets.json")).unwrap(),
                )
                .unwrap();
            use sha2::{Digest, Sha256};
            assert_eq!(
                assets["app.ibc"].sha256,
                <[u8; 32]>::from(Sha256::digest(&installed))
            );
            let mut carrier = exact_js_ibex::IbexAppCarrier::from_bytes(
                &plan.encode(),
                installed,
                Default::default(),
            )
            .unwrap();
            let reply = carrier
                .invoke_bytes("readStatus", &Value::list(vec![]).to_bytes())
                .unwrap()
                .0;
            assert_eq!(
                Value::from_bytes(&reply).unwrap(),
                Value::record(vec![value.into()])
            );
            if value == "first" {
                assert!(!dir.join("app.ibc").exists());
                fs::write(dir.join("app.ibc"), bytecode).unwrap();
            }
        }
        fs::write(dir.join("status.ts"), "export const label = ;").unwrap();
        assert!(resolve_here().is_err());
        fs::write(&source, "component App:\n  view:\n    text \"Ready\"\n").unwrap();
        let (plain, map) = contract::compile_path_mapped(&source).unwrap();
        assert!(resolve(dir, &plain, &map, false, false, false)
            .unwrap()
            .is_none());
        super::super::delivery::stage_bundle_assets(
            product.path(),
            Some(b"{}"),
            None,
            &plain.encode(),
            None,
        )
        .unwrap();
        assert!(!product.path().join("app.ibc").exists());
    }
}
