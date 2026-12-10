//! LLP 1064, LLP 1077 D4: `box-shadow` sets its one row; `text-transform` is
//! applied where the kernel produces runs, so what is measured is what a
//! host paints.

use crate::exact_runner::{DataError, DataSource, Event, Runner};
use crate::exact_runner::Kernel;
use exact_kernel_style::{Color, ColorValue, StyleProps, Vec2};
use exact_plan::Value;

#[derive(Default)]
struct NoData;

impl DataSource for NoData {
    fn query(&mut self, source: &str, _: &[Value]) -> Result<Value, DataError> {
        Err(DataError::UnknownSource(source.into()))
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

fn id(r: &Runner<NoData>, test_id: &str) -> u32 {
    let k = r.kernel();
    k.node_by_key(k.find_by_test_id(test_id)[0]).unwrap().id
}

/// The first shadow as (colour, offset, blur, count of shadows).
fn shadow(s: &StyleProps) -> (ColorValue, Vec2, f32, f32) {
    let list = s.box_shadow.shadows();
    match list.first() {
        Some(f) => (f.color, f.offset, f.blur, list.len() as f32),
        None => (
            ColorValue::Fixed(Color::TRANSPARENT),
            Vec2 { x: 0.0, y: 0.0 },
            0.0,
            0.0,
        ),
    }
}

fn fixed(hex: &str) -> ColorValue {
    ColorValue::Fixed(Color::parse(hex).unwrap())
}

#[test]
fn box_shadow_sets_its_row_from_a_literal_a_style_a_choice_and_a_template() {
    let mut r = boot(concat!(
        "style Raised\n  box-shadow=\"0 2px 12px rgba(0, 0, 0, 0.2)\"\n",
        "style Flat\n  box-shadow=\"none\"\n",
        "component App\n  state lift = 3\n  state pressed = false\n",
        "  action press\n    pressed = not pressed\n",
        "  view\n    column\n",
        "      view box-shadow=\"#11223380 1px -2px\" testId=\"literal\"\n",
        "      view class=Raised testId=\"styled\"\n",
        "      button class=(pressed ? Flat : Raised) press=press testId=\"chosen\"\n        text \"x\"\n",
        "      view box-shadow=`0 ${lift}px 6px light-dark(#000000, #ffffff)` testId=\"template\"\n",
    ));
    let style = |r: &Runner<NoData>, t: &str| r.kernel().node(id(r, t)).unwrap().style.clone();
    let v = |x, y| Vec2 { x, y };
    assert_eq!(
        shadow(&style(&r, "literal")),
        (fixed("#11223380"), v(1.0, -2.0), 0.0, 1.0)
    );
    let raised = (fixed("rgba(0,0,0,0.2)"), v(0.0, 2.0), 12.0, 1.0);
    assert_eq!(shadow(&style(&r, "styled")), raised);
    assert_eq!(shadow(&style(&r, "chosen")), raised);
    let (color, offset, blur, opacity) = shadow(&style(&r, "template"));
    assert!(matches!(color, ColorValue::LightDark(..)), "{color:?}");
    assert_eq!((offset, blur, opacity), (v(0.0, 3.0), 6.0, 1.0));
    r.dispatch(id(&r, "chosen"), Event::Press).unwrap();
    let flat = shadow(&style(&r, "chosen"));
    assert_eq!(flat.3, 0.0, "`none` is no shadow: {flat:?}");
}

#[test]
fn box_shadow_refusals_name_what_exact3_does_not_draw() {
    // LLP 1077 D4: lists, `inset` and spread are drawn now.
    let r = boot("component App\n  view\n    view box-shadow=\"0 1px 2px #000, inset 0 2px 4px 3px #fff\" testId=\"a\"\n");
    let list = r
        .kernel()
        .node(id(&r, "a"))
        .unwrap()
        .style
        .box_shadow
        .clone();
    assert_eq!(
        (list.0.len(), list.0[1].inset, list.0[1].spread),
        (2, true, 3.0)
    );
    for (value, says) in [
        ("\"inset inset 0 1px 2px #000\"", "once"),
        ("\"0 1px 2px\"", "currentcolor"),
        ("\"0 1 2 #000\"", "length in px"),
        ("\"0 1px -2px #000\"", "negative"),
        ("4", "takes a string"),
    ] {
        for style in [false, true] {
            let source = if style {
                format!("style S\n  box-shadow={value}\ncomponent App\n  view\n    view class=S\n")
            } else {
                format!("component App\n  view\n    view box-shadow={value}\n")
            };
            let e = contract::compile(&source).unwrap_err();
            assert!(e.message.contains(says), "{value}: {e}");
            assert!(e.message.contains("box-shadow"), "{value}: {e}");
        }
    }
}

#[test]
fn text_transform_is_refused_on_a_field_and_lists_its_values() {
    for tag in ["input", "textarea"] {
        for style in [false, true] {
            let source = if style {
                format!("style S\n  text-transform=\"uppercase\"\ncomponent App\n  view\n    {tag} class=S\n")
            } else {
                format!("component App\n  view\n    {tag} text-transform=\"uppercase\"\n")
            };
            let e = contract::compile(&source).unwrap_err();
            assert_eq!(e.id, "lower-attr-tag", "{e}");
            assert!(e.message.contains("shows what was typed"), "{e}");
        }
    }
    let e = contract::compile("component App\n  view\n    text \"a\" text-transform=\"caps\"\n")
        .unwrap_err();
    assert!(
        e.message
            .ends_with("expected one of \"none\", \"uppercase\", \"lowercase\", \"capitalize\""),
        "{e}"
    );
}
