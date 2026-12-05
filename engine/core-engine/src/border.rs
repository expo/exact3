//! A painted side is the width and colours the core's published row resolved, unless the
//! side has a selected colour pair; the background, corners and the roles a scene row
//! cannot carry as colours are the selected paint's.
use crate::prelude::*;
use exact_core::style_ir::{BorderPaint, ComputedStyle};
use exact_core_plan::paint::PaintInputs;
use exact_kernel::{style::inset_color, Color};

#[inline(never)]
pub(super) fn paint<const BORDERS: bool>(
    sides: &mut exact_scene::Sides,
    node: u32,
    border: BorderPaint,
    style: &ComputedStyle,
    paint: Option<&PaintInputs>,
    text: bool,
    symbol: bool,
) -> Result<Option<exact_scene::Paint>, String> {
    let widths = if BORDERS {
        border.widths.map(f32::from_bits)
    } else {
        [0.; 4]
    };
    let [light, dark] = paint.map_or([0; 2], |p| p.background);
    let corners = paint.map_or([[0.; 2]; 4], |p| p.corners);
    let mut roles = paint.map_or([0; 5], |p| p.roles);
    let ink = if style.text.role_ink() {
        style.color as u8
    } else {
        0
    };
    let drawn =
        roles[0] != 0 || widths != [0.; 4] || (light | dark) & 255 != 0 || corners != [[0.; 2]; 4];
    let text_role = if text && style.text.colour() { ink } else { 0 };
    let symbol_role = if symbol && style.text.colour() {
        ink
    } else {
        0
    };
    if !drawn && text_role == 0 && symbol_role == 0 {
        return Ok(None);
    }
    let mut colours = [[0; 2]; 4];
    let mut inset = 0;
    for (i, out) in colours.iter_mut().enumerate() {
        if widths[i] == 0. {
            roles[i + 1] = 0;
            continue;
        }
        if roles[i + 1] != 0 {
            inset |= u32::from(style.border_style[i] == 3) << i;
            continue;
        }
        let color = paint.and_then(|p| p.borders[i]);
        *out = if color.is_none() && border.roles & 1 << i == 0 {
            // The core resolved this side: an inset shade or the box's colour.
            let (light, dark) = border.colours[i];
            [light, dark]
        } else if style.border_style[i] == 3 {
            [0, 1].map(|scheme| inset_color(color.map(|v| Color(v[scheme])), i == 0 || i == 3).0)
        } else if color.is_none() && ink != 0 {
            roles[i + 1] = ink;
            [0; 2]
        } else {
            if let Some(pair) = color {
                pair
            } else {
                #[cfg(target_os = "ios")]
                return Err("border needs a scene colour role".into());
                #[cfg(not(target_os = "ios"))]
                {
                    roles[i + 1] = exact_scene::ColourRole::CanvasText as u8;
                    [0; 2]
                }
            }
        };
    }
    #[cfg(not(target_os = "ios"))]
    if roles != [0; 5] || text_role != 0 || symbol_role != 0 {
        use exact_scene::{ColourRole, ColourRoles};
        let role = |id: u8| ColourRole::of(id.into()).ok_or("unknown scene colour role");
        let [bg, t, r, b, l] = roles;
        super::publication::side(
            sides,
            ColourRoles {
                node,
                background: role(bg)?,
                top: role(t)?,
                right: role(r)?,
                bottom: role(b)?,
                left: role(l)?,
                text: role(text_role)?,
                symbol_tint: role(symbol_role)?,
                inset,
                ..Default::default()
            },
        );
    }
    if !drawn {
        return Ok(None);
    }
    let [t, r, b, l] = widths;
    let [[tl, td], [rl, rd], [bl, bd], [ll, ld]] = colours;
    let [[tlx, tly], [trx, try_], [brx, bry], [blx, bly]] = corners;
    Ok(Some(exact_scene::Paint::new(
        node, light, dark, t, tl, td, r, rl, rd, b, bl, bd, l, ll, ld, tlx, tly, trx, try_, brx,
        bry, blx, bly,
    )))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A host paints a border by the core's resolved row: a side in a written colour paints
    /// its exact width and colours, a side the core leaves to a role is the scene's text
    /// colour role beside the paint (refused where a platform carries no role), and a box
    /// with no painted side and no selected paint paints nothing.
    #[test]
    fn a_border_paints_the_cores_side_and_its_role() {
        let style = ComputedStyle::default();
        let mut sides = exact_scene::Sides::default();
        let mut border = BorderPaint::default();
        border.widths[3] = 1.001f32.to_bits();
        border.colours[3] = (0x336699ff, 0x112233ff);
        let painted = paint::<true>(&mut sides, 7, border, &style, None, false, false);
        let painted = painted.unwrap().unwrap();
        let left = (painted.left, painted.left_light, painted.left_dark);
        assert_eq!((painted.node, left), (7, (1.001, 0x336699ff, 0x112233ff)));
        border.roles = 1 << 3;
        let role = paint::<true>(&mut sides, 7, border, &style, None, false, false);
        #[cfg(target_os = "ios")]
        assert_eq!(
            role.err().as_deref(),
            Some("border needs a scene colour role")
        );
        #[cfg(not(target_os = "ios"))]
        {
            use exact_scene::{ColourRole, ColourRoles, Side};
            assert_eq!(role.unwrap().map(|p| p.left), Some(1.001));
            let roles = ColourRoles::of(&sides).get(&7).map(|(r, _)| r.left);
            assert_eq!(roles, Some(ColourRole::CanvasText));
        }
        let none = paint::<true>(
            &mut sides,
            7,
            BorderPaint::default(),
            &style,
            None,
            false,
            false,
        );
        assert!(none.unwrap().is_none());
    }
}
