use crate::dom::{SceneDom, SceneNode};
use exact_style_api::css::roles::{follows_accent, is_tint_role};
use exact_style_api::css::ColorValue;
use exact_style_api::StyleId;

/// The authored replacement of a UIKit tint role, if this node has one.
pub fn scoped_tint(
    dom: &dyn SceneDom,
    node: &SceneNode<'_>,
    colour: ColorValue,
) -> Option<ColorValue> {
    scope_colour(*node, colour, |owner| owner.parent.and_then(|id| dom.node(id)))
}

fn scope_colour<'a>(
    node: SceneNode<'a>,
    colour: ColorValue,
    mut parent: impl FnMut(SceneNode<'a>) -> Option<SceneNode<'a>>,
) -> Option<ColorValue> {
    let ColorValue::Role(role) = colour else { return None };
    if !follows_accent(role, false) {
        return None;
    }
    let mut scope = Some(node);
    while let Some(owner) = scope {
        if owner.style.mask.has(StyleId::AccentColor) {
            match owner.style.accent_color {
                Some(ColorValue::Role(role)) if is_tint_role(role) => {}
                accent => return accent.map(ColorValue::fallback),
            }
        }
        scope = parent(owner);
    }
    None
}

#[cfg(test)]
#[path = "canvas_colour_tests.rs"]
mod tests;
