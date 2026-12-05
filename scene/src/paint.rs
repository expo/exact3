//! Sparse authored paint facts. Colours retain both appearances; unsupported colour
//! spaces refuse rather than losing their gamut. Raster geometry is a later consumer.
use crate::dom::{SceneDom, SceneNode};
use crate::walk::{row, takes, Sink};
use crate::*;
#[allow(unused_imports)]
use exact_style_api::css::ColorValue;
use exact_style_api::StyleId;
#[cfg(not(exact_scene_colours))]
fn pair(c: ColorValue) -> Refused<(u32, u32)> {
    #[cfg(exact_apple_canvas)]
    let c = literal_apple_role(c);
    match c {
        ColorValue::Fixed(c) => Ok((c.0, c.0)),
        ColorValue::LightDark(l, d) => Ok((l.0, d.0)),
        _ => Err("the scene cannot carry this colour space or platform role; add its colour record before painting it".into()),
    }
}

pub(crate) fn record<S: Sink>(
    kernel: &dyn SceneDom,
    n: &SceneNode<'_>,
    sink: &mut S,
    authored_colour: bool,
    #[cfg(exact_scene_colours)] roles: &mut ColourRoles,
) -> Refusal {
    let (s, node) = (n.style, n.id);
    #[cfg(all(exact_apple_canvas, not(exact_scene_colours)))]
    let pair = |colour| pair(canvas_colour::scoped_tint(kernel, n, colour).unwrap_or(colour));
    if !takes::<S, PaintOrder>() && !n.is_root {
        let own =
            kernel.paint_order_own(node).ok_or("node disappeared; publish after the commit")?;
        if own.positioned || own.stacks || own.z.is_some() {
            return Err(format!("node {node} needs PaintOrder, which these tables leave out; publish through a producer"));
        }
    }
    if !takes::<S, Paint>() {
        if crate::needs_paint_tables!(s.mask) {
            return Err("paint facts need their tables; publish through a producer".into());
        }
        return Ok(());
    }
    let env = kernel.env_of(n.id);
    let env = &env;
    #[cfg(exact_scene_colours)]
    let text_colour = std::cell::OnceCell::new();
    #[cfg(exact_scene_colours)]
    let current = || *text_colour.get_or_init(|| n.text_color());
    #[cfg(not(exact_scene_colours))]
    let current = || n.text_color();
    if authored_colour {
        let (light, dark) =
            self::read_pair!(pair, current(), sink, node, "color", &mut roles.text)?;
        row(sink, TextColour::new(node, light, dark), String::new)?;
    }
    let widths = s.border_widths_in(env);
    let dimensions = [
        &s.border_radius_top_left,
        &s.border_radius_top_right,
        &s.border_radius_bottom_right,
        &s.border_radius_bottom_left,
    ];
    let radii = dimensions
        .map(|d| (d.at_basis(env, n.frame.width).max(0.), d.at_basis(env, n.frame.height).max(0.)));
    let background = if s.background_color.is_some() || s.mask.has(StyleId::BackgroundColor) {
        self::read_pair!(
            pair,
            s.background_color.unwrap_or_else(current),
            sink,
            node,
            "background-color",
            &mut roles.background
        )?
    } else {
        (0, 0)
    };
    #[cfg(exact_scene_colours)]
    let role_background = roles.background != ColourRole::None;
    #[cfg(not(exact_scene_colours))]
    let role_background = false;
    if !role_background
        && (background.0 | background.1) & 0xff == 0
        && widths == [0.; 4]
        && radii == [(0., 0.); 4]
    {
        return Ok(());
    }
    let mut colours = [(0, 0); 4];
    for (i, c) in s.border_colors(current()).into_iter().enumerate() {
        if widths[i] != 0. {
            #[cfg(exact_scene_colours)]
            let decoded = crate::paint::border(sink, s, roles, i, c)?;
            #[cfg(not(exact_scene_colours))]
            let decoded = pair(c)?;
            colours[i] = decoded;
        }
    }
    let [(tlx, tly), (trx, try_), (brx, bry), (blx, bly)] = radii;
    let [(tl, td), (rl, rd), (bl, bd), (ll, ld)] = colours;
    let [top, right, bottom, left] = widths;
    #[rustfmt::skip]
    let paint = Paint::new(
        node, background.0, background.1,
        top, tl, td,
        right, rl, rd,
        bottom, bl, bd,
        left, ll, ld,
        tlx, tly,
        trx, try_,
        brx, bry,
        blx, bly,
    );
    row(sink, paint, String::new)
}

pub(crate) fn order<S: Sink>(kernel: &dyn SceneDom, sink: &mut S) -> Refusal {
    if !takes::<S, PaintOrder>() {
        return Ok(());
    }
    for (node, p) in kernel.paint_order() {
        let n = kernel.node(node).ok_or("node disappeared; publish after the commit")?;
        if !n.is_root && !n.is_inline_run() && (p.rank != 0 || p.isolated || p.policy) {
            row(
                sink,
                PaintOrder::new(node, p.rank, p.isolated.into(), p.policy.into()),
                String::new,
            )?;
        }
    }
    Ok(())
}

macro_rules! read_pair {
    ($literal:path, $value:expr, $sink:expr, $node:expr, $property:expr, $role:expr) => {{
        #[cfg(exact_scene_colours)]
        let pair = crate::paint::pair($sink, $node, $property, || $value, $role);
        #[cfg(not(exact_scene_colours))]
        let pair = $literal($value);
        pair
    }};
}
pub(crate) use read_pair;

#[cfg(all(exact_apple_canvas, not(exact_scene_colours)))]
fn literal_apple_role(colour: ColorValue) -> ColorValue {
    use exact_style_api::css::roles::{role_of, role_pair, Column};
    match colour {
        ColorValue::Role(id) if role_of(id).is_some() => role_pair(id, Column::Apple),
        _ => colour,
    }
}
