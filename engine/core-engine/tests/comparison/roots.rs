//! A root sized as a percentage of the viewport, through both engines: the document root's
//! whole viewport is admitted on every axis and container, any other fraction is refused,
//! and a region arm's first node, which has no parent in the plan, is not a document root:
//! its percentage is refused, its container unproven. Each case's outcome is pinned by name.
use super::generated::{outcome, Tally};
use std::collections::BTreeMap;

const BODIES: [&str; 4] = [
    "text \"words\" testId=\"label\"",
    "view width=40 height=30\nview width=20 height=50",
    "input value=draft input=edit aria-label=\"Draft\" testId=\"label\"",
    "row height=40\n  view width=40 height=30\n  text \"inner\"",
];

fn indented(body: &str, by: usize) -> String {
    let pad = " ".repeat(by);
    body.lines().map(|l| format!("{pad}{l}\n")).collect()
}

fn source(container: Option<&str>, root: &str, body: &str) -> String {
    let head = "component App\n  state draft = \"\"\n  state shown = true\n  action edit(v: string)\n    draft = v\n  view\n";
    match container {
        None => format!("{head}    {root}\n{}", indented(body, 6)),
        Some(c) => format!(
            "{head}    {c}\n      if shown\n        {root}\n{}",
            indented(body, 10)
        ),
    }
}

/// Every case's class, and its refusal keys where it is refused.
fn outcomes(cases: &[(String, String, usize)]) -> (Tally, BTreeMap<String, String>) {
    let mut tally = Tally::default();
    for (name, src, edits) in cases {
        tally.note(name, outcome(src, *edits));
    }
    let classes = tally
        .lines
        .lines()
        .map(|l| {
            let mut f = l.splitn(3, '\t');
            let name = f.next().unwrap().to_string();
            let class = f.next().unwrap_or("").to_string();
            let detail = f.next().unwrap_or("");
            let detail = if class == "refused" { detail } else { "" };
            (name, format!("{class} {detail}").trim().to_string())
        })
        .collect();
    (tally, classes)
}

#[test]
fn a_root_filling_the_viewport_publishes_the_same_scene_in_both_engines() {
    let roots = [
        "column width=\"100%\" height=\"100%\"",
        "column width=\"100%\"",
        "column height=\"100%\"",
        "row width=\"100%\" height=\"100%\"",
        "view width=\"100%\" height=\"100%\" padding=8",
        "column width=\"100%\" height=\"100%\" gap=0 align-items=\"center\"",
        "column width=\"50%\" height=\"100%\"",
        "column width=\"100%\" height=\"99.5%\"",
    ];
    let mut cases = vec![];
    for root in roots {
        for (b, body) in BODIES.iter().enumerate() {
            let edits = if body.contains("input") { 2 } else { 0 };
            cases.push((format!("root {root} {b}"), source(None, root, body), edits));
        }
    }
    for container in ["column", "column height=200"] {
        for (b, body) in BODIES.iter().enumerate().take(2) {
            let root = "column height=\"100%\"";
            let name = format!("arm {root} in {container} {b}");
            cases.push((name, source(Some(container), root, body), 0));
        }
    }
    let (tally, classes) = outcomes(&cases);
    println!("{}", tally.lines);
    assert!(tally.differ.is_empty(), "{:#?}", tally.differ);
    assert_eq!(tally.unit, 0);
    for (name, class) in &classes {
        let fraction = name.contains("50%") || name.contains("99.5%");
        // The check does not reach an arm's container, so it proves none for an arm root.
        let unproven = name.starts_with("arm");
        if fraction || unproven {
            assert!(
                class.starts_with("refused") && class.contains("layout.percentage"),
                "{name}: {class}"
            );
        } else {
            assert!(
                !class.contains("layout.percentage"),
                "{name} is a whole root or a proven container: {class}"
            );
        }
    }
    let pinned: Vec<String> = classes.iter().map(|(n, c)| format!("{n}\t{c}")).collect();
    let expected = include_str!("roots.tsv");
    assert_eq!(
        pinned.join("\n").trim(),
        expected.trim(),
        "regenerate roots.tsv only on a cause"
    );
}
