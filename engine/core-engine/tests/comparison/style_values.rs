//! Each admitted style field with the value forms the current engine's parsers take and
//! refuse, as a static value, a computed initial value and a computed edit.
use super::generated::{outcome, Tally};

#[path = "../../../core-plan/tests/fixtures/style_forms.rs"]
mod style_forms;
use style_forms::Form::{self, Num, Str};
use style_forms::*;

const LENGTHS: &[Form] = &[
    Num("0"),
    Num("10"),
    Num("10.5"),
    Num("10.01"),
    Str("10px"),
    Str("10.5px"),
    Str("10.01px"),
    Str("50%"),
    Str("33.333%"),
    Str("auto"),
    Str("10em"),
    Str("10vw"),
    Str("calc(10px + 5px)"),
    Str("min-content"),
    Str("-5px"),
    Str("abc"),
];

/// A property the census admits only static, inside a 200-point column, and its forms.
fn statics() -> Vec<(&'static str, Vec<Form>)> {
    let keywords = |forms: &[&'static str]| forms.iter().map(|&f| Str(f)).collect();
    vec![
        ("width", LENGTHS.to_vec()),
        ("height", LENGTHS.to_vec()),
        ("padding", LENGTHS.to_vec()),
        ("padding-left", LENGTHS.to_vec()),
        ("border-width", LENGTHS.to_vec()),
        ("gap", LENGTHS.to_vec()),
        (
            "flex-shrink",
            vec![
                Num("0"),
                Num("1"),
                Num("2"),
                Num("0.5"),
                Num("0.0000001"),
                Num("10000000"),
                Str("abc"),
            ],
        ),
        (
            "box-sizing",
            keywords(&["content-box", "border-box", "padding-box", "x"]),
        ),
        (
            "position",
            keywords(&["static", "relative", "absolute", "sticky", "x"]),
        ),
        (
            "display",
            keywords(&["block", "flex", "none", "inline", "grid", "contents", "x"]),
        ),
        (
            "flex-direction",
            keywords(&["row", "column", "row-reverse", "x"]),
        ),
        (
            "align-items",
            keywords(&[
                "start",
                "flex-start",
                "end",
                "flex-end",
                "center",
                "stretch",
                "baseline",
                "x",
            ]),
        ),
        ("appearance", keywords(&["auto", "none", "x"])),
    ]
}

fn static_source(attribute: &str, form: Form) -> String {
    let mut extra = String::new();
    for fixed in ["width=100", "padding=4"] {
        if !fixed.starts_with(attribute.split('-').next().unwrap()) {
            extra = extra + " " + fixed;
        }
    }
    if attribute.starts_with("border") {
        extra += " border-style=\"solid\"";
    }
    format!(
        "component App\n  view\n    view width=200\n      view {attribute}={}{extra}\n        text \"label\" testId=\"label\"\n      text \"after\"\n",
        form.source()
    )
}

fn computed_source(attribute: &str, initial: Form, edit: Form) -> String {
    format!(
        "component App\n  state v = {}\n  action go(value: string)\n    v = {}\n  view\n    view {attribute}=v\n      text \"label\" input=go testId=\"label\"\n      text \"after\"\n",
        initial.source(),
        edit.source()
    )
}

#[test]
fn generated_style_values_publish_the_same_scene_in_both_engines() {
    std::thread::Builder::new()
        .stack_size(16 << 20)
        .spawn(|| {
            let mut statics_tally = Tally::default();
            for (attribute, forms) in statics() {
                for form in forms {
                    let name = format!("{attribute}\tstatic\t{}", form.source());
                    statics_tally.note(&name, outcome(&static_source(attribute, form), 0));
                }
            }
            let mut computed_tally = Tally::default();
            let mut computed_cases = 0;
            let mut reached = 0;
            for (attribute, bases, forms) in computed() {
                for form in forms {
                    let base = bases[usize::from(matches!(form, Str(_)))];
                    let name = format!("{attribute}\tstatic\t{}", form.source());
                    let source = static_source(attribute, form);
                    computed_tally.note(&name, outcome(&source, 0));
                    for (mode, initial, edit) in [("initial", form, base), ("edit", base, form)] {
                        let name = format!("{attribute}\t{mode}\t{}", form.source());
                        let source = computed_source(attribute, initial, edit);
                        let run = outcome(&source, 2);
                        if matches!(&run, super::generated::Outcome::Ran(_)) {
                            reached += 1;
                        }
                        if !matches!(&run, super::generated::Outcome::Uncompiled) {
                            computed_cases += 1;
                        }
                        computed_tally.note(&name, run);
                    }
                }
            }
            let mut failures = statics_tally.check("style-statics", 40);
            failures.extend(computed_tally.check("style-values", 15));
            assert_eq!(computed_cases, 432);
            if reached < 418 {
                failures.push(format!(
                    "only {reached} computed cases reached both engines"
                ));
            }
            assert!(failures.is_empty(), "{}", failures.join("\n"));
        })
        .unwrap()
        .join()
        .unwrap();
}

#[test]
fn selected_style_alternatives_set_clear_and_refuse_a_foreign_value() {
    let source = include_str!("../../../core-link/tests/fixtures/colour.contract");
    let p = contract::compile(source).unwrap();
    let links = include!(concat!(env!("OUT_DIR"), "/colour.links.rs"));
    let mut session = exact_core_plan::boot_selected(
        &p,
        1,
        Default::default(),
        "/",
        0.,
        links.in_column(exact_core_plan::StyleColumn::Web),
    )
    .unwrap();
    assert_eq!(
        (links.styles.unwrap().parse)(
            &p,
            &p.bindings
                .iter()
                .find(|b| b.kind == exact_plan::BindingKind::Style
                    && b.id == exact_style_api::StyleId::BoxShadow as u16)
                .unwrap(),
            &exact_plan::Value::str("none")
        ),
        Some(exact_core_plan::Declaration::EmptyShadow)
    );
    let initial = session.reader().node_at(0).unwrap().layout.unwrap();
    assert_eq!(initial.color, 0xff0000ff);
    session.action(exact_plan::ActionsId(0), &[]).unwrap();
    assert!(session
        .journal()
        .iter()
        .any(|n| n.contains("invalid text-color")));
    assert_ne!(
        session.reader().node_at(0).unwrap().layout.unwrap().color,
        initial.color
    );
    let other = contract::compile(&source.replace("\"red\"", "\"blue\"")).unwrap();
    assert!(links
        .admit(&other)
        .unwrap()
        .missing
        .contains_key("style.value-unlinked"));
}
