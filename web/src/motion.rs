//! Pay-for-use composable gesture, `motion.wasm`, and drag-to-reorder admission (`LLP 1241` D4, `LLP 1215.001`–`1215.004`).
//! Emits zero bytes and zero files on plans that declare no gestures, gesture events, or reorder props.
use crate::plan::Plan;
use exact_kernel_style::PropId;
use exact_plan::{BindingKind, EventKind};
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    process::Command,
};

#[derive(Clone, Default)]
pub(crate) struct Motion {
    pub(crate) enabled: bool,
    wasm: bool,
    photo_geometry: bool,
}

impl Motion {
    pub(crate) fn detect(plan: &exact_plan::Plan) -> Self {
        let layout_pan = plan
            .handlers
            .iter()
            .any(|h| matches!(h.event, EventKind::Pan | EventKind::Panrelease));
        let has_event = plan.handlers.iter().any(|h| is_motion_event(h.event));
        let has_prop = plan.bindings.iter().any(|b| {
            b.kind == BindingKind::Prop
                && (matches!(b.id, x if x == PropId::ReorderFor as u16 || x == PropId::ReorderGroup as u16)
                    || (b.id == PropId::Dataset as u16
                        && crate::events::binding_declares_gesture(plan, b.expr)))
        });
        Self {
            enabled: layout_pan || has_event || has_prop,
            wasm: has_event || has_prop,
            photo_geometry: plan
                .handlers
                .iter()
                .any(|h| h.event == EventKind::Transformgeometry),
        }
    }

    pub(crate) fn init(
        app: &Path,
        plan: &mut Plan,
        census: &mut crate::census::Census,
        assets: &mut BTreeMap<String, Vec<u8>>,
        inputs: &mut BTreeMap<String, Vec<u8>>,
    ) -> Result<(), String> {
        plan.facts.motion = Self::detect(plan);
        let motion = &plan.facts.motion;
        census.motion = motion.clone();
        if !motion.wasm {
            return Ok(());
        }
        use sha2::Digest;
        let wasm = locate_motion_wasm(app, motion.photo_geometry)?;
        inputs.insert("\0motion.wasm".into(), sha2::Sha256::digest(&wasm).to_vec());
        let module = crate::routes::select_template(
            include_str!("motion-runtime.js"),
            "photo",
            motion.photo_geometry,
        );
        assets.insert("exact-motion.mjs".into(), module.into_bytes());
        assets.insert("motion.wasm".into(), wasm);
        Ok(())
    }

    pub(crate) fn enabled(&self) -> bool {
        self.enabled
    }
}

pub(crate) fn is_motion_event(kind: EventKind) -> bool {
    matches!(
        kind,
        EventKind::Detentrelease
            | EventKind::Swiperight
            | EventKind::Swipeleft
            | EventKind::Transformrelease
            | EventKind::Transformgeometry
            | EventKind::Dblclick
            | EventKind::Longpress
            | EventKind::Reorderdrop
    )
}

pub(crate) const WASM_FIX: &str = "Pin a release that includes the web-motion part, or set EXACT_WEB_MOTION_WASM to a compatible prebuilt exact_web_motion.wasm. In a checkout, install the wasm32-unknown-unknown Rust target and rebuild.";

fn read_module(path: &Path, photo: bool) -> Result<Vec<u8>, String> {
    let bytes = std::fs::read(path)
        .map_err(|error| format!("Cannot read motion.wasm from {}: {error}", path.display()))?;
    wasmparser::Validator::new()
        .validate_all(&bytes)
        .map_err(|error| format!("Invalid motion.wasm at {}: {error}", path.display()))?;
    use wasmparser::{ExternalKind, Parser, Payload};
    let mut required = BTreeMap::from([
        ("memory", ExternalKind::Memory),
        ("m_in", ExternalKind::Func),
        ("m_out", ExternalKind::Func),
        ("m_lower", ExternalKind::Func),
        ("m_gp_register_dsl", ExternalKind::Func),
        ("m_gp_pointer", ExternalKind::Func),
    ]);
    if photo {
        required.insert("m_gp_register_photo_drag", ExternalKind::Func);
        required.insert("m_gp_cancel_pointer", ExternalKind::Func);
    }
    for section in Parser::new(0).parse_all(&bytes) {
        if let Payload::ExportSection(exports) = section.map_err(|error| error.to_string())? {
            for export in exports {
                let export = export.map_err(|error| error.to_string())?;
                if required.get(export.name) == Some(&export.kind) {
                    required.remove(export.name);
                }
            }
        }
    }
    if let Some((name, _)) = required.first_key_value() {
        return Err(format!(
            "{} is missing the motion runtime export {name}",
            path.display()
        ));
    }
    Ok(bytes)
}

fn locate_motion_wasm(_app: &Path, photo: bool) -> Result<Vec<u8>, String> {
    if let Some(path) = std::env::var_os("EXACT_WEB_MOTION_WASM") {
        return read_module(Path::new(&path), photo);
    }
    #[cfg(feature = "packed-toolchain")]
    if let Some(root) = std::env::var_os("EXACT_TOOLCHAIN_ROOT") {
        use exact_toolchain::{component_entry, install_core_parts, manifest, Component, Use};
        let root = Path::new(&root);
        let core = manifest(root).map_err(|error| error.to_string())?;
        let parts = install_core_parts(root, &core, Use::WebMotion, _app)
            .map_err(|error| error.to_string())?;
        let file = parts["web-motion"]
            .directory
            .join(component_entry(Component::WebMotion, "any"));
        return read_module(&file, photo);
    }
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("web crate has a workspace");
    let target = std::env::var_os("CARGO_TARGET_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| root.join("target"));
    let target = std::path::absolute(target)
        .map_err(|error| format!("Cannot locate the motion.wasm target directory: {error}"))?;
    let module = target.join("wasm32-unknown-unknown/release/exact_web_motion.wasm");
    let current = read_module(&module, photo);
    if current.is_ok() || !root.join("web/motion/Cargo.toml").is_file() {
        return current;
    }
    let build = Command::new("cargo")
        .current_dir(root)
        .args([
            "rustc",
            "--locked",
            "--offline",
            "--release",
            "--target",
            "wasm32-unknown-unknown",
            "-p",
            "exact-web-motion",
            "--lib",
            "--crate-type",
            "cdylib",
            "--target-dir",
        ])
        .arg(&target)
        .output()
        .map_err(|error| format!("Cannot build the required motion.wasm: {error}"))?;
    if !build.status.success() {
        return Err(format!(
            "Cannot build the required motion.wasm: {}",
            String::from_utf8_lossy(&build.stderr).trim()
        ));
    }
    read_module(&module, photo)
}

/// Runtime helper guarding dynamic motion CSS values against declaration/URL/escape injection
/// (`LLP 1191` D2.4, `LLP 1241` D4).
pub(crate) const DYNAMIC_STYLE_HELPER_JS: &str = "function $mcss(p,v,u){if(v==null||v==='')return '';const s=u&&typeof v==='number'?v+u:String(v);if(s.length>256||/[\\\\;{}<>]|[\\x00-\\x1f\\x7f]|url\\s*\\(|image-set\\s*\\(|@import|expression\\s*\\(|javascript:|data:|\\/\\*/i.test(s))return '';return p+':'+s+';';}";

/// Load the program engine only for documents that run a gesture program.
pub(crate) fn runtime(plan: &Plan) -> String {
    if !plan.facts.motion.wasm {
        return String::new();
    }
    if plan.facts.motion.photo_geometry {
        plan.facts
            .part_rules
            .borrow_mut()
            .insert(":where([data-transformdragfor]){touch-action:none}".into());
    }
    "let $motion,$motionClosed=false;function retireMotion(){$motionClosed=true;$motion?.close();$motion=null;r.removeEventListener('exact-retire',retireMotion);removeEventListener('pagehide',motionHide);}function motionHide(e){if(!e.persisted)retireMotion();}\
    r.addEventListener('exact-retire',retireMotion);addEventListener('pagehide',motionHide);\
    import('/exact-motion.mjs').then(m=>m.mountMotion(r)).then(h=>{if($motionClosed||hidden||!r.isConnected)h.close();else $motion=h;}).catch(e=>{if(!$motionClosed)console.error('Exact motion startup failed',e);});"
        .into()
}

pub(crate) fn dynamic_style(
    plan: &Plan,
    id: exact_plan::BindingsId,
    b: &exact_plan::BindingsRow,
    scope: &crate::expr::Scope,
    shaped: bool,
    census: &mut crate::census::Census,
    site: &str,
) -> Result<Option<String>, String> {
    use exact_kernel_style::StyleId;
    let (prop, unit) = match StyleId::from_bit(b.id.into()) {
        Some(StyleId::Translate) => ("translate", ""),
        Some(StyleId::TranslatePercent | StyleId::TranslateZ) => {
            return Ok(Some("''".into()));
        }
        Some(StyleId::Rotate) => ("rotate", "deg"),
        Some(StyleId::Scale) => ("scale", ""),
        Some(StyleId::Opacity) => ("opacity", ""),
        Some(StyleId::Height) => ("height", "px"),
        _ => return Ok(None),
    };
    let value = census.expression(plan, b.expr, scope, site);
    let expr = if unit.is_empty() {
        format!("$mcss('{prop}',{value})")
    } else {
        format!("$mcss('{prop}',{value},'{unit}')")
    };
    let expr = if shaped {
        expr
    } else {
        crate::bindings::value(plan, b.expr, scope, id, expr, census)?
    };
    Ok(Some(expr))
}

#[cfg(test)]
mod tests {
    #[test]
    fn hello_emits_zero_motion_assets_or_script() {
        let temp = tempfile::tempdir().unwrap();
        let app = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../apps/hello");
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
        assert!(!out.join("exact-motion.mjs").exists());
        assert!(!out.join("motion.wasm").exists());
        let html = std::fs::read_to_string(out.join("index.html")).unwrap();
        assert!(!html.contains("exact-motion.mjs"));
    }

    #[test]
    fn apple_gestures_builds_on_static_web_with_motion_runtime() {
        let temp = tempfile::tempdir().unwrap();
        let app = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../apps/apple-gestures");
        let out = temp.path().join("gestures");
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
        assert!(out.join("exact-motion.mjs").is_file());
        assert!(out.join("motion.wasm").is_file());
        let html = std::fs::read_to_string(out.join("index.html")).unwrap();
        assert!(html.contains("/exact-motion.mjs"), "{html}");
        assert!(
            html.contains("swipe(both, knee=64, commit=110, resistance=0.2)"),
            "{html}"
        );
        assert!(
            html.contains("detents(translate, -220, -110, 0, resistance=0.2, scroll=handoff)"),
            "{html}"
        );
        assert!(
            html.contains("data-reorderfor") || html.contains("single-list"),
            "{html}"
        );
    }
}
