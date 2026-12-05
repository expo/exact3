//! LLP 1061: `:active`'s `scale` lowers to a style row the hosts own; the user's motion
//! and transparency preferences are `exactViewport()` fields, re-answered in
//! one commit, so an app collapses its own motion.

use exact_kernel::{Kernel, StyleId};
use exact_plan::Value;
use exact_runner::{DataError, DataSource, Preferences, Runner};

struct NoData;

impl DataSource for NoData {
    fn query(&mut self, source: &str, _: &[Value]) -> Result<Value, DataError> {
        panic!("host fact reached data: {source}")
    }
}

fn boot(src: &str) -> Runner<NoData> {
    let plan = contract::bake(contract::compile(src).unwrap(), NoData).unwrap();
    Runner::boot(
        plan,
        NoData,
        Kernel::with_monospace(),
        Default::default(),
        "/",
    )
    .unwrap()
}

fn style<'a>(r: &'a Runner<NoData>, test_id: &str) -> &'a exact_kernel::StyleProps {
    let k = r.kernel();
    k.node_by_key(k.find_by_test_id(test_id)[0]).unwrap().style
}

fn feel() -> Runner<NoData> {
    boot(include_str!("../../../corpus/motion-feel.contract"))
}

#[test]
fn press_scale_is_a_row_set_only_where_authored() {
    let r = feel();
    let record = style(&r, "record");
    assert!(record.mask.has(StyleId::PressScale));
    assert_eq!(record.press_scale, 0.97);
    assert_eq!(style(&r, "card").press_scale, 0.994);
    // A bare node has no feedback: the row is unset, and its default is none.
    let root = style(&r, "root");
    assert!(!root.mask.has(StyleId::PressScale));
    assert_eq!(root.press_scale, 1.0);
}

/// `:active`'s `scale` is CSS's: the scale the node takes while pressed. The
/// hosts multiply the node's own `scale` by the press row, so over `scale=2`
/// the row is 0.25: 0.5 held, and 2 again once released (a factor of 1). A
/// class's base is the node's as well.
#[test]
fn an_active_scale_is_the_pressed_scale_over_the_nodes_own() {
    let r = boot(concat!(
        "style Big\n  scale=2\n\n",
        "component App\n  view\n    column\n",
        "      button testId=\"own\" scale=2\n        :active\n          scale=0.5\n        text \"own\"\n",
        "      button testId=\"class\" class=Big\n        :active\n          scale=0.5\n        text \"class\"\n",
        "      button testId=\"one\" scale=1\n        :active\n          scale=0.5\n        text \"one\"\n",
        "      button testId=\"bare\"\n        :active\n          scale=0.5\n        text \"bare\"\n",
    ));
    for id in ["own", "class", "one", "bare"] {
        let s = style(&r, id);
        let base = if matches!(id, "own" | "class") {
            2.0
        } else {
            1.0
        };
        assert_eq!(s.scale, base, "{id}: the node's own scale");
        assert_eq!(s.scale * s.press_scale, 0.5, "{id}: held");
        assert_eq!(s.scale * 1.0, base, "{id}: released, a factor of 1");
    }
    // A base the quotient cannot be computed from names the fix.
    for view in [
        "button scale=0\n      :active\n        scale=0.5\n      text \"b\"",
        "button scale=(on ? 2 : 1)\n      :active\n        scale=0.5\n      text \"b\"",
        "button scale=2\n      :active\n        scale=(on ? 0.5 : 1)\n      text \"b\"",
    ] {
        let src = format!("component App\n  state on = true\n  view\n    {view}\n");
        let e = contract::compile(&src).unwrap_err();
        assert!(
            e.message.contains("computes from two numbers"),
            "{view}: {e}"
        );
    }
}

#[test]
fn a_press_scale_from_an_expression_follows_its_state() {
    let mut r = boot(concat!(
        "component App\n  state firm = false\n",
        "  action soften\n    firm = not firm\n",
        "  view\n    button press=soften testId=\"b\"\n      :active\n        scale=(firm ? 1 : 0.97)\n      text \"b\"\n",
    ));
    assert_eq!(style(&r, "b").press_scale, 0.97);
    let k = r.kernel();
    let id = k.node_by_key(k.find_by_test_id("b")[0]).unwrap().id;
    r.dispatch(id, exact_runner::Event::Press).unwrap();
    assert_eq!(style(&r, "b").press_scale, 1.0);
}

#[test]
fn reduced_motion_is_read_by_the_app_and_reanswered_in_one_commit() {
    let mut r = feel();
    let still = |r: &Runner<NoData>| style(r, "root").animation.0.is_empty();
    assert!(!still(&r), "no preference: the entry rises");
    assert!(style(&r, "record").mask.has(StyleId::Transition));
    let receipt = r
        .set_preferences(Preferences {
            reduced_motion: true,
            reduced_transparency: false,
            ..Default::default()
        })
        .unwrap()
        .expect("a reader re-answers");
    assert_eq!(receipt.epoch, 2);
    assert!(still(&r), "reduced: the app chose `none`");
    assert!(style(&r, "record").transition.0.is_empty());
    // A size change keeps the preference; the same preference is no commit.
    r.set_viewport(1024.0, 768.0).unwrap();
    assert!(r.viewport().preferences.reduced_motion);
    assert!(r
        .set_preferences(Preferences {
            reduced_motion: true,
            reduced_transparency: false,
            ..Default::default()
        })
        .unwrap()
        .is_none());
    r.set_preferences(Preferences {
        reduced_motion: true,
        reduced_transparency: true,
        ..Default::default()
    })
    .unwrap()
    .unwrap();
    assert_eq!(style(&r, "card").opacity, 1.0);
}

#[test]
fn a_preference_is_a_bool_and_the_boot_fact_is_the_first_answer() {
    let src = "shape M\n  prefersReducedMotion: bool\ncomponent A\n  resource m = exactViewport() as shape M\n  view\n    text (m.prefersReducedMotion ? \"still\" : \"moving\") testId=\"t\"\n";
    let plan = contract::bake(contract::compile(src).unwrap(), NoData).unwrap();
    let mut viewport = exact_runner::Viewport::sized(390.0, 844.0);
    viewport.preferences = Preferences::from_bits(1);
    let r = Runner::boot(plan, NoData, Kernel::with_monospace(), viewport, "/").unwrap();
    let state: serde_json::Value = serde_json::from_str(&exact_runner::agent::state(&r)).unwrap();
    assert_eq!(state["resources"]["m"]["prefersReducedMotion"], true);
    let wrong = "shape M\n  prefersReducedMotion: number\ncomponent A\n  resource m = exactViewport() as shape M\n  view\n    text `${m.prefersReducedMotion}`\n";
    assert!(contract::bake(contract::compile(wrong).unwrap(), NoData).is_err());
}

/// LLP 1061 D6: `transform-origin` in CSS's grammar, from a literal or an
/// expression; a lone percentage and a value ending in one both arrive.
#[test]
fn transform_origin_is_css_from_a_literal_or_an_expression() {
    use exact_kernel::svg::TransformOrigin;
    use exact_kernel::Dimension::{Percent, Points};
    let mut r = boot(concat!(
        "component App\n  state low = false\n",
        "  action drop\n    low = not low\n",
        "  view\n    column testId=\"root\"\n",
        "      view rotate=3 transform-origin=\"top left\" testId=\"a\"\n",
        "      view scale=0.9 transform-origin=\"25%\" testId=\"b\"\n",
        "      button press=drop transform-origin=(low ? \"0 100%\" : \"right 4px\") testId=\"c\"\n        text \"c\"\n",
    ));
    let origin = |r: &Runner<NoData>, id: &str| style(r, id).transform_origin.clone();
    assert_eq!(origin(&r, "root"), TransformOrigin::default());
    assert!(!style(&r, "root").mask.has(StyleId::TransformOrigin));
    assert_eq!(
        origin(&r, "a"),
        TransformOrigin {
            x: Percent(0.0),
            y: Percent(0.0)
        }
    );
    assert_eq!(
        origin(&r, "b"),
        TransformOrigin {
            x: Percent(25.0),
            y: Percent(50.0)
        }
    );
    assert_eq!(
        origin(&r, "c"),
        TransformOrigin {
            x: Percent(100.0),
            y: Points(4.0)
        }
    );
    let k = r.kernel();
    let id = k.node_by_key(k.find_by_test_id("c")[0]).unwrap().id;
    r.dispatch(id, exact_runner::Event::Press).unwrap();
    assert_eq!(
        origin(&r, "c"),
        TransformOrigin {
            x: Points(0.0),
            y: Percent(100.0)
        }
    );
}

/// LLP 1061 D7: the pressed paint is three host-owned rows, set only where
/// written, from a literal or an expression; its colours take what any
/// colour row takes. Paint only: an opacity outside 0 to 1 and any other
/// `-exact-press-` name are refused.
#[test]
fn the_pressed_paint_is_three_rows_set_only_where_authored() {
    let mut r = boot(concat!(
        "component App\n  state firm = false\n",
        "  action soften\n    firm = not firm\n",
        "  view\n    column testId=\"root\"\n",
        "      button press=soften -exact-press-opacity=(firm ? 1 : 0.5) testId=\"dim\"\n        text \"a\"\n",
        "      view press=soften testId=\"wash\" role=\"button\"\n        :active\n          background-color=\"light-dark(#e5e5ea, #3a3a3c)\"\n          color=\"-exact-secondary-label\"\n        text \"b\"\n",
    ));
    let dim = style(&r, "dim");
    assert!(dim.mask.has(StyleId::PressOpacity));
    assert_eq!(dim.press_opacity, 0.5);
    assert!(!dim.mask.has(StyleId::PressBackgroundColor));
    let wash = style(&r, "wash");
    assert!(wash.mask.has(StyleId::PressBackgroundColor) && wash.mask.has(StyleId::PressColor));
    assert!(!wash.mask.has(StyleId::PressOpacity));
    assert_eq!(wash.press_opacity, 1.0);
    let root = style(&r, "root");
    for row in [
        StyleId::PressOpacity,
        StyleId::PressBackgroundColor,
        StyleId::PressColor,
    ] {
        assert!(!root.mask.has(row), "{row:?} on a bare node");
    }
    let k = r.kernel();
    let id = k.node_by_key(k.find_by_test_id("dim")[0]).unwrap().id;
    r.dispatch(id, exact_runner::Event::Press).unwrap();
    assert_eq!(style(&r, "dim").press_opacity, 1.0);

    let refused = |attr: &str| {
        let src = format!(
            "component A\n  state on = false\n  action go\n    on = not on\n  view\n    view press=go role=\"button\" {attr}\n      text \"a\"\n"
        );
        format!("{}", contract::compile(&src).expect_err(attr))
    };
    for (attr, id) in [
        ("-exact-press-opacity=1.5", "lower-attr-value"),
        ("-exact-press-opacity=-0.1", "lower-attr-value"),
        ("-exact-press-padding=4", "lower-unknown-attr"),
        (
            "\n      :active\n        background-color=\"currentcolor\"",
            "lower-attr-value",
        ),
    ] {
        let message = refused(attr);
        assert!(message.contains(id), "{attr}: {message}");
    }
    assert!(refused("-exact-press-padding=4").contains("paint only"));
    assert!(refused("activeOpacity=0.2").contains("-exact-press-opacity"));
}
