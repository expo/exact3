//! Pure iOS target admission check shared with `exact check ios` (`LLP 1258.003` D4.2/D4.3).

use exact_plan::Plan;
use std::path::Path;

/// One structured iOS target admission refusal with actionable guidance.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IosAdmissionRefusal {
    pub key: Option<String>,
    pub message: String,
    pub guidance: Option<String>,
}

/// Maps well-known refused admission keys to concrete author guidance (`LLP 1258.003` D4.3).
pub fn format_refusal_guidance(raw: &str) -> (Option<String>, Option<String>) {
    for (key, hint) in [
        ("style.backdrop_filter", "use `backgroundMaterial=\"thin\"` (or `\"regular\"` / `\"thick\"` / `\"ultra-thin\"`) on Apple hosts instead of CSS `backdrop-filter`"),
        ("list.window-insets", "put padding and gap on the row wrapper inside the virtualized `<list>` rather than `padding`/`gap` directly on `<list>`"),
        ("handlers.event.transformgeometry", r#"If you only need the release, remove `transformDragFor` and `transformgeometry`. Put `gesture="photo-transform()"` and `transformrelease=` on the moving element."#),
    ] {
        if raw.contains(key) {
            return (Some(key.into()), Some(hint.into()));
        }
    }
    (None, None)
}

/// Checks whether `plan` is admitted for native iOS without spawning Cargo or Swift.
pub fn admit_ios_plan(
    plan: &Plan,
    app_dir: &Path,
    is_origin: bool,
) -> Result<(), Vec<IosAdmissionRefusal>> {
    let manifest = contract::Manifest::read(app_dir).map_err(|message| {
        vec![IosAdmissionRefusal {
            key: None,
            message,
            guidance: Some("repair app.json before checking iOS".into()),
        }]
    })?;
    let mut refusals = Vec::new();
    if let Err(message) = crate::build::haptics::Patterns::for_plan(app_dir, &manifest.json, plan) {
        refusals.push(IosAdmissionRefusal {
            key: Some("apple.haptics".into()),
            message,
            guidance: Some("check the cue and bundle-relative resource paths in app.json".into()),
        });
    }
    let tier2 = !is_origin && crate::selection::needs_tier2_text(plan);
    for (site, name) in crate::selection::style_refusals_for_tier(plan, tier2) {
        refusals.push(IosAdmissionRefusal {
            key: Some(format!("host.ios.node.{site}.style.{name}")),
            message: format!("UIKit cannot present {name} on plan node {site}"),
            guidance: Some(format!("remove {name} from this node")),
        });
    }
    if is_origin {
        return refusals.is_empty().then_some(()).ok_or(refusals);
    }
    let vectors = crate::selection::native(plan, "Svg");
    let images = crate::selection::native(plan, "Image") || vectors;
    let scene_admission = crate::selection::native(plan, "Head")
        || crate::selection::landmarks(plan)
        || crate::selection::colour_scopes(plan)
        || exact_core_link::plan_uses_set_scheme(plan);
    let native_hints = crate::selection::native_hints(plan)
        || scene_admission
        || crate::selection::alerts(plan)
        || exact_core_link::dialog_commands_required(plan)
        || crate::selection::visual_effects(plan)
        || crate::selection::snap(plan)
        || crate::selection::navigation_chrome(plan)
        || crate::selection::hrefs(plan)
        || exact_core_link::plan_uses_material(plan)
        || exact_core_link::plan_uses_box_shadow(plan)
        || exact_core_link::plan_uses_video(plan)
        || exact_core_link::plan_uses_native_views(plan)
        || crate::selection::viewport(plan);

    if exact_core_link::plan_uses_native_views(plan) {
        if let Err(err) = crate::build::native_views::select(plan, app_dir, false, false) {
            refusals.push(IosAdmissionRefusal {
                key: Some("host.ios.native-views.missing-module".into()),
                message: err,
                guidance: Some(
                    "add `modules/apple/*.swift` defining an `ExactModule` subclass and `let exactModule: ExactModule.Type = ...`"
                        .into(),
                ),
            });
        }
    }

    // UIKit (`Host::Uikit`) does not yet present native `Checkbox`/`Switch`/`Range` controls
    // (`LLP 1258.001` D1, `scene/tables/scene.json`).
    for node in plan.nodes.iter() {
        if node.node_type == exact_schema::NodeType::Control as u8 {
            let prop = |key: exact_schema::PropId| {
                let binding = node
                    .bindings
                    .iter()
                    .map(|id| plan.binding(id))
                    .filter(|b| b.kind == exact_plan::BindingKind::Prop && b.id == key as u16)
                    .last()?;
                let (bytes, _) = plan.read_code(plan.code(binding.expr));
                let mut reader = exact_plan::bytes::Reader::new(bytes);
                if reader.u8().ok()? != exact_plan::Opcode::Str as u8 {
                    return None;
                }
                Some(plan.str(exact_plan::StrId(reader.u32().ok()?)))
            };
            let ty = prop(exact_schema::PropId::Type);
            if matches!(ty, Some("checkbox" | "range" | "radio")) || ty.is_none() {
                let role = prop(exact_schema::PropId::AccessibilityRole);
                let kind_name = if role == Some("switch") {
                    "Switch"
                } else {
                    ty.unwrap_or("checkbox")
                };
                refusals.push(IosAdmissionRefusal {
                    key: Some(format!("host.ios.unpresented-control.{kind_name}")),
                    message: format!(
                        "iOS (UIKit) does not yet present native `{kind_name}` form controls"
                    ),
                    guidance: Some(
                        "use a styled pressable toggle/control or target `macos` / `web`".into(),
                    ),
                });
                break;
            }
        }
    }

    if let Err(err) =
        exact_core_link::emit_native(plan, images, tier2, native_hints, scene_admission)
    {
        let raw = err.to_string();
        let (key, guidance) = format_refusal_guidance(&raw);
        let message = match &guidance {
            Some(hint) => format!("exact-core-link did not admit plan whole: {raw}; fix: {hint}"),
            None => format!("exact-core-link did not admit plan whole: {raw}"),
        };
        refusals.push(IosAdmissionRefusal {
            key,
            message,
            guidance,
        });
    }

    refusals.is_empty().then_some(()).ok_or(refusals)
}
