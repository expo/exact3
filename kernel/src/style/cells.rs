pub use exact_style_api::css::cells::*;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::generated::StyleProps;

    #[test]
    fn cells_are_eight_by_sixteen() {
        assert_eq!(parse("2ch"), Some(16.0));
        assert_eq!(parse(" 1.5lh "), Some(24.0));
        assert_eq!(parse("\t+.5Ch\n"), Some(4.0));
        assert_eq!(parse("1e1LH"), Some(160.0));
        assert_eq!(parse("ch"), None);
        assert_eq!(parse("2em"), None);
        for text in ["", "界ch", "é", "light-dark(#000, #fff)", "#ababab", "2 ch"] {
            assert_eq!(parse(text), None, "{text}");
        }
        let mut s = StyleProps::default();
        s.set_dynamic(StyleId::ColumnGap, &StyleValue::Text("1ch".into()))
            .unwrap();
        assert_eq!(s.column_gap, 8.0);
        s.set_dynamic(StyleId::PaddingTop, &StyleValue::Text("1lh".into()))
            .unwrap();
        assert_eq!(s.padding_top, Dimension::Points(16.0));
    }

    #[test]
    fn a_space_is_whole_cells_on_its_axis_under_the_terminal_rule() {
        // Down, a row: space.xs, sm, md (0, 8, 8 px) none, lg and xl (16) one;
        // an app's 14, 12 and 10 px one each; a tie toward zero.
        for (px, rows) in [
            (0.0, 0.0),
            (4.0, 0.0),
            (8.0, 0.0),
            (9.0, 1.0),
            (10.0, 1.0),
            (12.0, 1.0),
            (14.0, 1.0),
            (16.0, 1.0),
            (24.0, 1.0),
            (25.0, 2.0),
        ] {
            assert_eq!(space(px, ROW), rows * ROW, "{px}");
        }
        // Across, a column: a ch is one; a negative margin by its size.
        assert_eq!(space(8.0, COLUMN), 8.0);
        assert_eq!(space(4.0, COLUMN), 0.0);
        assert_eq!(space(12.0, COLUMN), 8.0);
        assert_eq!(space(-24.0, ROW), -16.0);
        assert_eq!(space(-8.0, ROW).to_bits(), 0.0f32.to_bits());
        // A large length already whole rows keeps every one, either sign.
        assert_eq!(space(134_217_744.0, ROW), 134_217_744.0);
        assert_eq!(space(-134_217_744.0, ROW), -134_217_744.0);
        // The engine's style: padding, margin and gap in points, each on its
        // axis; a percentage as it is; nothing changes without the rule.
        let mut s = StyleProps::default();
        for (id, v) in [
            (StyleId::PaddingTop, "8px"),
            (StyleId::PaddingLeft, "8px"),
            (StyleId::MarginBottom, "14px"),
            (StyleId::MarginRight, "12px"),
            (StyleId::PaddingRight, "10%"),
            (StyleId::RowGap, "8px"),
            (StyleId::ColumnGap, "12px"),
            (StyleId::MarginTop, "-24px"),
            (StyleId::PaddingBottom, "calc(10% + 8px)"),
            (StyleId::MarginLeft, "calc(0% + 14px)"),
        ] {
            s.set_dynamic(id, &StyleValue::Text(v.into())).unwrap();
        }
        let env = crate::Env::default();
        let plain = s.to_taffy(crate::NodeType::View, &env);
        let celled = s.to_taffy(crate::NodeType::View, &env.with_cell_spaces(true));
        use taffy::style::{LengthPercentage as Lp, LengthPercentageAuto as Lpa};
        assert_eq!(plain.padding.top, Lp::length(8.0));
        assert_eq!(celled.padding.top, Lp::length(0.0));
        assert_eq!(celled.padding.left, Lp::length(8.0));
        assert_eq!(celled.padding.right, Lp::percent(0.1));
        assert_eq!(celled.margin.bottom, Lpa::length(16.0));
        assert_eq!(celled.margin.right, Lpa::length(8.0));
        // A calc() of no percentage is points: 14 px across is two columns.
        assert_eq!(celled.margin.left, Lpa::length(16.0));
        assert_eq!(celled.gap.height, Lp::length(0.0));
        assert_eq!(celled.gap.width, Lp::length(8.0));
        assert_eq!(plain.gap.width, Lp::length(12.0));
        // A negative margin by its size; a calc() with a percentage as it is.
        assert_eq!(celled.margin.top, Lpa::length(-16.0));
        assert_eq!(celled.padding.bottom, plain.padding.bottom);
        assert_ne!(celled.padding.bottom, Lp::length(0.0));
        // A calc() tree whose percentage is 0 is points; one with a real
        // percentage is as it is.
        let mut t = StyleProps::default();
        for (id, v) in [
            (StyleId::PaddingTop, "calc(0% + 14px + 0vw)"),
            (StyleId::PaddingLeft, "calc(50% + 8px + 0vw)"),
        ] {
            t.set_dynamic(id, &StyleValue::Text(v.into())).unwrap();
        }
        let plain = t.to_taffy(crate::NodeType::View, &env);
        let celled = t.to_taffy(crate::NodeType::View, &env.with_cell_spaces(true));
        assert_eq!(celled.padding.top, Lp::length(16.0));
        assert_ne!(plain.padding.top, Lp::length(16.0));
        assert_eq!(celled.padding.left, plain.padding.left);
    }
}
