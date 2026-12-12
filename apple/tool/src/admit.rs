//! Pure iOS target admission check shared with `exact check ios` (`LLP 1258.003` D4.2/D4.3).

use exact_core_plan::native_tables::{
    is_alertdialog_role, is_popover_command, is_popover_hide_action, uikit_admits_popover_close,
    uikit_refuses_popover_root,
};
use exact_plan::{ArmsId, BindingKind, BindingsRow, NodesId, NodesRow, Plan};
use exact_schema::{ControlKind, NodeType, PropId};
use std::collections::BTreeSet;
use std::path::Path;

/// One structured iOS target admission refusal with actionable guidance.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IosAdmissionRefusal {
    pub key: Option<String>,
    pub message: String,
    pub guidance: Option<String>,
}

fn last_prop(plan: &Plan, node: &NodesRow, prop: PropId) -> Option<BindingsRow> {
    node.bindings
        .iter()
        .map(|id| plan.binding(id))
        .filter(|b| b.kind == BindingKind::Prop && b.id == prop as u16)
        .last()
}

fn all_closed_words(
    plan: &Plan,
    binding: &BindingsRow,
    mut pred: impl FnMut(&str) -> bool,
) -> bool {
    let mut saw = false;
    let mut ok = true;
    let closed = exact_core_plan::closed_string_words(plan, binding, |word| {
        saw = true;
        ok &= pred(word);
    });
    closed && saw && ok
}

fn single_constant_word(plan: &Plan, binding: &BindingsRow) -> Option<String> {
    let mut first: Option<String> = None;
    let mut unique = true;
    let closed = exact_core_plan::closed_string_words(plan, binding, |word| {
        if word.is_empty() {
            unique = false;
        } else if let Some(prev) = first.as_deref() {
            if prev != word {
                unique = false;
            }
        } else {
            first = Some(word.to_owned());
        }
    });
    if closed && unique {
        first
    } else {
        None
    }
}

fn node_scope(plan: &Plan, node: NodesId) -> Option<(NodesId, Vec<ArmsId>)> {
    let mut arms = Vec::new();
    let mut top = node;
    let (mut parent, mut arm) = (Some(node), None);
    for _ in 0..256 {
        if let Some(n) = parent.take() {
            top = n;
            let row = plan.node(n);
            (parent, arm) = (row.parent, row.arm);
            continue;
        }
        let Some(a) = arm.take() else {
            return Some((top, arms));
        };
        arms.push(a);
        let region = plan.region(plan.arm(a).region);
        (parent, arm) = (region.parent, region.arm);
    }
    None
}

fn collect_alertdialog_popover_targets(plan: &Plan) -> Vec<(String, (NodesId, Vec<ArmsId>))> {
    let mut candidates = Vec::new();
    let mut shadowed = BTreeSet::new();
    let mut any_open_non_alert_id = false;
    for (idx, node) in plan.nodes.iter().enumerate() {
        let node_id = NodesId(idx as u32);
        let id_binding = last_prop(plan, &node, PropId::Id);
        let guaranteed_popover = last_prop(plan, &node, PropId::Popover)
            .is_some_and(|b| all_closed_words(plan, &b, |_| true));
        let is_alertdialog = last_prop(plan, &node, PropId::AccessibilityRole)
            .is_some_and(|b| all_closed_words(plan, &b, is_alertdialog_role));
        if guaranteed_popover && is_alertdialog {
            if let (Some(id), Some(scope)) = (
                id_binding
                    .as_ref()
                    .and_then(|b| single_constant_word(plan, b)),
                node_scope(plan, node_id),
            ) {
                candidates.push((id, scope));
                continue;
            }
        }
        if let Some(id_b) = id_binding {
            let closed = exact_core_plan::closed_string_words(plan, &id_b, |id| {
                if !id.is_empty() {
                    shadowed.insert(id.to_owned());
                }
            });
            if !closed {
                any_open_non_alert_id = true;
            }
        }
    }
    if any_open_non_alert_id {
        candidates.clear();
    } else {
        candidates.retain(|(id, _)| !shadowed.contains(id));
    }
    candidates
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

    // UIKit (`Host::Uikit`) does not present certain form controls, ARIA roles (`scene/tables/scene.json`),
    // or non-alertdialog popover roots/commands (`engine/core-plan/src/native_tables.rs`).
    // Refuse them at `exact check ios` before launch (`P11`, `P13`, `P15`).
    let alert_popover_targets = collect_alertdialog_popover_targets(plan);
    let mut refused_control = false;
    let mut refused_popover = false;
    let mut refused_invalid_role = false;
    let mut refused_unproven_role = false;
    let mut refused_roles = BTreeSet::new();
    for (idx, node) in plan.nodes.iter().enumerate() {
        let node_id = NodesId(idx as u32);
        let role_binding = last_prop(plan, &node, PropId::AccessibilityRole);
        let mut control_refused_here = false;
        if node.node_type == NodeType::Control as u8 {
            let has_value_or_start = last_prop(plan, &node, PropId::Value).is_some()
                || last_prop(plan, &node, PropId::Start).is_some();
            let is_switch = role_binding
                .as_ref()
                .is_some_and(|b| all_closed_words(plan, b, |r| r == "switch"));
            let role_hint = is_switch.then_some("switch");
            let mut bad_type: Option<String> = None;
            let type_ok = match last_prop(plan, &node, PropId::Type) {
                None => false,
                Some(tb) => all_closed_words(plan, &tb, |ty| {
                    let presented = ControlKind::from_parts(
                        NodeType::Control,
                        Some(ty),
                        role_hint,
                        has_value_or_start,
                    )
                    .and_then(|c| exact_scene::kind_of_schema(NodeType::Control, Some(c)))
                    .is_some_and(|k| k.presented(exact_scene::Host::Uikit));
                    if presented {
                        true
                    } else {
                        if bad_type.is_none() {
                            bad_type = Some(ty.to_owned());
                        }
                        false
                    }
                }),
            };
            if !type_ok {
                control_refused_here = true;
                if !refused_control {
                    refused_control = true;
                    let kind_name = if is_switch {
                        "Switch".to_owned()
                    } else {
                        bad_type.unwrap_or_else(|| "checkbox".to_owned())
                    };
                    refusals.push(IosAdmissionRefusal {
                        key: Some(format!("host.ios.unpresented-control.{kind_name}")),
                        message: format!(
                            "iOS (UIKit) does not yet present native `{kind_name}` form controls"
                        ),
                        guidance: Some(
                            "use a styled pressable toggle/control or target `macos` / `web`"
                                .into(),
                        ),
                    });
                }
            }
        }
        if !control_refused_here {
            if let Some(ref rb) = role_binding {
                let closed = exact_core_plan::closed_string_words(plan, rb, |raw| {
                    match exact_scene::Role::authored(raw) {
                        Ok(Some(role)) => {
                            if !role.presented(exact_scene::Host::Uikit)
                                && refused_roles.insert(role.name())
                            {
                                let name = role.name();
                                let guidance = if role == exact_scene::Role::Alert {
                                    "use `role=\"status\"` on the text node or a `<dialog role=\"alertdialog\">`".to_owned()
                                } else {
                                    format!(
                                        "remove `role=\"{name}\"` or use a UIKit-presented role from `scene/tables/scene.json`"
                                    )
                                };
                                refusals.push(IosAdmissionRefusal {
                                    key: Some(format!("host.ios.unpresented-role.{name}")),
                                    message: format!(
                                        "iOS (UIKit) does not present `role=\"{name}\"` (see `scene/tables/scene.json`)"
                                    ),
                                    guidance: Some(guidance),
                                });
                            }
                        }
                        Ok(None) => {}
                        Err(err) => {
                            if !refused_invalid_role {
                                refused_invalid_role = true;
                                refusals.push(IosAdmissionRefusal {
                                    key: Some("host.ios.invalid-role".into()),
                                    message: format!(
                                        "iOS (UIKit) refuses invalid `role=\"{raw}\"`: {err}"
                                    ),
                                    guidance: Some(
                                        "use a valid UIKit-presented role from `scene/tables/scene.json`"
                                            .into(),
                                    ),
                                });
                            }
                        }
                    }
                });
                if !closed && !refused_unproven_role {
                    refused_unproven_role = true;
                    refusals.push(IosAdmissionRefusal {
                        key: Some("host.ios.unproven-role".into()),
                        message: "iOS (UIKit) requires a closed set of known `role` values at admission".into(),
                        guidance: Some(
                            "use a literal or closed conditional of UIKit-presented roles from `scene/tables/scene.json`"
                                .into(),
                        ),
                    });
                }
            }
        }
        if !refused_popover {
            let has_popover = last_prop(plan, &node, PropId::Popover).is_some();
            let is_alertdialog = role_binding
                .as_ref()
                .is_some_and(|b| all_closed_words(plan, b, is_alertdialog_role));
            let unpresented_popover_root = uikit_refuses_popover_root(has_popover, is_alertdialog);
            let mut unpresented_popover_cmd = false;
            if let Some(cmd_b) = last_prop(plan, &node, PropId::Command) {
                let closed = exact_core_plan::closed_string_words(plan, &cmd_b, |cmd| {
                    unpresented_popover_cmd |= is_popover_command(cmd);
                });
                if !closed {
                    unpresented_popover_cmd = true;
                }
            }
            let unpresented_popover_target =
                if let Some(pt_b) = last_prop(plan, &node, PropId::Popovertarget) {
                    let has_commandfor = last_prop(plan, &node, PropId::Commandfor).is_some();
                    let action_is_hide = last_prop(plan, &node, PropId::Popovertargetaction)
                        .is_some_and(|b| all_closed_words(plan, &b, is_popover_hide_action));
                    let target_ok = node_scope(plan, node_id).is_some_and(|(b_root, b_arms)| {
                        all_closed_words(plan, &pt_b, |target| {
                            alert_popover_targets.iter().any(|(id, (r_root, r_arms))| {
                                id == target && *r_root == b_root && b_arms.ends_with(r_arms)
                            })
                        })
                    });
                    !uikit_admits_popover_close(has_commandfor, action_is_hide, target_ok)
                } else {
                    false
                };
            if unpresented_popover_root || unpresented_popover_cmd || unpresented_popover_target {
                refused_popover = true;
                refusals.push(IosAdmissionRefusal {
                    key: Some("host.ios.unpresented-popover".into()),
                    message: "popover commands are not presented by UIKit".into(),
                    guidance: Some(
                        "use a `<dialog>` with `command=\"show-modal\"` / `\"close\"` or a native `<select>` menu"
                            .into(),
                    ),
                });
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

#[cfg(test)]
#[path = "admit_tests.rs"]
mod tests;
