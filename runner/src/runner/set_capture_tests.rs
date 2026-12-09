//! A `set` site's capture (LLP 1203.001 §3): its argument, the key then the named fields,
//! becomes a `Point::Set` of the key and the fields' places in the row, read once a site
//! at open; it takes no draw and counts as one of the edit's eight points.
use super::committed_tests::{collecting_from, collection, Collected};
use super::*;
use exact_plan::collection::{Admission, CollectionPlan, Operation, WriteSite};
use std::cell::Cell;
use std::rc::Rc;

/// The Notes screen saved by `set`.
const NOTES: &str = include_str!("../../../contract/corpus/origin-collection-set.contract");

/// A shape of three non-key fields, and a set that names the first and third of them in
/// the other order.
const THREE: &str = r#"shape Card
  id: string
  title: string
  body: string
  stars: number
collection cards: Card key id origin
  order (id)
component Cards
  action rate(c: Card)
    write cards.set(c.id, stars=3, title="rated")
  view
    column
      list virtualized=true height=384 estimated-item-height=48
        for c in cards
          row height=48
            text c.title
"#;

/// A save by `set` and a save by `put` of the same row, side by side.
const BOTH: &str = r#"shape Note
  id: string
  title: string
collection notes: Note key id origin
  order (id)
component Notes
  action save(n: Note)
    write notes.set(n.id, title="set")
  action replace(n: Note)
    write notes.put(Note(id=n.id, title="put"))
  view
    column
      list virtualized=true height=384 estimated-item-height=48
        for n in notes
          row height=48
            text n.title
"#;

fn read_once(opened: &CollectionPlan, site: &mut WriteSite) -> Option<Vec<u32>> {
    opened.set_fields(site)
}

fn drawing() -> Draws {
    let next = Rc::new(Cell::new(0u8));
    Draws::Live(Box::new(move || {
        next.set(next.get() + 1);
        [next.get(); 16]
    }))
}

/// A runner over `source`, opened at an empty head with `rows` in its first window.
fn opened(source: &str, rows: Vec<Value>, draws: Draws) -> Runner<Collected> {
    let mut r = collecting_from(source, read_once, draws);
    open(&mut r, rows);
    r
}

fn open(r: &mut Runner<Collected>, rows: Vec<Value>) {
    let head = Head::default();
    r.origin_answer(OriginAnswer::Opened(Ok(head))).unwrap();
    let work = collection(r).take_work();
    let Some(&OriginWork::Read { read, .. }) = work.last() else {
        panic!("an opened collection reads its window");
    };
    let rows = Ok((head, rows));
    r.origin_answer(OriginAnswer::Window { read, rows })
        .unwrap();
}

fn note(id: &str, title: &str) -> Value {
    Value::record(vec![Value::str(id), Value::str(title)])
}

fn described(field: &Field) -> String {
    match field {
        Field::Text(s) => format!("{s:?}"),
        Field::Number(n) => n.to_string(),
        Field::Int(n) => n.to_string(),
        Field::Float(n) => n.to_string(),
        Field::Bool(b) => b.to_string(),
    }
}

/// The posted edit's points, one line each.
fn posted(r: &mut Runner<Collected>) -> Vec<String> {
    r.origin_turn_ended(true, true);
    let work = collection(r).take_work();
    let Some(OriginWork::Edit { points, .. }) = work.first() else {
        return vec!["no edit".into()];
    };
    let list = |fields: &[Field]| fields.iter().map(described).collect::<Vec<_>>().join(", ");
    (points.iter())
        .map(|point| match point {
            Point::Add(row) => format!("add [{}]", list(row)),
            Point::Put(row) => format!("put [{}]", list(row)),
            Point::Set { key, fields } => {
                let named = (fields.iter()).map(|(place, f)| format!("{place}: {}", described(f)));
                format!("set {key:?} [{}]", named.collect::<Vec<_>>().join(", "))
            }
            Point::Remove(key) => format!("remove {key:?}"),
        })
        .collect()
}

#[test]
fn a_set_site_of_the_notes_screen_captures_a_set_of_the_key_and_the_title() {
    let mut r = opened(NOTES, vec![note("a", "old")], drawing());
    r.act("typeTitle", vec![Value::str("new")]).unwrap();
    r.act("save", vec![note("a", "old")]).unwrap();
    assert_eq!(posted(&mut r), [r#"set "a" [1: "new"]"#]);
}

#[test]
fn a_set_names_its_fields_by_their_places_in_the_row_in_ascending_order() {
    let card = Value::record(vec![
        Value::str("c"),
        Value::str("t"),
        Value::str("b"),
        Value::Number(1.0),
    ]);
    let mut r = opened(THREE, vec![card.clone()], drawing());
    r.act("rate", vec![card]).unwrap();
    assert_eq!(posted(&mut r), [r#"set "c" [1: "rated", 3: 3]"#]);
}

#[test]
fn a_set_site_with_no_places_is_refused_by_name_before_its_argument_runs() {
    // No places at open, and an argument that traps if it runs: the body of
    // `typeTitle`, which writes a slot an argument may not write.
    let read = |opened: &CollectionPlan, site: &mut WriteSite| {
        let plan = opened.plan();
        let typing = plan
            .actions
            .iter()
            .find(|a| plan.str(a.name) == "typeTitle");
        if site.operation == Operation::Set {
            site.argument = typing.unwrap().body;
        }
        None
    };
    let mut r = collecting_from(NOTES, read, drawing());
    open(&mut r, vec![note("a", "old")]);
    let refused = format!("{:?}", r.act("save", vec![note("a", "old")]).unwrap_err());
    let named = "a set site whose field places were read at open";
    assert!(refused.contains(named), "{refused}");
    assert_eq!(posted(&mut r), ["no edit"]);
}

/// A session of an add then a set: its points, and the draws it recorded.
fn add_then_set(draws: Draws) -> (Vec<String>, Vec<RecordedDraw>, Result<(), DrawRefusal>) {
    let mut r = opened(NOTES, vec![note("a", "old")], draws);
    r.act("typeTitle", vec![Value::str("new")]).unwrap();
    let _ = r.act("add", vec![]);
    let _ = r.act("save", vec![note("a", "old")]);
    let points = posted(&mut r);
    let state = collection(&mut r);
    (points, state.draws(), state.finish_replay())
}

/// No draw is recorded for a set, and a replay of the recorded draws reads the same points.
fn replays(recorded: Vec<RecordedDraw>, points: &[String]) -> Result<(), String> {
    let mut r = collecting_from(NOTES, read_once, Draws::Live(Box::new(|| [0; 16])));
    let sites = &collection(&mut r).declaration().sites;
    let drawn = |d: &RecordedDraw| sites[d.site as usize].operation;
    if let Some(d) = recorded.iter().find(|d| drawn(d) != Operation::Add) {
        return Err(format!("a {:?} site took a draw", drawn(d)));
    }
    let left = recorded.into_iter().collect();
    let (replayed, _, finished) = add_then_set(Draws::Replay(left));
    if let Err(refusal) = finished {
        return Err(format!("the replay refused: {refusal:?}"));
    }
    if replayed != points {
        return Err(format!("{replayed:?} replayed, {points:?} recorded"));
    }
    Ok(())
}

#[test]
fn a_set_takes_no_draw_and_its_session_replays_to_the_same_points() {
    let (points, recorded, _) = add_then_set(drawing());
    assert_eq!(points.len(), 2, "{points:?}");
    assert!(points[1].starts_with("set"), "{points:?}");
    assert_eq!(recorded.len(), 1, "only the add draws");
    replays(recorded, &points).unwrap();
}

#[test]
fn a_recording_in_which_a_set_took_a_draw_is_refused() {
    let (points, mut recorded, _) = add_then_set(drawing());
    let mut r = collecting_from(NOTES, read_once, drawing());
    let sites = &collection(&mut r).declaration().sites;
    let set = sites.iter().position(|s| s.operation == Operation::Set);
    let mut seeded = recorded[0].clone();
    seeded.site = set.unwrap() as u32;
    seeded.turn += 1;
    recorded.push(seeded);
    let refused = replays(recorded, &points).unwrap_err();
    assert!(refused.contains("a Set site took a draw"), "{refused}");
    println!("{refused}");
}

/// Eight saves by `write` in one public turn are admitted; the ninth is refused. The
/// refusals of a ninth set and a ninth put are the same. The public turn ends refused, as a
/// turn whose action trapped does: it posts nothing and the window is the one before it.
/// Returns the refusal and whether the turn posted an edit or changed the window.
fn ninth(action: &str) -> (String, bool, bool) {
    let mut r = opened(BOTH, vec![note("a", "old")], drawing());
    // The window slot is named after the row's shape.
    let before = r.slot("Note").cloned().expect("the window");
    // The limit, written out: eight presses admitted, whatever the constant says.
    for press in 1..=8 {
        let pressed = r.act(action, vec![note("a", "old")]);
        assert!(pressed.is_ok(), "press {press} of eight: {pressed:?}");
    }
    let refused = r.act(action, vec![note("a", "old")]).unwrap_err();
    let refused = format!("{refused:?}");
    let named = format!(" in action {action:?}");
    assert!(refused.ends_with(&named), "{refused}");
    let why = refused.trim_end_matches(&named).to_owned();
    // The engine publishes what a refused turn owes after its public entry returns.
    if r.origin_turn_ended(false, true) {
        r.origin_publish().unwrap();
    }
    let work = collection(&mut r).take_work();
    let posted = (work.iter()).any(|w| matches!(w, OriginWork::Edit { .. }));
    let after = r.slot("Note").expect("the window");
    (why, posted, !crate::compare::equivalent(&before, after))
}

#[test]
fn eight_sets_in_one_turn_are_admitted_and_a_ninth_is_refused_as_a_ninth_put_is() {
    let (set, set_posted, set_moved) = ninth("save");
    let (put, put_posted, put_moved) = ninth("replace");
    assert!(set.contains("at most eight collection points"), "{set}");
    assert_eq!(set, put);
    assert!(
        !set_posted && !put_posted,
        "the refused turn posted an edit"
    );
    assert!(
        !set_moved && !put_moved,
        "the refused turn changed the window"
    );
}

/// The cost of a set's capture: `presses` sets in one turn, then a turn with no collection
/// write. `capture` presses a save; the plan's set fields are read through a counter.
/// Returns the reads at open, after the sets, and whether the quiet turn cost nothing.
fn set_reads(
    presses: usize,
    capture: impl Fn(&mut Runner<Collected>, &dyn Fn(&WriteSite) -> Option<Vec<u32>>),
) -> Result<(), String> {
    let reads = Rc::new(Cell::new(0));
    let counted = reads.clone();
    let opened_plan: Rc<Cell<Option<CollectionPlan>>> = Default::default();
    let kept = opened_plan.clone();
    let read = move |opened: &CollectionPlan, site: &mut WriteSite| {
        counted.set(counted.get() + 1);
        let declarations = [opened.declaration().clone()];
        let bytes = CollectionPlan::encode(opened.plan(), &declarations).unwrap();
        kept.set(Some(
            CollectionPlan::decode(&bytes, Admission::Open).unwrap(),
        ));
        opened.set_fields(site)
    };
    let mut r = collecting_from(NOTES, read, drawing());
    open(&mut r, vec![note("a", "old")]);
    let at_open = reads.get();
    let plan = opened_plan.take().unwrap();
    let reread = |site: &WriteSite| {
        reads.set(reads.get() + 1);
        plan.set_fields(site)
    };
    for _ in 0..presses {
        capture(&mut r, &reread);
    }
    let captures = collection(&mut r).counts().captures;
    if captures != presses {
        return Err(format!("{captures} captures of {presses} sets"));
    }
    if reads.get() != at_open {
        let read = reads.get() - at_open;
        return Err(format!(
            "{read} reads of set fields after open, for {presses} sets"
        ));
    }
    let before = collection(&mut r).counts();
    r.act("typeTitle", vec![Value::str("quiet")]).unwrap();
    if collection(&mut r).counts() != before {
        return Err("a turn with no collection write counted collection work".into());
    }
    Ok(())
}

fn press_save(r: &mut Runner<Collected>, _: &dyn Fn(&WriteSite) -> Option<Vec<u32>>) {
    r.act("save", vec![note("a", "old")]).unwrap();
}

#[test]
fn a_set_capture_reads_no_set_fields_at_one_and_eight_sets() {
    for presses in [1, 8] {
        set_reads(presses, press_save).unwrap();
    }
}

#[test]
fn a_capture_that_reads_set_fields_each_time_is_refused() {
    let rereading = |r: &mut Runner<Collected>, read: &dyn Fn(&WriteSite) -> Option<Vec<u32>>| {
        let sites = collection(r).declaration().sites.clone();
        let set = sites.iter().find(|s| s.operation == Operation::Set);
        read(set.unwrap());
        press_save(r, read);
    };
    let refused = set_reads(8, rereading).unwrap_err();
    assert!(
        refused.contains("8 reads of set fields after open"),
        "{refused}"
    );
    println!("{refused}");
}

/// A row whose key is not its first field: a put of it, read as a set, names a number first.
const RANKED: &str = r#"shape Ranked
  rank: number
  id: string
  title: string
collection ranks: Ranked key id origin
  order (id)
component Ranks
  action replace(r: Ranked)
    write ranks.put(Ranked(rank=1, id=r.id, title="put"))
  view
    column
      list virtualized=true height=384 estimated-item-height=48
        for r in ranks
          row height=48
            text r.title
"#;

/// The refusal of pressing `action` with `row` where the plan's set or put site is
/// hand-made into a set of `places`, past the plan's admission. The refusal leaves no
/// point and no capture behind.
fn hand_made(source: &str, places: &[u32], action: &str, row: Value) -> String {
    let places = places.to_vec();
    let read = move |_: &CollectionPlan, site: &mut WriteSite| {
        let made = matches!(site.operation, Operation::Set | Operation::Put);
        made.then(|| {
            site.operation = Operation::Set;
            places.clone()
        })
    };
    let mut r = collecting_from(source, read, drawing());
    open(&mut r, vec![row.clone()]);
    let refused = format!("{:?}", r.act(action, vec![row]).unwrap_err());
    assert_eq!(collection(&mut r).counts().captures, 0, "{refused}");
    assert_eq!(posted(&mut r), ["no edit"], "{refused}");
    refused
}

fn card() -> Value {
    Value::record(vec![
        Value::str("c"),
        Value::str("t"),
        Value::str("b"),
        Value::Number(1.0),
    ])
}

#[test]
fn a_set_of_a_place_past_the_row_is_refused_at_capture() {
    let refused = hand_made(NOTES, &[2], "save", note("a", "old"));
    assert!(
        refused.contains("places are fields of the row"),
        "{refused}"
    );
}

#[test]
fn a_set_of_the_keys_place_is_refused_at_capture() {
    let refused = hand_made(NOTES, &[0], "save", note("a", "old"));
    assert!(refused.contains("names no place of the key"), "{refused}");
}

#[test]
fn a_set_whose_places_do_not_ascend_is_refused_at_capture() {
    let refused = hand_made(THREE, &[3, 1], "rate", card());
    assert!(
        refused.contains("places ascend, each named once"),
        "{refused}"
    );
}

#[test]
fn a_set_value_of_another_kind_is_refused_at_capture() {
    // `stars=3` lands on the body's place, a string field.
    let refused = hand_made(THREE, &[1, 2], "rate", card());
    assert!(
        refused.contains("of its field's declared kind"),
        "{refused}"
    );
}

#[test]
fn a_set_whose_key_is_not_a_string_is_refused_at_capture() {
    let ranked = Value::record(vec![Value::Number(1.0), Value::str("r"), Value::str("t")]);
    let refused = hand_made(RANKED, &[1, 2], "replace", ranked);
    assert!(refused.contains("key is a string"), "{refused}");
}

/// A row of the most fields a row holds (`ROW_FIELDS`), its key second and its last
/// field `last`; `pick` reads the last field into what the view shows, `saveLast` sets
/// the last field, `saveAll` every field.
fn widest() -> String {
    let count = exact_plan::collection::ROW_FIELDS;
    let mut source = String::from("shape Wide\n  f0: string\n  id: string\n");
    for at in 2..count - 1 {
        source.push_str(&format!("  f{at}: string\n"));
    }
    source.push_str("  last: string\ncollection wides: Wide key id origin\n  order (id)\n");
    source.push_str("component Wides\n  state picked = \"\"\n  action pick(w: Wide)\n");
    source.push_str("    picked = w.last\n  action saveLast(w: Wide)\n");
    source.push_str("    write wides.set(w.id, last=\"new\")\n  action saveAll(w: Wide)\n");
    source.push_str("    write wides.set(w.id, f0=\"v0\"");
    for at in 2..count - 1 {
        source.push_str(&format!(", f{at}=\"v{at}\""));
    }
    source.push_str(", last=\"new\")\n  view\n    column\n      text picked testId=\"last\"\n");
    source.push_str("      list virtualized=true height=384 estimated-item-height=48\n");
    source.push_str("        for w in wides\n          row height=48\n");
    source.push_str("            text w.last\n");
    source
}

/// Full width (about a minute in a debug build): `cargo test -p exact-runner --lib
/// set_capture_tests::a_row_of_the_most -- --ignored`.
#[test]
#[ignore]
fn a_row_of_the_most_fields_a_row_holds_shows_and_sets_its_last_field() {
    let count = exact_plan::collection::ROW_FIELDS;
    let fields = (0..count).map(|at| match at {
        1 => Value::str("key"),
        at if at == count - 1 => Value::str("old last"),
        at => Value::str(&format!("old {at}")),
    });
    let row = Value::record(fields.collect());
    let mut r = opened(&widest(), vec![row.clone()], drawing());
    r.act("pick", vec![row.clone()]).unwrap();
    let label = r.kernel.find_first_by_test_id("last").unwrap();
    let text = r.kernel.node_by_key(label).unwrap().props;
    assert_eq!(text.str(exact_kernel::PropId::Text), Some("old last"));
    // One turn, so one edit of both points.
    r.act("saveLast", vec![row.clone()]).unwrap();
    r.act("saveAll", vec![row]).unwrap();
    let mut points = posted(&mut r).into_iter();
    let last = format!(r#"set "key" [{}: "new"]"#, count - 1);
    assert_eq!(points.next(), Some(last));
    let want = (0..count).filter(|&at| at != 1).map(|at| match at {
        at if at == count - 1 => format!(r#"{at}: "new""#),
        at => format!(r#"{at}: "v{at}""#),
    });
    let all = format!(r#"set "key" [{}]"#, want.collect::<Vec<_>>().join(", "));
    assert_eq!(points.collect::<Vec<_>>(), [all]);
}

/// Exactly eight saves in one public turn, by `set` or by `put`: the turn ends accepted and
/// its edit posts all eight points.
#[test]
fn eight_writes_in_one_turn_post_all_eight_points() {
    for (action, point) in [
        ("save", r#"set "a" [1: "set"]"#),
        ("replace", r#"put ["a", "put"]"#),
    ] {
        let mut r = opened(BOTH, vec![note("a", "old")], drawing());
        for press in 1..=8 {
            let pressed = r.act(action, vec![note("a", "old")]);
            assert!(
                pressed.is_ok(),
                "{action}: press {press} of eight: {pressed:?}"
            );
        }
        assert_eq!(posted(&mut r), vec![point; 8], "{action}");
    }
}
