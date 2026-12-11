//! Pay-for-use composable gesture, `motion.wasm`, and drag-to-reorder admission (`LLP 1241` D4, `LLP 1215.001`–`1215.004`).
//! Emits zero bytes and zero files on plans that declare no gestures, gesture events, or reorder props.
use crate::plan::Plan;
use exact_kernel_style::PropId;
use exact_plan::{BindingKind, EventKind};
use std::collections::BTreeMap;

#[derive(Clone, Default)]
pub(crate) struct Motion {
    pub(crate) enabled: bool,
}

impl Motion {
    pub(crate) fn detect(plan: &exact_plan::Plan) -> Self {
        let has_event = plan.handlers.iter().any(|h| is_motion_event(h.event));
        let has_prop = plan.bindings.iter().any(|b| {
            b.kind == BindingKind::Prop
                && (matches!(b.id, x if x == PropId::ReorderFor as u16 || x == PropId::ReorderGroup as u16)
                    || (b.id == PropId::Dataset as u16
                        && binding_declares_gesture(plan, b.expr)))
        });
        Self {
            enabled: has_event || has_prop,
        }
    }

    pub(crate) fn init(
        plan: &mut Plan,
        census: &mut crate::census::Census,
        assets: &mut BTreeMap<String, Vec<u8>>,
    ) {
        let motion = Self::detect(plan);
        if !motion.enabled {
            return;
        }
        assets.insert(
            "exact-motion.mjs".into(),
            include_str!("motion-runtime.js").as_bytes().to_vec(),
        );
        if let Some(wasm) = locate_motion_wasm() {
            assets.insert("motion.wasm".into(), wasm);
        }
        plan.facts.motion = motion.clone();
        census.motion = motion;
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
            | EventKind::Pan
            | EventKind::Panrelease
            | EventKind::Reorderdrop
    )
}

/// Whether `site` carries a compiler-lowered `gesture="..."` dataset binding.
pub(crate) fn node_has_gesture(plan: &exact_plan::Plan, site: usize) -> bool {
    plan.node(exact_plan::NodesId(site as u32))
        .bindings
        .iter()
        .map(|id| plan.binding(id))
        .any(|b| {
            b.kind == BindingKind::Prop
                && b.id == PropId::Dataset as u16
                && binding_declares_gesture(plan, b.expr)
        })
}

fn binding_declares_gesture(plan: &exact_plan::Plan, code: exact_plan::Code) -> bool {
    exact_plan::bytecode::instructions(plan.code(code)).any(|ins| {
        ins.is_ok_and(|i| {
            i.op == exact_plan::Opcode::Str
                && plan.str(exact_plan::StrId(i.args[0] as u32)) == "exact-gesture"
        })
    })
}

fn locate_motion_wasm() -> Option<Vec<u8>> {
    if let Some(path) = std::env::var_os("EXACT_WEB_MOTION_WASM") {
        if let Ok(bytes) = std::fs::read(path) {
            return Some(bytes);
        }
    }
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).parent()?;
    let target = std::env::var_os("CARGO_TARGET_DIR")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| root.join("target"));
    let candidate = target.join("wasm32-unknown-unknown/release/exact_web_motion.wasm");
    std::fs::read(candidate).ok()
}

/// Runtime helper guarding dynamic motion CSS values against declaration/URL/escape injection
/// (`LLP 1191` D2.4, `LLP 1241` D4).
pub(crate) const DYNAMIC_STYLE_HELPER_JS: &str = "function $mcss(p,v,u){if(v==null||v==='')return '';const s=u&&typeof v==='number'?v+u:String(v);if(s.length>256||/[\\\\;{}<>]|[\\x00-\\x1f\\x7f]|url\\s*\\(|image-set\\s*\\(|@import|expression\\s*\\(|javascript:|data:|\\/\\*/i.test(s))return '';return p+':'+s+';';}";

/// Inline bootstrap injected only when `plan.facts.motion.enabled()`.
pub(crate) fn runtime(plan: &Plan) -> String {
    if !plan.facts.motion.enabled() {
        return String::new();
    }
    "let $motion=null;const $motionReady=import('./exact-motion.mjs').then(m=>m.mountMotion(r)).then(h=>{if(hidden){h?.close();return null;}$motion=h;return h;}).catch(()=>null);\
    addEventListener('pagehide',e=>{if(!e.persisted)$motion?.close();});"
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
        Some(StyleId::TranslatePercent | StyleId::TranslateZ | StyleId::RotateAxis) => {
            return Ok(Some("''".into()));
        }
        Some(StyleId::Rotate) => ("rotate", ""),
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
        let html = std::fs::read_to_string(out.join("index.html")).unwrap();
        assert!(html.contains("./exact-motion.mjs"), "{html}");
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
