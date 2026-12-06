#[cfg(exact_core_no_std)]
#[allow(unused_imports)]
use crate::vocab::no_std_prelude::*;
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum PaintField {
    Background,
    ObjectFit,
    Tint,
    Shadows,
    ZIndex,
    Opacity,
    Fill,
    Stroke,
    Border(usize),
    Corner(usize),
}

/// The physical side/corner order used by Paint. The schema supplies every field name.
pub fn field(name: &str) -> Option<PaintField> {
    const SIDES: [&str; 4] = ["top", "right", "bottom", "left"];
    const CORNERS: [&str; 4] = ["top_left", "top_right", "bottom_right", "bottom_left"];
    if name == "background_color" {
        Some(PaintField::Background)
    } else if name == "box_shadow" {
        Some(PaintField::Shadows)
    } else if name == "tint_color" {
        Some(PaintField::Tint)
    } else if name == "z_index" {
        Some(PaintField::ZIndex)
    } else if name == "opacity" {
        Some(PaintField::Opacity)
    } else if name == "object_fit" {
        Some(PaintField::ObjectFit)
    } else if name == "fill" {
        Some(PaintField::Fill)
    } else if name == "stroke" {
        Some(PaintField::Stroke)
    } else if let Some(side) = name.strip_prefix("border_color_") {
        SIDES
            .iter()
            .position(|&s| s == side)
            .map(PaintField::Border)
    } else {
        let corner = name.strip_prefix("border_radius_")?;
        CORNERS
            .iter()
            .position(|&s| s == corner)
            .map(PaintField::Corner)
    }
}
