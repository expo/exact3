//! Regression tests for `roles::role`, `svg::Paint::parse`, and CSS property
//! grammar parsing in `exact-kernel-style` (LLP 1241).

use exact_kernel_style::clip::ClipPath;
use exact_kernel_style::ratio::AspectRatio;
use exact_kernel_style::style::roles::role;
use exact_kernel_style::svg::Paint;
use exact_kernel_style::{ColorValue, LineHeight, StyleId, StyleProps, StyleValue};

#[test]
fn deeply_nested_accent_var_is_refused_without_recursing() {
    // Run on a 512 KiB stack so unbounded recursion fails immediately with stack overflow.
    std::thread::Builder::new()
        .stack_size(512 * 1024)
        .spawn(|| {
            let nested = format!(
                "{}{}",
                "var(--exact-accent,".repeat(50_000),
                ")".repeat(50_000)
            );
            assert_eq!(role(&nested), None);
            assert_eq!(ColorValue::parse_light_dark(&nested), None);
            assert_eq!(
                role("var(--exact-accent, var(--exact-accent, AccentColor))"),
                None
            );
            assert_eq!(
                role("var(--exact-accent, var(--exact-linktext))"),
                role("LinkText")
            );
            assert_eq!(
                role("var(--exact-accent, AccentColor)"),
                role("AccentColor")
            );
            assert_eq!(
                role("var(--exact-accent-text,   AccentColorText)"),
                role("AccentColorText")
            );
        })
        .unwrap()
        .join()
        .unwrap();
}

#[test]
fn repeated_url_paints_are_refused_without_recursing() {
    std::thread::Builder::new()
        .stack_size(512 * 1024)
        .spawn(|| {
            let repeated = "url(#a)".repeat(50_000);
            assert_eq!(Paint::parse(&repeated), None);
            assert_eq!(Paint::parse("url(#a) url(#b)"), None);
            assert_eq!(ClipPath::parse(&repeated), None);
            assert!(Paint::parse("url(#a) #ff0000").is_some());
            assert!(Paint::parse("url(#a) none").is_some());
            assert!(Paint::parse("url(#a) currentcolor").is_some());
        })
        .unwrap()
        .join()
        .unwrap();
}

#[test]
fn font_stretch_percentage_is_one_css_token() {
    let mut style = StyleProps::default();
    for (css, want) in [("62.5%", 62.5), (".5e2%", 50.0), ("condensed", 75.0)] {
        style
            .set_dynamic(StyleId::FontStretch, &StyleValue::Text(css.into()))
            .unwrap_or_else(|e| panic!("{css}: {e:?}"));
        assert_eq!(style.font_stretch, want, "{css}");
    }
    for bad in ["50 %", "50.%", "50\t%", "-1%", "infinity%"] {
        assert!(
            style
                .set_dynamic(StyleId::FontStretch, &StyleValue::Text(bad.into()))
                .is_err(),
            "{bad:?}"
        );
    }
}

#[test]
fn aspect_ratio_numbers_follow_css_number_grammar() {
    for bad in ["2.", "1./2", "16 / 9.", "2.e1", "auto 4. / 3"] {
        assert_eq!(AspectRatio::parse(bad), None, "{bad:?}");
    }
    assert!(AspectRatio::parse(".5 / +2e1").is_some());
}

#[test]
fn line_height_pixel_strings_use_css_numbers_and_case_insensitive_units() {
    let mut style = StyleProps::default();
    style
        .set_dynamic(StyleId::LineHeight, &StyleValue::Text("24PX".into()))
        .unwrap();
    assert_eq!(style.line_height, LineHeight::Length(24.0));
    for text in ["1.px", "1.e1px", "infinitypx", "1e40px"] {
        let before = style.clone();
        assert!(
            style
                .set_dynamic(StyleId::LineHeight, &StyleValue::Text(text.into()))
                .is_err(),
            "{text}"
        );
        assert_eq!(style, before);
    }
}

#[test]
fn safe_area_keeps_the_native_region_and_alignment_bits() {
    let id = StyleId::SafeArea;
    let mut style = StyleProps::default();
    for (words, bits) in [
        ("auto", 0),
        ("none", 15),
        ("top bottom", 5),
        ("keyboard bottom", 16),
        ("container keyboard", 31),
        ("container bottom align bottom", 36),
    ] {
        style
            .set_dynamic(id, &StyleValue::Text(words.into()))
            .unwrap();
        assert_eq!(
            style.get(id),
            exact_kernel_style::RowValue::Number(f64::from(bits))
        );
    }
    for bad in [
        "top top",
        "container keyboard left align bottom",
        "none bottom",
    ] {
        assert!(style
            .set_dynamic(id, &StyleValue::Text(bad.into()))
            .is_err());
    }
}
