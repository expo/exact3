//! Pure iOS target admission check shared with `exact check ios` (`LLP 1258.003` D4.2/D4.3).

use exact_plan::Plan;
use std::collections::BTreeMap;
use std::path::Path;

const BACKDROP_FILTER_GUIDANCE: &str =
    "use `backgroundMaterial=\"thin\"` (or `\"regular\"` / `\"thick\"` / `\"ultra-thin\"`) on Apple hosts instead of CSS `backdrop-filter`";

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
                Some(BACKDROP_FILTER_GUIDANCE.into()),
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

    let mut refused_styles: BTreeMap<&'static str, Vec<u32>> = BTreeMap::new();
    for (node, name) in crate::selection::style_refusals_for_tier(plan, tier2) {
        let nodes = refused_styles.entry(name).or_default();
        if nodes.last() != Some(&node) {
            nodes.push(node);
        }
    }
    for (name, nodes) in refused_styles {
        let key = format!("style.{name}");
        if refusals
            .iter()
            .any(|r| r.key.as_deref() == Some(key.as_str()))
        {
            continue;
        }
        let site = if nodes.len() == 1 {
            format!("plan node {}", nodes[0])
        } else {
            format!("{} plan nodes (first: plan node {})", nodes.len(), nodes[0])
        };
        let guidance = if name == "backdrop_filter" {
            BACKDROP_FILTER_GUIDANCE
        } else {
            "remove this style for iOS or add its UIKit scene and applier translation"
        };
        refusals.push(IosAdmissionRefusal {
            key: Some(key),
            message: format!("UIKit cannot present `{name}` on {site}"),
            guidance: Some(guidance.into()),
        });
    }

    if refusals.is_empty() {
        Ok(())
    } else {
        Err(refusals)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    fn admit_source(source: &str) -> Result<(), Vec<IosAdmissionRefusal>> {
        let plan = contract::compile(source).expect("compile contract");
        admit_ios_plan(&plan, Path::new("."), false)
    }

    #[test]
    fn refuses_unpresented_uikit_styles_and_deduplicates_by_name() {
        for (style_attr, expected_name) in [
            (r#"column corner-shape="-exact-continuous""#, "corner_shape"),
            (r#"column transition="opacity 200ms""#, "transition"),
            (r#"column scale=1.2"#, "scale"),
            (
                r#"text "Hello" overflow-wrap="break-word""#,
                "overflow_wrap",
            ),
            (r#"column touch-action="none""#, "touch_action"),
        ] {
            let src = format!("component App:\n  view:\n    {style_attr}\n");
            let err = admit_source(&src).expect_err(&format!(
                "admit_ios_plan must refuse unpresented UIKit style {expected_name}"
            ));
            let expected_key = format!("style.{expected_name}");
            let matched = err
                .iter()
                .find(|r| r.key.as_deref() == Some(expected_key.as_str()))
                .unwrap_or_else(|| {
                    panic!("expected key {expected_key} for `{style_attr}`, got {err:?}")
                });
            assert!(
                matched.message.contains("UIKit cannot present")
                    && matched.message.contains(expected_name),
                "unexpected message for {expected_name}: {:?}",
                matched.message
            );
            assert!(
                matched.guidance.is_some(),
                "expected guidance for {expected_name}: {matched:?}"
            );
        }

        // Multiple nodes sharing one unpresented style collapse into one refusal.
        let repeated = r#"component App:
  view:
    column:
      column corner-shape="-exact-continuous"
      column corner-shape="-exact-continuous"
      column corner-shape="-exact-continuous"
"#;
        let err = admit_source(repeated).expect_err("repeated corner-shape must be refused");
        let corner_refusals: Vec<_> = err
            .iter()
            .filter(|r| r.key.as_deref() == Some("style.corner_shape"))
            .collect();
        assert_eq!(
            corner_refusals.len(),
            1,
            "repeated unpresented style must be deduplicated: {err:?}"
        );
        assert!(
            corner_refusals[0].message.contains("3 plan nodes"),
            "expected node count in deduplicated refusal: {:?}",
            corner_refusals[0].message
        );
    }

    #[test]
    fn admits_carried_context_styles_tier2_styles_and_sample_apps() {
        // TextInput / textarea admit overflow-wrap.
        admit_source(
            r#"component App:
  view:
    column:
      input value="Hi" aria-label="Name" overflow-wrap="break-word"
      textarea value="Body" aria-label="Body"
"#,
        )
        .expect("input/textarea overflow-wrap must be admitted");

        // Gesture nodes admit scale and touch-action; reorder handles admit touch-action.
        admit_source(
            r#"component App:
  state s = 1.0
  view:
    column:
      column gesture="photo-transform(min-scale=0.5, max-scale=2.0)" scale=s touch-action="none" width=100 height=100
      column reorderFor="items" touch-action="none" width=32 height=32
"#,
        )
        .expect("gesture scale/touch-action and reorder handle touch-action must be admitted");

        // Tier-2 promoted text styles are admitted when tier2 activates.
        admit_source(
            r#"component App:
  view:
    column:
      text "Headline" text-wrap="balance"
      text "Prose" text-align="justify"
"#,
        )
        .expect("Tier-2 carried text styles must be admitted");

        // Existing shipping iOS sample apps remain admitted.
        for app in [
            "hello",
            "shop",
            "caltrain",
            "notes",
            "apple-gestures",
            "tier2-text",
        ] {
            let app_dir = crate::root().join(format!("apps/{app}"));
            let plan = contract::compile_path(&app_dir.join("app.contract"))
                .unwrap_or_else(|e| panic!("compile {app}: {e:?}"));
            let res = admit_ios_plan(&plan, &app_dir, false);
            assert!(
                res.is_ok(),
                "sample app apps/{app} must remain admitted on iOS: {res:?}"
            );
        }
    }
}
