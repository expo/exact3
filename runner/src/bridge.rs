//! Re-exported from [`exact_plan_kernel_helpers::bridge`].
pub use exact_plan_kernel_helpers::bridge::*;

#[cfg(test)]
mod tests {
    use super::*;

    /// Stage 14 C2: a computed `symbol:` source naming an icon is written
    /// from its row through `exact_kernel::Icon`, so an even-odd icon's
    /// source keeps its `evenodd:` marker and a nonzero one is as before.
    #[test]
    fn a_computed_icon_source_keeps_its_fill_rule() {
        let mut b = exact_plan::builder::PlanBuilder::new(0, 0);
        b.icon(
            "icon.ring",
            "",
            "0 0 24 24",
            "evenodd:M0 0h4v4H0Z;M1 1h2v2H1Z",
            "icons/ring.svg",
        );
        b.icon(
            "icon.dot",
            "circle",
            "0 0 24 24",
            "M0 0h1Z",
            "icons/dot.svg",
        );
        b.icon(
            "icon.odd",
            "",
            "0 0 24 24",
            "winding:M0 0h1Z",
            "icons/odd.svg",
        );
        let plan = b.finish().unwrap();
        let source =
            |v: &str| match icon_source(&plan, PropId::ImageSource, PropValue::Str(v.into())) {
                PropValue::Str(s) => s.to_string(),
                other => panic!("{other:?}"),
            };
        assert_eq!(
            source("symbol:icon.ring"),
            "symbol:icon||0 0 24 24|evenodd:M0 0h4v4H0Z;M1 1h2v2H1Z|icons/ring.svg"
        );
        assert_eq!(
            source("symbol:icon.dot"),
            "symbol:icon|circle|0 0 24 24|M0 0h1Z|icons/dot.svg"
        );
        assert_eq!(
            source("symbol:sf/circle"),
            "symbol:icon|circle|0 0 24 24|M0 0h1Z|icons/dot.svg"
        );
        assert_eq!(
            source("symbol:icon.odd"),
            "symbol:icon.odd",
            "a row no reader reads is left as named"
        );
    }

    #[test]
    fn runtime_css_family_members_keep_quoted_commas_and_order() {
        assert_eq!(
            runtime_family_members("Missing, 'A, B', ui-monospace"),
            [
                RuntimeFamilyMember {
                    name: "Missing".into(),
                    quoted: false
                },
                RuntimeFamilyMember {
                    name: "A, B".into(),
                    quoted: true
                },
                RuntimeFamilyMember {
                    name: "ui-monospace".into(),
                    quoted: false
                },
            ]
        );
        assert!(runtime_family_members("'unfinished, serif").is_empty());
        assert!(runtime_family_members("serif,,monospace").is_empty());
    }

    #[test]
    fn invalid_runtime_lists_do_not_intern() {
        let mut fonts = RuntimeFonts::default();
        for value in [
            "inherit",
            "initial",
            "unset",
            "revert",
            "revert-layer",
            "serif,,monospace",
            "'unfinished",
            // Not CSS identifiers: the browser refuses the declaration.
            "Arial;",
            "1Arial",
            "Arial 2",
            "Arial!",
            "Foo/Bar",
            "-1x",
            "Arial, 1x",
            "Arial, initial",
            "default",
            "serif Foo",
            "Monospace Foo",
        ] {
            assert_eq!(fonts.intern(value, 8), None, "{value}");
        }
        assert!(fonts.names().is_empty());
        assert_eq!(fonts.intern("'inherit', Arial", 8), Some(8));
        for value in [
            "'Arial;'",
            "Helvetica Neue",
            "Helvetica\tNeue",
            "-x",
            "--x",
            "_x",
            "a-b_c9",
            "\\31 x",
            "Foo default",
            "inherit Foo",
            "Foo serif",
            "emoji Foo",
            "ui-monospace Foo",
            "Ünï",
        ] {
            assert!(fonts.intern(value, 8).is_some(), "{value}");
        }
    }

    /// CSS-wide keywords: `initial` is the row's initial value, the
    /// kernel's family 0, not the parent's; `revert` on an author style,
    /// with no user-agent rule for the row, is `unset`, as `inherit` is.
    #[test]
    fn initial_is_the_kernel_family_and_revert_inherits() {
        let family = StyleId::FontFamily as u16;
        for keyword in ["initial", "INITIAL", " initial "] {
            let mut style = StyleProps::default();
            set_style(&mut style, family, &Value::Number(4.0), 8).unwrap();
            set_style(&mut style, family, &Value::str(keyword), 8).unwrap();
            assert!(style.mask.has(StyleId::FontFamily), "{keyword}");
            assert_eq!(style.font_family, 0, "{keyword}");
        }
        for keyword in ["inherit", "unset", "revert", "Revert-Layer"] {
            assert!(unsets(family, &Value::str(keyword)), "{keyword}");
        }
        assert!(!unsets(family, &Value::str("initial")));
    }

    #[test]
    fn a_platform_color_is_admitted_only_as_a_plan_literal() {
        let literal = "-exact-platform-color(ios bridgeTestColor, #010203)";
        let mut plan = exact_plan::Plan::default();
        plan.strings.push(literal);
        let color = StyleId::TextColor as u16;
        let mut style = StyleProps::default();
        assert!(set_plan_style(&mut style, color, &Value::str(literal), &plan).is_ok());
        for built in [
            "-exact-platform-color(ios bridgeTestOtherColor, #010203)",
            "linear-gradient(-exact-platform-color(ios bridgeTestColor, #010203), #fff)",
        ] {
            assert!(
                matches!(
                    set_plan_style(&mut style, color, &Value::str(built), &plan),
                    Err(BridgeError::StyleKind { .. })
                ),
                "{built}"
            );
        }
        assert!(set_plan_style(&mut style, color, &Value::str("#fff"), &plan).is_ok());
    }

    /// LLP 1115.002 D6: a metric's name is the compiler's. A row its author
    /// wrote never reads one, whatever built the value; a row of a sheet
    /// the compiler wrote holds the metric's value in this process's column
    /// (the web's, until a host says its platform).
    #[test]
    fn a_metric_is_read_only_on_a_row_the_compiler_wrote() {
        let plan = exact_plan::Plan::default();
        let row = |written| exact_plan::BindingsRow {
            kind: exact_plan::BindingKind::Style,
            id: StyleId::MinHeight as u16,
            expr: Default::default(),
            written,
        };
        let name = Value::str("-exact-grouped-row-min-height");
        let mut style = StyleProps::default();
        assert!(matches!(
            set_binding_style(&mut style, &row(true), &name, &plan),
            Err(BridgeError::StyleKind { .. })
        ));
        assert!(!style.mask.has(StyleId::MinHeight));
        set_binding_style(&mut style, &row(false), &name, &plan).unwrap();
        assert_eq!(style.min_height, exact_kernel::Dimension::Points(52.0));
        assert!(!style.written.has(StyleId::MinHeight), "the platform's");
    }

    /// LLP 1115.000 D2: where two bindings set one row the node has the
    /// winner's bit, an implied winner's too. A compiled plan has one
    /// binding a row, but validation admits two.
    #[test]
    fn a_later_binding_for_the_same_row_brings_its_own_written_bit() {
        let plan = exact_plan::Plan::default();
        let row = |written| exact_plan::BindingsRow {
            kind: exact_plan::BindingKind::Style,
            id: StyleId::TextColor as u16,
            expr: Default::default(),
            written,
        };
        let mut style = StyleProps::default();
        set_binding_style(&mut style, &row(true), &Value::str("#ff0000"), &plan).unwrap();
        assert!(style.written.has(StyleId::TextColor));
        set_binding_style(&mut style, &row(false), &Value::str("#0000ff"), &plan).unwrap();
        assert!(style.mask.has(StyleId::TextColor), "the row is still set");
        assert!(
            !style.written.has(StyleId::TextColor),
            "the implied winner takes the written bit off"
        );
        set_binding_style(&mut style, &row(true), &Value::str("#00ff00"), &plan).unwrap();
        assert!(style.written.has(StyleId::TextColor));
    }

    #[test]
    fn css_percentages_accept_browser_exponents() {
        let mut style = StyleProps::default();
        set_style(
            &mut style,
            StyleId::GridTemplateColumns as u16,
            &Value::str("1e2%"),
            0,
        )
        .unwrap();
        assert_eq!(style.rare.grid_template_columns.css(), "100%");
    }

    /// A computed `none` is no material: the row cleared, nothing journaled.
    #[test]
    fn a_computed_none_material_clears_the_row() {
        use crate::{DataError, DataSource, Event, Runner};
        struct NoData;
        impl DataSource for NoData {
            fn query(&mut self, source: &str, _: &[Value]) -> Result<Value, DataError> {
                Err(DataError::UnknownSource(source.into()))
            }
        }
        let plan = contract::compile("component App\n  state on = false\n  action flip\n    on = not on\n  view\n    button press=flip testId=\"cap\" backgroundMaterial=(on ? \"none\" : \"glass\")\n      text \"x\"\n").unwrap();
        let mut r = Runner::boot(
            plan,
            NoData,
            exact_kernel::Kernel::with_monospace(),
            Default::default(),
            "/",
        )
        .unwrap();
        let material = |r: &Runner<NoData>| {
            let k = r.kernel();
            let node = k.node_by_key(k.find_by_test_id("cap")[0]).unwrap();
            (
                node.id,
                node.props
                    .str(PropId::BackgroundMaterial)
                    .map(str::to_owned),
            )
        };
        let (id, glass) = material(&r);
        assert_eq!(glass.as_deref(), Some("glass"));
        r.dispatch(id, Event::Press).unwrap();
        assert_eq!(material(&r).1, None);
        assert!(
            !r.journal().any(|l| l.contains("invalid")),
            "{:?}",
            r.journal().collect::<Vec<_>>()
        );
        r.dispatch(id, Event::Press).unwrap();
        assert_eq!(material(&r).1.as_deref(), Some("glass"));
        assert_eq!(
            prop_value(PropId::BackgroundMaterial as u16, &Value::str("none")),
            Err(BridgeError::Unset(PropId::BackgroundMaterial))
        );
    }
}
