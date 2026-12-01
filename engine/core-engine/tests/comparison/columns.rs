//! Columns whose items the host measures or a region repeats: an automatic column with
//! gaps, padding or border, which the current engine sizes as its items' sum, then the
//! gaps' total, then the padding and border, in binary32; and a definite column its
//! items overflow, whose items the solvers shrink as CSS flex does. Each parent
//! stretches the column, so its width is never its content's.
use super::fit::run;
use super::generated::Tally;

/// Parents that stretch the column across, and three that leave its width to its
/// content.
const PARENTS: [&str; 6] = [
    "column",
    "view width=180",
    "column height=500",
    "column width=200 align-items=\"start\"",
    "column width=200 align-items=\"center\"",
    "column width=200 align-items=\"end\"",
];
const COLUMNS: [&str; 11] = [
    "column gap=8",
    "column gap=3",
    "column gap=13",
    "view gap=8",
    "column gap=8 padding=5",
    "column gap=7 padding-top=3 border-width=1",
    "column gap=5 width=150",
    "column height=40 gap=8",
    "column height=400 gap=8",
    "column height=24 padding=4",
    "column height=30 gap=2 border-width=1",
];
/// The column's items: `{i}` is replaced by the case's ordinal so sizes vary.
const ITEMS: [&str; 10] = [
    "text \"one line\" font-size={a}\ntext \"two words here\" font-size={b}\n",
    "input value=v input=go aria-label=\"Title\" testId=\"label\"\nbutton press=noop\n  text \"Save\"\n",
    "for item in (v == \"1\" ? [\"a\", \"bb\", \"ccc\", \"dddd\"] : v == \"2\" ? [\"a\"] : [\"a\", \"bb\", \"ccc\"]) key=item\n  text item font-size={a}\n",
    "text \"head\" font-size={b}\nif v != \"1\"\n  text \"shown when not one\" font-size={a}\nview width=40 height=12\n",
    "column\n  text \"nested\" font-size={a}\n  text \"nested two\" font-size={b}\ntext \"after\" font-size={b}\n",
    "h1 \"Page not found\"\ntext \"There is no page at /x.\"\nbutton press=noop\n  text \"Home\"\n",
    "view width=30 height=10\ntext \"wrapping text that is long enough to wrap twice\" font-size={a}\n",
    "scroll height=30\n  text \"inside a port\" font-size={a}\ntext \"below\" font-size={b}\n",
    "view height=14 flex-shrink=0\ntext \"beside a rigid box\" font-size={a}\n",
    // An item that is itself a wrapping row.
    "row flex-wrap=\"wrap\"\n  view width=120 height=10\n  view width=120 height=10\ntext \"after\" font-size={a}\n",
];

fn source(parent: &str, column: &str, items: &str, i: usize) -> String {
    let (a, b) = (9 + (i * 7) % 12, 10 + (i * 5) % 11);
    let mut s = String::from(
        "component App\n  state v = \"0\"\n  action go(value: string)\n    v = value\n  action noop\n    v = v\n  view\n",
    );
    s += &format!("    {parent}\n      {column}\n");
    for line in items
        .replace("{a}", &a.to_string())
        .replace("{b}", &b.to_string())
        .lines()
    {
        s += &format!("        {line}\n");
    }
    if !items.contains("testId=\"label\"") {
        s += "      text \"edit\" input=go testId=\"label\"\n";
    }
    s
}

/// Texts at widths around their own, rounded down to the 1/64 grid: the width there, one
/// unit under and one over. A line within one layout unit of its offer fits (LLP 1186),
/// so the core keeps a text's line at its rounded width, where the current engine wraps
/// it (the work list's `band` row); further under both wrap and over both keep it. The
/// fixture measurer advances 0.6 of the size a character.
fn band() -> Vec<(String, String)> {
    let mut out = vec![];
    for size in [9, 11, 13, 16, 19] {
        for n in [2, 3, 5] {
            let text = "x".repeat(n);
            let own = (0.6 * f64::from(size) * n as f64 * 64.).floor() as i64;
            let shapes = [
                ("row", 1, "row\n  text \"{t}\" font-size={s}\n"),
                ("column", 1, "text \"{t}\" font-size={s}\n"),
                ("view", 1, "view\n  text \"{t}\" font-size={s}\n"),
                ("two", 2, "row\n  text \"{t}\" font-size={s}\n  text \"{t}\" font-size={s}\n"),
                ("rigid", 2, "row\n  text \"{t}\" font-size={s}\n  text \"{t}\" font-size={s} flex-shrink=0\n"),
                ("beside", 1, "row gap=8\n  view width=10 height=10\n  text \"{t}\" font-size={s}\n"),
            ];
            for (name, times, body) in shapes {
                let extra = if name == "beside" { 18 * 64 } else { 0 };
                for step in [-1, 0, 1] {
                    let width = (own * times + extra + step) as f64 / 64.;
                    let mut src = String::from("component App\n  state v = \"0\"\n  action go(value: string)\n    v = value\n  view\n    column\n");
                    src += &format!("      column width={width}\n");
                    let body = body.replace("{t}", &text).replace("{s}", &size.to_string());
                    for line in body.lines() {
                        src += &format!("        {line}\n");
                    }
                    src += "      text v input=go testId=\"label\"\n";
                    out.push((format!("band\t{name}\t{size}\t{n}\t{step}"), src));
                }
            }
        }
    }
    out
}

pub fn cases() -> Vec<(String, String)> {
    let mut out = band();
    let mut i = 0;
    for parent in PARENTS {
        for column in COLUMNS {
            for (k, items) in ITEMS.iter().enumerate() {
                i += 1;
                out.push((
                    format!("{parent}\t{column}\t{k}"),
                    source(parent, column, items, i),
                ));
            }
        }
    }
    out
}

/// Named members: each a source and the class it must have. A layout style a run can
/// change must continue to satisfy the shrink and limit checks.
fn members() -> Vec<(String, String, &'static str)> {
    let app =
        "component App\n  state v = \"0\"\n  action go(value: string)\n    v = value\n  view\n";
    let mut out = vec![(
        "fit-content-gap-column".to_string(),
        format!("{app}    column width=200 align-items=\"start\"\n      column gap=8\n        text \"one\"\n        text \"two\"\n      text v input=go testId=\"label\"\n"),
        "equal",
    )];
    for (name, attribute) in [
        ("height", "height=(v == \"1\" ? 100 : 10)"),
        ("min-height", "min-height=(v == \"1\" ? 100 : 10)"),
        ("max-height", "max-height=(v == \"1\" ? 5 : 100)"),
        (
            "overflow",
            "overflow=(v == \"1\" ? \"hidden\" : \"visible\")",
        ),
        ("flex-shrink", "flex-shrink=(v == \"1\" ? 1 : 0)"),
    ] {
        out.push((
            format!("closed-{name}"),
            format!("{app}    column\n      column height=40\n        text \"t\"\n        view {attribute}\n      text v input=go testId=\"label\"\n"),
            if name == "overflow" { "style-binding.computed" } else { "equal" },
        ));
    }
    out
}

#[test]
fn automatic_columns_with_gaps_lay_out_alike_in_both_engines() {
    let mut all = cases();
    let named = members();
    all.extend(
        named
            .iter()
            .map(|(n, s, _)| (format!("member\t{n}"), s.clone())),
    );
    let mut tally = Tally::default();
    for ((name, _), outcome) in all.iter().zip(run(&all, 3)) {
        tally.note(name, outcome);
    }
    // Every differing case, its summed columns at every checkpoint among them, is held
    // line by line in the work list's record.
    let mut failures = tally.check("gap-columns", 0);
    // Notes' detail and missing-page columns, and texts a unit under and over their own rounded widths: in a row, alone, in a
    // line their unrounded widths overflow, and beside a rigid one.
    let required = [
        ("column\tcolumn gap=8\t1", "equal"),
        ("column\tcolumn gap=8\t5", "equal"),
        ("band\trow\t16\t3\t-1", "unit"),
        ("band\tcolumn\t16\t3\t-1", "unit"),
        ("band\ttwo\t16\t3\t-1", "unit"),
        ("band\trow\t16\t3\t1", "unit"),
        ("band\tcolumn\t16\t3\t1", "equal"),
        ("band\trigid\t19\t5\t0", "unit"),
    ];
    let wanted: Vec<_> = named
        .iter()
        .map(|(n, _, want)| (format!("member\t{n}"), *want))
        .chain(required.iter().map(|(n, w)| (n.to_string(), *w)))
        .collect();
    let wanted: Vec<_> = wanted.iter().map(|(n, w)| (n.as_str(), *w)).collect();
    failures.extend(tally.expect("gap-columns", &wanted));
    failures.extend(tally.pinned("gap-columns", PINNED));
    for (name, src) in &all {
        for state in ["1", "2"] {
            if let Some(d) = super::super::live_against_cold(src, state) {
                failures.push(format!("gap-columns\t{name}\tcold {state}\t{d}"));
            }
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// The programs this family admits on each catalogue: default, native, fields, native
/// with typography, images.
const PINNED: [Option<usize>; 5] = [Some(869); 5];
