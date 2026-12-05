pub use exact_style_api::css::ratio::*;

#[cfg(test)]
mod tests {
    use super::AspectRatio;

    #[test]
    fn the_css_grammar() {
        let r = |css: &str| AspectRatio::parse(css);
        let ratio = |auto, w, h| {
            Some(AspectRatio {
                auto,
                ratio: Some([w, h]),
            })
        };
        assert_eq!(r("auto"), Some(AspectRatio::default()));
        assert_eq!(r("2"), ratio(false, 2.0, 1.0));
        assert_eq!(r("16/9"), ratio(false, 16.0, 9.0));
        assert_eq!(r(" 16 /  9 "), ratio(false, 16.0, 9.0));
        assert_eq!(r("auto 4/3"), ratio(true, 4.0, 3.0));
        assert_eq!(r("4 / 3 auto"), ratio(true, 4.0, 3.0));
        assert_eq!(r("0"), ratio(false, 0.0, 1.0));
        assert_eq!(r("1.5 / 0.5"), ratio(false, 1.5, 0.5));
        for bad in [
            "",
            "none",
            "-1",
            "1 / -2",
            "auto auto",
            "1 2",
            "1 / ",
            "/ 2",
            "1 / 2 / 3",
            "2 auto 3",
            "16:9",
            "1px",
            "inf",
            "NaN",
        ] {
            assert_eq!(r(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn round_trips_and_resolves() {
        for css in ["auto", "16 / 9", "auto 4 / 3", "0 / 1", "1.5 / 1"] {
            let parsed = AspectRatio::parse(css).unwrap();
            assert_eq!(parsed.css(), css);
            assert_eq!(AspectRatio::parse(&parsed.css()), Some(parsed));
        }
        let p = |css: &str| AspectRatio::parse(css).unwrap();
        assert_eq!(p("16/9").preferred(), Some(16.0 / 9.0));
        assert_eq!(p("0").preferred(), None);
        assert_eq!(p("1/0").preferred(), None);
        assert!(p("auto").defers_to_natural() && p("0").defers_to_natural());
        assert!(!p("4/3").defers_to_natural() && p("auto 4/3").defers_to_natural());
        assert!(p("auto 4/3").content_box() && !p("4/3").content_box());
    }
}
