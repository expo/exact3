//! `set` (LLP 1203.001 §3) on the store's origin over the memory store, against the
//! reference model.
use super::probe::{Call, Probe};
use super::*;
use crate::counted::{Counted, Counts};

const FIELDS: &[Field] = &[
    Field {
        number: 3,
        scalar: Scalar::Text,
        nullable: false,
        apart: None,
    },
    Field {
        number: 9,
        scalar: Scalar::Text,
        nullable: false,
        apart: None,
    },
    Field {
        number: 12,
        scalar: Scalar::Text,
        nullable: false,
        apart: None,
    },
];
const NOTES: Collection<'static> = Collection {
    fields: FIELDS,
    ..COLLECTION
};
static NOTES_SCHEMA: Descriptor<'static> = Descriptor {
    sources: &[],
    collections: &[NOTES],
};

fn note(id: &str, title: &str, body: &str) -> Row {
    let text = |s: &str| Value::Text(s.into());
    Row {
        shape: NOTES.shape,
        version: NOTES.version,
        fields: vec![text(id), text(title), text(body)],
    }
}

fn set(id: &str, fields: &[(u32, &str)]) -> Write {
    Write::Set {
        key: key(id),
        fields: (fields.iter())
            .map(|(number, value)| (*number, Value::Text((*value).into())))
            .collect(),
    }
}

fn rows(port: &impl OriginPort) -> Vec<Row> {
    let window = port.read(&Cut::Low, false, 64).unwrap();
    window
        .rows
        .into_iter()
        .map(|presented| presented.row)
        .collect()
}

fn committed(delivery: EditDelivery) -> OriginHead {
    let EditDelivery::Answer(EditReply::Committed { head, .. }) = delivery else {
        panic!("the edit must commit: {delivery:?}");
    };
    head
}

/// A misbehaving set, applied in front of the store's port (W1).
#[derive(Clone, Copy, PartialEq, Eq)]
enum Seed {
    None,
    /// Staged as a put of the row with empty text in the fields it does not name.
    Defaults,
    /// Staged as such a put when no row has the key.
    Upserts,
    /// Reads the row a second time before staging.
    ReadsTwice,
}

struct Seeded<S> {
    real: Engine<'static, S>,
    head: OriginHead,
    seed: Seed,
}

impl<S: Store> Seeded<S> {
    fn new(store: S, seed: Seed) -> Self {
        let mut real = Engine::new_origin(&NOTES_SCHEMA, store, APP, NAME).unwrap();
        let head = OriginPort::open(&mut real, APP, NAME).unwrap();
        Self { real, head, seed }
    }

    fn edit(&mut self, writes: Vec<Write>) -> EditDelivery {
        let mut edit = input(self.head.seq + 1, self.head, writes);
        for write in edit.writes.iter_mut().filter(|_| self.seed != Seed::None) {
            let Write::Set { key, fields } = write else {
                continue;
            };
            let order = key.clone();
            let at = Cut::Before(Position {
                order,
                key: key.clone(),
            });
            let window = self.real.read(&at, false, 1).unwrap();
            let found = window.rows.iter().any(|p| p.at.identity.key == *key);
            if self.seed == Seed::Defaults || self.seed == Seed::Upserts && !found {
                let Value::Text(id) = &key[0] else {
                    panic!("a text key")
                };
                let mut row = note(id, "", "");
                for (number, value) in fields.drain(..) {
                    row.fields[if number == 9 { 1 } else { 2 }] = value;
                }
                *write = Write::Put(row);
            }
        }
        let answer = self.real.edit(edit);
        if let EditDelivery::Answer(EditReply::Committed { head, .. }) = answer {
            self.head = head;
        }
        answer
    }
}

/// Add a note with a title and a body, set its title, read: the body stands.
fn keeps_the_others<S: Store>(port: &mut Seeded<S>) -> Result<(), String> {
    committed(port.edit(vec![Write::Add(note("a", "first title", "the body"))]));
    committed(port.edit(vec![set("a", &[(9, "renamed")])]));
    let read = rows(&port.real);
    let expected = [note("a", "renamed", "the body")];
    (read == expected)
        .then_some(())
        .ok_or(format!("read {read:?}"))
}

#[test]
fn origin_set_of_one_field_keeps_the_others() {
    let dirs = Directories::default();
    keeps_the_others(&mut Seeded::new(store(&dirs), Seed::None)).unwrap();
}

#[test]
fn seeded_origin_set_staged_as_a_put_with_defaults_is_refused() {
    let dirs = Directories::default();
    let error = keeps_the_others(&mut Seeded::new(store(&dirs), Seed::Defaults)).unwrap_err();
    assert!(error.contains(r#"Text("")"#), "{error}");
    println!("{error}");
}

/// A set of an absent key refuses the whole edit as missing, at its index: the head and
/// every row stay, and nothing reaches the store's commit.
fn absent_is_missing(port: &mut Seeded<Probe<Memory>>) -> Result<(), String> {
    committed(port.edit(vec![Write::Add(note("a", "title", "body"))]));
    let before = (port.real.head(), rows(&port.real));
    port.real.store().calls.borrow_mut().clear();
    let edits = [
        (vec![set("b", &[(9, "absent")])], 0),
        (vec![set("a", &[(12, "kept?")]), set("b", &[(9, "x")])], 1),
    ];
    for (writes, index) in edits {
        let answer = port.edit(writes);
        let EditDelivery::Answer(EditReply::Refused { why, .. }) = answer else {
            return Err(format!("answer {answer:?}"));
        };
        if why != (OriginRefusal::KeyMissing { index }) {
            return Err(format!("refused {why:?} at {index}"));
        }
    }
    let after = (port.real.head(), rows(&port.real));
    let calls = port.real.store().calls.borrow();
    let commits = calls.iter().filter(|c| matches!(c, Call::Commit(..)));
    match (after == before, commits.count()) {
        (true, 0) => Ok(()),
        (same, commits) => Err(format!("unchanged {same}, {commits} commits")),
    }
}

#[test]
fn origin_set_of_an_absent_key_is_refused_whole() {
    let dirs = Directories::default();
    let mut port = Seeded::new(Probe::new(store(&dirs), probe::Seed::None), Seed::None);
    absent_is_missing(&mut port).unwrap();
    assert_eq!(
        OriginRefusal::KeyMissing { index: 3 }.to_string(),
        "no row has this key at write 3. Use add or put"
    );
}

#[test]
fn seeded_origin_set_that_upserts_is_refused() {
    let dirs = Directories::default();
    let mut port = Seeded::new(Probe::new(store(&dirs), probe::Seed::None), Seed::Upserts);
    let error = absent_is_missing(&mut port).unwrap_err();
    assert!(error.starts_with("answer Answer(Committed"), "{error}");
    println!("{error}");
}

/// Each edit runs on the store and on the reference model: the same answer, the same rows.
#[test]
fn origin_set_in_one_edit_follows_the_earlier_points() {
    let dirs = Directories::default();
    let mut real = Engine::new_origin(&NOTES_SCHEMA, store(&dirs), APP, NAME).unwrap();
    let mut model = OriginInterim::admit(&NOTES_SCHEMA, APP, NAME).unwrap();
    let missing = |index| Err(OriginRefusal::KeyMissing { index });
    let cases: [(Vec<Write>, _, &[Row]); 7] = [
        (
            vec![Write::Add(note("a", "t", "b"))],
            Ok(()),
            &[note("a", "t", "b")],
        ),
        (
            vec![
                Write::Add(note("c", "t", "b")),
                set("c", &[(9, "added then set")]),
            ],
            Ok(()),
            &[note("a", "t", "b"), note("c", "added then set", "b")],
        ),
        (
            vec![
                Write::Put(note("a", "put", "put body")),
                set("a", &[(12, "then set")]),
            ],
            Ok(()),
            &[
                note("a", "put", "then set"),
                note("c", "added then set", "b"),
            ],
        ),
        (
            vec![
                set("a", &[(9, "one"), (12, "two")]),
                set("a", &[(9, "later")]),
            ],
            Ok(()),
            &[note("a", "later", "two"), note("c", "added then set", "b")],
        ),
        (
            vec![Write::Remove(key("a")), set("a", &[(9, "after remove")])],
            missing(1),
            &[note("a", "later", "two"), note("c", "added then set", "b")],
        ),
        (
            vec![
                set("c", &[(12, "set then removed")]),
                Write::Remove(key("c")),
            ],
            Ok(()),
            &[note("a", "later", "two")],
        ),
        (
            vec![set("a", &[(3, "the key")]), set("a", &[])],
            Err(OriginRefusal::InvalidWrite {
                index: 0,
                reason: Invalid::Projection,
            }),
            &[note("a", "later", "two")],
        ),
    ];
    let mut head = OriginPort::open(&mut real, APP, NAME).unwrap();
    assert_eq!(model.open(APP, NAME), Ok(head));
    for (case, (writes, outcome, expected)) in cases.into_iter().enumerate() {
        let edit = input(case as u64 + 1, head, writes);
        let answer = real.edit(edit.clone());
        assert_eq!(answer, model.edit(edit), "case {case}");
        match (answer, outcome) {
            (EditDelivery::Answer(EditReply::Committed { head: next, .. }), Ok(())) => head = next,
            (EditDelivery::Answer(EditReply::Refused { why, .. }), Err(expected)) => {
                assert_eq!(why, expected, "case {case}")
            }
            (answer, _) => panic!("case {case}: {answer:?}"),
        }
        assert_eq!(rows(&real), expected, "case {case}");
        compare(&real, &model).unwrap();
    }
}

/// The store calls and entries of an edit: what a set must spend as a put does.
fn calls(counts: Counts) -> [usize; 12] {
    let c = counts;
    [
        c.gets,
        c.ranges,
        c.seeks,
        c.gathers,
        c.returned,
        c.primary_seeks,
        c.order_reads,
        c.submitted,
        c.order_submitted,
        c.commits,
        c.strict_commits,
        c.barriers,
    ]
}

/// At 1,000 and 8,000 rows, a one-set edit costs the store what a one-put edit does:
/// one head get, one gather of the key's primary and locator, one strict commit of the
/// head and the two entries of the row.
fn set_costs_a_put(seed: Seed) -> Result<(), String> {
    for size in [1_000, 8_000] {
        let dirs = Directories::default();
        let mut port = Seeded::new(Counted::new(store(&dirs)), seed);
        for from in (0..size).step_by(8) {
            let writes = (from..from + 8)
                .map(|i| Write::Add(note(&format!("{i:05}"), "draft", "body")))
                .collect();
            committed(port.edit(writes));
        }
        port.real.store().take();
        committed(port.edit(vec![Write::Put(note("00001", "put", "body"))]));
        let put = port.real.store().take();
        committed(port.edit(vec![set("00002", &[(9, "set")])]));
        let set = port.real.store().take();
        let bound = [1, 0, 3, 1, 3, 1, 1, 3, 1, 1, 1, 0];
        if calls(set) != calls(put) || calls(put) != bound {
            return Err(format!(
                "{size} rows: set {:?}, put {:?}",
                calls(set),
                calls(put)
            ));
        }
        println!("{size} rows: a set and a put each spend {:?}", calls(set));
    }
    Ok(())
}

#[test]
fn origin_set_costs_the_store_what_a_put_does() {
    set_costs_a_put(Seed::None).unwrap();
}

#[test]
fn seeded_origin_set_that_reads_its_row_again_is_refused() {
    let error = set_costs_a_put(Seed::ReadsTwice).unwrap_err();
    assert!(error.starts_with("1000 rows: set"), "{error}");
    println!("{error}");
}

/// The set rule, stated here and not through the check the store and the model share: a
/// set names fields of the shape by number, ascending and once each, never the key's,
/// at least one, each a value of its field's kind. Every other set is `InvalidWrite` at
/// its statement's index, `Projection`, and the edit stages nothing: the put before it
/// is not kept.
#[test]
fn origin_set_refuses_each_malformed_naming_at_its_index_and_stages_nothing() {
    let dirs = Directories::default();
    let mut real = Engine::new_origin(&NOTES_SCHEMA, store(&dirs), APP, NAME).unwrap();
    let mut model = OriginInterim::admit(&NOTES_SCHEMA, APP, NAME).unwrap();
    let zero = OriginPort::open(&mut real, APP, NAME).unwrap();
    assert_eq!(model.open(APP, NAME), Ok(zero));
    let edit = input(1, zero, vec![Write::Add(note("a", "title", "body"))]);
    let head = committed(real.edit(edit.clone()));
    assert_eq!(committed(model.edit(edit)), head);
    let text = |s: &str| Value::Text(s.into());
    let malformed: [Vec<(u32, Value)>; 6] = [
        vec![(12, text("x")), (9, text("y"))],
        vec![(9, text("x")), (9, text("y"))],
        vec![],
        vec![(3, text("the key"))],
        vec![(7, text("no such field"))],
        vec![(9, Value::Number(1.0))],
    ];
    let before = snapshot(&store(&dirs));
    for (case, fields) in malformed.into_iter().enumerate() {
        let writes = vec![
            Write::Put(note("a", "staged", "staged")),
            Write::Set {
                key: key("a"),
                fields,
            },
        ];
        let edit = input(case as u64 + 2, head, writes);
        let refused = EditDelivery::Answer(EditReply::Refused {
            op: edit.op,
            why: OriginRefusal::InvalidWrite {
                index: 1,
                reason: Invalid::Projection,
            },
        });
        assert_eq!(real.edit(edit.clone()), refused, "case {case}");
        assert_eq!(model.edit(edit), refused, "case {case} on the model");
        assert_eq!(rows(&real), [note("a", "title", "body")], "case {case}");
        assert_eq!(snapshot(&store(&dirs)), before, "case {case} staged");
        compare(&real, &model).unwrap();
    }
}

/// A set stamps the row it writes with the new head's sequence, as a put does.
#[test]
fn origin_set_stamps_its_row_with_the_new_head() {
    use exact_collection::storage::{primary_key, PrimaryRecord};
    let dirs = Directories::default();
    let mut engine = Engine::new_origin(&NOTES_SCHEMA, store(&dirs), APP, NAME).unwrap();
    let zero = OriginPort::open(&mut engine, APP, NAME).unwrap();
    let edit = input(1, zero, vec![Write::Add(note("a", "title", "body"))]);
    let one = committed(engine.edit(edit));
    let two = committed(engine.edit(input(2, one, vec![set("a", &[(12, "set")])])));
    assert_eq!((one.seq, two.seq), (1, 2));
    let raw = engine.into_store();
    let primary = primary_key(&NOTES, &key("a")).unwrap();
    let record = PrimaryRecord::decode(&raw.get(&primary).unwrap().unwrap(), None).unwrap();
    assert_eq!(
        record.stamp, two.seq,
        "the set's row is stamped at its head"
    );
    assert_eq!(record.body, note("a", "title", "set"));
}
