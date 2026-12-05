//! Image sources are resolved once; styles keep authored absence distinct from fill.
use crate::dom::SceneNode;
use crate::walk::{row, Sink};
use crate::*;
use exact_scene_schema::{NodeType, PropId};
use exact_style_api::StyleId;

pub(crate) fn record<S: Sink>(
    n: &SceneNode<'_>,
    sink: &mut S,
    #[cfg(exact_scene_colours)] roles: &mut ColourRoles,
) -> Refusal {
    if n.node_type != NodeType::Image {
        return Ok(());
    }
    if let Some(source) = n.props.str(PropId::ImageSource) {
        let (kind, value) = if let Some(role) = source.strip_prefix("symbol:") {
            (2, exact_style_api::symbol::apple_symbol_name(role))
        } else if source.starts_with("https://") || source.starts_with("http://") {
            (0, source)
        } else {
            (1, source)
        };
        row(sink, ImageSource::new(n.id, kind), || value.to_string())?;
    }
    let symbol = n.props.str(PropId::ImageSource).is_some_and(|s| s.starts_with("symbol:"));
    let s = n.style;
    let fit = if s.mask.has(StyleId::ObjectFit) { s.object_fit as u32 + 1 } else { 0 };
    // Symbol lowering writes currentcolor for the web even when the author wrote no ink.
    let tint = if symbol { n.symbol_color_said() } else { s.mask.has(StyleId::TintColor) };
    if fit != 0 || tint {
        let (light, dark) = if tint {
            crate::native_paint::read_pair!(
                crate::native_paint::pair,
                if symbol {
                    n.text_color()
                } else {
                    s.tint_color.unwrap_or_else(|| n.text_color())
                },
                sink,
                n.id,
                if symbol { "color" } else { "-exact-tint-color" },
                if symbol { &mut roles.symbol_tint } else { &mut roles.tint }
            )?
        } else {
            (0, 0)
        };
        row(sink, ImageStyle::new(n.id, fit, tint.into(), light, dark), String::new)?;
    }
    Ok(())
}
