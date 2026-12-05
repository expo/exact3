//! Re-exported from `exact-style-api` (LLP 1210.000 D1).
pub use exact_style_api::css::roles::*;

/// What an authored colour writes beside itself under a theme that replaces
/// `CanvasText`: [`SCHEME_COLOR`] unset, so its subtree inherits it.
#[track_caller]
pub fn scheme_color(style: &super::StyleProps) -> &'static str {
    exact_style_api::css::roles::scheme_color_for_mask(style.mask)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::generated::COLOR_ROLES;
    use crate::gradient::ColorText;
    use crate::style::{Color, ColorValue};

    /// The Mac's surface pairs: on current macOS windowBackgroundColor and controlBackgroundColor are one colour
    /// (#ffffff / #1e1e1e), so each card role names an AppKit colour apart from its page's, the under-page grey; the
    /// grouped page keeps the window's name, which SheetsMac and SplitMac read; the Apple and neutral columns are as
    /// they were.
    #[test]
    fn the_macs_card_roles_name_a_colour_apart_from_their_pages() {
        let by = |name: &str| COLOR_ROLES.iter().find(|r| r.name == name).unwrap();
        for (page, card) in [
            ("background", "secondary-background"),
            ("grouped-background", "secondary-grouped-background"),
        ] {
            assert_ne!(by(page).macos, by(card).macos, "{card} on {page}");
            assert_eq!(by(card).macos, "underPageBackgroundColor", "{card}");
        }
        assert_eq!(by("grouped-background").macos, "windowBackgroundColor");
        let columns = |name: &str| {
            let r = by(name);
            (r.ios, r.light, r.dark, r.neutral_light, r.neutral_dark)
        };
        assert_eq!(
            columns("secondary-background"),
            (
                "secondarySystemBackgroundColor",
                0xf2f2_f7ff,
                0x1c1c_1eff,
                0xf5f5_f5ff,
                0x1e1e_1eff
            )
        );
        assert_eq!(
            columns("secondary-grouped-background"),
            (
                "secondarySystemGroupedBackgroundColor",
                0xffff_ffff,
                0x1c1c_1eff,
                0xffff_ffff,
                0x1e1e_1eff
            )
        );
    }

    #[test]
    fn a_themes_accent_and_highlight_reach_the_ring_and_the_selection() {
        let pair = |l: u32, d: u32| ColorValue::LightDark(Color(l), Color(d));
        let id = |name: &str| role(name).unwrap();
        set_overrides(vec![(id("CanvasText"), pair(0x1f2a_22ff, 0xece7_daff))]);
        let plain = theme_css();
        assert!(
            !plain.contains(":focus-visible") && !plain.contains("::selection"),
            "{plain}"
        );
        set_overrides(vec![
            (id("AccentColor"), pair(0x2f6b_3fff, 0x7cc0_8aff)),
            (id("Highlight"), pair(0x2f6b_3fff, 0x7cc0_8aff)),
        ]);
        let branded = theme_css();
        assert!(
            branded.contains("#exact-root#exact-root :where(:focus-visible:not([aria-invalid=true])),#exact-root#exact-root [navigationkey]>header::part(back):focus-visible{outline:2px solid var(--exact-accent)}"),
            "{branded}"
        );
        assert!(branded.contains("#exact-root ::selection{background-color:var(--exact-highlight,Highlight);color:var(--exact-highlight-text,HighlightText)}"), "{branded}");
        // A theme's red is said, so a destructive control draws it as written (neutral.css).
        set_overrides(vec![(
            id("-exact-system-red"),
            pair(0xff78_78ff, 0xff78_78ff),
        )]);
        let red = theme_css();
        assert!(
            red.starts_with(":root{--exact-system-red:")
                && red.contains(";--exact-system-red-said:var(--exact-system-red);"),
            "{red}"
        );
        set_overrides(Vec::new());
        assert_eq!(theme_css(), "");
    }

    #[test]
    fn a_reported_resolution_replaces_the_fallback_until_withdrawn() {
        // A name no other test reports: the table is process-wide.
        let c = ColorValue::parse_light_dark(
            "-exact-platform-color(ios rolesTestReportColor, light-dark(#010203, #040506))",
        )
        .unwrap();
        assert_eq!(c.resolve(true), Color(0x0405_06ff));
        assert!(references(false)
            .iter()
            .any(|(r, name)| *r == c && &**name == "rolesTestReportColor"));
        let before = reported_generation();
        let first = set_reported([(c, true, Color(0xff00_00ff))]);
        assert!(first > before);
        assert_eq!(c.resolve(true), Color(0xff00_00ff));
        assert_eq!(
            c.resolve(false),
            Color(0x0102_03ff),
            "light was not reported"
        );
        assert_eq!(
            set_reported([(c, true, Color(0xff00_00ff))]),
            first,
            "unchanged"
        );
        assert!(set_reported([]) > first);
        // An id past the table, or never interned, is no reference: dropped,
        // and it names no role (transparent, never another role's colours).
        let bad_role = ColorValue::Role(u8::try_from(COLOR_ROLES.len()).unwrap());
        assert!(!is_known_reference(bad_role));
        assert!(role_of(u8::MAX).is_none());
        assert_eq!(bad_role.fallback(), ColorValue::Fixed(Color::TRANSPARENT));
        assert_eq!(bad_role.resolve(false), Color::TRANSPARENT);
        assert_eq!(bad_role.system_name(), None);
        let mut css = String::new();
        reference_css(&mut css, bad_role, ColorText::Css);
        assert_eq!(css, "transparent");
        assert!(!is_known_reference(ColorValue::Platform(u16::MAX)));
        // A report without the tint keeps the last one (here its fallback,
        // so no other test sees a change).
        let accent = role("AccentColor").unwrap();
        assert!(is_tint_role(accent) && is_tint_role(role("Highlight").unwrap()));
        assert!(!is_tint_role(role("CanvasText").unwrap()));
        let ColorValue::LightDark(light, dark) = role_fallback(accent) else {
            panic!()
        };
        let a = ColorValue::Role(accent);
        set_reported([
            (a, false, light),
            (a, true, dark),
            (c, true, Color(0xff00_00ff)),
        ]);
        set_reported([(c, true, Color(0x00ff_00ff))]);
        assert_eq!(reported(a, false), Some(light), "the tint is kept");
        assert_eq!(reported(a, true), Some(dark));
        assert_eq!(reported(c, true), Some(Color(0x00ff_00ff)));
        set_reported([]);
        let empty = reported_generation();
        assert_eq!(
            set_reported([(bad_role, false, Color(0xff00_00ff))]),
            empty,
            "nothing known was reported"
        );
        assert_eq!(c.resolve(true), Color(0x0405_06ff));
    }

    #[test]
    fn roles_answer_to_css_and_webkit_names_and_their_own_css() {
        let id = role("-exact-secondary-label").unwrap();
        assert_eq!(role("-Exact-Secondary-Label"), Some(id));
        assert_eq!(
            role("secondary-label"),
            None,
            "an Exact role is spelled -exact- (LLP 1081)"
        );
        assert_eq!(
            role("-exact-canvastext"),
            None,
            "a CSS colour keeps its CSS name"
        );
        assert_eq!(role("-apple-system-secondary-label"), Some(id));
        assert_eq!(
            role("var(--exact-secondary-label, light-dark(#3c3c4399, #ebebf599))"),
            Some(id)
        );
        assert_eq!(role("canvastext"), role("CanvasText"));
        assert!(role("ButtonBorder").is_none() && role("secondary_label").is_none());
        assert_eq!(
            role_fallback(id),
            ColorValue::LightDark(Color(0x3c3c_4399), Color(0xebeb_f599))
        );
        let mut css = String::new();
        reference_css(&mut css, ColorValue::Role(id), ColorText::Css);
        assert_eq!(
            ColorValue::parse_light_dark(&css),
            Some(ColorValue::Role(id))
        );
        // The tint is the nearest accent for the browser, its name on the
        // wire, and reads back as itself (LLP 1116.001 D2). A link is the
        // accent there too, one blue (LLP 1115.000 D3.5), under its own
        // name, so it is still `LinkText` when read back.
        for (name, web) in [
            ("AccentColor", "var(--exact-accent, AccentColor)"),
            (
                "LinkText",
                "var(--exact-linktext, var(--exact-accent, AccentColor))",
            ),
        ] {
            let tint = ColorValue::Role(role(name).unwrap());
            css.clear();
            reference_css(&mut css, tint, ColorText::Css);
            assert_eq!(css, web);
            assert_eq!(ColorValue::parse_light_dark(&css), Some(tint));
            css.clear();
            reference_css(&mut css, tint, ColorText::Wire);
            assert_eq!(css, name);
        }
        assert_eq!(
            role("var(--exact-accent, LinkText)"),
            role("LinkText"),
            "as it was written before"
        );
        assert_eq!(role("-exact-linktext"), None, "no author's spelling");
        assert_eq!(role("var(--exact-canvastext, CanvasText)"), None);
        // An Exact role that is the tint on iOS is the accent for the browser
        // too, under its own name: a link named by its role, and a symbol
        // nobody tinted (LLP 1115.000 D3.9).
        for name in ["-exact-link", "-exact-symbol"] {
            let tint = ColorValue::Role(role(name).unwrap());
            css.clear();
            reference_css(&mut css, tint, ColorText::Css);
            assert_eq!(
                css,
                format!(
                    "var(--exact-{}, var(--exact-accent, AccentColor))",
                    &name["-exact-".len()..]
                )
            );
            assert_eq!(ColorValue::parse_light_dark(&css), Some(tint));
            // On the wire an Exact role is its own pair, as before.
            css.clear();
            reference_css(&mut css, tint, ColorText::Wire);
            assert!(
                css.ends_with(", light-dark(#0088ffff, #0091ffff))"),
                "{css}"
            );
            assert_eq!(ColorValue::parse_light_dark(&css), Some(tint));
        }
        for name in ["Highlight", "CanvasText", "ButtonText"] {
            css.clear();
            reference_css(
                &mut css,
                ColorValue::Role(role(name).unwrap()),
                ColorText::Css,
            );
            assert_eq!(css, name, "not the tint at full strength");
        }
        assert_eq!(role("var(--exact-accent, CanvasText)"), None);
    }

    /// LLP 1115.000 D3.2: the table holds two columns. Apple's are the
    /// measurements (the separator, the system red and blue and the tint,
    /// iOS 27); each host shows them until it throws the switch, which no
    /// host does yet (`kernel/tests/column.rs` throws it, in a process of
    /// its own).
    #[test]
    fn a_role_has_apples_pair_and_a_neutral_one_and_shows_apples() {
        let pair = |name: &str, column| role_pair(role(name).unwrap(), column);
        let both = |light, dark| ColorValue::LightDark(Color(light), Color(dark));
        for (name, apple, neutral) in [
            (
                "-exact-separator",
                both(0x3c3c_431f, 0x5454_5880),
                both(0x0000_001f, 0xffff_ff29),
            ),
            (
                "-exact-system-red",
                both(0xff38_3cff, 0xff42_45ff),
                both(0xc90f_1aff, 0xfe73_67ff),
            ),
            (
                "-exact-system-blue",
                both(0x0088_ffff, 0x0091_ffff),
                both(0x0b66_d6ff, 0x68a5_feff),
            ),
            (
                "Canvas",
                both(0xffff_ffff, 0x0000_00ff),
                both(0xffff_ffff, 0x1212_12ff),
            ),
        ] {
            assert_eq!(pair(name, Column::Apple), apple, "{name}");
            assert_eq!(pair(name, Column::Neutral), neutral, "{name}");
        }
        assert_eq!(column(), Column::Apple, "a process starts in Apple's");
        for id in 0..COLOR_ROLES.len() as u8 {
            assert_eq!(role_fallback(id), role_pair(id, Column::Apple));
        }
        assert_eq!(
            role_pair(u8::MAX, Column::Neutral),
            ColorValue::Fixed(Color::TRANSPARENT)
        );
        // The tint is one colour: a role that is the tint on iOS, or the
        // tint at an alpha (`Highlight`), falls back to `AccentColor`'s pair
        // in Apple's column, so a host without a tint shows one blue. LLP
        // 1115.000 D3.6: a button's text and a link are the tint there, as
        // UIKit draws them, so an authored accent reaches both, and
        // `-exact-link` and `LinkText` resolve alike.
        let named = |name: &str| COLOR_ROLES[usize::from(role_id(name))];
        let accent = named("AccentColor");
        let tints: Vec<&str> = COLOR_ROLES
            .iter()
            .filter(|r| r.ios.starts_with("@tint"))
            .map(|r| r.name)
            .collect();
        assert_eq!(
            tints,
            [
                "LinkText",
                "Highlight",
                "AccentColor",
                "ButtonText",
                "link",
                "symbol"
            ]
        );
        for r in COLOR_ROLES.iter().filter(|r| r.ios.starts_with("@tint")) {
            let alpha = if r.ios == "@tint" { 0xff } else { 0x33 };
            for (got, want) in [(r.light, accent.light), (r.dark, accent.dark)] {
                assert_eq!(got, want & 0xffff_ff00 | alpha, "{}: Apple's", r.name);
            }
            assert_eq!(
                follows_accent(role_id(r.name), false),
                r.ios == "@tint",
                "{}",
                r.name
            );
        }
        // LLP 1115.000 D3.4: on the Mac the accent alone is the view's tint,
        // the nearest authored `accent-color` and else the system's; a link
        // and a control's text are AppKit's own colours there.
        let mac: Vec<&str> = COLOR_ROLES
            .iter()
            .filter(|r| follows_accent(role_id(r.name), true))
            .map(|r| r.name)
            .collect();
        assert_eq!(mac, ["AccentColor"]);
        assert_eq!(named("link").ios, named("LinkText").ios);
        assert_eq!(
            named("link").macos,
            "linkColor",
            "the Mac's own link colour"
        );
        assert_eq!(named("ButtonText").macos, "controlTextColor");
        // In the neutral column a link is the accent too; a button's text is
        // the page's ink, as a browser's own `ButtonText` is.
        for name in ["LinkText", "link", "Highlight", "symbol"] {
            let r = named(name);
            for (got, want) in [
                (r.neutral_light, accent.neutral_light),
                (r.neutral_dark, accent.neutral_dark),
            ] {
                assert_eq!(got >> 8, want >> 8, "{name}: neutral");
            }
        }
        let (button, ink) = (named("ButtonText"), named("CanvasText"));
        assert_eq!(
            (button.neutral_light, button.neutral_dark),
            (ink.neutral_light, ink.neutral_dark)
        );
        // An unset page background is `-exact-background`, the window's on
        // the Mac; `Canvas` stays the document's white there.
        assert_eq!(named("background").macos, "windowBackgroundColor");
        assert_eq!(named("background").ios, "systemBackgroundColor");
        assert_eq!(named("Canvas").macos, "textBackgroundColor");
    }

    /// A role's id by the name the table gives it.
    fn role_id(name: &str) -> u8 {
        let at = COLOR_ROLES.iter().position(|r| r.name == name);
        u8::try_from(at.unwrap()).unwrap()
    }

    /// The neutral column's own rule (the schema's `_colors`): a text role
    /// reads at WCAG's 4.5:1 or better on every background role of its
    /// scheme, and an ink on the fill it is named for, over each of them.
    #[test]
    fn the_neutral_column_reads_at_4_5_to_1_on_its_grounds() {
        fn linear(c: u8) -> f64 {
            let c = f64::from(c) / 255.0;
            if c <= 0.04045 {
                c / 12.92
            } else {
                ((c + 0.055) / 1.055).powf(2.4)
            }
        }
        // A colour over an opaque ground, as channels.
        fn over(top: Color, ground: [f64; 3]) -> [f64; 3] {
            let a = f64::from(top.a()) / 255.0;
            let mix = |t: u8, g: f64| f64::from(t) * a + g * (1.0 - a);
            [
                mix(top.r(), ground[0]),
                mix(top.g(), ground[1]),
                mix(top.b(), ground[2]),
            ]
        }
        fn luminance(c: [f64; 3]) -> f64 {
            let l = |v: f64| linear(v.round() as u8);
            0.2126 * l(c[0]) + 0.7152 * l(c[1]) + 0.0722 * l(c[2])
        }
        fn contrast(a: [f64; 3], b: [f64; 3]) -> f64 {
            let (a, b) = (luminance(a), luminance(b));
            (a.max(b) + 0.05) / (a.min(b) + 0.05)
        }
        let neutral = |name: &str, dark: bool| {
            let r = COLOR_ROLES[usize::from(role(name).unwrap_or_else(|| panic!("{name}")))];
            Color(if dark {
                r.neutral_dark
            } else {
                r.neutral_light
            })
        };
        const GROUNDS: &[&str] = &[
            "Canvas",
            "Field",
            "-exact-background",
            "-exact-secondary-background",
            "-exact-tertiary-background",
            "-exact-grouped-background",
            "-exact-secondary-grouped-background",
            "-exact-tertiary-grouped-background",
        ];
        const INKS: &[(&str, &str)] = &[
            ("AccentColorText", "AccentColor"),
            ("ButtonText", "ButtonFace"),
            ("HighlightText", "Highlight"),
            ("FieldText", "Field"),
        ];
        // Every other role is a text's colour: the labels, the links, the
        // tint and the hues (a destructive row's red, an error's). The ink
        // on the accent is no text on the page.
        let text: Vec<String> = COLOR_ROLES
            .iter()
            .filter(|r| {
                let name = r.name;
                !name.ends_with("background")
                    && !name.ends_with("fill")
                    && !name.ends_with("separator")
                    && !["Canvas", "Field", "ButtonFace", "Highlight"].contains(&name)
                    && name != "AccentColorText"
            })
            .map(|r| {
                if is_css_system(r) {
                    r.name.to_owned()
                } else {
                    format!("-exact-{}", r.name)
                }
            })
            .collect();
        assert!(text.len() >= 24, "{text:?}");
        for dark in [false, true] {
            for ground_name in GROUNDS {
                let ground = over(neutral(ground_name, dark), [0.0; 3]);
                for name in &text {
                    let ratio = contrast(over(neutral(name, dark), ground), ground);
                    assert!(
                        ratio >= 4.5,
                        "{name} on {ground_name} (dark: {dark}) is {ratio:.2}:1"
                    );
                }
                for (ink, fill) in INKS {
                    let fill = over(neutral(fill, dark), ground);
                    let ratio = contrast(over(neutral(ink, dark), fill), fill);
                    assert!(
                        ratio >= 4.5,
                        "{ink} on its fill over {ground_name} (dark: {dark}) is {ratio:.2}:1"
                    );
                }
            }
        }
    }

    #[test]
    fn the_ink_on_the_accent_reads_back_as_itself() {
        let ink = role("AccentColorText").unwrap();
        let mut css = String::new();
        reference_css(&mut css, ColorValue::Role(ink), ColorText::Css);
        assert_eq!(css, "var(--exact-accent-text, AccentColorText)");
        assert_eq!(
            role(&css),
            Some(ink),
            "the web's spelling is the role again"
        );
    }

    #[test]
    fn a_platform_color_is_interned_with_a_required_fallback() {
        let a = parse_platform("-exact-platform-color(ios systemMintColor, macos systemMintColor, light-dark(#00c7be, #63e6e2))").unwrap();
        let b = parse_platform(
            "-exact-platform-color(macos systemMintColor,ios systemMintColor,light-dark(#00c7be,#63e6e2))",
        )
        .unwrap();
        assert_eq!(a, b, "one canonical form, one id");
        let ColorValue::Platform(id) = a else {
            panic!("{a:?}")
        };
        let p = platform(id).unwrap();
        assert_eq!(p.ios.as_deref(), Some("systemMintColor"));
        assert_eq!(a.resolve(true), Color(0x63e6_e2ff));
        assert!(
            parse_platform("-exact-platform-color(ios systemMintColor)").is_none(),
            "no fallback"
        );
        assert!(parse_platform("-exact-platform-color(ios _privateColor, #000)").is_none());
        assert!(parse_platform("-exact-platform-color(ios new, #000)").is_none());
        assert!(
            parse_platform("-exact-platform-color(ios labelColor, label)").is_none(),
            "a reference is no fallback"
        );
        assert!(parse_platform("-exact-platform-color(android x, #000)").is_none());
        assert!(parse_platform("-exact-platform-color(ios named:Brand, #c8102e)").is_some());
    }

    #[test]
    fn a_literals_platform_colours_are_interned_wherever_they_stand() {
        let a = "-exact-platform-color(ios rolesTestLiteralAColor, light-dark(#010203, #040506))";
        let b = "-exact-platform-color(ios rolesTestLiteralBColor, #070809)";
        intern_literals(&format!(
            "linear-gradient({a}, transparent), 0 1px {b}, -exact-platform-color("
        ));
        let names: Vec<_> = references(false).into_iter().map(|(_, n)| n).collect();
        for name in ["rolesTestLiteralAColor", "rolesTestLiteralBColor"] {
            assert!(names.iter().any(|n| &**n == name), "{name}");
        }
    }

    #[test]
    fn references_cross_the_wire_as_what_they_name() {
        use crate::wire::codec::{Reader, Writer};
        for text in [
            "-exact-secondary-label",
            "Canvas",
            "-exact-platform-color(ios systemTealColor, light-dark(#30b0c7, #40c8e0))",
        ] {
            let c = ColorValue::parse_light_dark(text).unwrap();
            let mut w = Writer::new();
            w.color_value(c);
            let bytes = w.into_vec();
            assert_eq!(Reader::new(&bytes).color_value().unwrap(), c, "{text}");
        }
    }

    #[test]
    fn composite_rows_keep_their_references_across_the_wire() {
        use crate::wire::codec::{Reader, Writer};
        use crate::{StyleId, StyleProps, StyleValue};
        // A web colour, so the browser's CSS differs from what was written.
        let p = "-exact-platform-color(ios systemOrangeColor, web orange, #010203)";
        let mut style = StyleProps::default();
        for (id, text) in [
            (
                StyleId::BackgroundImage,
                format!("linear-gradient({p}, -exact-system-orange)"),
            ),
            (
                StyleId::MaskImage,
                format!("linear-gradient({p}, transparent)"),
            ),
            (
                StyleId::BoxShadow,
                format!("0 1px 2px {p}, 0 0 4px -exact-secondary-label"),
            ),
            (StyleId::TextShadow, format!("1px 1px 2px {p}")),
            (StyleId::SymbolPalette, format!("{p} -exact-system-orange")),
            (StyleId::Fill, p.to_string()),
            (StyleId::Stroke, format!("url(#g) {p}")),
            (
                StyleId::Filter,
                format!("drop-shadow(0 2px 4px {p}) drop-shadow(1px 1px -exact-system-orange)"),
            ),
        ] {
            style
                .set_dynamic(id, &StyleValue::Text(text.as_str().into()))
                .unwrap_or_else(|e| panic!("{text}: {e:?}"));
        }
        assert!(
            !style.background_image.css().contains("platform-color"),
            "the browser's CSS"
        );
        let mut w = Writer::new();
        style.encode_patch(&mut w);
        let back = StyleProps::decode_patch(&mut Reader::new(w.as_slice())).unwrap();
        assert_eq!(back, style);
        let ColorValue::Platform(id) = back.background_image.layers()[0].stops[0].color else {
            panic!("{:?}", back.background_image)
        };
        assert_eq!(
            platform(id).unwrap().ios.as_deref(),
            Some("systemOrangeColor")
        );
    }
}
