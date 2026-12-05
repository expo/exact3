//! Native presentation shape and invoker destinations are resolved on the scene's walk.
use crate::dom::{SceneDom, SceneInvocation, SceneNode};
use crate::walk::{row, Sink};
use crate::*;
use exact_scene_schema::controls::ControlKind;
use exact_scene_schema::{NodeType, PropId};
fn alert_popover(n: &SceneNode<'_>) -> bool {
    n.props.contains(PropId::Popover)
        && n.props.str(PropId::AccessibilityRole) == Some("alertdialog")
}

fn hides_popover(n: &SceneNode<'_>) -> bool {
    n.props
        .str(PropId::Popovertargetaction)
        .is_some_and(|action| action.eq_ignore_ascii_case("hide"))
}

/// Resolve the additional native forms selected by action dialog commands.
#[doc(hidden)]
pub fn read_dialog_popover(kernel: &dyn SceneDom, node: &SceneNode<'_>) -> (bool, Option<u32>) {
    let closes = node
        .props
        .str(PropId::Popovertarget)
        .filter(|_| !node.props.contains(PropId::Commandfor) && hides_popover(node))
        .and_then(|name| SceneInvocation::element(kernel, name))
        .and_then(|key| kernel.node_by_key(key))
        .filter(alert_popover)
        .map(|target| target.id);
    (alert_popover(node), closes)
}

fn dialog(n: &SceneNode<'_>) -> bool {
    n.props.str(PropId::SemanticTag) == Some("dialog")
        || n.props.contains(PropId::Popover)
        || n.props.str(PropId::AccessibilityRole) == Some("alertdialog")
}
pub(crate) fn record<S: Sink>(
    kernel: &dyn SceneDom,
    n: &SceneNode<'_>,
    facts: &Facts,
    sink: &mut S,
) -> Refusal {
    let (popover, popover_close) =
        facts.dialog_popovers.map_or((false, None), |read| read(kernel, n));
    if (n.props.contains(PropId::Popover) && !popover)
        || (n.props.contains(PropId::Popovertarget) && popover_close.is_none())
        || n.props
            .str(PropId::Command)
            .is_some_and(|c| c.to_ascii_lowercase().ends_with("-popover"))
    {
        return Err(
            "popover commands are not presented by UIKit; use a dialog with show-modal or close"
                .into(),
        );
    }
    if let Some(target) = popover_close {
        row(sink, Invocation::new(n.id, target, native_command("close")?), String::new)?;
    } else if let Some(name) = n.props.str(PropId::Commandfor) {
        let target = SceneInvocation::element(kernel, name).ok_or_else(|| {
            format!("commandfor `{name}` has no target; give the dialog or popover that id")
        })?;
        let command = n.props.str(PropId::Command).unwrap_or("");
        row(
            sink,
            Invocation::new(
                n.id,
                kernel
                    .node_by_key(target)
                    .ok_or("invoker target disappeared; publish after the commit")?
                    .id,
                native_command(command)?,
            ),
            String::new,
        )?;
    }
    if !dialog(n) {
        return Ok(());
    }
    let role = n.props.str(PropId::AccessibilityRole);
    let commanded =
        n.props.str(PropId::SemanticTag) == Some("dialog") || n.props.contains(PropId::Popover);
    let closedby = match n.props.str(PropId::Closedby).unwrap_or("closerequest") {
        "none" => 0,
        "closerequest" => 1,
        "any" => 2,
        other => {
            return Err(format!(
                "closedby `{other}` has no UIKit meaning; use none, closerequest or any"
            ))
        }
    };
    let kind = if role == Some("alertdialog") {
        if closedby == 2 {
            2
        } else {
            0
        }
    } else if n.props.contains(PropId::Popover) {
        3
    } else {
        1
    };
    let mut stack: Vec<_> = n.children().into_iter().rev().collect();
    let mut lines = vec![];
    let mut parts = vec![];
    while let Some(id) = stack.pop() {
        let child = kernel.node(id).ok_or("dialog child disappeared; publish after a commit")?;
        if dialog(&child) {
            continue;
        }
        let button = kind_of(child.node_type, ControlKind::of(child.node_type, &child.props))
            == Some(Kind::Button);
        if button {
            let pressed = facts.pressed.is_some_and(|f| f(id));
            let closes = if popover {
                facts.dialog_popovers.and_then(|read| read(kernel, &child).1) == Some(n.id)
            } else {
                child.props.str(PropId::Command) == Some("close")
                    && child.props.str(PropId::Commandfor) == n.props.str(PropId::Id)
            };
            let style = if child.props.bool(PropId::Destructive) == Some(true) {
                2
            } else if closes && !pressed {
                1
            } else {
                0
            };
            parts.push(DialogPart::new(id, n.id, 4, style));
        } else {
            if child.node_type == NodeType::Text {
                let text = child.text_runs().iter().map(|r| r.text.as_ref()).collect::<String>();
                if !text.is_empty() {
                    lines.push((id, text));
                }
            }
            stack.extend(child.children().into_iter().rev());
        }
        if let Some(part) = child.props.str(PropId::AlertPart) {
            let part = match part {
                "title" => 1,
                "message" => 2,
                "actions" => 3,
                other => {
                    return Err(format!(
                        "alertPart `{other}` is unknown; use the compiler's alert parts"
                    ))
                }
            };
            if !button {
                parts.push(DialogPart::new(id, n.id, part, 0));
            }
        }
    }
    let texts: Vec<_> = lines.iter().map(|(_, t)| t.clone()).collect();
    let label = n.props.str(PropId::AccessibilityLabel);
    let (title, _) = exact_style_api::confirmation::alert_text(label, &texts);
    for (i, (id, _)) in lines.iter().enumerate() {
        if !parts.iter().any(|p| p.node == *id) {
            parts.push(DialogPart::new(
                *id,
                n.id,
                if label.is_none() && i == 0 { 1 } else { 2 },
                0,
            ));
        }
    }
    row(sink, Dialog::new(n.id, kind, commanded.into(), closedby), || title.unwrap_or_default())?;
    for part in parts {
        row(sink, part, String::new)?;
    }
    Ok(())
}
