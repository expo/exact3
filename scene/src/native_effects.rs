//! CSS effects and snap geometry, resolved in the scene rather than on each host.
use crate::dom::{SceneDom, SceneNode};
use crate::walk::{row, Sink};
use crate::*;
use exact_scene_schema::PropId;
use exact_style_api::css::RowValue;
use exact_style_api::snap::SnapAlign;
use exact_style_api::{ScrollSnapAlign, ScrollSnapType, StyleId};
fn word<'a>(n: &SceneNode<'a>, id: StyleId) -> &'a str {
    match n.computed(id) {
        RowValue::Enum(s) => s,
        _ => unreachable!("enum style has an enum row"),
    }
}
pub(crate) fn record<S: Sink>(kernel: &dyn SceneDom, n: &SceneNode<'_>, sink: &mut S) -> Refusal {
    let pointer = word(n, StyleId::PointerEvents);
    if !["auto", "none"].contains(&pointer) {
        return Err(format!(
            "pointer-events `{pointer}` needs an SVG hit region; UIKit boxes accept auto or none"
        ));
    }
    let styled = n.props.bool(PropId::DisabledStyled) == Some(true);
    if n.style.mask.has(StyleId::Opacity)
        || n.style.mask.has(StyleId::PointerEvents)
        || pointer == "none"
        || styled
    {
        row(
            sink,
            Effect::new(
                n.id,
                n.style.opacity.clamp(0., 1.),
                u32::from(pointer != "none"),
                u32::from(styled),
            ),
            String::new,
        )?;
    }
    let snap =
        ScrollSnapType::from_css(word(n, StyleId::ScrollSnapType)).expect("kernel snap type");
    let (x, y) = snap.axes();
    if x || y {
        row(
            sink,
            SnapPort::new(
                n.id,
                u32::from(x) | u32::from(y) << 1,
                u32::from(snap.mandatory()),
                n.frame.width,
                n.frame.height,
            ),
            String::new,
        )?;
    }
    let align = ScrollSnapAlign::from_css(word(n, StyleId::ScrollSnapAlign))
        .expect("kernel snap alignment");
    if align == ScrollSnapAlign::None {
        return Ok(());
    }
    let mut at = n.parent;
    while let Some(id) = at {
        let parent = kernel.node(id).ok_or("snap parent disappeared; publish after a commit")?;
        let kind = kind_of(
            parent.node_type,
            exact_scene_schema::controls::ControlKind::of(parent.node_type, &parent.props),
        );
        let captures = kind.is_some_and(|k| k.flags() & flag::SCROLLS != 0);
        if captures {
            let snap = ScrollSnapType::from_css(word(&parent, StyleId::ScrollSnapType))
                .expect("kernel snap port");
            let (x, y) = snap.axes();
            let axis = |vertical| -> (f32, f32, u32) {
                let Some(align) = align.along(vertical) else { return (0., 0., 0) };
                let (lo, size, port) = if vertical {
                    (n.frame.y - parent.frame.y, n.frame.height, parent.frame.height)
                } else {
                    (n.frame.x - parent.frame.x, n.frame.width, parent.frame.width)
                };
                let hi = lo + size;
                let position = if size > port {
                    lo
                } else {
                    match align {
                        SnapAlign::Start => lo,
                        SnapAlign::Center => (lo + hi - port) / 2.,
                        SnapAlign::End => hi - port,
                    }
                };
                (position, if size > port { hi - port } else { position }, 1)
            };
            let (x1, x2, xon) = axis(false);
            let (y1, y2, yon) = axis(true);
            let axes = u32::from(x) * xon | u32::from(y) * yon << 1;
            if axes != 0 {
                row(sink, SnapArea::new(n.id, id, axes, x1, x2, y1, y2), String::new)?;
            }
            break;
        }
        at = parent.parent;
    }
    Ok(())
}

#[cfg(not(exact_scene_admission))]
pub(super) use record as record_selected;

#[cfg(exact_scene_admission)]
pub(super) fn record_selected<S: Sink>(
    kernel: &dyn SceneDom,
    n: &SceneNode<'_>,
    sink: &mut S,
) -> Refusal {
    use exact_style_api::css::roles::is_tint_role;
    use exact_style_api::css::{ColorScheme, ColorValue};
    let s = n.style;
    let scheme = if s.mask.has(StyleId::ColorScheme) {
        match s.color_scheme {
            ColorScheme::Light => ScopeScheme::Light,
            ColorScheme::Dark => ScopeScheme::Dark,
            ColorScheme::Normal => ScopeScheme::Inherit,
        }
    } else {
        ScopeScheme::Inherit
    };
    let (accent, light, dark) = if s.mask.has(StyleId::AccentColor) {
        match s.accent_color {
            None => (ScopeAccent::Auto, 0, 0),
            Some(ColorValue::Role(id)) if is_tint_role(id) => (ScopeAccent::Inherit, 0, 0),
            Some(colour) => match colour.fallback() {
                ColorValue::Fixed(c) => (ScopeAccent::Rgba, c.0, c.0),
                ColorValue::LightDark(l, d) => (ScopeAccent::Rgba, l.0, d.0),
                _ => return Err("accent-color needs an sRGB colour, a system role or auto; use one of those values".into()),
            },
        }
    } else {
        (ScopeAccent::Inherit, 0, 0)
    };
    if scheme != ScopeScheme::Inherit || accent != ScopeAccent::Inherit {
        row(sink, ColourScope::new(n.id, scheme as u32, accent as u32, light, dark), String::new)?;
    }
    record(kernel, n, sink)
}
