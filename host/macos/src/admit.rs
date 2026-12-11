//! Pure shared macOS target admission check (`LLP 1258.003` D4.2/D4.3, `P11`).
//!
//! Invoked by both `exact build macos` (`build_app`) and `exact check macos` so target-specific
//! refusals share one single source of truth without spawning `cargo` or `swiftc`.

use crate::{build::select_for_plan, MacosAppConfig};
use exact_plan::Plan;
use std::path::Path;

/// One structured macOS target admission refusal with actionable guidance.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MacosAdmissionRefusal {
    pub key: Option<String>,
    pub message: String,
    pub guidance: Option<String>,
}

/// Maps well-known refused admission keys to concrete author guidance (`LLP 1258.003` D4.3).
pub fn format_refusal_guidance(raw: &str) -> (Option<String>, Option<String>) {
    if raw.contains("style.backdrop_filter") {
        return (
            Some("style.backdrop_filter".into()),
            Some(
                "use `backgroundMaterial=\"thin\"` (or `\"regular\"` / `\"thick\"` / `\"ultra-thin\"`) on Apple hosts instead of CSS `backdrop-filter`"
                    .into(),
            ),
        );
    }
    if raw.contains("list.window-insets") {
        return (
            Some("list.window-insets".into()),
            Some(
                "put padding and gap on the row wrapper inside the virtualized `<list>` rather than `padding`/`gap` directly on `<list>`"
                    .into(),
            ),
        );
    }
    (None, None)
}

/// Checks whether `plan` at `app_dir` is admitted for native macOS without invoking Cargo or Swift.
pub fn admit_plan(
    plan: &Plan,
    app_dir: &Path,
    is_origin: bool,
) -> Result<(), Vec<MacosAdmissionRefusal>> {
    let mut refusals = Vec::new();
    if app_dir.join("app.ts").is_file() {
        refusals.push(MacosAdmissionRefusal {
            key: Some("host.macos.app-ts".into()),
            message: "macOS native host does not yet link app.ts (ibex3)".into(),
            guidance: Some("remove app.ts or target web/iOS".into()),
        });
    }
    if !is_origin {
        let config = MacosAppConfig::load(app_dir).unwrap_or_else(|_| {
            MacosAppConfig::defaults_for(
                app_dir
                    .file_name()
                    .and_then(|s| s.to_str())
                    .unwrap_or("exact-app"),
            )
        });
        let selected = select_for_plan(plan, &config, false);
        if let Err(err) = exact_core_link::emit_native_with_colours(
            plan,
            selected.archive_plan.images,
            selected.archive_plan.tier2,
            selected.native_hints,
            selected.scene_admission,
            true,
        ) {
            let raw = err.to_string();
            let (key, guidance) = format_refusal_guidance(&raw);
            let message = match &guidance {
                Some(hint) => {
                    format!("exact-core-link did not admit plan whole: {raw}; fix: {hint}")
                }
                None => format!("exact-core-link did not admit plan whole: {raw}"),
            };
            refusals.push(MacosAdmissionRefusal {
                key,
                message,
                guidance,
            });
        }
    }
    if refusals.is_empty() {
        Ok(())
    } else {
        Err(refusals)
    }
}
