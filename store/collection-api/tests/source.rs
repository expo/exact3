use exact_collection_api::source::{Kind, Plan, PlanRefusal, Refusal, View};
use exact_collection_api::*;
use std::alloc::{GlobalAlloc, Layout as AllocLayout, System};
use std::cell::Cell;
use std::collections::LinkedList;
use std::hint::black_box;

enum Input {
    List(Vec<Input>),
    Record(Vec<Input>),
    Option(Option<Box<Input>>),
    Text(String),
    Boolean(bool),
}

#[derive(Clone, Copy)]
struct Borrowed<'a>(&'a Input);

impl<'a> View<'a> for Borrowed<'a> {
    fn list(self) -> Option<impl Iterator<Item = Self>> {
        match self.0 {
            Input::List(items) => Some(items.iter().map(Self)),
            _ => None,
        }
    }

    fn record(self) -> Option<impl Iterator<Item = Self>> {
        match self.0 {
            Input::Record(fields) => Some(fields.iter().map(Self)),
            _ => None,
        }
    }

    fn option(self) -> Option<Option<Self>> {
        match self.0 {
            Input::Option(value) => Some(value.as_deref().map(Self)),
            _ => None,
        }
    }

    fn text(self) -> Option<&'a str> {
        match self.0 {
            Input::Text(text) => Some(text),
            _ => None,
        }
    }

    fn boolean(self) -> Option<bool> {
        match self.0 {
            Input::Boolean(value) => Some(*value),
            _ => None,
        }
    }
}

#[derive(Default)]
struct Visits {
    rows: Cell<usize>,
    fields: Cell<usize>,
}

#[derive(Clone, Copy)]
enum Counted<'a> {
    List(&'a LinkedList<Input>, &'a Visits),
    Record(&'a Input, &'a Visits),
    Field(Borrowed<'a>),
}

impl<'a> View<'a> for Counted<'a> {
    fn list(self) -> Option<impl Iterator<Item = Self>> {
        let Self::List(rows, visits) = self else {
            return None;
        };
        let mut rows = rows.iter();
        // This adapter can yield items without promising a count.
        Some(std::iter::from_fn(move || {
            rows.next().map(|row| {
                visits.rows.set(visits.rows.get() + 1);
                Self::Record(row, visits)
            })
        }))
    }

    fn record(self) -> Option<impl Iterator<Item = Self>> {
        let Self::Record(input, visits) = self else {
            return None;
        };
        Borrowed(input).record().map(|fields| {
            fields.map(move |field| {
                visits.fields.set(visits.fields.get() + 1);
                Self::Field(field)
            })
        })
    }

    fn option(self) -> Option<Option<Self>> {
        match self {
            Self::Field(input) => input.option().map(|value| value.map(Self::Field)),
            _ => None,
        }
    }

    fn text(self) -> Option<&'a str> {
        match self {
            Self::Field(input) => input.text(),
            _ => None,
        }
    }

    fn boolean(self) -> Option<bool> {
        match self {
            Self::Field(input) => input.boolean(),
            _ => None,
        }
    }
}

fn text(value: impl Into<String>) -> Input {
    Input::Text(value.into())
}

fn some(value: Input) -> Input {
    Input::Option(Some(Box::new(value)))
}

const NONE: Input = Input::Option(None);

const fn field(number: u32, scalar: Scalar, nullable: bool) -> Field {
    Field {
        number,
        scalar,
        nullable,
        apart: None,
    }
}

const QUESTION_FIELDS: [Field; 8] = [
    field(19, Scalar::Number, false),
    field(8, Scalar::Text, false),
    field(16, Scalar::Text, true),
    field(6, Scalar::Number, false),
    field(30, Scalar::Number, false),
    field(2, Scalar::Number, false),
    field(44, Scalar::Text, false),
    field(1, Scalar::Boolean, false),
];

const QUESTION: Collection<'static> = Collection {
    id: 21,
    holding: Holding::Windowed,
    shape: 42,
    version: 3,
    fields: &QUESTION_FIELDS,
    primary: &[19],
    order: &[Projection {
        field: 6,
        descending: true,
    }],
    prefix_len: 0,
};

fn row(fields: Vec<Value>) -> Row {
    Row {
        shape: QUESTION.shape,
        version: QUESTION.version,
        fields,
    }
}

fn refusal(row: Option<usize>, field: Option<u32>, kind: Kind) -> Refusal {
    Refusal { row, field, kind }
}

fn convert_one(scalar: Scalar, raw: &str) -> Result<Value, Refusal> {
    let descriptor = Collection {
        fields: &[field(19, scalar, false)],
        order: &[],
        ..QUESTION
    };
    let plan = Plan::new(&descriptor).unwrap();
    let input = Input::List(vec![Input::Record(vec![text(raw)])]);
    plan.convert(Borrowed(&input))
        .map(|mut rows| rows.remove(0).fields.remove(0))
}

#[test]
fn seeded_exact_numbers() {
    use Scalar::{Number, Signed, Unsigned};
    let unsigned = [
        ("1e3", Some(1000)),
        ("1.0", Some(1)),
        ("12000E-003", Some(12)),
        ("0.0002e+004", Some(2)),
        ("-0", Some(0)),
        ("-0.00e999999999", Some(0)),
        ("18446744073709551615", Some(u64::MAX)),
        ("184467440737095516150e-1", Some(u64::MAX)),
        ("18446744073709551616", None),
        ("-1", None),
        ("12.50", None),
        ("1e-1", None),
        ("1e999999999", None),
        ("1e-999999999", None),
    ];
    let signed = [
        ("1e3", Some(1000)),
        ("-1.0", Some(-1)),
        ("-0", Some(0)),
        ("-9223372036854775808", Some(i64::MIN)),
        ("-922337203685477580.8e1", Some(i64::MIN)),
        ("9223372036854775807", Some(i64::MAX)),
        ("9223372036854775808", None),
        ("-9223372036854775809", None),
        ("-12.50", None),
    ];
    let binary = [
        ("9007199254740993", None),
        ("9007199254740993.0", None),
        ("90071992547409930e-1", None),
        ("9007199254740992", Some(9007199254740992.0)),
        ("1e3", Some(1000.0)),
        ("12.50", Some(12.5)),
        ("0.1", Some(0.1)),
        ("9007199254740992.1", Some(9007199254740992.0)),
        ("1e22", Some(1e22)),
        ("1e23", None),
        ("18446744073709551615", None),
        ("18446744073709551616", Some(18446744073709551616.0)),
        (
            "340282366920938463463374607431768211456",
            Some(2f64.powi(128)),
        ),
        ("340282366920938463463374607431768211457", None),
        ("1.7976931348623157e308", None),
        ("1e400", None),
        ("1e999999999", None),
        ("1e-999999999", Some(0.0)),
        ("-0", Some(0.0)),
        ("-1e-400", Some(0.0)),
        ("2e-324", Some(0.0)),
        ("3e-324", Some(f64::from_bits(1))),
        ("NaN", None),
        ("Infinity", None),
    ];
    let inexact = refusal(Some(0), Some(19), Kind::InexactNumber);
    for (raw, expected) in unsigned {
        assert_eq!(
            convert_one(Unsigned, raw),
            expected.map(Value::Unsigned).ok_or(inexact),
            "{raw}"
        );
    }
    for (raw, expected) in signed {
        assert_eq!(
            convert_one(Signed, raw),
            expected.map(Value::Signed).ok_or(inexact),
            "{raw}"
        );
    }
    for (raw, expected) in binary {
        let actual = convert_one(Number, raw);
        assert_eq!(actual, expected.map(Value::Number).ok_or(inexact), "{raw}");
        if let Ok(Value::Number(n)) = actual {
            assert_eq!(n.to_bits(), expected.unwrap().to_bits(), "{raw}");
        }
    }

    // The integer at the upper end of binary64, given by its exact decimal expansion.
    let max = concat!(
        "179769313486231570814527423731704356798070567525844996598917476803",
        "157260780028538760589558632766878171540458953514382464234321326889",
        "464182768467546703537516986049910576551282076245490090389328944075",
        "868508455133942304583236903222948165808559332123348274797826204144",
        "723168738177180919299881250404026184124858368"
    );
    assert_eq!(convert_one(Number, max), Ok(Value::Number(f64::MAX)));

    let midpoint = "1.00000000000000011102230246251565404236316680908203125";
    let at = format!("{midpoint}{}", "0".repeat(4_096));
    let above = format!("{at}1");
    assert_eq!(convert_one(Number, &at), Ok(Value::Number(1.0)));
    assert_eq!(
        convert_one(Number, &above),
        Ok(Value::Number(f64::from_bits(1.0f64.to_bits() + 1)))
    );
}

#[test]
fn seeded_one_edit_number_lexemes_are_refused() {
    let edits = [
        ("0", ""),
        ("0", "+0"),
        ("1", "01"),
        ("-0", "-00"),
        ("1", " 1"),
        ("1", "1\n"),
        ("1.0", ".0"),
        ("1.0", "1."),
        ("1.0", "1..0"),
        ("0e1", "0e"),
        ("0e1", "0eX"),
        ("0e+1", "0e+"),
        ("0e-1", "0e--1"),
        ("0e-1", "0e-."),
        ("0e1", "0ee1"),
        ("0", "０"),
    ];
    let expected = Err(refusal(Some(0), Some(19), Kind::InexactNumber));
    let mut admitted = Vec::new();
    for (number, edited) in edits {
        for scalar in [Scalar::Unsigned, Scalar::Signed, Scalar::Number] {
            assert!(convert_one(scalar, number).is_ok(), "{number:?} {scalar:?}");
            let actual = convert_one(scalar, edited);
            if actual != expected {
                admitted.push((number, edited, scalar, actual));
            }
        }
    }
    assert!(admitted.is_empty(), "{admitted:?}");
    for scalar in [Scalar::Unsigned, Scalar::Signed, Scalar::Number] {
        assert_eq!(convert_one(scalar, "0eBAD"), expected);
    }
}

#[test]
fn seeded_plan_refusals_name_fields() {
    fn plan(
        fields: &[Field],
        primary: &[u32],
        order: &[Projection],
        prefix_len: usize,
    ) -> Option<PlanRefusal> {
        Plan::new(&Collection {
            fields,
            primary,
            order,
            prefix_len,
            ..QUESTION
        })
        .err()
    }
    assert_eq!(
        plan(&[field(19, Scalar::Bytes, false)], &[19], &[], 0),
        Some(PlanRefusal::Bytes(19))
    );
    assert_eq!(
        plan(&[field(19, Scalar::Text, true)], &[19], &[], 0),
        Some(PlanRefusal::NullableProjection(19))
    );
    assert_eq!(
        plan(QUESTION.fields, &[4], &[], 0),
        Some(PlanRefusal::MissingProjection(4))
    );
    assert_eq!(
        plan(QUESTION.fields, &[], &[], 0),
        Some(PlanRefusal::EmptyPrimary)
    );
    assert_eq!(
        plan(QUESTION.fields, &[19], QUESTION.order, 2),
        Some(PlanRefusal::InvalidPrefix)
    );
}

#[test]
fn plan_outlives_locally_built_collection() {
    fn prepare(key: u32) -> Plan {
        let fields = [
            field(key, Scalar::Signed, false),
            field(6, Scalar::Boolean, false),
        ];
        let primary = [key];
        let order = [Projection {
            field: 6,
            descending: true,
        }];
        let collections = [Collection {
            fields: &fields,
            primary: &primary,
            order: &order,
            ..QUESTION
        }];
        one_source(&collections).validate().unwrap();
        Plan::new(&collections[0]).unwrap()
    }

    let plan = prepare(19);
    let input = Input::List(vec![Input::Record(vec![text("7"), Input::Boolean(true)])]);
    assert_eq!(
        plan.convert(Borrowed(&input)),
        Ok(vec![row(vec![Value::Signed(7), Value::Boolean(true)])])
    );
}

fn question(id: impl Into<String>, owner: Input) -> Vec<Input> {
    vec![
        text(id),
        text("A question about exact number text"),
        owner,
        text("1700000000"),
        text("12"),
        text("-5"),
        text("https://feed.example/questions/1"),
        Input::Boolean(false),
    ]
}

#[test]
fn seeded_repeated_key_names_the_later_row() {
    let plan = Plan::new(&QUESTION).unwrap();
    for (first, spelling) in [
        ("1", "1.0"),
        ("1", "1e0"),
        ("0", "-0.0"),
        ("0.1", "0.100000000000000001"),
    ] {
        let reply = Input::List(vec![
            Input::Record(question(first, NONE)),
            Input::Record(question("2", NONE)),
            Input::Record(question(spelling, some(text("Another owner")))),
        ]);
        let (result, meter) = measured(|| plan.convert(Borrowed(&reply)));
        assert_eq!(result, Err(refusal(Some(2), Some(19), Kind::RepeatedKey)));
        assert_eq!(meter.live, 0, "{meter:?}");
    }
}

#[test]
fn seeded_repeat_precedes_a_later_number_refusal() {
    let collection = Collection {
        fields: &[field(19, Scalar::Signed, false)],
        order: &[],
        ..QUESTION
    };
    let plan = Plan::new(&collection).unwrap();
    let reply = Input::List(
        ["1", "1.0", "1.5"]
            .into_iter()
            .map(|value| Input::Record(vec![text(value)]))
            .collect(),
    );
    assert_eq!(
        plan.convert(Borrowed(&reply)),
        Err(refusal(Some(1), Some(19), Kind::RepeatedKey))
    );
}

#[test]
fn seeded_understated_list_hint_keeps_every_row() {
    let rows = [
        Input::Record(question("7", NONE)),
        Input::Record(question("8", NONE)),
    ]
    .into_iter()
    .collect();
    let visits = Visits::default();
    let plan = Plan::new(&QUESTION).unwrap();
    let input = Counted::List(&rows, &visits);
    assert_eq!(input.list().unwrap().size_hint(), (0, None));
    let converted = plan.convert(input).unwrap();
    let keys: Vec<_> = converted.iter().map(|row| &row.fields[0]).collect();
    assert_eq!(keys, [&Value::Number(7.0), &Value::Number(8.0)]);
    assert_eq!(visits.rows.get(), 2);
}

#[test]
fn seeded_forward_view_visits_each_node_once() {
    let plan = Plan::new(&QUESTION).unwrap();
    let mut counts = Vec::new();
    for size in [128, 256, 1_024] {
        let rows = (0..size)
            .map(|i| Input::Record(question(i.to_string(), NONE)))
            .collect();
        let visits = Visits::default();
        let converted = plan.convert(Counted::List(&rows, &visits)).unwrap();
        assert_eq!(converted.len(), size);
        counts.push((size, visits.rows.get(), visits.fields.get()));
    }
    assert!(
        counts
            .iter()
            .all(|&(size, rows, fields)| rows == size && fields == size * QUESTION_FIELDS.len()),
        "{counts:?}"
    );
}

#[test]
fn seeded_extra_field_reads_only_the_first_extra() {
    let plan = Plan::new(&QUESTION).unwrap();
    for key in ["7", "bad"] {
        let mut fields = question(key, NONE);
        fields.extend([NONE, NONE]);
        let rows = [Input::Record(fields)].into_iter().collect();
        let visits = Visits::default();
        assert_eq!(
            plan.convert(Counted::List(&rows, &visits)),
            Err(refusal(Some(0), None, Kind::Case))
        );
        assert_eq!(visits.fields.get(), QUESTION_FIELDS.len() + 1);
    }
}

#[test]
fn seeded_second_row_repeat_bounds_reads_and_allocations() {
    let collection = Collection {
        fields: &[
            field(19, Scalar::Signed, false),
            field(8, Scalar::Text, false),
        ],
        order: &[],
        ..QUESTION
    };
    let plan = Plan::new(&collection).unwrap();
    const BODY_BYTES: usize = 8 * 1024;
    let mut counts = Vec::new();
    for size in [2, 2_048] {
        let rows = (0..size)
            .map(|_| Input::Record(vec![text("7"), text("b".repeat(BODY_BYTES))]))
            .collect();
        let visits = Visits::default();
        let (result, meter) = measured(|| plan.convert(Counted::List(&rows, &visits)));
        assert_eq!(result, Err(refusal(Some(1), Some(19), Kind::RepeatedKey)));
        counts.push((size, visits.rows.get(), meter));
    }
    assert!(
        counts.iter().all(|(_, reads, meter)| {
            *reads == 2 && meter.bytes <= 2 * BODY_BYTES + 2_048 && meter.live == 0
        }),
        "{counts:?}"
    );
}

#[test]
fn seeded_absent_and_null_become_one_value() {
    let plan = Plan::new(&QUESTION).unwrap();
    // The view already represents absent and explicit null as the same option.
    let reply = Input::List(vec![
        Input::Record(question("1", NONE)),
        Input::Record(question("2", NONE)),
        Input::Record(question("3", some(text("An owner")))),
    ]);
    let rows = plan.convert(Borrowed(&reply)).unwrap();
    assert_eq!(rows[0].fields[2], Value::Null);
    assert_eq!(rows[1].fields[2], Value::Null);
    assert_eq!(rows[2].fields[2], Value::Text("An owner".into()));
    let mut fields = question("1", NONE);
    fields[1] = NONE;
    let reply = Input::List(vec![Input::Record(fields)]);
    assert_eq!(
        plan.convert(Borrowed(&reply)),
        Err(refusal(Some(0), Some(8), Kind::Case))
    );

    let mut fields = QUESTION_FIELDS;
    fields[3] = field(6, Scalar::Unsigned, true);
    fields[4] = field(30, Scalar::Signed, true);
    fields[5] = field(2, Scalar::Number, true);
    fields[7] = field(1, Scalar::Boolean, true);
    let collection = Collection {
        fields: &fields,
        order: &[],
        ..QUESTION
    };
    let plan = Plan::new(&collection).unwrap();
    let mut empty = question("1", NONE);
    let mut present = question("2", some(text("Owner")));
    for slot in [3, 4, 5, 7] {
        empty[slot] = NONE;
        present[slot] = some(std::mem::replace(&mut present[slot], NONE));
    }
    let input = Input::List(vec![Input::Record(empty), Input::Record(present)]);
    let rows = plan.convert(Borrowed(&input)).unwrap();
    assert_eq!(
        rows[0].fields[3..6],
        [Value::Null, Value::Null, Value::Null]
    );
    assert_eq!(rows[0].fields[7], Value::Null);
    assert_eq!(
        rows[1].fields[3..6],
        [
            Value::Unsigned(1700000000),
            Value::Signed(12),
            Value::Number(-5.0),
        ]
    );
    assert_eq!(rows[1].fields[7], Value::Boolean(false));
}

fn page(rows: Vec<Row>) -> Delta {
    let page = Page {
        ticket: Ticket {
            grant: 1,
            source: 11,
            collection: QUESTION.id,
            span: Span {
                prefix: Vec::new(),
                lo: Cut::Low,
                hi: Cut::High,
            },
            captured_seq: 0,
            nonce: 1,
        },
        served_position: None,
        rows,
    };
    Delta {
        collection: QUESTION.id,
        edit: DeltaEdit::Replace(page),
    }
}

fn one_source<'a>(collections: &'a [Collection<'a>]) -> Descriptor<'a> {
    Descriptor {
        sources: &[Source {
            id: 11,
            collections: &[QUESTION.id],
        }],
        collections,
    }
}

#[test]
fn seeded_descriptor_validation_owns_field_uniqueness() {
    let collections = [Collection {
        fields: &[
            field(19, Scalar::Signed, false),
            field(19, Scalar::Text, false),
        ],
        order: &[],
        ..QUESTION
    }];
    assert_eq!(
        one_source(&collections).validate(),
        Err(DescriptorError::DuplicateField(QUESTION.id, 19))
    );
}

#[test]
fn seeded_nullable_order_is_refused_by_plan_and_port() {
    let collections = [Collection {
        fields: &[
            field(19, Scalar::Signed, false),
            field(6, Scalar::Text, true),
        ],
        ..QUESTION
    }];
    assert_eq!(
        Plan::new(&collections[0]).err(),
        Some(PlanRefusal::NullableProjection(6))
    );
    let row = row(vec![Value::Signed(1), Value::Text("present".into())]);
    assert_eq!(
        page(vec![row]).validate(&one_source(&collections)),
        Err(Invalid::Projection)
    );
}

#[test]
fn seeded_mixed_prefixes_convert_but_only_matching_rows_fit_the_ticket() {
    let collections = [Collection {
        holding: Holding::Scoped,
        fields: &[
            field(19, Scalar::Signed, false),
            field(6, Scalar::Text, false),
        ],
        prefix_len: 1,
        ..QUESTION
    }];
    let descriptor = one_source(&collections);
    descriptor.validate().unwrap();
    let plan = Plan::new(&collections[0]).unwrap();
    let reply = Input::List(vec![
        Input::Record(vec![text("1"), text("A")]),
        Input::Record(vec![text("2"), text("B")]),
    ]);
    let rows = plan.convert(Borrowed(&reply)).unwrap();
    assert_eq!(rows.len(), 2);
    assert_eq!(
        page(rows.clone()).validate(&descriptor),
        Err(Invalid::Projection)
    );
    for (index, prefix) in ["A", "B"].into_iter().enumerate() {
        let scoped = |rows| {
            let mut delta = page(rows);
            let DeltaEdit::Replace(page) = &mut delta.edit else {
                unreachable!()
            };
            page.ticket.span.prefix.push(Value::Text(prefix.into()));
            delta.validate(&descriptor)
        };
        assert_eq!(scoped(rows.clone()), Err(Invalid::Page));
        assert_eq!(scoped(vec![rows[index].clone()]), Ok(()));
    }
}

const PAGE_SEED: u64 = 0xa39e_d14b_c627_9b81;
const CASE_SEED: u64 = 0x7d52_9aca_b78c_87c3;

fn next(seed: &mut u64) -> u64 {
    *seed ^= *seed << 13;
    *seed ^= *seed >> 7;
    *seed ^= *seed << 17;
    *seed
}

fn spelling(n: i64, seed: &mut u64) -> String {
    match next(seed) % 4 {
        0 => format!("{n}"),
        1 => format!("{n}.00"),
        2 => format!("{}e-2", n * 100),
        _ => format!("{n}E+00"),
    }
}

#[test]
fn seeded_converted_rows_agree_with_page_validation() {
    let mut fields = QUESTION_FIELDS;
    fields[4] = field(30, Scalar::Unsigned, false);
    fields[5] = field(2, Scalar::Signed, false);
    let collections = [Collection {
        fields: &fields,
        primary: &[19, 8, 1],
        ..QUESTION
    }];
    let descriptor = one_source(&collections);
    descriptor.validate().unwrap();
    let plan = Plan::new(&collections[0]).unwrap();
    let mut seed = PAGE_SEED;
    let mut accepted = 0;
    let mut repeated = 0;
    for _ in 0..2_500 {
        let trace = seed;
        let count = (next(&mut seed) % 14) as usize;
        let mut keys = Vec::new();
        let mut duplicate = None;
        let mut inputs = Vec::new();
        let mut expected = Vec::new();
        for index in 0..count {
            let id = (next(&mut seed) % 9) as i64 - 2;
            let title = ["one", "two\0", "", "é"][(next(&mut seed) % 4) as usize];
            let answered = next(&mut seed) % 2 == 0;
            let quarters = (next(&mut seed) % 200) as i64;
            let answers = (next(&mut seed) % 50) as i64;
            let score = (next(&mut seed) % 100) as i64 - 50;
            let link = "https://feed.example/questions";
            let owner = match next(&mut seed) % 4 {
                0 | 1 => None,
                2 => Some(""),
                _ => Some("An owner"),
            };
            let key = (id, title, answered);
            if keys.contains(&key) && duplicate.is_none() {
                duplicate = Some(index);
            }
            keys.push(key);
            let id_raw = if id == 0 && next(&mut seed) % 2 == 0 {
                "-0.00".into()
            } else {
                spelling(id, &mut seed)
            };
            let asked_raw = match next(&mut seed) % 3 {
                0 => format!("{}.{:02}", quarters / 4, (quarters % 4) * 25),
                1 => format!("{}e-2", quarters * 25),
                _ => format!("{}e-3", quarters * 250),
            };
            inputs.push(Input::Record(vec![
                text(id_raw),
                text(title),
                owner.map_or(NONE, |name| some(text(name))),
                text(asked_raw),
                text(spelling(answers, &mut seed)),
                text(spelling(score, &mut seed)),
                text(link),
                Input::Boolean(answered),
            ]));
            expected.push(row(vec![
                Value::Number(id as f64),
                Value::Text(title.into()),
                owner.map_or(Value::Null, |name| Value::Text(name.into())),
                Value::Number(quarters as f64 / 4.0),
                Value::Unsigned(answers as u64),
                Value::Signed(score),
                Value::Text(link.into()),
                Value::Boolean(answered),
            ]));
        }
        let result = plan.convert(Borrowed(&Input::List(inputs)));
        let context = format!("generator seed {PAGE_SEED:#x}, reply seed {trace:#x}");
        if let Some(index) = duplicate {
            repeated += 1;
            assert_eq!(
                result,
                Err(refusal(Some(index), Some(19), Kind::RepeatedKey)),
                "{context}"
            );
            assert_eq!(
                page(expected).validate(&descriptor),
                Err(Invalid::Page),
                "{context}"
            );
        } else {
            accepted += 1;
            assert_eq!(result, Ok(expected), "{context}");
            assert_eq!(
                page(result.unwrap()).validate(&descriptor),
                Ok(()),
                "{context}"
            );
        }
    }
    assert!(accepted >= 500 && repeated >= 500, "seed {PAGE_SEED:#x}");
}

#[test]
fn seeded_projection_width_agrees_with_page_validation() {
    let collections = [Collection {
        primary: &[8],
        order: &[Projection {
            field: 6,
            descending: true,
        }],
        ..QUESTION
    }];
    let descriptor = one_source(&collections);
    let plan = Plan::new(&collections[0]).unwrap();
    let room = exact_store_api::MAX_KEY_BYTES - ORDER_KEY_OVERHEAD - 2;
    for extra in [0, 1] {
        let title = format!("{}\0{}", "a".repeat(room - 12), "a".repeat(extra));
        let mut input = question("1", NONE);
        input[1] = text(&title);
        let result = plan.convert(Borrowed(&Input::List(vec![Input::Record(input)])));
        if extra == 0 {
            assert_eq!(page(result.unwrap()).validate(&descriptor), Ok(()));
        } else {
            assert_eq!(
                result,
                Err(refusal(Some(0), Some(8), Kind::ProjectionTooWide))
            );
            let manual = row(vec![
                Value::Number(1.0),
                Value::Text(title),
                Value::Null,
                Value::Number(1700000000.0),
                Value::Number(12.0),
                Value::Number(-5.0),
                Value::Text(String::new()),
                Value::Boolean(false),
            ]);
            assert_eq!(
                page(vec![manual]).validate(&descriptor),
                Err(Invalid::Length)
            );
        }
    }
}

#[test]
fn seeded_fixed_width_overflow_names_the_projection_in_the_plan() {
    let mut fields: Vec<_> = (0..125)
        .map(|number| field(number, Scalar::Signed, false))
        .collect();
    fields.extend((125..129).map(|number| field(number, Scalar::Boolean, false)));
    let primary: Vec<_> = (0..128).collect();
    let collection = Collection {
        fields: &fields,
        primary: &primary,
        order: &[],
        ..QUESTION
    };
    assert!(Plan::new(&collection).is_ok());
    let too_wide: Vec<_> = (0..129).collect();
    let collection = Collection {
        primary: &too_wide,
        ..collection
    };
    assert_eq!(
        Plan::new(&collection).err(),
        Some(PlanRefusal::ProjectionTooWide(128))
    );
}

#[test]
fn seeded_width_refusal_names_text_before_the_fixed_key() {
    let collections = [Collection {
        fields: &[
            field(20, Scalar::Text, false),
            field(12, Scalar::Signed, false),
        ],
        primary: &[12],
        order: &[Projection {
            field: 20,
            descending: true,
        }],
        ..QUESTION
    }];
    let descriptor = one_source(&collections);
    let plan = Plan::new(&collections[0]).unwrap();
    for key in ["0", "-9223372036854775808", "9223372036854775807"] {
        let reply = |width| {
            Input::List(vec![Input::Record(vec![
                text("a".repeat(width)),
                text(key),
            ])])
        };
        let rows = plan.convert(Borrowed(&reply(993))).unwrap();
        assert_eq!(page(rows).validate(&descriptor), Ok(()));
        assert_eq!(
            plan.convert(Borrowed(&reply(994))),
            Err(refusal(Some(0), Some(20), Kind::ProjectionTooWide))
        );
    }
}

#[test]
fn seeded_text_budget_counts_overlap_in_field_order() {
    let collections = [Collection {
        fields: &[
            field(20, Scalar::Text, false),
            field(8, Scalar::Text, false),
        ],
        primary: &[20],
        order: &[
            Projection {
                field: 8,
                descending: false,
            },
            Projection {
                field: 20,
                descending: true,
            },
        ],
        ..QUESTION
    }];
    let descriptor = one_source(&collections);
    let plan = Plan::new(&collections[0]).unwrap();
    for (width, other, blamed) in [
        (497, "aaa", None),
        (497, "aaaa", Some(8)),
        (499, "", Some(20)),
    ] {
        let first = "a".repeat(width);
        let reply = Input::List(vec![Input::Record(vec![text(&first), text(other)])]);
        let result = plan.convert(Borrowed(&reply));
        if let Some(number) = blamed {
            let example = row(vec![Value::Text(first), Value::Text(other.into())]);
            assert_eq!(
                page(vec![example]).validate(&descriptor),
                Err(Invalid::Length)
            );
            assert_eq!(
                result,
                Err(refusal(Some(0), Some(number), Kind::ProjectionTooWide))
            );
        } else {
            assert_eq!(page(result.unwrap()).validate(&descriptor), Ok(()));
        }
    }
}

#[test]
fn seeded_wide_text_is_refused_before_copying_it_or_later_fields() {
    let collection = Collection {
        fields: &[
            field(19, Scalar::Text, false),
            field(8, Scalar::Text, false),
        ],
        order: &[],
        ..QUESTION
    };
    let plan = Plan::new(&collection).unwrap();
    let mut counts = Vec::new();
    for size in [1_002, 1 << 14, 1 << 22] {
        let reply = Input::List(vec![Input::Record(vec![
            text("k".repeat(size)),
            text("b".repeat(size)),
        ])]);
        let (result, meter) = measured(|| plan.convert(Borrowed(&reply)));
        assert_eq!(
            result,
            Err(refusal(Some(0), Some(19), Kind::ProjectionTooWide))
        );
        counts.push((size, meter));
    }
    assert!(
        counts
            .iter()
            .all(|(_, meter)| meter.bytes <= 128 && meter.live == 0),
        "{counts:?}"
    );
}

fn wrong_cases() -> [Input; 7] {
    [
        Input::List(Vec::new()),
        Input::Record(Vec::new()),
        NONE,
        some(Input::Boolean(true)),
        some(text("word")),
        text("word"),
        Input::Boolean(true),
    ]
}

#[test]
fn seeded_wrong_cases_are_refused_at_every_position() {
    let plan = Plan::new(&QUESTION).unwrap();
    let mut seed = CASE_SEED;
    for input in wrong_cases().into_iter().skip(1) {
        assert_eq!(
            plan.convert(Borrowed(&input)),
            Err(refusal(None, None, Kind::Case)),
            "seed {seed:#x}"
        );
    }
    for index in 0..17 {
        for input in wrong_cases() {
            let mut rows = (0..17)
                .map(|id| Input::Record(question(id.to_string(), some(text("Owner")))))
                .collect::<Vec<_>>();
            rows[index] = input;
            assert_eq!(
                plan.convert(Borrowed(&Input::List(rows))),
                Err(refusal(Some(index), None, Kind::Case)),
                "seed {seed:#x}"
            );
        }
        let mut fields = question("1", NONE);
        if index % 2 == 0 {
            fields.pop();
        } else {
            fields.push(NONE);
        }
        let reply = Input::List(vec![Input::Record(fields)]);
        assert_eq!(
            plan.convert(Borrowed(&reply)),
            Err(refusal(Some(0), None, Kind::Case)),
            "seed {seed:#x}"
        );
        for (slot, field) in QUESTION.fields.iter().enumerate() {
            for mut wrong in wrong_cases() {
                match (field.scalar, field.nullable, &wrong) {
                    (Scalar::Boolean, _, Input::Boolean(_))
                    | (
                        Scalar::Text | Scalar::Number | Scalar::Signed | Scalar::Unsigned,
                        false,
                        Input::Text(_),
                    ) => continue,
                    (_, true, Input::Option(Some(value))) if matches!(**value, Input::Text(_)) => {
                        continue
                    }
                    (_, true, Input::Option(None)) => continue,
                    (_, true, Input::Option(Some(_)) | Input::Text(_)) => {}
                    (_, true, _) if next(&mut seed) % 2 == 0 => wrong = some(wrong),
                    _ => {}
                }
                let mut fields = question("100", some(text("Owner")));
                fields[slot] = wrong;
                let mut rows: Vec<_> = (0..17)
                    .map(|id| Input::Record(question(id.to_string(), NONE)))
                    .collect();
                rows[index] = Input::Record(fields);
                assert_eq!(
                    plan.convert(Borrowed(&Input::List(rows))),
                    Err(refusal(Some(index), Some(field.number), Kind::Case)),
                    "base seed {CASE_SEED:#x}, value seed {seed:#x}"
                );
            }
        }
    }
}

#[derive(Clone, Copy, Default, Debug)]
struct Meter {
    allocations: usize,
    bytes: usize,
    live: isize,
}

thread_local! {
    static METER: Cell<Option<Meter>> = const { Cell::new(None) };
}

fn allocated(bytes: usize, freed: usize) {
    METER.with(|cell| {
        if let Some(mut meter) = cell.get() {
            meter.allocations += usize::from(bytes != 0);
            meter.bytes += bytes;
            meter.live += bytes as isize - freed as isize;
            cell.set(Some(meter));
        }
    });
}

struct Counting;

unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: AllocLayout) -> *mut u8 {
        let pointer = unsafe { System.alloc(layout) };
        if !pointer.is_null() {
            allocated(layout.size(), 0);
        }
        pointer
    }

    unsafe fn dealloc(&self, pointer: *mut u8, layout: AllocLayout) {
        allocated(0, layout.size());
        unsafe { System.dealloc(pointer, layout) };
    }

    unsafe fn realloc(&self, pointer: *mut u8, layout: AllocLayout, size: usize) -> *mut u8 {
        let pointer = unsafe { System.realloc(pointer, layout, size) };
        if !pointer.is_null() {
            allocated(size, layout.size());
        }
        pointer
    }
}

#[global_allocator]
static ALLOCATOR: Counting = Counting;

fn measured<T>(call: impl FnOnce() -> T) -> (T, Meter) {
    METER.set(Some(Meter::default()));
    let result = call();
    (result, METER.replace(None).unwrap())
}

#[test]
fn seeded_lexeme_storage_is_bounded() {
    let fields = [field(19, Scalar::Number, false)];
    let descriptor = Collection {
        fields: &fields,
        order: &[],
        ..QUESTION
    };
    let plan = Plan::new(&descriptor).unwrap();
    let inexact = refusal(Some(0), Some(19), Kind::InexactNumber);
    for size in [1 << 14, 1 << 17, 1 << 20] {
        let magnitude = "9".repeat(size);
        let zeros = "0".repeat(size);
        for (lexeme, expected) in [
            ("1e999999999".into(), Err(inexact)),
            (format!("1e{magnitude}"), Err(inexact)),
            (format!("1e{zeros}3"), Ok(1000.0)),
            (format!("0.{zeros}1"), Ok(0.0)),
            (format!("0.{zeros}1e{size}"), Ok(0.1)),
            (format!("1{zeros}e-{size}"), Ok(1.0)),
            (
                format!("340282366920938463463374607431768211456{zeros}e-{size}"),
                Ok(2f64.powi(128)),
            ),
            (
                format!("{}.{}e-{}", &magnitude[..1], &magnitude[1..], size),
                Ok(0.0),
            ),
            (magnitude, Err(inexact)),
        ] {
            let reply = Input::List(vec![Input::Record(vec![text(lexeme)])]);
            let (outcome, meter) = measured(|| {
                plan.convert(Borrowed(&reply))
                    .map(|rows| match rows[0].fields[0] {
                        Value::Number(n) => n,
                        ref other => panic!("unexpected field {other:?}"),
                    })
            });
            assert_eq!(outcome, expected, "lexeme size group {size}");
            assert!(
                meter.allocations <= 2 && meter.bytes <= 128 && meter.live == 0,
                "lexeme size group {size}, {meter:?}"
            );
        }
    }
}

fn question_page(start: u32, count: u32) -> Input {
    Input::List(
        (start..start + count)
            .map(|index| {
                let owner = if index < 2 {
                    NONE
                } else {
                    some(text(format!("Owner {index}")))
                };
                let mut fields =
                    question((1_234_567_890_000 + u64::from(index)).to_string(), owner);
                fields[1] = text(format!("Question {index:08}"));
                fields[3] = text((1_700_000_000 + index).to_string());
                fields[4] = text((index % 7).to_string());
                fields[5] = text((index as i64 - 2).to_string());
                fields[6] = text(format!("https://feed.example/questions/{index:08}"));
                fields[7] = Input::Boolean(index % 3 == 0);
                Input::Record(fields)
            })
            .collect(),
    )
}

#[test]
fn question_pages() {
    let collections = [QUESTION];
    let descriptor = one_source(&collections);
    let plan = Plan::new(&collections[0]).unwrap();
    let first = question_page(0, 12);
    let second = question_page(12, 5);
    for (input, start, count, owners) in [(&first, 0, 12, 10), (&second, 12, 5, 5)] {
        let rows = plan.convert(Borrowed(input)).unwrap();
        assert_eq!(rows.len(), count);
        assert_eq!(
            rows.iter()
                .filter(|row| row.fields[2] != Value::Null)
                .count(),
            owners
        );
        for (index, row) in rows.iter().enumerate() {
            assert_eq!(
                row.fields[0],
                Value::Number(1_234_567_890_000.0 + (index + start) as f64)
            );
        }
        assert_eq!(page(rows).validate(&descriptor), Ok(()));
    }

    // A row costs one allocation for its fields and one for each text it
    // holds. The page adds its row list and its key table.
    let (rows, meter) = measured(|| plan.convert(black_box(Borrowed(&first))).unwrap());
    assert_eq!(rows.len(), 12);
    assert!(meter.allocations <= 48, "{} allocations", meter.allocations);
}
