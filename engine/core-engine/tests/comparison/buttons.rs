//! Pressables without a destination (`layout.button-table-item`): the current engine lays
//! one out as a button box.
use super::fit::run;
use super::generated::Tally;

const PARENTS: [&str; 10] = [
    "column",
    "column align-items=\"center\"",
    "column align-items=\"start\"",
    "column width=200 height=300",
    "row",
    "row height=80",
    "row align-items=\"center\"",
    "view",
    "view width=200",
    "column direction=\"rtl\"",
];
const BUTTONS: [&str; 11] = [
    "",
    " width=120",
    " height=60",
    " width=120 height=60",
    " padding=6",
    " height=10",
    " width=\"50%\"",
    " gap=4",
    " border-width=2 border-style=\"solid\" border-color=\"#123456\" height=60",
    " position=\"relative\" width=120 height=60",
    " disabled=(v == \"1\") height=60",
];
const CONTENT: [&str; 6] = [
    "text \"Press\"\n",
    "text \"A longer label that wraps in a narrow box\" font-size=13\n",
    "text \"one\"\ntext \"two\"\n",
    "view width=30 height=20\n",
    // An absolutely positioned child: out of flow, so outside the centring.
    "column position=\"absolute\" inset=0\n  text \"over\"\n",
    // The button's own label is edited, through wrapping and overflow.
    "text (v == \"1\" ? \"A much longer label that wraps over several lines and overflows the box\" : \"Press\") input=go testId=\"label\"\n",
];

pub fn cases() -> Vec<(String, String)> {
    let mut out = vec![];
    for parent in PARENTS {
        for button in BUTTONS {
            for (c, content) in CONTENT.iter().enumerate() {
                let mut s = String::from("component App\n  state v = \"0\"\n  action go(value: string)\n    v = value\n  view\n");
                s += &format!("    {parent}\n      button press=go(\"p\") appearance=\"none\"{button} testId=\"b\"\n");
                for line in content.lines() {
                    s += &format!("        {line}\n");
                }
                if !content.contains("testId=\"label\"") {
                    s += "      text v input=go testId=\"label\"\n";
                }
                out.push((format!("{parent}\t{button}\t{c}"), s));
            }
        }
    }
    out
}

/// Named members: each a source and the class it must have.
fn members() -> Vec<(&'static str, String, &'static str)> {
    let app =
        "component App\n  state v = \"0\"\n  action go(value: string)\n    v = value\n  view\n";
    vec![
        (
            "relative-block-button-absolute-child",
            format!("{app}    view width=200\n      button press=go(\"p\") appearance=\"none\" position=\"relative\" width=120 height=60\n        column position=\"absolute\" inset=0\n          text \"over\"\n      text v input=go testId=\"label\"\n"),
            "equal",
        ),
        (
            "focused-button",
            format!("{app}    column\n      button press=go(\"p\") appearance=\"none\" height=60 testId=\"b\"\n        text \"Press\"\n      text v input=go testId=\"label\"\n"),
            "equal",
        ),
    ]
}

#[test]
fn pressables_without_a_destination_lay_out_alike_in_both_engines() {
    let mut all = cases();
    let named = members();
    all.extend(
        named
            .iter()
            .map(|(n, s, _)| (format!("member\t{n}"), s.clone())),
    );
    let mut tally = Tally::default();
    for ((name, _), outcome) in all.iter().zip(run(&all, 2)) {
        tally.note(name, outcome);
    }
    let mut failures = tally.check("button-boxes", 0);
    // Notes' list row, and its save and home buttons' parent.
    let required = ["column\t\t0", "column\t height=60\t0", "column\t\t1"];
    let wanted: Vec<_> = named
        .iter()
        .map(|(n, _, want)| (format!("member\t{n}"), *want))
        .chain(required.iter().map(|n| (n.to_string(), "equal")))
        .collect();
    let wanted: Vec<_> = wanted.iter().map(|(n, w)| (n.as_str(), *w)).collect();
    failures.extend(tally.expect("button-boxes", &wanted));
    failures.extend(tally.pinned("button-boxes", PINNED));
    for (name, src) in &all {
        for state in ["1", "2"] {
            if let Some(d) = super::super::live_against_cold(src, state) {
                failures.push(format!("button-boxes\t{name}\tcold {state}\t{d}"));
            }
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// The programs this family admits on each catalogue: default, native, fields, native
/// with typography, images.
const PINNED: [Option<usize>; 5] = [Some(452); 5];
