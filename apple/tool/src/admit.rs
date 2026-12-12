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
    if let Err(message) = crate::build::haptics::Patterns::for_plan(app_dir, &manifest.json, plan) {
        return Err(vec![IosAdmissionRefusal {
            key: Some("apple.haptics".into()),
            message,
            guidance: Some("check the cue and bundle-relative resource paths in app.json".into()),
        }]);
    }
    if is_origin {
        return Ok(());
    }
    let mut refusals = Vec::new();
    let vectors = crate::selection::native(plan, "Svg");
    let images = crate::selection::native(plan, "Image") || vectors;
    let tier2 = crate::selection::needs_tier2_text(plan);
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
            let ty = node
                .bindings
                .iter()
                .map(|id| plan.binding(id))
                .filter(|b| {
                    b.kind == exact_plan::BindingKind::Prop
                        && b.id == exact_schema::PropId::Type as u16
                })
                .last()
                .and_then(|b| {
                    let (bytes, _) = plan.read_code(plan.code(b.expr));
                    let mut r = exact_plan::bytes::Reader::new(bytes);
                    let op = r.u8().ok().and_then(exact_plan::Opcode::from_wire)?;
                    if op == exact_plan::Opcode::Str {
                        r.u32().ok().map(|s| plan.str(exact_plan::StrId(s)))
                    } else {
                        None
                    }
                });
            if matches!(ty, Some("checkbox" | "range" | "radio")) || ty.is_none() {
                let role = node
                    .bindings
                    .iter()
                    .map(|id| plan.binding(id))
                    .filter(|b| {
                        b.kind == exact_plan::BindingKind::Prop
                            && b.id == exact_schema::PropId::AccessibilityRole as u16
                    })
                    .last()
                    .and_then(|b| {
                        let (bytes, _) = plan.read_code(plan.code(b.expr));
                        let mut r = exact_plan::bytes::Reader::new(bytes);
                        let op = r.u8().ok().and_then(exact_plan::Opcode::from_wire)?;
                        if op == exact_plan::Opcode::Str {
                            r.u32().ok().map(|s| plan.str(exact_plan::StrId(s)))
                        } else {
                            None
                        }
                    });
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
        let (key, guidance) = if raw.contains("style.backdrop_filter") {
            (
                Some("style.backdrop_filter".into()),
                Some(
                    "use `backgroundMaterial=\"thin\"` (or `\"regular\"` / `\"thick\"` / `\"ultra-thin\"`) on Apple hosts instead of CSS `backdrop-filter`"
                        .into(),
                ),
            )
        } else if raw.contains("list.window-insets") {
            (
                Some("list.window-insets".into()),
                Some(
                    "put padding and gap on the row wrapper inside the virtualized `<list>` rather than `padding`/`gap` directly on `<list>`"
                        .into(),
                ),
            )
        } else {
            (None, None)
        };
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

    if refusals.is_empty() {
        Ok(())
    } else {
        Err(refusals)
    }
}
