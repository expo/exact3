//! Role-valued paint for hostless consumers.
use crate::dom::{SceneDom, SceneNode};
pub(crate) use crate::native_paint::order;
use crate::walk::{row, Sink};
use crate::*;
use exact_style_api::css::{ColorValue, StyleProps};

pub(crate) fn pair<S: Sink>(
    _sink: &mut S,
    node: u32,
    property: &str,
    read: impl Fn() -> ColorValue,
    role: &mut ColourRole,
) -> Refused<(u32, u32)> {
    #[cfg(test)]
    let read = || _sink.read_colour(read);
    match read() {
        ColorValue::Fixed(c) => Ok((c.0, c.0)),
        ColorValue::LightDark(l, d) => Ok((l.0, d.0)),
        ColorValue::Role(id) => {
            *role = ColourRole::of(u32::from(id) + 1).ok_or_else(|| {
                format!("node {node} has unknown platform colour role {id} for {property}; use a named colour role")
            })?;
            Ok((0, 0))
        }
        other => {
            Err(format!("node {node} has an unsupported colour for {property} ({other:?}); add its colour record to the scene"))
        }
    }
}

pub(crate) fn record<S: Sink>(
    kernel: &dyn SceneDom,
    n: &SceneNode<'_>,
    sink: &mut S,
    authored_colour: bool,
) -> Refusal {
    let mut roles = ColourRoles { node: n.id, ..ColourRoles::default() };
    crate::native_paint::record(kernel, n, sink, authored_colour, &mut roles)?;
    #[cfg(all(exact_scene_images, any(not(exact_vectors), exact_vector_images)))]
    crate::image::record(n, sink, &mut roles)?;
    #[cfg(all(exact_scene_images, exact_vectors, not(exact_vector_images)))]
    if n.node_type == exact_scene_schema::NodeType::Image {
        return Err("image needs the combined image and vector catalogue; rebuild the app".into());
    }
    if roles.roles().next().is_some() {
        row(sink, roles, String::new)?;
    }
    Ok(())
}

pub(crate) fn border(
    sink: &mut impl Sink,
    style: &StyleProps,
    roles: &mut ColourRoles,
    side: usize,
    shaded: ColorValue,
) -> Refused<(u32, u32)> {
    let properties =
        ["border-top-color", "border-right-color", "border-bottom-color", "border-left-color"];
    let authored = [
        style.border_color_top,
        style.border_color_right,
        style.border_color_bottom,
        style.border_color_left,
    ];
    let slots = [&mut roles.top, &mut roles.right, &mut roles.bottom, &mut roles.left];
    let inset_role = authored[side].filter(|colour| {
        matches!(colour, ColorValue::Role(_)) && !matches!(shaded, ColorValue::Role(_))
    });
    roles.inset |= u32::from(inset_role.is_some()) << side;
    pair(
        sink,
        roles.node,
        properties[side],
        || inset_role.unwrap_or(shaded),
        slots.into_iter().nth(side).unwrap(),
    )
}

impl Snapshot {
    /// A drawing reader without a platform palette stops before projecting the snapshot.
    pub fn require_literal_colours(&self, reader: &str) -> Refusal {
        let mut rows = self.sides.colour_roles.values();
        rows.find_map(|(row, _)| row.refusal(reader)).map_or(Ok(()), Err)
    }
}

#[cfg(test)]
#[path = "paint_tests.rs"]
mod tests;
