//! Android hybrid translucent material fallback helper (`LLP 1053.000`, `LLP 1069.011`).

#[cfg(exact_native)]
use exact_scene::Material;

/// Populate translucent background fill and subtle hairline border fallback on Android when
/// a node declares `backgroundMaterial` or glass `buttonStyle` without an explicit fill/border.
#[cfg(exact_native)]
#[allow(clippy::too_many_arguments)]
pub(crate) fn apply_material_fallback(
    mat: &Material,
    dark: bool,
    bg: &mut u32,
    top: &mut f32,
    right: &mut f32,
    bottom: &mut f32,
    left: &mut f32,
    bt: &mut u32,
    br: &mut u32,
    bb: &mut u32,
    bl: &mut u32,
) {
    let is_glass_button = matches!(mat.button_style, 9..=12);
    if mat.material == 0 && !is_glass_button {
        return;
    }
    let tint_rgba = if mat.tinted != 0 {
        let c = if dark { mat.tint_dark } else { mat.tint_light };
        ((c & 0xFF) != 0).then_some(c)
    } else {
        None
    };
    let fallback_rgba = if let Some(c) = tint_rgba {
        c
    } else if mat.material > 0 {
        exact_core_plan::vocab::MATERIALS
            .get((mat.material - 1) as usize)
            .and_then(|name| exact_core_plan::vocab::material(name))
            .map(|m| {
                let c = if dark { m.dark } else { m.light };
                u32::from_be_bytes(c)
            })
            .unwrap_or(if dark { 0x2626_29B3 } else { 0xFFFF_FFB3 })
    } else {
        match mat.button_style {
            10 | 12 => 0x0A84_FFCC,
            11 => {
                if dark {
                    0xFFFF_FF1A
                } else {
                    0xFFFF_FF26
                }
            }
            _ => {
                if dark {
                    0x2626_29B3
                } else {
                    0xFFFF_FFB3
                }
            }
        }
    };
    let applied_fallback_bg = *bg == 0 && fallback_rgba != 0;
    if applied_fallback_bg {
        *bg = fallback_rgba;
    }
    if applied_fallback_bg && *top == 0.0 && *right == 0.0 && *bottom == 0.0 && *left == 0.0 {
        let hairline = if dark { 0xFFFF_FF2E } else { 0x0000_001F };
        *top = 0.5;
        *right = 0.5;
        *bottom = 0.5;
        *left = 0.5;
        *bt = hairline;
        *br = hairline;
        *bb = hairline;
        *bl = hairline;
    }
}
