pub use exact_style_api::css::border::*;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn role_and_platform_inset_shade_the_fallback_pair() {
        let role = ColorValue::parse_light_dark("CanvasText").unwrap();
        assert_eq!(
            shade(role, true),
            ColorValue::LightDark(grey(84), grey(171))
        );
        assert_eq!(
            shade(role, false),
            ColorValue::LightDark(grey(168), grey(255))
        );
        let platform =
            ColorValue::parse_light_dark("-exact-platform-color(macos labelColor, #808080)")
                .unwrap();
        assert_eq!(shade(platform, true), ColorValue::Fixed(grey(44)));
        assert_eq!(shade(platform, false), ColorValue::Fixed(grey(212)));
    }

    #[test]
    fn wide_inset_shading_keeps_out_of_gamut_components() {
        let value = super::super::wide::parse_wide(
            "light-dark(color(display-p3 1 0 0), color(rec2100-linear 4 4 4))",
        )
        .unwrap();
        let ColorValue::Wide(id) = shade(value, true) else {
            panic!("wide inset was clipped")
        };
        let shaded = super::super::wide::wide(id).unwrap();
        assert!(shaded.half(false).linear_srgb()[1] < 0.0);
        assert!(shaded.half(true).linear_srgb()[0] > 3.0);
    }

    fn grey(v: u8) -> Color {
        Color::rgba(v, v, v, 0xff)
    }

    fn rgb(r: u8, g: u8, b: u8) -> Color {
        Color::rgba(r, g, b, 0xff)
    }

    /// Chrome 154's pixels for `border: 4px inset` (top, right, bottom,
    /// left): a `currentcolor` side, unwritten or `border-color:
    /// currentcolor`, is the `#eeeeee` pair under any `color`; a written
    /// colour is shaded itself, whatever `color` is.
    #[test]
    fn currentcolor_inset_is_chromes_grey_pair() {
        let fixed = ColorValue::Fixed;
        let mut s = StyleProps::default();
        s.border_style_top = BorderStyle::Inset;
        s.border_style_right = BorderStyle::Inset;
        s.border_style_bottom = BorderStyle::Inset;
        s.border_style_left = BorderStyle::Inset;
        let pair = [grey(0x9a), grey(0xee), grey(0xee), grey(0x9a)].map(fixed);
        for current in [
            rgb(0xff, 0, 0),
            grey(0x80),
            rgb(0, 0, 0x40),
            grey(0),
            grey(0xee),
        ] {
            assert_eq!(s.border_colors(fixed(current)), pair, "{current:?}");
        }
        let red = Some(fixed(rgb(0xff, 0, 0)));
        s.border_color_top = red;
        s.border_color_right = red;
        s.border_color_bottom = red;
        s.border_color_left = red;
        let reds = [
            rgb(0xab, 0, 0),
            rgb(0xff, 0, 0),
            rgb(0xff, 0, 0),
            rgb(0xab, 0, 0),
        ];
        assert_eq!(s.border_colors(fixed(rgb(0, 0, 0xff))), reds.map(fixed));
    }

    /// Each pair Chrome painted for `border: 2px inset <colour>` (top, then
    /// bottom), read from its pixels (Chrome 154; the dark saturated colours
    /// are where luminance, not distance from black, decides).
    #[test]
    fn inset_shades_are_chromes() {
        for (colour, top, bottom) in [
            (grey(0x00), grey(84), grey(168)),
            (grey(0x10), grey(100), grey(184)),
            (grey(0x20), grey(116), grey(200)),
            (grey(0x30), grey(0), grey(132)),
            (grey(0x54), grey(0), grey(168)),
            (grey(0x80), grey(44), grey(212)),
            (grey(0xa8), grey(84), grey(253)),
            (grey(0xd0), grey(124), grey(255)),
            (grey(0xeb), grey(151), grey(255)),
            (grey(0xee), grey(154), grey(238)),
            (grey(0xf8), grey(164), grey(248)),
            (grey(0xff), grey(171), grey(255)),
            (
                Color::rgba(0xff, 0, 0, 0xff),
                Color::rgba(171, 0, 0, 0xff),
                Color::rgba(255, 0, 0, 0xff),
            ),
            (
                Color::rgba(0x33, 0x66, 0x99, 0xff),
                Color::rgba(23, 46, 69, 0xff),
                Color::rgba(79, 158, 238, 0xff),
            ),
            (rgb(0x00, 0x00, 0x40), rgb(0, 0, 148), rgb(0, 0, 233)),
            (rgb(0x40, 0x00, 0x00), rgb(148, 0, 0), rgb(233, 0, 0)),
            (rgb(0x00, 0x40, 0x00), rgb(0, 0, 0), rgb(0, 148, 0)),
            (rgb(0x00, 0x00, 0x80), rgb(0, 0, 44), rgb(0, 0, 212)),
            (rgb(0x00, 0x00, 0x60), rgb(0, 0, 180), rgb(0, 0, 255)),
            (rgb(0x0a, 0x0a, 0x40), rgb(23, 23, 148), rgb(36, 36, 233)),
            (rgb(0x10, 0x10, 0x40), rgb(37, 37, 148), rgb(58, 58, 233)),
            (rgb(0x20, 0x20, 0x00), rgb(116, 116, 0), rgb(200, 200, 0)),
            (rgb(0x3a, 0x00, 0x00), rgb(142, 0, 0), rgb(227, 0, 0)),
            (rgb(0x00, 0x3a, 0x3a), rgb(0, 0, 0), rgb(0, 142, 142)),
            (rgb(0x00, 0xff, 0x00), rgb(0, 171, 0), rgb(0, 255, 0)),
            (
                rgb(0xe0, 0xe0, 0xf0),
                rgb(146, 146, 156),
                rgb(238, 238, 255),
            ),
            (
                rgb(0xf0, 0xe0, 0xe0),
                rgb(156, 146, 146),
                rgb(255, 238, 238),
            ),
            (grey(0x1f), grey(115), grey(199)),
            (grey(0x21), grey(0), grey(117)),
            (grey(0x4b), grey(0), grey(159)),
        ] {
            assert_eq!(inset_shade(colour, true), top, "{colour:?} top");
            assert_eq!(inset_shade(colour, false), bottom, "{colour:?} bottom");
        }
    }
}
