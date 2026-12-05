//! Re-exported from `exact-style-api` (LLP 1210.000 D1).
pub use exact_style_api::css::metrics::*;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::generated::{Metric, MetricKind, MetricValue, StyleId, StyleProps, METRICS};
    use crate::style::StyleValue;

    fn metric(name: &str) -> &'static Metric {
        named(&format!("-exact-{name}")).unwrap_or_else(|| panic!("{name}"))
    }

    #[test]
    fn a_metric_is_named_exactly_and_nothing_else_is_one() {
        assert_eq!(
            metric("grouped-row-min-height").name,
            "grouped-row-min-height"
        );
        for other in [
            "grouped-row-min-height",
            "-EXACT-grouped-row-min-height",
            " -exact-grouped-row-min-height",
            "-exact-grouped-row-min-height ",
            "-exact-hairline",
            "-exact-body",
            "-exact-label",
            "-exact-",
            "",
        ] {
            assert!(named(other).is_none(), "{other:?}");
        }
    }

    /// iOS's and the web's columns are the grouped sheet's numbers as they
    /// stood before they were data (LLP 1115.002 D6: neither moves), and the
    /// Mac's are the measured form's.
    #[test]
    fn the_columns_hold_each_platforms_grouped_form() {
        use MetricValue::{Number, Text};
        for (name, ios, mac) in [
            ("grouped-row-min-height", Number(52.0), Number(36.0)),
            ("grouped-separator-end", Number(0.0), Number(10.0)),
            ("grouped-row-padding-block", Text("unset"), Number(10.0)),
            ("grouped-card-radius", Number(26.0), Number(10.0)),
            ("grouped-card-inset", Number(16.0), Number(20.0)),
            ("grouped-section-max-width", Text("unset"), Number(744.0)),
            ("grouped-section-top", Number(35.0), Number(10.0)),
            ("grouped-section-top-first", Number(35.33), Number(20.0)),
            ("grouped-header-weight", Number(600.0), Number(700.0)),
            (
                "grouped-footer-font",
                Text("-exact-footnote"),
                Text("-exact-subheadline"),
            ),
            (
                "grouped-card-fill",
                Text("light-dark(#ffffff, #1c1c1e)"),
                Text("-exact-platform-color(macos exactGroupedCardColor, light-dark(#f9f9f9, #272727))"),
            ),
            (
                "grouped-destructive-color",
                Text("-exact-system-red"),
                Text("-exact-label"),
            ),
        ] {
            let m = metric(name);
            assert_eq!(value(m, Column::Ios), ios, "{name} on iOS");
            assert_eq!(value(m, Column::Web), ios, "{name} on the web");
            assert_eq!(value(m, Column::Mac), mac, "{name} on the Mac");
        }
        let MetricValue::Text(card) = value(metric("grouped-card-fill"), Column::Mac) else {
            panic!("the Mac card is a surface colour")
        };
        let card = crate::ColorValue::parse_light_dark(card).unwrap();
        assert_eq!(card.resolve(false), crate::style::Color(0xf9f9_f9ff));
        assert_eq!(card.resolve(true), crate::style::Color(0x2727_27ff));
        assert!(matches!(card, crate::ColorValue::Platform(_)));
        // The first web look keeps iOS's metrics except title-heading
        // emphasis, which native text styles supply themselves.
        for m in METRICS {
            let emphasis = match m.name {
                "heading-title-weight" => Some(700.0),
                "heading-small-title-weight" => Some(600.0),
                _ => None,
            };
            if let Some(weight) = emphasis {
                assert_eq!(
                    [m.ios, m.macos, m.material],
                    [Text("unset"); 3],
                    "{}",
                    m.name
                );
                assert_eq!(
                    [m.web, m.neutral, m.terminal],
                    [Number(weight); 3],
                    "{}",
                    m.name
                );
            } else {
                assert_eq!(m.web, m.ios, "{}", m.name);
            }
        }
        // The neutral look's grouped list is a web page's (LLP 1115.000 D4
        // part B, D4.16): edged cards with a surface's corners on the page's
        // own ground, headed in the label's ink, a readable width at most,
        // spaced as a web form's sections are.
        for m in METRICS.iter().filter(|m| m.kind == MetricKind::Style) {
            let neutral = match m.name {
                "grouped-ground"
                | "grouped-ground-plain"
                | "grouped-page-ground"
                | "grouped-card-fill" => Text("-exact-background"),
                "grouped-card-radius" => Number(12.0),
                "grouped-card-edge-width" => Number(1.0),
                "grouped-card-edge-style" => Text("solid"),
                "grouped-header-color" => Text("-exact-label"),
                "grouped-label-inset" => Number(16.0),
                "grouped-section-width" => Text("100%"),
                "grouped-section-max-width" => Number(720.0),
                "grouped-section-margin-inline" => Text("auto"),
                "grouped-section-top" => Number(24.0),
                "grouped-section-top-first" | "grouped-section-bottom" => Number(16.0),
                "header-ground" => Text("-exact-background"),
                "header-color" => Text("-exact-label"),
                "header-edge-width" => Number(1.0),
                "header-edge-style" => Text("solid"),
                "header-edge-color" => Text("-exact-separator"),
                "header-min-height" => Number(32.0),
                "header-padding-block" => Number(6.0),
                "header-padding-inline" => Number(16.0),
                "header-position" => Text("sticky"),
                "header-top" => Number(0.0),
                _ => m.web,
            };
            assert_eq!(m.neutral, neutral, "{}", m.name);
            if m.name.starts_with("header-") {
                assert_eq!([m.web, m.ios, m.macos], [Text("unset"); 3], "{}", m.name);
            }
        }
    }

    /// A row code reads (LLP 1115.000 D17). The neutral look sizes a mark by
    /// its control's font size; every other column holds the sizes the
    /// kernel had before they were rows, so no host that is not neutral
    /// moves. A row of the neutral look alone has no value elsewhere.
    #[test]
    fn a_length_is_read_in_a_column_at_a_font_size() {
        use crate::generated::metric;
        for (index, old, neutral) in [
            (metric::MARK_SIZE, 13.0, 20.0),
            (metric::SWITCH_WIDTH, 38.0, 36.0),
            (metric::SWITCH_HEIGHT, 22.0, 20.0),
            (metric::RANGE_HEIGHT, 16.0, 20.0),
        ] {
            for column in [Column::Web, Column::Ios, Column::Mac] {
                assert_eq!(length_in(index, column, 16.0, 16.0), Some(old));
                assert_eq!(length_in(index, column, 32.0, 16.0), Some(old));
            }
            assert_eq!(length_in(index, Column::Neutral, 16.0, 16.0), Some(neutral));
            assert_eq!(
                length_in(index, Column::Neutral, 32.0, 16.0),
                Some(neutral * 2.0)
            );
        }
        assert_eq!(
            length_in(metric::CONTROL_HEIGHT, Column::Neutral, 16.0, 20.0),
            Some(36.0)
        );
        assert_eq!(
            length_in(metric::TABBAR_HEIGHT, Column::Neutral, 12.0, 20.0),
            Some(70.0),
            "a rem follows the root"
        );
        assert_eq!(
            length_in(metric::CONTROL_HEIGHT, Column::Web, 16.0, 16.0),
            None
        );
        // This process shows the web's first look, where the neutral look's
        // own rows have no value and the kernel's sizes are the old ones.
        assert_eq!(column(), Column::Web);
        assert_eq!(length(metric::MARK_SIZE, 16.0, 16.0), Some(13.0));
        assert_eq!(number(metric::CONTROL_LINE_ALPHA), None);
        assert_eq!(
            METRICS[metric::CONTROL_LINE_ALPHA].neutral,
            MetricValue::Number(0.45)
        );
        // No sheet names a row code reads.
        assert!(named("-exact-mark-size").is_none());
        assert!(named("-exact-control-height").is_none());
    }

    /// The rows the grouped sheet writes a `style` metric on, by its name, as
    /// the row test found them before the length marker: the oracle the
    /// flag is held to ([`the_length_marker_is_the_names_length_rows`]).
    fn written_on(name: &str) -> &'static [StyleId] {
        use StyleId::*;
        match name {
            n if n.ends_with("-fill") || n.contains("-ground") => &[BackgroundColor],
            "grouped-separator" => &[BorderColorBottom, BorderColorTop],
            "header-edge-width" => &[BorderWidthBottom],
            "header-edge-style" => &[BorderStyleBottom],
            "header-edge-color" => &[BorderColorBottom],
            "header-position" => &[PositionType],
            "header-top" => &[Top],
            n if n.ends_with("-color") => &[TextColor],
            n if n.ends_with("-tint") => &[TintColor],
            "grouped-section-width" => &[Width],
            "grouped-section-max-width" => &[MaxWidth],
            "grouped-footer-font" => &[FontSize],
            n if n.ends_with("-weight") => &[FontWeight],
            n if n.ends_with("-radius") => &[BorderRadiusTopLeft],
            "grouped-edge-width" | "grouped-card-edge-width" => &[BorderWidthTop],
            "grouped-card-edge-style" => &[BorderStyleTop],
            n if n.ends_with("-gap") => &[RowGap, ColumnGap],
            n if n.ends_with("-min-height") => &[MinHeight],
            n if n.ends_with("-height") => &[Height],
            n if n.ends_with("-width") || n.ends_with("-size") && !n.contains("switch") => &[Width],
            "grouped-switch-size" => &[ControlSize],
            "grouped-field-align" | "grouped-title-button-align" => &[TextAlign],
            "grouped-button-appearance" => &[Appearance],
            "grouped-button-box-sizing" => &[BoxSizing],
            "grouped-button-title-grow" => &[FlexGrow],
            "grouped-button-align" => &[AlignSelf],
            "grouped-value-wrap" => &[FlexWrap],
            n if n.ends_with("-shape") => &[CornerShape],
            n if n.contains("padding") => &[PaddingTop, PaddingLeft],
            _ => &[MarginTop, MarginLeft],
        }
    }

    /// The length properties among [`written_on`]'s.
    const LENGTH_ROWS: [StyleId; 14] = {
        use StyleId::*;
        [
            Top,
            Width,
            MaxWidth,
            MinHeight,
            Height,
            RowGap,
            ColumnGap,
            BorderRadiusTopLeft,
            BorderWidthTop,
            BorderWidthBottom,
            PaddingTop,
            PaddingLeft,
            MarginTop,
            MarginLeft,
        ]
    };

    /// the length marker (LLP 1121 stage 11 B): the `style` rows the schema
    /// marks as lengths (`style length`, [`Metric::length`]) are exactly
    /// those the names said are written on a length property, so the marker
    /// moves nothing the kernel reads.
    #[test]
    fn the_length_marker_is_the_names_length_rows() {
        let mut marked = 0;
        for m in METRICS.iter().filter(|m| m.kind == MetricKind::Style) {
            let by_name = written_on(m.name).iter().all(|r| LENGTH_ROWS.contains(r));
            assert_eq!(m.length, by_name, "{}", m.name);
            marked += usize::from(m.length);
        }
        assert_eq!(marked, 58);
        // A `length` row is a length too; a `number` row is not.
        assert!(METRICS
            .iter()
            .all(|m| m.length == (m.kind == MetricKind::Length) || m.kind == MetricKind::Style));
    }

    /// Every value of every column is one its kind of row takes: a metric
    /// that a row refused would leave a hole in one platform's sheet only.
    /// Whether a row is a length is the schema's marker; which length (or
    /// other) property it is written on, its name's.
    #[test]
    fn every_value_is_one_a_row_takes() {
        for m in METRICS.iter().filter(|m| m.kind == MetricKind::Style) {
            let rows = written_on(m.name);
            assert_eq!(
                rows.iter().all(|r| LENGTH_ROWS.contains(r)),
                m.length,
                "{}: the marker and its row",
                m.name
            );
            for (column, cell) in [
                ("iOS", m.ios),
                ("the Mac", m.macos),
                ("the web", m.web),
                ("the neutral look", m.neutral),
            ] {
                for &row in rows {
                    let Some(written) = as_written(row, cell) else {
                        continue;
                    };
                    let mut style = StyleProps::default();
                    assert!(
                        style.set_dynamic(row, &written).is_ok(),
                        "{} on {column}: {row:?} refuses {cell:?}",
                        m.name
                    );
                    assert!(style.mask.has(row), "{} on {column}", m.name);
                }
            }
        }
    }

    /// The web's column is the default, and `set_dynamic` reads a name as
    /// its value there: the kernel's other tests run beside this one, so the
    /// switch is thrown in a binary of its own (`tests/metrics.rs`).
    #[test]
    fn a_row_given_a_metric_holds_its_value() {
        assert_eq!(column(), Column::Web);
        let name = |n: &str| StyleValue::Text(format!("-exact-{n}").into());
        let mut style = StyleProps::default();
        style
            .set_dynamic(StyleId::MinHeight, &name("grouped-row-min-height"))
            .unwrap();
        assert_eq!(style.min_height, crate::Dimension::Points(52.0));
        assert!(style.relative.is_empty(), "a value, not a unit");
        style
            .set_dynamic(StyleId::FontSize, &name("grouped-footer-font"))
            .unwrap();
        assert_eq!(
            style.relative.get(StyleId::FontSize),
            crate::style::relative::parse("-exact-footnote"),
            "a text style, which still follows the root font size"
        );
        // No row in this column: nothing is set, and it reads as `unset`.
        style
            .set_dynamic(StyleId::MaxWidth, &name("grouped-section-max-width"))
            .unwrap();
        assert!(!style.mask.has(StyleId::MaxWidth));
        assert!(name("grouped-section-max-width").unsets(StyleId::MaxWidth));
        assert!(!name("grouped-row-min-height").unsets(StyleId::MinHeight));
        assert_eq!(text("-exact-grouped-row-min-height"), None);
        assert_eq!(text("-exact-grouped-separator"), Some("-exact-separator"));
    }
}
