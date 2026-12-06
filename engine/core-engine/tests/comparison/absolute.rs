//! Absolutely positioned boxes (`value.style.position_type`): out of flow, placed at
//! their insets in their containing block, in every containing block and inset form the
//! core admits, beside the forms it refuses, with edits that change their content and
//! the stack of them a region keeps. Each edited state is compared with a cold build.
use super::fit::run;
use super::generated::Tally;

/// A containing block: the document root, or a positioned box inside it.
const BLOCKS: [&str; 8] = [
    "main width=\"100%\" height=\"100%\"",
    "column width=\"100%\" height=\"100%\" gap=4",
    "view width=\"100%\" height=\"100%\" padding=10",
    "row width=\"100%\" height=\"100%\" align-items=\"center\"",
    "column width=\"100%\" height=\"100%\"\n  column width=200 height=300 position=\"relative\" top=7",
    "column width=\"100%\" height=\"100%\"\n  column width=200 height=300",
    // A right-to-left root: a box inherits the direction it does not declare.
    "main width=\"100%\" height=\"100%\" direction=\"rtl\"",
    // A root 100 high, which an inset box's content overflows.
    "main width=\"100%\" height=100",
];
const BOXES: [&str; 11] = [
    "column position=\"absolute\" inset=0",
    "column position=\"absolute\" inset=0 gap=8",
    "column position=\"absolute\" top=10 right=30 bottom=40 left=20 padding=3",
    "view position=\"absolute\" top=5 left=6 width=100 height=50",
    "column position=\"absolute\" top=5 left=6",
    "column position=\"absolute\" inset=0 direction=\"rtl\" align-items=\"start\"",
    "column position=\"absolute\" top=\"10%\" left=0 right=0 bottom=0",
    // A content box: its declared size is inside its padding.
    "view position=\"absolute\" top=5 left=6 width=100 height=50 padding=4",
    "view position=\"absolute\" top=5 left=6 width=100 height=50 padding=4 border-width=2",
    "view position=\"absolute\" top=5 right=6 width=100 height=50",
    // Larger than its containing block, from before its start edges.
    "view position=\"absolute\" top=-20 left=-10 width=500 height=900",
];
const CONTENT: [&str; 5] = [
    "text v testId=\"shown\"\n",
    "input value=v input=go aria-label=\"Title\"\nbutton press=go(\"pressed\")\n  text \"Save\"\n",
    "button press=go(\"row\") appearance=\"none\"\n  text \"A row\"\nh1 \"Page not found\"\n",
    "for item in (v == \"1\" ? [\"a\", \"b\", \"c\"] : [\"a\"]) key=item\n  text item\n",
    // An item the box's height can shrink, beside one it cannot.
    "view height=200\ntext \"after\"\n",
];

/// Named members: each a source and the class it must have, `equal` or the key that
/// refuses it.
fn members() -> Vec<(&'static str, String, &'static str)> {
    let app =
        "component App\n  state v = \"0\"\n  action go(value: string)\n    v = value\n  view\n";
    let edit = "      view position=\"absolute\" top=600 left=0 width=100 height=20\n        text \"edit\" input=go testId=\"label\"\n";
    let with = |body: &str| format!("{app}{body}{edit}");
    // A box in a 100-wide relative parent, under a root of the given direction.
    let relative = |direction: &str, insets: &str| {
        format!("{app}    view width=\"100%\" height=\"100%\"{direction}\n      view width=100 height=100 position=\"relative\"\n        view position=\"absolute\" {insets}\n          text \"o\"\n      text \"later\" input=go testId=\"label\"\n")
    };
    vec![
        (
            "rtl-root-left-inset",
            with("    main width=\"100%\" height=\"100%\" direction=\"rtl\"\n      view position=\"absolute\" left=6 top=5 width=100 height=50\n        text \"x\"\n"),
            "equal",
        ),
        (
            "content-box-padding",
            with("    main width=\"100%\" height=\"100%\"\n      view position=\"absolute\" left=6 top=5 width=100 height=50 padding=4\n        text \"x\"\n"),
            "equal",
        ),
        // A static root is not the containing block of its absolute boxes: the core
        // places them in the viewport, and the engines part (the work list).
        (
            "inset-height-shrinks-an-item",
            with("    main width=\"100%\" height=100\n      column position=\"absolute\" inset=0\n        view height=200\n        text \"after\"\n"),
            "differs",
        ),
        (
            "inset-scroll-implied-axis",
            with("    main width=\"100%\" height=100\n      column position=\"absolute\" inset=0\n        scroll height=\"auto\"\n          view height=200\n        text \"after\"\n"),
            "differs",
        ),
        (
            "inset-height-shrinks-an-item-of-a-positioned-root",
            with("    main width=\"100%\" height=100 position=\"relative\"\n      column position=\"absolute\" inset=0\n        view height=200\n        text \"after\"\n"),
            "equal",
        ),
        (
            "inset-scroll-implied-axis-of-a-positioned-root",
            with("    main width=\"100%\" height=100 position=\"relative\"\n      column position=\"absolute\" inset=0\n        scroll height=\"auto\"\n          view height=200\n        text \"after\"\n"),
            "equal",
        ),
        (
            "rtl-both-inline-insets",
            relative(" direction=\"rtl\"", "left=60 right=60 top=0 height=10"),
            "equal",
        ),
        (
            "ltr-both-inline-insets",
            relative("", "left=60 right=60 top=0 height=10"),
            "equal",
        ),
        (
            "own-rtl-both-inline-insets",
            relative("", "direction=\"rtl\" left=60 right=60 top=0 height=10"),
            "equal",
        ),
        (
            "rtl-right-inset",
            relative(" direction=\"rtl\"", "right=60 top=0 width=20 height=10"),
            "equal",
        ),
        (
            "rtl-left-inset",
            relative(" direction=\"rtl\"", "left=60 top=0 width=20 height=10"),
            "equal",
        ),
        (
            "content-box-border",
            with("    main width=\"100%\" height=\"100%\"\n      view position=\"absolute\" left=6 top=5 width=100 height=50 padding=4 border-width=2\n        text \"x\"\n"),
            "equal",
        ),
        (
            "border-box-border",
            with("    main width=\"100%\" height=\"100%\"\n      view position=\"absolute\" left=6 top=5 width=100 height=50 padding=4 border-width=2 box-sizing=\"border-box\"\n        text \"x\"\n"),
            "equal",
        ),
        (
            "keyed-reorder",
            with("    main width=\"100%\" height=\"100%\"\n      for item in (v == \"1\" ? [\"b\", \"a\"] : [\"a\", \"b\"]) key=item\n        column position=\"absolute\" top=10 left=0 width=100 height=30\n          text item\n"),
            "equal",
        ),
        (
            "hidden-leaf",
            with("    main width=\"100%\" height=\"100%\"\n      view display=\"none\" position=\"absolute\" top=5 left=6 width=50 height=20\n      text v position=\"absolute\" top=40 left=6 width=50 height=20\n"),
            "equal",
        ),
        (
            "rtl-field",
            with("    main width=\"100%\" height=\"100%\"\n      column position=\"absolute\" inset=0 direction=\"rtl\"\n        input value=v input=go aria-label=\"Title\"\n"),
            "equal",
        ),
        (
            "rtl-pressable-text",
            with("    main width=\"100%\" height=\"100%\"\n      column position=\"absolute\" inset=0 direction=\"rtl\"\n        button press=go(\"p\")\n          text \"Save\"\n"),
            "layout.button-text-direction",
        ),
        (
            "larger-than-parent",
            with("    main width=\"100%\" height=\"100%\"\n      view position=\"absolute\" top=-20 left=-10 width=500 height=900\n        text \"wide\"\n"),
            "equal",
        ),
        (
            "overflows-relative-parent",
            format!("{app}    view width=\"100%\" height=\"100%\"\n      view width=200 height=100 position=\"relative\"\n        view position=\"absolute\" top=60 left=0 width=300 height=200\n          text \"over\"\n      text \"later\" input=go testId=\"label\"\n"),
            "equal",
        ),
        (
            "computed-direction",
            with("    main width=\"100%\" height=\"100%\" direction=(v == \"1\" ? \"rtl\" : \"ltr\")\n      view position=\"absolute\" left=6 top=5 width=100 height=50\n        text \"x\"\n"),
            "equal",
        ),
    ]
}

fn indent(text: &str, by: usize) -> String {
    let pad = " ".repeat(by);
    text.lines().map(|l| format!("{pad}{l}\n")).collect()
}

fn source(block: &str, boxes: &[&str], content: &str) -> String {
    let mut s = String::from(
        "component App\n  state v = \"0\"\n  action go(value: string)\n    v = value\n  view\n",
    );
    s += &indent(block, 4);
    let depth = 4 + 2 * block.lines().count();
    for b in boxes {
        s += &indent(b, depth);
        s += &indent(content, depth + 2);
    }
    // The edit target sits in its own positioned box, so every box beside the measured
    // one is positioned.
    s += &indent("view position=\"absolute\" top=600 left=0 width=100 height=20\n  text \"edit\" input=go testId=\"label\"", depth);
    s
}

pub fn cases() -> Vec<(String, String)> {
    let mut out = vec![];
    for (b, block) in BLOCKS.iter().enumerate() {
        for (x, item) in BOXES.iter().enumerate() {
            for (c, content) in CONTENT.iter().enumerate() {
                out.push((
                    format!("{b}\t{x}\t{c}\tone"),
                    source(block, &[item], content),
                ));
                // Two of them stacked, the later over the earlier.
                let second = "column position=\"absolute\" inset=0 testId=\"over\"";
                out.push((
                    format!("{b}\t{x}\t{c}\tstacked"),
                    source(block, &[item, second], content),
                ));
            }
        }
    }
    out
}

/// Notes' columns from their insets, in roots from 40 to 120 high across each height
/// where their items stop fitting: the detail's field and native button, with the error
/// line an edit shows and without it, and the missing page's heading, message and
/// button; and the missing page with a message longer than a 480-high viewport. Each
/// is run in a positioned root, which contains its columns, and in a static one, whose
/// columns the viewport contains.
const POSITIONED: &str = "notes-positioned";

fn notes_columns() -> Vec<(String, String)> {
    const HEIGHTS: [u32; 20] = [
        40, 48, 56, 57, 58, 59, 60, 61, 62, 64, 72, 80, 87, 88, 89, 90, 96, 104, 108, 120,
    ];
    let app = "component App\n  state v = \"0\"\n  action go(value: string)\n    v = value\n  action noop\n    v = v\n  view\n";
    let detail = "column position=\"absolute\" inset=0 gap=8\n  input value=v input=go aria-label=\"Title\" testId=\"label\"\n  button press=noop\n    text \"Save\"\n  if v == \"1\"\n    text \"The note couldn't be saved.\" testId=\"error\"\n";
    let missing = |path: &str| {
        format!("column position=\"absolute\" inset=0 gap=8\n  h1 \"Page not found\"\n  text \"There is no page at /{path}.\"\n  button press=noop\n    text \"Home\"\nview position=\"absolute\" top=600 left=0 width=100 height=20\n  text \"edit\" input=go testId=\"label\"\n")
    };
    let mut out = vec![];
    for (name, position) in [("notes", ""), (POSITIONED, " position=\"relative\"")] {
        let page = |height: u32, body: &str| {
            format!(
                "{app}    main width=\"100%\" height={height}{position}\n{}",
                indent(body, 6)
            )
        };
        for h in HEIGHTS {
            out.push((format!("{name}\tdetail\t{h}"), page(h, detail)));
            out.push((format!("{name}\tmissing\t{h}"), page(h, &missing("x"))));
        }
        let long = "x".repeat(1500);
        for h in [120, 480, 640] {
            out.push((format!("{name}\tlong\t{h}"), page(h, &missing(&long))));
        }
    }
    out
}

/// A stack of absolute columns a keyed region keeps, each arm a different page, as Notes
/// draws its navigation stack.
fn stacks() -> Vec<(String, String)> {
    let mut out = vec![];
    for block in [BLOCKS[0], BLOCKS[1]] {
        let mut s = String::from(
            "component App\n  state v = \"0\"\n  action go(value: string)\n    v = value\n  view\n",
        );
        s += &indent(block, 4);
        s += "      for e in (v == \"1\" ? [\"list\", \"detail\"] : v == \"2\" ? [\"detail\"] : [\"list\"]) key=e\n";
        s += "        if e == \"list\"\n          column position=\"absolute\" inset=0\n            text \"list\"\n            input value=v input=go aria-label=\"Title\" testId=\"label\"\n";
        s += "        if e == \"detail\"\n          column position=\"absolute\" inset=0 gap=8\n            text \"detail\"\n            input value=v input=go aria-label=\"Title\" testId=\"label\"\n";
        out.push((format!("stack\t{}", block.split(' ').next().unwrap()), s));
    }
    out
}

#[test]
fn absolutely_positioned_boxes_lay_out_alike_in_both_engines() {
    let mut all = cases();
    all.extend(stacks());
    all.extend(notes_columns());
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
    let mut failures = tally.check("absolute", 0);
    let wanted: Vec<_> = named
        .iter()
        .map(|(n, _, want)| (format!("member\t{n}"), *want))
        .chain(stacks().into_iter().map(|(n, _)| (n, "equal")))
        .chain(
            notes_columns()
                .into_iter()
                .filter(|(n, _)| n.starts_with(POSITIONED))
                .map(|(n, _)| (n, "equal")),
        )
        .collect();
    let wanted: Vec<_> = wanted.iter().map(|(n, w)| (n.as_str(), *w)).collect();
    failures.extend(tally.expect("absolute", &wanted));
    failures.extend(tally.pinned("absolute", PINNED));
    for (name, src) in &all {
        for state in ["1", "2"] {
            if let Some(d) = super::super::live_against_cold(src, state) {
                failures.push(format!("absolute\t{name}\tcold {state}\t{d}"));
            }
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// The programs this family admits on each catalogue: default, native, fields, native
/// with typography, images.
const PINNED: [Option<usize>; 5] = [Some(951); 5];

/// A turn that would change an absolute column's content, a centred button box's text
/// and a gap column's items, and also sets a heading level the core refuses at commit,
/// publishes nothing. Right after it, after an edit that touches none of the nodes it
/// would have changed, and after the good form of the same edit, the live session's
/// geometry and properties equal a clean control that never saw it.
#[test]
fn a_refused_turn_through_the_three_rules_restores_every_record() {
    use super::super::{case_input, frames_by_path, hosts, open, scene, Run, Verdict};
    use contract_difftest::script::Event;
    let plan = contract::compile(
        "component App\n  state v = \"0\"\n  state w = \"0\"\n  state level = 2\n  state kind = \"heading\"\n  action go(value: string)\n    v = value\n    level = value == \"bad\" ? 7 : 3\n  action other(value: string)\n    w = value\n  view\n    main width=\"100%\" height=\"100%\"\n      column position=\"absolute\" inset=0 gap=8\n        text \"title\" role=kind aria-level=level\n        text w input=other testId=\"other\"\n        button press=go(\"p\") appearance=\"none\" height=60\n          text v\n        column gap=8\n          for item in (v == \"0\" ? [\"a\"] : [\"a\", \"b\", \"c\"]) key=item\n            text item\n          text w\n        input value=v input=go aria-label=\"Title\" testId=\"label\"\n",
    )
    .unwrap();
    assert!(exact_core_link::admit(&plan).unwrap().missing.is_empty());
    let (mut live, _) = hosts(&plan, false).unwrap();
    let (mut control, _) = hosts(&plan, false).unwrap();
    for host in [&mut live, &mut control] {
        let mut run = Run::default();
        let (mut other, _) = hosts(&plan, false).unwrap();
        open(&mut run, host, &mut other);
    }
    let same = |live: &mut super::super::Host<_>, control: &mut super::super::Host<_>, at: &str| {
        assert_eq!(
            frames_by_path(&live.scene),
            frames_by_path(&control.scene),
            "{at}: geometry"
        );
        let a = scene::Scene::read(&live.scene, &mut live.identities);
        let b = scene::Scene::read(&control.scene, &mut control.identities);
        assert_eq!(a.first_difference(&b), None, "{at}: properties");
    };
    let bad = Event::Type("label".into(), "bad".into());
    assert_eq!(
        case_input(&mut live, &bad),
        Ok((Verdict::Queued, Verdict::CommitRefused))
    );
    assert_eq!(live.receive(), Ok(None), "a refused turn publishes nothing");
    same(&mut live, &mut control, "after the refusal");
    for (step, event) in [
        ("beside it", Event::Type("other".into(), "5".into())),
        ("the retry", Event::Type("label".into(), "1".into())),
    ] {
        for host in [&mut live, &mut control] {
            assert_eq!(
                case_input(host, &event),
                Ok((Verdict::Queued, Verdict::Accepted)),
                "{step}"
            );
            assert_eq!(host.receive(), Ok(Some(Verdict::Accepted)), "{step}");
        }
        same(&mut live, &mut control, step);
    }
    let texts: Vec<_> = live
        .scene
        .tables()
        .sides
        .texts
        .values()
        .map(|t| t.1.clone())
        .collect();
    assert!(texts.contains(&"c".to_string()), "{texts:?}");
}

/// An edit admission excludes before any turn: an absolute box whose parent height is an
/// open expression; a pressable whose destination a run can set is admitted and switches
/// layout kind cleanly.
#[test]
fn edits_the_rules_cannot_follow_are_refused_at_admission() {
    let app =
        "component App\n  state v = \"0\"\n  action go(value: string)\n    v = value\n  view\n";
    let dynamic_href = format!("{app}    column\n      button press=go(\"p\") appearance=\"none\" href=(v == \"1\" ? \"/x\" : \"/y\")\n        text \"Go\"\n      text v input=go testId=\"label\"\n");
    let plan = contract::compile(&dynamic_href).unwrap();
    let missing = exact_core_link::admit(&plan).unwrap().missing;
    assert!(missing.is_empty(), "{missing:?}");

    let open_height = format!("{app}    view width=\"100%\" height=\"100%\"\n      view position=\"relative\" width=200 height=(v.length + 10)\n        view position=\"absolute\" inset=0\n          text v input=go testId=\"label\"\n");
    let plan = contract::compile(&open_height).unwrap();
    let missing = exact_core_link::admit(&plan).unwrap().missing;
    assert!(missing.is_empty(), "{missing:?}");

    let open_overflow = format!("{app}    view width=\"100%\" height=\"100%\"\n      view position=\"relative\" width=200 overflow-x=(v == \"1\" ? \"hidden\" : v)\n        view position=\"absolute\" inset=0\n          text v input=go testId=\"label\"\n");
    let plan = contract::compile(&open_overflow).unwrap();
    let missing = exact_core_link::admit(&plan).unwrap().missing;
    assert!(
        missing.contains_key("style-binding.computed"),
        "{missing:?}"
    );
}

/// The cost of a keyed move of one out-of-flow box: it lays the parent out again, one
/// node measured and a visit to every sibling, the same work as a keyed move in flow in
/// the same parent. Counted at 100 and 1,000 siblings, each in both forms.
/// Counting is development-only.
#[cfg(debug_assertions)]
#[test]
fn a_keyed_move_of_an_out_of_flow_box_lays_its_parent_out_again() {
    use super::super::{case_input, hosts, open, Run, Verdict};
    use contract_difftest::script::Event;
    let mut counts = vec![];
    for n in [100, 1_000] {
        for absolute in [true, false] {
            let names: Vec<String> = (0..n).map(|i| format!("\"r{i}\"")).collect();
            let moved = format!("[{}, {}]", names[n - 1], names[..n - 1].join(", "));
            let box_style = if absolute {
                "column position=\"absolute\" top=10 left=0 width=100 height=30"
            } else {
                "column width=100 height=30"
            };
            let label = if absolute {
                "      view position=\"absolute\" top=600 left=0 width=100 height=20\n        text \"edit\" input=go testId=\"label\"\n"
            } else {
                "      text \"edit\" input=go testId=\"label\"\n"
            };
            let source = format!("component App\n  state v = \"0\"\n  action go(value: string)\n    v = value\n  view\n    main width=\"100%\" height=\"100%\"\n      for item in (v == \"1\" ? {moved} : [{}]) key=item\n        {box_style}\n          text item\n{label}", names.join(", "));
            let plan = contract::compile(&source).unwrap();
            assert!(exact_core_link::admit(&plan).unwrap().missing.is_empty());
            let (mut core, mut interim) = hosts(&plan, false).unwrap();
            let mut run = Run::default();
            open(&mut run, &mut core, &mut interim);
            assert_eq!(run.other, None);
            // The layout counters hold the last flush's work.
            let event = Event::Type("label".into(), "1".into());
            assert_eq!(
                case_input(&mut core, &event),
                Ok((Verdict::Queued, Verdict::Accepted))
            );
            let after = core.engine.work().unwrap().1;
            let (measured, visits) = (after.nodes_measured, after.child_visits);
            println!("KEYED-MOVE n={n} absolute={absolute} nodes_measured={measured} child_visits={visits}");
            counts.push((n, absolute, measured, visits));
        }
    }
    // Out of flow, as in flow, the move lays the parent out again: one node measured and
    // a visit to each sibling and the label's box. The absolute boxes of a static root
    // are placed by the viewport, which is laid out with it: one more node and visit.
    for &(n, absolute, measured, visits) in &counts {
        let more = u64::from(absolute);
        assert_eq!(
            (measured, visits),
            (1 + more, n as u64 + 1 + more),
            "{counts:?}"
        );
    }
}
