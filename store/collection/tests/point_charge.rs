#[allow(dead_code)]
#[path = "model/counted.rs"]
mod counted;

use std::path::Path;

use counted::{Counted, Counts};
use exact_collection::Engine;
use exact_collection_api::{
    ApplyReply, Batch, Collection, Coverage, Cut, Delta, DeltaEdit, Descriptor, Durability, Field,
    Holding, Mark, Projection, Refusal, Row, Scalar, Source, SourceState, Span, Value, APART,
};
use exact_store_api::StoreDirectory;
use exact_store_memory::{Directories, Memory};

const COLLECTION: u32 = 1;
const SOURCE: u32 = 3;
const HEAD: usize = 24;
const SOURCES: &[Source<'_>] = &[Source {
    id: SOURCE,
    collections: &[COLLECTION],
}];

fn field(number: u32, scalar: Scalar) -> Field {
    Field {
        number,
        scalar,
        nullable: false,
        apart: None,
    }
}

fn projection(field: u32, descending: bool) -> Projection {
    Projection { field, descending }
}

fn collection<'a>(
    fields: &'a [Field],
    primary: &'a [u32],
    order: &'a [Projection],
) -> Collection<'a> {
    Collection {
        id: COLLECTION,
        holding: Holding::Resident,
        shape: 1,
        version: 1,
        fields,
        primary,
        order,
        prefix_len: 0,
    }
}

fn row(fields: impl Into<Vec<Value>>) -> Row {
    Row {
        shape: 1,
        version: 1,
        fields: fields.into(),
    }
}

fn text(value: &str) -> Value {
    Value::Text(value.into())
}

struct Applies<'a> {
    engine: Engine<'a, Counted<Memory>>,
    seq: u64,
}

impl<'a> Applies<'a> {
    fn new(schema: &'a Descriptor<'a>) -> Self {
        let memory = Directories::default()
            .open(Path::new("point-charge"), 1)
            .unwrap();
        Self {
            engine: Engine::new(schema, Counted::new(memory)).unwrap(),
            seq: 1,
        }
    }

    fn apply(&mut self, edits: impl IntoIterator<Item = DeltaEdit>) -> (ApplyReply, Counts) {
        let input = Batch {
            source: SOURCE,
            seq: self.seq,
            state: SourceState::Keep,
            durability: Durability::Strict,
            deltas: edits
                .into_iter()
                .map(|edit| Delta {
                    collection: COLLECTION,
                    edit,
                })
                .collect(),
        };
        self.engine.store().take();
        let reply = self.engine.source_grant_for(SOURCE, 1).apply(&input);
        self.seq += 1;
        (reply, self.engine.store().take())
    }

    fn charged(
        &mut self,
        fixture: &str,
        step: &str,
        edits: impl IntoIterator<Item = DeltaEdit>,
        expected: usize,
    ) {
        let (reply, observed) = self.apply(edits);
        assert!(
            matches!(reply, ApplyReply::Accepted(_)),
            "{fixture}, {step}: {reply:?}"
        );
        assert_eq!(observed.commits, 1, "{fixture}, {step}: commit count");
        assert_eq!(observed.submitted_bytes, expected, "{fixture}, {step}");
    }
}

fn byte_lengths(bytes: &[u8]) -> (usize, usize) {
    let n = bytes.len();
    let z = bytes.iter().filter(|&&byte| byte == 0).count();
    (n + z + 2, n + 5)
}

// Widths in a key component and in a record field, respectively.
fn lengths(field: &Field, value: &Value) -> (usize, usize) {
    match (field.scalar, value) {
        (Scalar::Text, Value::Text(value)) => byte_lengths(value.as_bytes()),
        (Scalar::Bytes, Value::Bytes(value)) => byte_lengths(value),
        (Scalar::Boolean, Value::Boolean(_)) => (1, 2),
        (Scalar::Number, Value::Number(_))
        | (Scalar::Signed, Value::Signed(_))
        | (Scalar::Unsigned, Value::Unsigned(_)) => (8, 9),
        (_, Value::Null) if field.nullable => (0, 1),
        _ => panic!("field {} has the wrong fixture value", field.number),
    }
}

fn slot(declaration: &Collection<'_>, number: u32) -> usize {
    declaration
        .fields
        .iter()
        .position(|field| field.number == number)
        .unwrap()
}

struct Charge<'a> {
    e: usize,
    o: usize,
    wk: usize,
    wo: usize,
    s: usize,
    apart: Option<&'a [u8]>,
}

fn charge<'a>(declaration: &Collection<'_>, row: &'a Row) -> Charge<'a> {
    let widths = |number| {
        let index = slot(declaration, number);
        lengths(&declaration.fields[index], &row.fields[index])
    };
    let sum = |(a, b), (c, d)| (a + c, b + d);
    let (e, wk) = declaration
        .primary
        .iter()
        .copied()
        .map(widths)
        .fold((0, 0), sum);
    // The prefix is part of the order projection and contributes to both widths.
    let (o, wo) = declaration
        .order
        .iter()
        .map(|p| widths(p.field))
        .fold((0, 0), sum);
    let mut s = 16;
    let mut apart = None;
    for (field, value) in declaration.fields.iter().zip(&row.fields) {
        let (_, wire) = lengths(field, value);
        s += wire;
        if field.apart.is_some() && *value != Value::Null {
            let bytes = match value {
                Value::Text(value) => value.as_bytes(),
                Value::Bytes(value) => value,
                _ => panic!("expected text or bytes stored apart"),
            };
            s += 12;
            s -= bytes.len();
            apart = Some(bytes);
        }
    }
    Charge {
        e,
        o,
        wk,
        wo,
        s,
        apart,
    }
}

impl Charge<'_> {
    fn primary_put(&self) -> usize {
        46 + self.e + self.s + 2 * self.wk + self.wo
    }

    fn primary_delete(&self) -> usize {
        13 + self.e
    }

    fn order_entry(&self) -> usize {
        27 + self.e + self.o
    }

    fn field_delete(&self) -> usize {
        17 + self.e
    }

    fn field_edit(&self, previous: Option<&Self>) -> usize {
        let previous = previous.and_then(|charge| charge.apart);
        // The distinct payloads in these fixtures have distinct summaries.
        match self.apart {
            Some(bytes) if Some(bytes) != previous => self.field_delete() + bytes.len(),
            None if previous.is_some() => self.field_delete(),
            _ => 0,
        }
    }
}

fn check_points(name: &str, declaration: &Collection<'_>, puts: &[(&str, Row)]) {
    let schema = Descriptor {
        sources: SOURCES,
        collections: std::slice::from_ref(declaration),
    };
    let mut applies = Applies::new(&schema);
    let mut previous: Option<(&Row, Charge<'_>)> = None;
    for (step, row) in puts {
        let next = charge(declaration, row);
        let order_entries = match &previous {
            None => next.order_entry(),
            Some((before, old))
                if declaration.order.iter().any(|p| {
                    let i = slot(declaration, p.field);
                    before.fields[i] != row.fields[i]
                }) =>
            {
                next.order_entry() + old.order_entry()
            }
            Some(_) => 0,
        };
        let old = previous.as_ref().map(|(_, old)| old);
        applies.charged(
            name,
            step,
            [DeltaEdit::Put(row.clone())],
            HEAD + next.primary_put() + order_entries + next.field_edit(old),
        );
        previous = Some((row, next));
    }

    let (row, charge) = previous.unwrap();
    let key = declaration
        .primary
        .iter()
        .map(|&field| row.fields[slot(declaration, field)].clone())
        .collect::<Vec<_>>();
    let apart_delete = if declaration.fields.iter().any(|field| field.apart.is_some()) {
        charge.field_delete()
    } else {
        0
    };
    applies.charged(
        name,
        "remove existing row",
        [DeltaEdit::Remove(key.clone())],
        HEAD + charge.primary_delete() + charge.order_entry() + apart_delete,
    );
    applies.charged(
        name,
        "remove absent row",
        [DeltaEdit::Remove(key)],
        HEAD + apart_delete,
    );
}

#[test]
fn empty_apply_charges_only_the_source_head() {
    let fields = [field(1, Scalar::Boolean)];
    let schema = Descriptor {
        sources: SOURCES,
        collections: &[collection(&fields, &[1], &[])],
    };
    Applies::new(&schema).charged("source head", "no edit", [], HEAD);
}

#[test]
fn two_point_edits_share_one_source_head() {
    let fields = [field(1, Scalar::Boolean)];
    let declaration = collection(&fields, &[1], &[]);
    let schema = Descriptor {
        sources: SOURCES,
        collections: std::slice::from_ref(&declaration),
    };
    let rows = [row([Value::Boolean(false)]), row([Value::Boolean(true)])];
    let charges = rows.iter().map(|row| {
        let charge = charge(&declaration, row);
        charge.primary_put() + charge.order_entry()
    });
    let expected = HEAD + charges.sum::<usize>();
    Applies::new(&schema).charged(
        "source head",
        "two new rows",
        rows.map(DeltaEdit::Put),
        expected,
    );
}

#[test]
fn text_key_and_order_count_escapes_in_e_and_o() {
    let fields = [
        field(10, Scalar::Text),
        field(20, Scalar::Text),
        Field {
            nullable: true,
            ..field(30, Scalar::Text)
        },
    ];
    for (name, descending, key) in [
        ("plain text key, ascending text order", false, "key"),
        ("zero in text key, ascending text order", false, "k\0y"),
        ("plain text key, descending text order", true, "key"),
        ("zero in text key, descending text order", true, "k\0y"),
    ] {
        let order = [projection(20, descending)];
        let make = |ordered, body| row([text(key), text(ordered), body]);
        // Equal-length primary strings have unequal E and equal Wk. The
        // distinct order field changes both O and Wo on a move.
        check_points(
            name,
            &collection(&fields, &[10], &order),
            &[
                ("new row", make("é\0", Value::Null)),
                (
                    "same position, changed inline body",
                    make("é\0", text("body")),
                ),
                ("move to longer order", make("a\0\0z", text("body"))),
            ],
        );
    }
}

#[test]
fn text_order_at_the_combined_key_limit() {
    let fields = [field(1, Scalar::Text), field(2, Scalar::Text)];
    for (name, descending) in [
        ("largest ascending text order", false),
        ("largest descending text order", true),
    ] {
        let order = [projection(2, descending)];
        let declaration = collection(&fields, &[1], &order);
        let make = |ordered: &str| row([text("k\0y"), text(ordered)]);
        let largest = "\0".repeat(497) + "x";
        let at_limit = make(&largest);
        let size = charge(&declaration, &at_limit);
        assert_eq!(size.e + size.o, 1_003, "{name}");
        check_points(
            name,
            &declaration,
            &[
                ("new row at the limit", at_limit.clone()),
                ("same position at the limit", at_limit.clone()),
                ("move from the limit", make("y")),
                ("move back to the limit", at_limit),
            ],
        );

        let schema = Descriptor {
            sources: SOURCES,
            collections: std::slice::from_ref(&declaration),
        };
        let over_limit = make(&(largest + "x"));
        let size = charge(&declaration, &over_limit);
        assert_eq!(size.e + size.o, 1_004, "{name}");
        let (reply, observed) = Applies::new(&schema).apply([DeltaEdit::Put(over_limit)]);
        assert!(
            matches!(reply, ApplyReply::Refused(Refusal::WrongKey)),
            "{name}: {reply:?}"
        );
        assert_eq!(observed.commits, 0, "{name}: commit past the key limit");
    }
}

#[test]
fn compound_key_and_order_count_each_scalar_component() {
    let fields = [
        field(1, Scalar::Bytes),
        field(2, Scalar::Unsigned),
        field(3, Scalar::Number),
        field(4, Scalar::Boolean),
    ];
    let order = [projection(3, true), projection(4, false)];
    let make = |number, bit| {
        row([
            Value::Bytes(vec![0, 255, 0]),
            Value::Unsigned(9),
            Value::Number(number),
            Value::Boolean(bit),
        ])
    };
    check_points(
        "bytes and unsigned key, number and boolean order",
        &collection(&fields, &[2, 1], &order),
        &[
            ("new row", make(-2.0, false)),
            ("same position", make(-2.0, false)),
            ("move by number", make(3.0, false)),
            ("move by boolean", make(3.0, true)),
        ],
    );
}

#[test]
fn scoped_order_counts_prefix_and_suffix() {
    let fields = [
        field(1, Scalar::Boolean),
        field(2, Scalar::Text),
        field(3, Scalar::Signed),
    ];
    let order = [projection(2, false), projection(3, true)];
    let declaration = Collection {
        holding: Holding::Scoped,
        prefix_len: 1,
        ..collection(&fields, &[1], &order)
    };
    let make = |prefix, suffix| row([Value::Boolean(false), text(prefix), Value::Signed(suffix)]);
    check_points(
        "escaped text prefix and signed suffix",
        &declaration,
        &[
            ("new row under prefix", make("p\0", 1)),
            ("same position under prefix", make("p\0", 1)),
            ("move within prefix", make("p\0", 2)),
            ("move across prefixes", make("other", 2)),
        ],
    );
}

#[test]
fn same_position_in_a_new_generation_replaces_the_order_entry() {
    let fields = [field(1, Scalar::Boolean), field(2, Scalar::Text)];
    let order = [projection(2, false)];
    let declaration = Collection {
        holding: Holding::Windowed,
        ..collection(&fields, &[1], &order)
    };
    let schema = Descriptor {
        sources: SOURCES,
        collections: std::slice::from_ref(&declaration),
    };
    let mut applies = Applies::new(&schema);
    let before = row([Value::Boolean(false), text("ordered")]);
    let old = charge(&declaration, &before);
    let primary = HEAD + old.primary_put();
    let name = "same position across generations";
    applies.charged(
        name,
        "new row",
        [DeltaEdit::Put(before.clone())],
        primary + old.order_entry(),
    );
    // The hole sets up a new generation for the subsequent point edit.
    let (reply, _) = applies.apply([DeltaEdit::Mark(Mark {
        span: Span {
            prefix: Vec::new(),
            lo: Cut::Low,
            hi: Cut::High,
        },
        coverage: Coverage::Hole,
    })]);
    assert!(
        matches!(reply, ApplyReply::Accepted(_)),
        "{name}: {reply:?}"
    );
    applies.charged(
        name,
        "same position, new generation",
        [DeltaEdit::Put(before.clone())],
        primary + 2 * old.order_entry(),
    );
    applies.charged(
        name,
        "same position and generation",
        [DeltaEdit::Put(before.clone())],
        primary,
    );
    let moved = row([Value::Boolean(false), text("next order")]);
    let next = charge(&declaration, &moved);
    applies.charged(
        name,
        "move in the new generation",
        [DeltaEdit::Put(moved.clone())],
        HEAD + next.primary_put() + next.order_entry() + old.order_entry(),
    );
    let key = [Value::Boolean(false)];
    applies.charged(
        name,
        "remove existing row",
        [DeltaEdit::Remove(key.to_vec())],
        HEAD + next.primary_delete() + next.order_entry(),
    );
    applies.charged(
        name,
        "remove absent row",
        [DeltaEdit::Remove(key.to_vec())],
        HEAD,
    );
}

#[test]
fn apart_field_charges_summary_and_only_submitted_field_edits() {
    let fields = [
        field(1, Scalar::Boolean),
        field(2, Scalar::Boolean),
        Field {
            nullable: true,
            apart: APART,
            ..field(3, Scalar::Text)
        },
    ];
    let order = [projection(2, false)];
    let declaration = collection(&fields, &[1], &order);
    let make = |order, apart| row([Value::Boolean(false), Value::Boolean(order), apart]);
    for (name, value) in [
        ("null field apart", Value::Null),
        ("empty field apart", text("")),
        ("non-empty field apart", text("a\0")),
    ] {
        check_points(
            name,
            &declaration,
            &[
                ("new row", make(false, value.clone())),
                ("same position and field", make(false, value.clone())),
                ("move with unchanged field", make(true, value)),
            ],
        );
    }
    check_points(
        "changing field apart",
        &declaration,
        &[
            ("new row with null", make(false, Value::Null)),
            ("same position, null to empty", make(false, text(""))),
            ("same position, change length", make(false, text("a\0"))),
            (
                "same position, change hash at equal length",
                make(false, text("b\0")),
            ),
            (
                "move and change hash at equal length",
                make(true, text("c\0")),
            ),
            ("same position, make field null", make(true, Value::Null)),
            ("move and put field", make(false, text("d\0"))),
            ("move and make field null", make(true, Value::Null)),
        ],
    );
}
