use super::super::{select, Selection};
use super::*;
use crate::{decode, decode_bound, Counts};

fn plan(src: &str) -> Plan {
    Plan::decode(&contract::compile(src).unwrap().encode()).unwrap()
}

/// A source of `shapes` whose reply is `ty`, read at `pointer`.
fn source(shapes: &str, ty: &str, pointer: &str) -> Plan {
    declared(shapes, ty, pointer, "")
}

/// [`source`] with a GraphQL body, whose reply's `errors` member the selector reads.
fn graphql(shapes: &str, ty: &str, pointer: &str) -> Plan {
    declared(shapes, ty, pointer, "  graphql \"query { r }\"\n")
}

fn declared(shapes: &str, ty: &str, pointer: &str, body: &str) -> Plan {
    let pointer = if pointer.is_empty() {
        String::new()
    } else {
        format!("  pointer \"{pointer}\"\n")
    };
    plan(&format!(
        "{shapes}\nsource read() -> {ty}:\n  url \"https://data.example.test/r\"\n\
         {body}{pointer}\ncomponent App:\n  resource reply = read() as shape {ty}\n  view:\n    \
         text \"ok\"\n"
    ))
}

#[test]
fn a_page_refuses_the_first_excess_item_before_reserving_or_expanding_it() {
    let p = source(
        "type Row = { a: string?, b: string? }\ntype Page = { rows: Row[1]? }",
        "Page",
        "/data",
    );
    let (row, ty) = (&p.fetches[0], p.resources[0].ty);
    let body = br#"{"data":{"rows":[{},{}]}}"#;
    // The root, rows, the first row and its two absent fields fit exactly.
    let decode = |body: &[u8], nodes| crate::page::<true>(&p, row, ty, body, (nodes, 0));
    assert!(decode(br#"{"data":{"rows":[{}]}}"#, 5).is_ok());
    assert_eq!(decode(body, 4).unwrap_err().message(), None);
    let too_many = decode(body, 5).unwrap_err();
    assert_eq!(
        too_many.message(),
        Some("read: list exceeds the declared maximum 1")
    );
    let wrong = decode(br#"{"data":{"rows":[false,{}]}}"#, 5).unwrap_err();
    assert_eq!(wrong.message(), Some("read: the reply does not match Page"));
    assert_eq!(
        crate::page::<false>(&p, row, ty, body, (5, 0))
            .unwrap_err()
            .message(),
        Some("it failed")
    );
}

#[test]
fn a_refused_page_reports_the_envelope_without_projecting_its_data_again() {
    let p = graphql(ONE, "One", "/data");
    let decode = |body: &[u8]| {
        crate::page::<true>(&p, &p.fetches[0], p.resources[0].ty, body, (2, 0)).unwrap_err()
    };
    let error = decode(br#"{"errors":[{"message":"offline"}],"data":{}}"#);
    assert_eq!(error.message(), Some("read: offline"));
    assert_eq!(
        decode(b"{}").message(),
        Some("read: the reply has nothing at `/data`")
    );
    assert!(decode(b"{")
        .message()
        .unwrap()
        .starts_with("read: the reply is not JSON"));
}

fn both(plan: &Plan, body: &str) -> (Option<Value>, Option<Value>) {
    let (row, ty) = (&plan.fetches[0], plan.resources[0].ty);
    let converted = decode(plan, row, ty, body.as_bytes(), None).0;
    (converted, decode_bound(plan, row, ty, body.as_bytes()).0)
}

const ONE: &str = "type One = {\n  n: number,\n}\n";

/// Each lexeme, the `f64` `decode` gives for it (`None`: refused), as bits.
const LEXEMES: [(&str, Option<f64>); 13] = [
    ("0", Some(0.0)),
    ("-0", Some(-0.0)),
    ("1e3", Some(1000.0)),
    ("1E+3", Some(1000.0)),
    ("12.50", Some(12.5)),
    ("9007199254740993", Some(9007199254740992.0)),
    ("18446744073709551615", Some(18446744073709551615.0)),
    ("-9223372036854775808", Some(-9223372036854775808.0)),
    ("1e400", None),
    ("0.1", Some(0.1)),
    ("1.0", Some(1.0)),
    ("1e-0", Some(1.0)),
    ("1e007", Some(1e7)),
];

/// What `P` hands over for each lexeme of the table that is not the lexeme itself.
fn spelled_wrong<P: Numbers + Default>() -> Vec<String> {
    let shape = Shape::record(vec![("n".into(), Shape::Number)]);
    let selection = Selection {
        pointer: &[],
        shape: &shape,
        errors: false,
        held: None,
        repeat: false,
    };
    let mut wrong = Vec::new();
    for (lexeme, _) in LEXEMES {
        let body = format!(r#"{{"n": {lexeme}}}"#);
        let (value, _) = select::<P>(body.as_bytes(), &selection);
        if value != Some(Value::record(vec![Value::str(lexeme)])) {
            wrong.push(format!("{lexeme}: {value:?}"));
        }
    }
    wrong
}

#[test]
fn a_selected_number_is_handed_over_as_its_lexeme_byte_for_byte() {
    assert_eq!(spelled_wrong::<Spelled>(), Vec::<String>::new());
    let plan = source(ONE, "One", "");
    for (lexeme, number) in LEXEMES {
        let (converted, bound) = both(&plan, &format!(r#"{{"n":{lexeme}}}"#));
        let Some(Value::Record(fields)) = bound else {
            panic!("{lexeme}: {bound:?}")
        };
        assert_eq!(fields[0].as_str(), Some(lexeme));
        let converted = converted.map(|v| match v {
            Value::Record(fields) => fields[0].as_number().map(f64::to_bits),
            other => panic!("{lexeme}: {other:?}"),
        });
        assert_eq!(converted, number.map(|n| Some(n.to_bits())), "{lexeme}");
    }
}

/// The seed: a policy that converts the lexeme to `f64` and formats it back.
#[derive(Clone, Copy, Default)]
struct Reformatted;

impl Numbers for Reformatted {
    type Errors = Reformatted;

    fn number(reader: &mut Reader<'_, Self>, shape: &Shape) -> Result<Got, CoreFault> {
        let n = reader.number()?;
        Ok(matches!(shape, Shape::Number).then(|| Value::str(&exact_num::js(n))))
    }
}

#[test]
fn the_lexeme_table_refuses_a_number_formatted_back_from_its_f64() {
    let wrong = spelled_wrong::<Reformatted>();
    for lexeme in ["12.50", "1E+3", "9007199254740993", "-0", "1e400"] {
        assert!(
            wrong.iter().any(|w| w.starts_with(&format!("{lexeme}: "))),
            "{lexeme} passes the seed: {wrong:?}"
        );
    }
}

#[test]
fn malformed_numbers_are_refused_by_both_entries() {
    let plan = source(ONE, "One", "");
    for lexeme in [
        "01", "1.", ".5", "+1", "1e", "--1", "NaN", "Infinity", "-", "1e+",
    ] {
        let body = format!(r#"{{"n":{lexeme}}}"#);
        assert_eq!(both(&plan, &body), (None, None), "{lexeme}");
    }
}

#[test]
fn an_ignored_number_is_validated_as_decode_validates_it() {
    let plan = source(ONE, "One", "");
    for body in [r#"{"n":1,"x":1e400}"#, r#"{"x":[-1e999],"n":1}"#] {
        assert_eq!(both(&plan, body), (None, None), "{body}");
    }
    let (converted, bound) = both(&plan, r#"{"n":1,"x":[1e300,"s"]}"#);
    assert!(converted.is_some() && bound.is_some());
}

#[test]
fn a_list_of_records_under_a_pointer_carries_its_numbers_as_text() {
    let shapes =
        "type Owner = {\n  rank: number,\n  name: string,\n}\n\ntype Row = {\n  id: number,\n  \
                  score: option<number>,\n  owner: Owner,\n  open: bool,\n  tags: number[],\n}\n\n\
                  type Page = {\n  items: Row[],\n}\n";
    let plan = source(shapes, "Row[]", "/items");
    let body = r#"{"items":[
        {"id":1e3,"score":-0,"owner":{"rank":2.50,"name":"a","x":7},"open":true,"tags":[1,2E1]},
        {"id":7,"score":null,"owner":{"name":"b","rank":0},"open":false,"tags":[]},
        {"open":true,"id":12,"owner":{"rank":-1,"name":"c"},"tags":[3]}
    ],"more":false}"#;
    let row = |id, score: Value, rank, name, open, tags: Vec<Value>| {
        Value::record(vec![
            id,
            score,
            Value::record(vec![rank, Value::str(name)]),
            Value::Bool(open),
            Value::list(tags),
        ])
    };
    let (n, s) = (Value::Number, Value::str);
    let converted = Value::list(vec![
        row(
            n(1e3),
            Value::some(n(-0.0)),
            n(2.5),
            "a",
            true,
            vec![n(1.0), n(20.0)],
        ),
        row(n(7.0), Value::NONE, n(0.0), "b", false, vec![]),
        row(n(12.0), Value::NONE, n(-1.0), "c", true, vec![n(3.0)]),
    ]);
    let bound = Value::list(vec![
        row(
            s("1e3"),
            Value::some(s("-0")),
            s("2.50"),
            "a",
            true,
            vec![s("1"), s("2E1")],
        ),
        row(s("7"), Value::NONE, s("0"), "b", false, vec![]),
        row(s("12"), Value::NONE, s("-1"), "c", true, vec![s("3")]),
    ]);
    assert_eq!(both(&plan, body), (Some(converted), Some(bound)));
}

#[test]
fn an_id_carried_as_a_number_is_handed_over_as_its_lexeme() {
    let shapes = "type Question = {\n  id: Id<Question, number>,\n  title: string,\n}\n";
    let plan = source(shapes, "Question", "");
    let body = r#"{"id":9007199254740993,"title":"t"}"#;
    let (converted, bound) = both(&plan, body);
    let title = Value::str("t");
    assert_eq!(
        converted,
        Some(Value::record(vec![
            Value::Number(9007199254740992.0),
            title.clone()
        ]))
    );
    assert_eq!(
        bound,
        Some(Value::record(vec![Value::str("9007199254740993"), title]))
    );
}

/// `rows` rows of a question feed at `/items`, and the bytes of the four numbers the type
/// selects in them.
fn feed(rows: usize) -> (String, u64) {
    let (mut out, mut selected) = (String::from(r#"{"items":["#), 0);
    for i in 0..rows {
        if i > 0 {
            out.push(',');
        }
        let id = 79_012_345 + i;
        out.push_str(&format!(
            r#"{{"question_id": {id}, "title": "question {i}", "owner": {{"display_name": "owner {i}"}},
             "creation_date": 1764547200, "answer_count": 3, "score": -2,
             "link": "https://qa.example/q/{id}", "is_answered": true, "tags": ["a", "b"],
             "view_count": 1e3}}"#
        ));
        selected += (id.to_string().len() + "1764547200".len() + "3".len() + "-2".len()) as u64;
    }
    out.push_str("]}");
    (out, selected)
}

/// The bound entry reads each byte once and scans each number once, its counts equal to
/// the converting selector's but for the four selected numbers a row builds as text, at
/// sizes eightfold and more apart. The seed traverses again and the same bound refuses it.
/// A GraphQL reply whose root is projected is read twice in both entries, the errors
/// rule's cost: each byte twice, each number scanned twice, and only the number a row
/// ignores converted, once; the seed whose errors pass converts is refused.
#[test]
fn a_bound_reply_reads_each_byte_once_and_scans_each_number_once() {
    let fields = [
        ("question_id", Shape::Number),
        ("title", Shape::String),
        ("creation_date", Shape::Number),
        ("answer_count", Shape::Number),
        ("score", Shape::Number),
        ("link", Shape::String),
        ("is_answered", Shape::Bool),
    ];
    let row = Shape::record(fields.map(|(n, s)| (n.to_owned(), s)).to_vec());
    let shape = Shape::list(row);
    let pointer = ["items".to_owned()];
    for rows in [100, 1_000, 10_000] {
        let (body, selected) = feed(rows);
        let k = rows as u64;
        let selection = |repeat| Selection {
            pointer: &pointer,
            shape: &shape,
            errors: false,
            held: None,
            repeat,
        };
        let (converted, plain) = select::<Converted>(body.as_bytes(), &selection(false));
        let start = std::time::Instant::now();
        let (spelled, counts) = select::<Spelled>(body.as_bytes(), &selection(false));
        let elapsed = start.elapsed();
        let law = Counts {
            bytes: body.len() as u64,
            numbers: 5 * k,
            values: 8 * k + 1,
            built: 7 * k + 1,
            copied: plain.copied + selected,
            // The one number a row does not select.
            converted: k,
            #[cfg(debug_assertions)]
            kind_inspections: 0,
            ..Counts::default()
        };
        assert_eq!(counts, law, "{rows} rows");
        assert_eq!(plain.converted, 5 * k);
        assert_eq!(
            (plain.bytes, plain.numbers, plain.values),
            (law.bytes, law.numbers, law.values)
        );
        assert_eq!(plain.built + 4 * k, law.built);
        let (Some(Value::List(a)), Some(Value::List(b))) = (converted, spelled) else {
            panic!("{rows} rows project")
        };
        assert_eq!((a.len(), b.len()), (rows, rows));
        let (_, seeded) = select::<Spelled>(body.as_bytes(), &selection(true));
        assert_ne!(seeded, law, "the seed's second traversal passes the law");
        let page = Shape::record(vec![("items".into(), shape.clone())]);
        let graphql = Selection {
            pointer: &[],
            shape: &page,
            errors: true,
            held: None,
            repeat: false,
        };
        let (value, twice) = select::<Spelled>(body.as_bytes(), &graphql);
        let read = |c: Counts| (c.bytes, c.numbers, c.converted);
        assert!(value.is_some(), "{rows} rows read twice");
        assert_eq!(
            read(twice),
            (2 * law.bytes, 2 * law.numbers, k),
            "{rows} rows"
        );
        let (_, again) = select::<ConvertedAgain>(body.as_bytes(), &graphql);
        assert_eq!(read(again), (2 * law.bytes, 2 * law.numbers, 6 * k));
        println!(
            "{rows} rows, {} bytes: {counts:?} in {elapsed:?}; seed {seeded:?}",
            body.len()
        );
    }
}

/// A body whose numbers are all selected converts none of them, at sizes eightfold apart;
/// the seed that converts and formats back converts each one and is refused.
#[test]
fn a_selected_number_is_scanned_once_and_never_converted() {
    let row = Shape::record(vec![
        ("a".into(), Shape::Number),
        ("b".into(), Shape::Number),
    ]);
    let shape = Shape::list(row);
    let selection = Selection {
        pointer: &[],
        shape: &shape,
        errors: false,
        held: None,
        repeat: false,
    };
    for rows in [100u64, 1_000] {
        let body = format!(
            "[{}]",
            vec![r#"{"a": 12.50, "b": -0}"#; rows as usize].join(",")
        );
        let (value, counts) = select::<Spelled>(body.as_bytes(), &selection);
        assert!(value.is_some(), "{rows} rows");
        assert_eq!(
            (counts.numbers, counts.converted),
            (2 * rows, 0),
            "{rows} rows"
        );
        let (_, seeded) = select::<Reformatted>(body.as_bytes(), &selection);
        assert_eq!((seeded.numbers, seeded.converted), (2 * rows, 2 * rows));
        println!("{rows} rows: {counts:?}");
    }
}

/// A seed for the GraphQL path: [`Spelled`] whose errors pass converts every number.
#[derive(Clone, Copy, Default)]
struct ConvertedAgain;

/// A seed for the GraphQL path: [`Spelled`] that only scans an ignored number.
#[derive(Clone, Copy, Default)]
struct Lenient;

fn lexeme_of<P: Numbers>(reader: &mut Reader<'_, P>, shape: &Shape) -> Result<Got, CoreFault> {
    lexeme!(reader);
    Ok(matches!(shape, Shape::Number).then(|| Value::str(&reader.lexeme)))
}

impl Numbers for ConvertedAgain {
    type Errors = Converted;

    fn number(reader: &mut Reader<'_, Self>, shape: &Shape) -> Result<Got, CoreFault> {
        lexeme_of(reader, shape)
    }
}

impl Numbers for Lenient {
    type Errors = Checked;

    fn number(reader: &mut Reader<'_, Self>, shape: &Shape) -> Result<Got, CoreFault> {
        lexeme_of(reader, shape)
    }

    fn ignored(reader: &mut Reader<'_, Self>) -> Result<(), CoreFault> {
        lexeme_of(reader, &Shape::Unit).map(drop)
    }
}

/// Which of the GraphQL path's cases `P` gets wrong, read with the selector directly.
fn graphql_wrong<P: Numbers + Default>() -> Vec<&'static str> {
    let one = Shape::record(vec![("n".into(), Shape::Number)]);
    let twice = |pointer: &[String], shape: &Shape, body: &str| {
        let selection = Selection {
            pointer,
            shape,
            errors: true,
            held: None,
            repeat: false,
        };
        let (value, counts) = select::<P>(body.as_bytes(), &selection);
        (value, counts.numbers, counts.converted)
    };
    let record = |n| Some(Value::record(vec![Value::str(n)]));
    let errors = ["errors".to_owned()];
    let cases = [
        (
            "selected 1e400",
            twice(&[], &one, r#"{"n":1e400}"#).0 == record("1e400"),
        ),
        (
            "errors 1e400",
            twice(&errors, &Shape::Number, r#"{"errors":1e400}"#).0 == Some(Value::str("1e400")),
        ),
        (
            "12.50 counts",
            twice(&[], &one, r#"{"n":12.50}"#) == (record("12.50"), 2, 0),
        ),
        (
            "ignored 1e400",
            twice(&[], &one, r#"{"n":1,"x":1e400}"#).0.is_none(),
        ),
    ];
    cases.into_iter().filter(|c| !c.1).map(|c| c.0).collect()
}

/// A GraphQL reply whose root is projected is read twice; the second pass reads only
/// `errors`, after the first has validated every number, and converts none. Each seed is
/// refused for its own case.
#[test]
fn a_graphql_reply_read_twice_converts_no_selected_number() {
    assert_eq!(graphql_wrong::<Spelled>(), Vec::<&str>::new());
    let wrong = ["selected 1e400", "errors 1e400", "12.50 counts"];
    assert_eq!(graphql_wrong::<ConvertedAgain>(), wrong);
    assert_eq!(graphql_wrong::<Lenient>(), ["ignored 1e400"]);
    let (one, errors) = (graphql(ONE, "One", ""), graphql("", "number", "/errors"));
    let record = |n| Some(Value::record(vec![Value::str(n)]));
    let (row, ty) = (&one.fetches[0], one.resources[0].ty);
    let (value, counts) = decode_bound(&one, row, ty, br#"{"n":12.50}"#);
    assert_eq!(
        (
            both(&one, r#"{"n":1e400}"#),
            both(&errors, r#"{"errors":1e400}"#),
            (value, counts.numbers, counts.converted)
        ),
        (
            (None, record("1e400")),
            (None, Some(Value::str("1e400"))),
            (record("12.50"), 2, 0)
        )
    );
}

/// On the same path a nonempty `errors` array, and an ignored number no `f64` holds,
/// refuse the reply in both entries.
#[test]
fn a_graphql_reply_read_twice_is_refused_as_decode_refuses_it() {
    let one = graphql(ONE, "One", "");
    for body in [
        r#"{"n":1,"errors":[{"message":"m"}]}"#,
        r#"{"errors":[1],"n":1}"#,
        r#"{"n":1,"x":1e400}"#,
        r#"{"x":[-1e999],"n":1,"errors":[]}"#,
    ] {
        assert_eq!(both(&one, body), (None, None), "{body}");
    }
    let (converted, bound) = both(&one, r#"{"n":1,"errors":[],"x":1e300}"#);
    assert!(converted.is_some() && bound.is_some());
}

/// The bound entry's conformance filter refuses what the type refuses past its shape:
/// an enum's string that is not one of its values. The seed is the selection unfiltered,
/// which takes it.
#[test]
fn a_bound_reply_is_refused_where_its_type_refuses_a_value() {
    let plan = source(
        "type Issue = {\n  state: enum<\"open\", \"closed\">,\n}\n",
        "Issue",
        "",
    );
    let (row, ty) = (&plan.fetches[0], plan.resources[0].ty);
    let other = br#"{"state":"other"}"#;
    assert_eq!(decode_bound(&plan, row, ty, other).0, None);
    assert!(decode_bound(&plan, row, ty, br#"{"state":"open"}"#)
        .0
        .is_some());
    assert!(crate::selected::<Spelled>(&plan, row, ty, other, None)
        .0
        .is_some());
}

#[test]
fn mapped_field_pointers_extract_nested_objects_and_arrays_in_one_pass() {
    let plan = source(
        "type Item = {\n  id: number,\n  author: string,\n  firstLabel: string?,\n  score: number?,\n}\n",
        "Item[]",
        "/data/0/items",
    );
    let (row, ty) = (&plan.fetches[0], plan.resources[0].ty);
    let ptrs: Vec<String> = ["", "/author/name", "/labels/0", "/metrics/a~1b~0c"]
        .into_iter()
        .map(String::from)
        .collect();
    let body = br#"{"data":[{"items":[{"id":1,"author":{"name":"author-1","ignored":1},"labels":["bug","p1"],"metrics":{"a/b~c":9007199254740993}},{"id":2,"author":{"name":"author-overwritten"},"author":{"name":"author-2"},"labels":[],"metrics":null}]}]}"#;
    let (value, counts) = crate::decode_bound_mapped(&plan, row, ty, &ptrs, body);
    assert_eq!(counts.bytes, body.len() as u64);
    assert_eq!(counts.converted, 1); // only ignored:1 converted, selected numbers stay lexemes
    let Some(Ok(Value::List(rows))) = value else {
        panic!("expected list: {value:?}");
    };
    assert_eq!(rows.len(), 2);
    assert_eq!(
        rows[0],
        Value::record(vec![
            Value::str("1"),
            Value::str("author-1"),
            Value::some(Value::str("bug")),
            Value::some(Value::str("9007199254740993")),
        ])
    );
    assert_eq!(
        rows[1],
        Value::record(vec![
            Value::str("2"),
            Value::str("author-2"),
            Value::NONE,
            Value::NONE,
        ])
    );
    // Duplicate key clears prior nested values so nothing leaks from the overwritten object.
    let cleared =
        br#"{"data":[{"items":[{"id":3,"author":{"name":"author-overwritten"},"author":{}}]}]}"#;
    assert_eq!(
        crate::decode_bound_mapped(&plan, row, ty, &ptrs, cleared)
            .0
            .unwrap()
            .unwrap_err()
            .actual,
        "missing"
    );
    // Wrong type at leaf refuses the reply even when the field is optional.
    let bad_leaf = br#"{"data":[{"items":[{"id":4,"author":{"name":"author-1"},"labels":[42]}]}]}"#;
    assert_eq!(
        crate::decode_bound_mapped(&plan, row, ty, &ptrs, bad_leaf)
            .0
            .unwrap()
            .unwrap_err()
            .actual,
        "number"
    );
    // W10 single-pass count law vs repeat seed.
    let shape = Shape::from_plan(&plan, ty).unwrap();
    let pointer = vec!["data".into(), "0".into(), "items".into()];
    let (_, once) = select_mapped(
        body,
        &Selection {
            pointer: &pointer,
            shape: &shape,
            errors: false,
            held: None,
            repeat: false,
        },
        &ptrs,
    );
    let (_, twice) = select_mapped(
        body,
        &Selection {
            pointer: &pointer,
            shape: &shape,
            errors: false,
            held: None,
            repeat: true,
        },
        &ptrs,
    );
    assert_eq!(once.bytes, body.len() as u64);
    assert_eq!(twice.bytes, 2 * body.len() as u64);
}

#[test]
fn mapped_decoder_checks_pointer_depth_before_reading_an_empty_reply() {
    let plan = source("type Item = {\n  title: string,\n}\n", "Item[]", "");
    let (row, ty) = (&plan.fetches[0], plan.resources[0].ty);
    let decode = |path| crate::decode_bound_mapped(&plan, row, ty, &[path], b"[]");
    assert!(decode("/x".repeat(127)).0.is_some());
    let (value, counts) = decode("/x".repeat(128));
    assert!(value.is_none());
    assert_eq!(counts.bytes, 0);
}

#[test]
fn mapped_array_tokens_are_unsigned_ascii_without_leading_zeroes() {
    let plan = source("type Item = {\n  title: string,\n}\n", "Item[]", "");
    let (row, ty) = (&plan.fetches[0], plan.resources[0].ty);
    let decode = |path: &str, body: &[u8]| {
        crate::decode_bound_mapped(&plan, row, ty, &[path.into()], body)
            .0
            .and_then(Result::ok)
    };
    let array = br#"[{"labels":["first","second"]}]"#;
    let second = Some(Value::list(vec![Value::record(vec![Value::str("second")])]));
    assert_eq!(decode("/labels/1", array), second);
    for token in ["+1", "-1", "01", "１", "-", ""] {
        assert_eq!(
            decode(&format!("/labels/{token}"), array),
            None,
            "{token:?}"
        );
    }
    assert_eq!(
        decode("/labels/+1", br#"[{"labels":{"+1":"second"}}]"#),
        second
    );
}
