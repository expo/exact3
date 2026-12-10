//! Pay-for-use native-module web package bundling and runtime wiring (`LLP 1241` D3, P9, P12).
//! Emits zero bytes and zero files when a plan reaches no native modules, views, or events.
use crate::{plan::Plan, resource::quote};
use exact_plan::{NodesRow, ResourcesRow};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

/// The 13 locked Beta packages with first-party Web adapters under `modules/packages/<slug>/web/`.
const BETA_SLUGS: &[&str] = &[
    "auth-session",
    "background",
    "clipboard",
    "device",
    "keyboard",
    "local-auth",
    "local-server",
    "media",
    "notifications",
    "oauth",
    "photos",
    "sign-in",
    "webview",
];

#[derive(Clone, Default)]
pub(crate) struct Modules {
    /// Extension short name -> emitted relative asset path (e.g. `"exact-pkg/clipboard.mjs"`).
    pub(crate) loaders: BTreeMap<String, String>,
    /// Extension short name -> web config JSON object from `app.json` `"packages"`.
    pub(crate) configs: BTreeMap<String, Value>,
    /// Normalized newline-joined grant lines from `app.json` `"grants"`.
    pub(crate) grants: String,
    /// Plan-declared module operations by source name (`source -> (extension, declared)`).
    pub(crate) ops: BTreeMap<String, (String, String)>,
    /// Emitted module host runtime path (`"exact-modules.mjs"` when enabled).
    pub(crate) host_path: String,
}

impl Modules {
    pub(crate) fn enabled(&self) -> bool {
        !self.loaders.is_empty()
    }

    pub(crate) fn init(
        manifest: &Value,
        plan: &mut Plan,
        map: &contract::SourceMap,
        app: &Path,
        census: &mut crate::census::Census,
        assets: &mut BTreeMap<String, Vec<u8>>,
    ) -> Result<(), Box<exact_diag::Diagnostic>> {
        if plan.modules.is_empty() && plan.views.is_empty() && plan.module_events.is_empty() {
            return Ok(());
        }
        let modules = Self::read(manifest, plan, map, app, assets).map_err(|why| {
            crate::diagnostic::refusal(
                crate::diagnostic::INPUT,
                why,
                "Declare the package in app.json \"packages\" and ensure its web adapter exists under modules/packages/",
            )
        })?;
        plan.facts.modules = modules.clone();
        census.modules = modules;
        Ok(())
    }

    fn read(
        manifest: &Value,
        plan: &exact_plan::Plan,
        map: &contract::SourceMap,
        app: &Path,
        assets: &mut BTreeMap<String, Vec<u8>>,
    ) -> Result<Self, String> {
        let sdk_root = Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .ok_or("cannot locate workspace root for modules/packages")?;
        let reached_slices = contract::reached_module_slices(plan);
        let mut slices_by_pkg: BTreeMap<&str, BTreeSet<&str>> = BTreeMap::new();
        for (pkg, slice) in &reached_slices {
            slices_by_pkg
                .entry(pkg.as_str())
                .or_default()
                .insert(slice.as_str());
        }
        let mut loaders = BTreeMap::new();
        let mut configs = BTreeMap::new();
        let mut ops = BTreeMap::new();
        let mut needs_auth_callback = false;

        for row in &plan.modules {
            let source = plan.str(plan.sources[row.source.0 as usize].name);
            let ext = plan.str(row.extension);
            let declared = plan.str(row.declared);
            ops.insert(source.into(), (ext.into(), declared.into()));
        }

        for (ext, pkg) in plan.package_extensions() {
            let slug = pkg
                .split_once('/')
                .filter(|(scope, _)| *scope == "@exact")
                .map_or(ext, |(_, name)| name);
            if BETA_SLUGS.contains(&slug) {
                let web_dir = sdk_root.join("modules/packages").join(slug).join("web");
                let slices = slices_by_pkg.get(pkg);
                let (entry_file, extras): (&str, &[&str]) = match slug {
                    "media" => match slices.map(BTreeSet::len) {
                        Some(1) if slices.unwrap().contains("audio") => ("audio.mjs", &[]),
                        Some(1) if slices.unwrap().contains("camera") => ("camera.mjs", &[]),
                        _ => ("media.mjs", &["audio.mjs", "camera.mjs"]),
                    },
                    "sign-in" => match slices.map(BTreeSet::len) {
                        Some(1) if slices.unwrap().contains("apple") => ("apple.mjs", &[]),
                        Some(1) if slices.unwrap().contains("google") => ("google.mjs", &[]),
                        _ => ("sign-in.mjs", &["apple.mjs", "google.mjs"]),
                    },
                    _ => (&format!("{slug}.mjs"), &[]),
                };
                let entry_path = web_dir.join(entry_file);
                let bytes = std::fs::read(&entry_path).map_err(|e| {
                    format!("Package {pkg} web adapter {}: {e}", entry_path.display())
                })?;
                let emitted = format!("exact-pkg/{slug}/{entry_file}");
                assets.insert(emitted.clone(), bytes);
                for extra in extras {
                    let extra_path = web_dir.join(extra);
                    let extra_bytes = std::fs::read(&extra_path).map_err(|e| {
                        format!("Package {pkg} slice {}: {e}", extra_path.display())
                    })?;
                    assets.insert(format!("exact-pkg/{slug}/{extra}"), extra_bytes);
                }
                loaders.insert(ext.to_owned(), format!("./{emitted}"));
                if matches!(slug, "auth-session" | "oauth") {
                    needs_auth_callback = true;
                }
            } else if let Some(entry_path) = resolve_interface_provider(plan, map, app, ext, pkg)? {
                let bytes = std::fs::read(&entry_path).map_err(|e| {
                    format!("Package {pkg} web provider {}: {e}", entry_path.display())
                })?;
                let emitted = format!("exact-pkg/{ext}.mjs");
                assets.insert(emitted.clone(), bytes);
                loaders.insert(ext.to_owned(), format!("./{emitted}"));
            } else {
                return Err(format!(
                    "Package {pkg} ({ext}) has no web implementation available"
                ));
            }
            if let Some(cfg) = manifest
                .get("packages")
                .and_then(|p| p.get(pkg))
                .and_then(|p| p.get("web"))
            {
                configs.insert(ext.to_owned(), cfg.clone());
            }
        }

        if loaders.is_empty() {
            return Ok(Self::default());
        }

        assets.insert(
            "exact-modules.mjs".into(),
            include_str!("modules.js").as_bytes().to_vec(),
        );
        if needs_auth_callback {
            let auth_dir = sdk_root.join("modules/web");
            for (src, dst) in [
                ("auth-callback.html", ".exact/auth/callback"),
                ("auth-callback.js", ".exact/auth/callback.js"),
            ] {
                let bytes = std::fs::read(auth_dir.join(src))
                    .map_err(|e| format!("auth callback asset {src}: {e}"))?;
                assets.insert(dst.into(), bytes);
            }
        }

        let grants = manifest
            .get("grants")
            .and_then(Value::as_array)
            .map(|items| {
                items
                    .iter()
                    .filter_map(Value::as_str)
                    .collect::<Vec<_>>()
                    .join("\n")
            })
            .unwrap_or_default();

        Ok(Self {
            loaders,
            configs,
            grants,
            ops,
            host_path: "./exact-modules.mjs".into(),
        })
    }

    pub(crate) fn admits_view(&self, plan: &Plan, node: &NodesRow) -> bool {
        self.enabled()
            && node.node_type == exact_kernel_style::NodeType::NativeView as u8
            && !plan.views.is_empty()
    }

    pub(crate) fn has_operation(&self, source: &str) -> bool {
        self.ops.contains_key(source)
    }

    pub(crate) fn operation(&self, source: &str) -> Option<(&str, &str)> {
        self.ops
            .get(source)
            .map(|(ext, op)| (ext.as_str(), op.as_str()))
    }
}

fn resolve_interface_provider(
    plan: &exact_plan::Plan,
    map: &contract::SourceMap,
    app: &Path,
    ext: &str,
    pkg: &str,
) -> Result<Option<PathBuf>, String> {
    let Ok(admitted) = contract::Manifest::read(app) else {
        return Ok(None);
    };
    let bindings = contract::web_package_bindings(plan, map, &admitted);
    let Some(entry) = bindings.get(ext) else {
        return Ok(None);
    };
    let Some(provider) = entry.get("provider") else {
        return Ok(None);
    };
    let Some(file) = provider.get("file").and_then(Value::as_str) else {
        return Ok(None);
    };
    let Some(js) = provider
        .get("declaration")
        .and_then(|d| d.get("sources"))
        .and_then(|s| s.get("javascript"))
        .and_then(Value::as_array)
        .and_then(|a| a.first())
        .and_then(Value::as_str)
    else {
        return Ok(None);
    };
    let resolved = Path::new(file)
        .parent()
        .ok_or_else(|| format!("Package {pkg} provider path invalid"))?
        .join(js);
    Ok(Some(resolved))
}

pub(crate) fn resource(plan: &Plan, row: &ResourcesRow) -> bool {
    plan.facts.modules.enabled() && plan.facts.modules.has_operation(plan.str(row.source))
}

pub(crate) fn runtime(plan: &Plan) -> String {
    if !plan.facts.modules.enabled() {
        return String::new();
    }
    let m = &plan.facts.modules;
    let bound = m
        .loaders
        .iter()
        .map(|(ext, path)| format!("{}:()=>import({})", quote(ext), quote(path)))
        .collect::<Vec<_>>()
        .join(",");
    let configs = crate::sanitize::escape_inline_script(
        &serde_json::to_string(&m.configs).unwrap_or_else(|_| "{}".into()),
    );
    let grants = quote(&m.grants);
    let host_url = quote(&m.host_path);
    format!(
        "let $modHost=null;const $modReady=import({host_url}).then(m=>{{$modHost=m.modules({{}},{{{bound}}},{{}},{{}},{{configs:{configs},grants:{grants}}});$modHost(r);return $modHost;}});\
        function moduleCommand(ext,op,args){{$modReady.then(h=>h?.command(ext,op,args),()=>{{}});}}\
        function moduleSend(idx,ext,op,args){{const m=mutations[idx];m.pending=true;m.failure=null;$modReady.then(h=>h.call(ext,op,args)).then(v=>{{if(hidden)return;turn(()=>{{m.pending=false;if(v&&typeof v==='object'&&typeof v.error==='string'){{m.failure=['error',v.error,''];}}else{{m.value=v;m.failure=null;}}}});}},e=>{{if(hidden)return;turn(()=>{{m.pending=false;m.failure=['error',String(e?.message??e),''];}});}});}}\
        addEventListener('pagehide',e=>{{if(!e.persisted)$modHost?.destroy();}});"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hello_emits_zero_module_assets_or_script() {
        let temp = tempfile::tempdir().unwrap();
        let app = Path::new(env!("CARGO_MANIFEST_DIR")).join("../apps/hello");
        let out = temp.path().join("hello");
        let result = crate::build(&crate::Build {
            app,
            out: out.clone(),
            development: false,
            fragment: None,
        });
        assert_eq!(
            result.verdict,
            exact_op::Verdict::Pass,
            "{:?}",
            result.findings
        );
        assert!(!out.join("exact-modules.mjs").exists());
        assert!(!out.join("exact-pkg").exists());
        let html = std::fs::read_to_string(out.join("index.html")).unwrap();
        assert!(!html.contains("$modHost"));
        assert!(!html.contains("exact-modules.mjs"));
    }

    #[test]
    fn beta_package_keyboard_and_clipboard_bundle_pay_for_use() {
        let temp = tempfile::tempdir().unwrap();
        let app = temp.path().join("app");
        std::fs::create_dir(&app).unwrap();
        let (kb_pkg, clip_pkg) = (
            format!("{}/keyboard", "@exact"),
            format!("{}/clipboard", "@exact"),
        );
        std::fs::write(
            app.join("app.json"),
            format!(
                r#"{{"app":{{"id":"dev.exact.modtest","name":"ModTest"}},"packages":["{kb_pkg}","{clip_pkg}"],"grants":["clipboard.write"]}}"#
            ),
        )
        .unwrap();
        std::fs::write(
            app.join("app.contract"),
            format!(
                r#"use dismiss from "{kb_pkg}"
use writeText from "{clip_pkg}"

component App
  state copied = false
  action copy
    writeText(text="hello")
    dismiss()
    copied = true
  view
    column
      button press=copy testId="copy"
        text (copied ? "Copied" : "Copy")
"#
            ),
        )
        .unwrap();
        let out = temp.path().join("out");
        let result = crate::build(&crate::Build {
            app,
            out: out.clone(),
            development: false,
            fragment: None,
        });
        assert_eq!(
            result.verdict,
            exact_op::Verdict::Pass,
            "{:?}",
            result.findings
        );
        assert!(out.join("exact-modules.mjs").is_file());
        assert!(out.join("exact-pkg/keyboard/keyboard.mjs").is_file());
        assert!(out.join("exact-pkg/clipboard/clipboard.mjs").is_file());
        // Pay-for-use: unused packages and auth callback are not emitted.
        assert!(!out.join("exact-pkg/oauth").exists());
        assert!(!out.join(".exact/auth/callback").exists());
        let html = std::fs::read_to_string(out.join("index.html")).unwrap();
        assert!(html.contains("./exact-modules.mjs"), "{html}");
        assert!(html.contains("./exact-pkg/keyboard/keyboard.mjs"), "{html}");
        assert!(
            html.contains("./exact-pkg/clipboard/clipboard.mjs"),
            "{html}"
        );
    }
}
