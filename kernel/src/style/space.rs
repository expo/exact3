pub use exact_style_api::css::space::*;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rotate_takes_css_forms_and_splits_into_axis_and_angle() {
        assert_eq!(rotate("45deg"), Some(([0.0, 0.0, 1.0], 45.0)));
        assert_eq!(rotate("x 0.25turn"), Some(([1.0, 0.0, 0.0], 90.0)));
        assert_eq!(rotate("30deg y"), Some(([0.0, 1.0, 0.0], 30.0)));
        assert_eq!(rotate("1 1 0 10deg"), Some(([1.0, 1.0, 0.0], 10.0)));
        assert_eq!(rotate("none"), Some(([0.0, 0.0, 1.0], 0.0)));
        assert_eq!(rotate("12"), Some(([0.0, 0.0, 1.0], 12.0)));
        assert_eq!(rotate("w 10deg"), None);
        assert_eq!(rotate("0 0 0 10deg"), None);
        assert_eq!(RotateAxis::parse("y 30deg").unwrap().css(), "y");
        assert!(RotateAxis::parse("y 30deg").unwrap().is_3d());
        // The wire form round-trips, and a -z axis is z (its angle turns).
        for text in ["y 30deg", "1 1 0 10deg", "x 1turn"] {
            let a = RotateAxis::parse(text).unwrap();
            assert_eq!(RotateAxis::parse(&a.css()), Some(a), "{text}");
        }
        assert_eq!(
            RotateAxis::parse("0 0 -1 30deg").unwrap().0,
            [0.0, 0.0, 1.0]
        );
        let mut s = crate::StyleProps::default();
        s.set_dynamic(
            crate::StyleId::Rotate,
            &crate::StyleValue::Text("0 0 -1 30deg".into()),
        )
        .unwrap();
        assert_eq!(s.rotate, -30.0);
        assert_eq!(translate_z("10px 20px 30px"), Some(30.0));
        assert_eq!(translate_z("10px"), Some(0.0));
        assert_eq!(perspective("none"), Some(0.0));
        assert_eq!(perspective("800px"), Some(800.0));
        assert_eq!(perspective("-1px"), None);
    }
}
