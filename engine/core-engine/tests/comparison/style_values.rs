//! Each admitted style field with the value forms the current engine's parsers take and
//! refuse, as a static value, a computed initial value and a computed edit.
use super::generated::{outcome, Tally};

/// A value form as written in source: a bare number or a quoted string.
#[derive(Clone, Copy)]
enum Form {
    Num(&'static str),
    Str(&'static str),
}

impl Form {
    fn source(self) -> String {
        match self {
            Form::Num(n) => n.to_owned(),
            Form::Str(s) => format!("{s:?}"),
        }
    }
}

use Form::{Num, Str};

/// Every CSS colour name in the colour crate's own table.
fn named_colours() -> Vec<&'static str> {
    let table = include_str!("../../../../color/src/named.rs");
    let names: Vec<_> = table
        .lines()
        .filter_map(|l| l.trim().strip_prefix("(\"")?.split_once('"'))
        .map(|(name, _)| name)
        .collect();
    assert_eq!(names.len(), 148, "the colour table's row shape changed");
    names
}

const COLOURS: &[&str] = &[
    "#fff",
    "#FfF",
    "#ffff",
    "#1234",
    "#123456",
    "#12345678",
    "#AbCdEf",
    "RED",
    "transparent",
    "currentcolor",
    "rgb(1, 2, 3)",
    "rgb(1 2 3 / 50%)",
    "rgba(10,20,30,0.5)",
    "hsl(120 50% 50%)",
    "hwb(120 10% 10%)",
    "oklch(0.5 0.1 120)",
    "color(display-p3 1 0 0)",
    "#12",
    "#12345",
    "#gggggg",
    "notacolour",
    "",
    " #123456",
];

const SIZES: &[Form] = &[
    Num("0"),
    Num("12"),
    Num("13.1"),
    Num("13.125"),
    Num("1000"),
    Str("12"),
    Str("12px"),
    Str("13.1px"),
    Str("0.8125em"),
    Str("1.5em"),
    Str("-1em"),
    Str("120%"),
    Str("1rem"),
    Str("12pt"),
    Str("large"),
    Str("smaller"),
    Str("-exact-body"),
    Str("-exact-headline"),
    Str("-apple-system-title1"),
    Str("-exact-nothing"),
    Str("-1px"),
    Str("abc"),
    Str(""),
];

const WEIGHTS: &[Form] = &[
    Num("100"),
    Num("400"),
    Num("550"),
    Num("650.5"),
    Num("1000"),
    Num("0"),
    Num("1001"),
    Str("bold"),
    Str("normal"),
    Str("bolder"),
    Str("lighter"),
    Str("550"),
    Str("BOLD"),
    Str("x"),
    Str(""),
];

const ALIGNS: &[Form] = &[
    Str("left"),
    Str("center"),
    Str("right"),
    Str("justify"),
    Str("start"),
    Str("end"),
    Str("CENTER"),
    Str("match-parent"),
    Str("middle"),
    Str(""),
];

const DIRECTIONS: &[Form] = &[Str("ltr"), Str("rtl"), Str("RTL"), Str("auto"), Str("")];

/// A property the census admits computed, a valid value of each type to edit from, and
/// its forms.
fn computed() -> Vec<(&'static str, [Form; 2], Vec<Form>)> {
    let mut colours: Vec<Form> = COLOURS.iter().map(|&c| Str(c)).collect();
    colours.extend(named_colours().into_iter().map(Str));
    vec![
        ("color", [Str("#123456"), Str("#123456")], colours),
        ("font-size", [Num("12"), Str("12px")], SIZES.to_vec()),
        ("font-weight", [Num("500"), Str("bold")], WEIGHTS.to_vec()),
        ("text-align", [Str("left"), Str("left")], ALIGNS.to_vec()),
        ("direction", [Str("ltr"), Str("ltr")], DIRECTIONS.to_vec()),
    ]
}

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
            for (attribute, bases, forms) in computed() {
                for form in forms {
                    let base = bases[usize::from(matches!(form, Str(_)))];
                    let name = format!("{attribute}\tstatic\t{}", form.source());
                    let source = static_source(attribute, form);
                    computed_tally.note(&name, outcome(&source, 0));
                    for (mode, initial, edit) in [("initial", form, base), ("edit", base, form)] {
                        let name = format!("{attribute}\t{mode}\t{}", form.source());
                        let source = computed_source(attribute, initial, edit);
                        if contract::compile(&source).is_ok() {
                            computed_cases += 1;
                        }
                        computed_tally.note(&name, outcome(&source, 2));
                    }
                }
            }
            let mut failures = statics_tally.check("style-statics", 40);
            failures.extend(computed_tally.check("style-values", 15));
            // A computed style value is refused at admission: the core has neither the
            // current engine's parsers nor its clearing of an invalid value.
            let computed_refusals = computed_tally.refused.get("style-binding.computed");
            if computed_refusals != Some(&computed_cases) {
                failures.push(format!(
                    "{computed_cases} computed cases, {computed_refusals:?} refused as computed"
                ));
            }
            assert!(failures.is_empty(), "{}", failures.join("\n"));
        })
        .unwrap()
        .join()
        .unwrap();
}
