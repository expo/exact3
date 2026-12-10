//! What a write's argument reads is prepared before its action runs. A `measure` is
//! answered ahead (LLP 1051.000 D2), so one named only in a write argument is answered
//! as one in the action's body is, and the point the action captures carries the width
//! the view was laid out at, not the unavailable answer's zero.

mod support;
use exact_collection_door::CollectionOp;
use exact_core_plan::{Links, StyleColumn};
use exact_engine_api::Verdict;
use exact_engine_origin::{Collecting, CollectionLinks, Origin};
use support::*;

const ROWS: &str = r#"type Note = {
  id: string,
  title: string,
}
collection notes: Note key id origin:
  order (id)
component Notes:
  action seed:
    write notes.put(Note(id="0", title="zero"))
    write notes.put(Note(id="120", title="wide"))
  action go:
    write WRITE
  view:
    column:
      column id="box" width=120 height=10
      button "Seed" press=seed testId="seed"
      button "Go" press=go testId="go"
      list virtualized=true height=384 estimated-item-height=48:
        for n in notes:
          row height=48:
            text n.title
"#;

/// The calls an action prepares before it runs, each as an expression of the view
/// `box`, 120 wide, that returns its width as text.
const PREPARED: &[&str] = &[r#"measure("box").width.toString()"#];

/// Each place a write takes an expression, with `READ` where the read goes, and the
/// writes the edit posts with `W` where the answer goes. Both sets change a seeded row:
/// the row keyed `0`, its title the width; the row keyed by the width, its title `t`.
const PLACES: &[(&str, &str, &str)] = &[
    (
        "add",
        "notes.add(Note(title=READ))",
        r#"[Add(Row { shape: 4180915697, version: 1, fields: [Text("01000000000000000000000000000000"), Text("W")] })]"#,
    ),
    (
        "put",
        r#"notes.put(Note(id="k", title=READ))"#,
        r#"[Put(Row { shape: 4180915697, version: 1, fields: [Text("k"), Text("W")] })]"#,
    ),
    (
        "set key",
        r#"notes.set(READ, title="t")"#,
        r#"[Set { key: [Text("W")], fields: [(2, Text("t"))] }]"#,
    ),
    (
        "set field",
        r#"notes.set("0", title=READ)"#,
        r#"[Set { key: [Text("0")], fields: [(2, Text("W"))] }]"#,
    ),
    ("remove", "notes.remove(READ)", r#"[Remove([Text("W")])]"#),
];

/// A session whose window holds the rows keyed `0` and `120`, its action `go` writing
/// `write`.
fn seeded(write: &str) -> World {
    let mut world = World::new(&once(ROWS, "WRITE", write), counting(1));
    world.open();
    world.serve();
    assert_eq!(world.press("seed"), Verdict::Accepted);
    world.serve();
    let rows = [("0", "zero"), ("120", "wide")].map(|(k, t)| (k.to_owned(), t.to_owned()));
    assert_eq!(world.window(), rows, "the seeded rows");
    world
}

/// The writes of the edit `go` posts, as the port receives them.
fn posted(world: &mut World) -> String {
    assert_eq!(world.press("go"), Verdict::Accepted);
    world.take();
    let edit = (world.held.iter())
        .find_map(|work| match &work.op {
            CollectionOp::Edit(edit) => Some(format!("{:?}", edit.writes)),
            _ => None,
        })
        .expect("the press posts an edit");
    world.held.clear();
    edit
}

#[test]
fn a_measure_read_only_in_a_remove_argument_removes_the_measured_row() {
    let mut world = seeded(r#"notes.remove(measure("box").width.toString())"#);
    assert_eq!(world.press("go"), Verdict::Accepted);
    world.serve();
    assert_eq!(world.window(), [("0".to_owned(), "zero".to_owned())]);
}

#[test]
fn a_measure_read_only_in_a_put_field_writes_the_measured_width() {
    let mut world = seeded(r#"notes.put(Note(id="0", title=measure("box").width.toString()))"#);
    assert_eq!(world.press("go"), Verdict::Accepted);
    world.serve();
    let rows = [("0", "120"), ("120", "wide")].map(|(k, t)| (k.to_owned(), t.to_owned()));
    assert_eq!(world.window(), rows);
}

/// Every prepared call at every place a write takes an expression: the edit carries the
/// width, never the zero an unprepared read answers. One line per miss.
#[test]
fn every_prepared_call_in_every_write_argument_is_answered() {
    let mut missed = Vec::new();
    let mut cases = 0;
    for read in PREPARED {
        for (place, write, point) in PLACES {
            let writes = posted(&mut seeded(&write.replace("READ", read)));
            cases += 1;
            if writes != point.replace('W', "120") {
                missed.push(format!("{read} in {place}: {writes}"));
            }
        }
    }
    assert_eq!(cases, PREPARED.len() * PLACES.len());
    assert!(missed.is_empty(), "unprepared:\n{}", missed.join("\n"));
}

/// An engine built from the collection envelope of `go` writing `write`, with `links`.
fn built(write: &str, links: Links) -> Result<Collecting, String> {
    let origin = Origin {
        app_id: APP.into(),
        epoch: 3,
        draws: counting(1),
    };
    let bytes = envelope(&once(ROWS, "WRITE", write));
    Collecting::new_with_links(
        &bytes,
        7,
        Box::new(Fixed),
        VIEWPORT,
        links,
        CollectionLinks::FLAT,
        origin,
    )
}

const FRAMED: &str = r#"notes.put(Note(id="0", title=frame("box").width.toString()))"#;

/// A write argument's call needs its link as a body's does: an engine without it is
/// refused at construction by the refusal an ordinary plan missing the link gets, not
/// trapped at the first press.
#[test]
fn an_engine_without_a_link_its_write_argument_needs_is_refused_at_construction() {
    let full = exact_core_link::dynamic(StyleColumn::Web);
    let without_calls = Links {
        opcodes: |name| name != "Call" && exact_core_eval::supports(name),
        ..full
    };
    let refused = built(FRAMED, without_calls).err();
    assert!(
        refused
            .as_deref()
            .is_some_and(|msg| msg.contains("opcode.Call")),
        "{refused:?}"
    );
    // The refusal an ordinary plan whose action body reads `frame` gets, by the same links.
    let source = "component Wide:\n  state w = \"\"\n  action go:\n    w = frame(\"box\").width.toString()\n  view:\n    column id=\"box\" width=120:\n      text w\n";
    let file = contract_syntax::parse(source).unwrap();
    let checked = contract_types::check(&file, contract_lower::tags::style).unwrap();
    let analysis = contract_analyze::check(&checked).unwrap();
    let lowered = contract_lower::lower_with_collection_port(&checked, &analysis, None).unwrap();
    let contract_lower::LoweredPlan::Ordinary(plan) = lowered else {
        panic!("no collection, no envelope");
    };
    let ordinary = exact_core_engine::CoreEngine::selected(
        plan,
        7,
        exact_core_engine::HostInputs {
            viewport: VIEWPORT,
            platform: Box::new(exact_engine_origin::PlainPlatform(Box::new(Fixed))),
            column: StyleColumn::Web,
        },
        without_calls,
    );
    assert!(
        ordinary
            .err()
            .as_deref()
            .is_some_and(|msg| msg.contains("opcode.Call")),
        "ordinary plan must refuse the same missing opcode"
    );
    assert!(built(FRAMED, full).is_ok());
    let mut world = seeded(FRAMED);
    assert_eq!(world.press("go"), Verdict::Accepted);
    world.serve();
    let rows = [("0", "120"), ("120", "wide")].map(|(k, t)| (k.to_owned(), t.to_owned()));
    assert_eq!(world.window(), rows);
}
