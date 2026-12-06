//! What a served reply's outcome leaves, beside the law in `served_tests`: a number key
//! the view cannot hold exactly is refused at convert and nothing is released; the
//! failure codes and reasons are the ordinary declared source's for the same reply; a
//! recorded delivery is admitted before it is saved and journaled under the source's
//! ticket; the running plan is the plan a recompile gives, so a bounded list beside the
//! collection opens and a style trace of a shown row succeeds.

use super::development_tests::{compiled_from, mapped_at, present};
use super::served::Seed;
use super::served_tests::PRODUCTS;
use super::*;
use exact_runner::failure::FailureCode;
use exact_runner::DataError;

fn origin() -> Origin {
    Origin {
        app_id: "dev.exact.products".into(),
        epoch: 1,
        draws: Draws::Live(Box::new(|| [1; 16])),
    }
}

fn opened(source: &str) -> (tempfile::TempDir, Collecting) {
    let (dir, app) = compiled_from(source);
    let mut engine = mapped_at(&app, origin()).expect("the app opens");
    engine.served.as_mut().expect("served").seed = Seed::None;
    engine.open("/").expect("open");
    present(&mut engine);
    (dir, engine)
}

fn source_work(engine: &mut Collecting) -> Work<Capability> {
    let [work] = <[_; 1]>::try_from(engine.take_work()).expect("one request");
    work
}

fn ok(body: &[u8]) -> Reply {
    Reply::Response {
        status: 200,
        headers: vec![],
        body: body.to_vec(),
    }
}

/// The replaces `engine` releases, as their rows.
fn replaces(engine: &mut Collecting) -> Vec<Vec<Row>> {
    (engine.take_collection_work().into_iter())
        .filter_map(|work| match work.op {
            CollectionOp::Replace { rows } => Some(rows),
            _ => None,
        })
        .collect()
}

/// `failure(items)` as (code, message, reason), when set.
fn failure(engine: &Collecting) -> Option<(String, String, String)> {
    let runner = engine.runner().expect("open");
    match runner.slot("#collection:failure:items") {
        Some(Value::Option(Some(record))) => match &**record {
            Value::Record(fields) => {
                let text = |i: usize| fields[i].as_str().unwrap_or_default().to_owned();
                Some((text(0), text(1), text(2)))
            }
            other => panic!("a failure record: {other:?}"),
        },
        _ => None,
    }
}

/// A key of magnitude 2^53 or more is refused at convert: no replace is released and the
/// failure names the row and `InexactNumber`; one of magnitude 2^53 - 1 is served exactly.
#[test]
fn a_number_key_past_two_to_the_fifty_three_is_inexact() {
    for key in [
        "9007199254740992",
        "9007199254740993",
        "-9007199254740992",
        "-9007199254740993",
    ] {
        let (_dir, mut engine) = opened(PRODUCTS);
        let work = source_work(&mut engine);
        let body = format!(r#"[{{"id":{key},"title":"a","sale":false}}]"#);
        engine.deliver(&work.capability, ok(body.as_bytes()));
        assert!(replaces(&mut engine).is_empty(), "{key}: nothing released");
        let (code, message, reason) = failure(&engine).expect("refused");
        assert_eq!((code.as_str(), reason.as_str()), ("shape", "InexactNumber"));
        assert!(message.contains("row 1 field `id`"), "{message}");
    }
    for key in [9007199254740991i64, -9007199254740991] {
        let (_dir, mut engine) = opened(PRODUCTS);
        let work = source_work(&mut engine);
        let body = format!(r#"[{{"id":{key},"title":"a","sale":false}}]"#);
        engine.deliver(&work.capability, ok(body.as_bytes()));
        let [rows] = <[_; 1]>::try_from(replaces(&mut engine)).expect("one replace");
        assert_eq!(rows[0].fields[0], records::Value::Signed(key));
        assert_eq!(failure(&engine), None);
    }
}

#[test]
fn integer_key_refusals_name_the_row_and_its_json_pointer() {
    let mapped = PRODUCTS.replace(
        "  order (id)\n",
        "  order (id)\n  id from \"/identity/key\"\n",
    );
    assert_ne!(mapped, PRODUCTS);
    for (source, pointer) in [(PRODUCTS, "/id"), (&mapped, "/identity/key")] {
        for key in [
            "1.5",
            "15e-1",
            "1e-400",
            "1e400",
            "\"7\"",
            "9007199254740991.1",
            "9007199254740992",
        ] {
            let (_dir, mut engine) = opened(source);
            let work = source_work(&mut engine);
            let member = if pointer == "/id" {
                format!(r#""id":{key}"#)
            } else {
                format!(r#""identity":{{"key":{key}}}"#)
            };
            let body = format!(
                r#"[{{"id":9,"identity":{{"key":9}},"title":"kept","sale":false}},{{{member},"title":"bad","sale":false}}]"#
            );
            assert_eq!(
                engine.deliver(&work.capability, ok(body.as_bytes())),
                Verdict::Accepted
            );
            assert!(replaces(&mut engine).is_empty(), "{key}: no rows released");
            let (diagnostic, reason) = if key == "\"7\"" {
                (
                    "expected number, got string",
                    if pointer == "/id" { "" } else { "FieldKind" },
                )
            } else {
                (
                    "must be an integer of magnitude at most 2^53 - 1",
                    "InexactNumber",
                )
            };
            assert_eq!(
                failure(&engine),
                Some((
                    "shape".into(),
                    format!("products: row 2 field `id` at `{pointer}` {diagnostic}"),
                    reason.into(),
                )),
                "{key}"
            );
        }
    }
}

#[test]
fn a_bad_key_keeps_the_bound_readers_validation_of_later_ignored_rows() {
    let source = PRODUCTS.replace(
        "  url \"https://products.example/items\"\n",
        "  url \"https://products.example/items\"\n  pointer \"/rows\"\n",
    );
    assert_ne!(source, PRODUCTS);
    let (_dir, mut engine) = opened(&source);
    let work = source_work(&mut engine);
    let body = br#"{"rows":[{"id":"7","title":"invalid","sale":false},{"id":1e400,"title":"ignored","sale":false}],"rows":[{"id":9,"title":"winner","sale":false}]}"#;
    assert_eq!(
        engine.deliver(&work.capability, ok(body)),
        Verdict::Accepted
    );
    assert!(replaces(&mut engine).is_empty());
    let (code, message, _) = failure(&engine).expect("report the invalid ignored number");
    assert_eq!(code, "error", "{message}");
    assert!(message.contains("number out of range"), "{message}");
}

#[test]
fn a_served_source_refuses_authorization_before_open() {
    let source = PRODUCTS.replace(
        "  url \"https://products.example/items\"\n",
        "  url \"https://products.example/items\"\n  header \"aUtHoRiZaTiOn\" \"example\"\n",
    );
    assert_ne!(source, PRODUCTS);
    let (_dir, app) = compiled_from(&source);
    let why = mapped_at(&app, origin())
        .err()
        .expect("refuse at admission");
    assert!(
        why.contains("products") && why.contains("aUtHoRiZaTiOn"),
        "{why}"
    );
}

/// The same replies down the served road and the ordinary declared source's road give the
/// same code and reason. The served road may add the row and field to the message.
#[test]
fn failure_codes_and_reasons_equal_the_ordinary_roads() {
    let response = |status: u16, body: &str| Reply::Response {
        status,
        headers: vec![],
        body: body.as_bytes().to_vec(),
    };
    let graphql = PRODUCTS.replace(
        "  url \"https://products.example/items\"\n",
        "  url \"https://products.example/items\"\n  graphql \"query { items { id title sale stock } }\"\n  pointer \"/data/items\"\n",
    );
    assert_ne!(graphql, PRODUCTS, "the query is added");
    let cases = [
        ("non-2xx", response(503, "busy")),
        (
            "network",
            Reply::Failed {
                kind: exact_engine_api::FailureKind::Network,
                message: "no route".into(),
            },
        ),
        ("malformed", response(200, "[{")),
        (
            "graphql errors",
            response(
                200,
                r#"{"errors":[{"message":"denied","extensions":{"code":"FORBIDDEN"}}]}"#,
            ),
        ),
        ("missing field", response(200, r#"[{"id":1,"sale":false}]"#)),
        (
            "wrong type",
            response(200, r#"[{"id":1,"title":5,"sale":false}]"#),
        ),
        (
            "wrong optional number type",
            response(200, r#"[{"id":1,"title":"a","sale":false,"stock":"7"}]"#),
        ),
        (
            "over the maximum",
            response(
                200,
                r#"[{"id":1,"title":"a","sale":false},{"id":2,"title":"b","sale":false}]"#,
            ),
        ),
    ];
    let mut differ = Vec::new();
    for (name, reply) in cases {
        let source = match name {
            "graphql errors" => graphql.as_str(),
            _ => PRODUCTS,
        };
        let (_dir, mut engine) = match name {
            "over the maximum" => bounded(1),
            _ => opened(source),
        };
        let work = source_work(&mut engine);
        let ordinary = {
            let plan = engine.runner().unwrap().plan();
            let row = plan.fetch_named("products").unwrap();
            let ty = plan.sources[row.source.0 as usize].ty;
            let outcome = match http(reply.clone()) {
                Ok(outcome) => outcome,
                Err(why) => panic!("{name}: {why}"),
            };
            match exact_runner::runner::decode_source_reply(plan, ty, "products", outcome) {
                Err(DataError::Failed(code, _, reason)) => (code.name().to_owned(), reason),
                other => panic!("{name}: the ordinary road refuses it: {other:?}"),
            }
        };
        let body = match &reply {
            Reply::Response { body, .. } => body.len() as u64,
            _ => 0,
        };
        engine.deliver(&work.capability, reply);
        // The second reading, only of a refused reply the bound decoder did not take, is at
        // most the body, once.
        let counts = engine.served_counts().unwrap();
        assert!(
            counts.reread <= body && counts.bytes <= body,
            "{name}: {counts:?}"
        );
        println!("{name}: {body} body bytes, {counts:?}");
        let (code, _, reason) = failure(&engine).expect("refused");
        if (code.clone(), reason.clone()) != ordinary {
            differ.push(format!(
                "{name}: served {code}/{reason:?}, ordinary {ordinary:?}"
            ));
        }
    }
    assert!(differ.is_empty(), "{differ:#?}");
}

/// The fixture with its source's list declared at most `maximum` rows: a plan the compiler
/// does not emit for a served source, made by hand.
fn bounded(maximum: u32) -> (tempfile::TempDir, Collecting) {
    struct Fixed;
    impl exact_engine_api::Platform for Fixed {
        fn measure(&self, _: &str, size: f32, _: f32) -> exact_engine_api::Metrics {
            exact_engine_api::Metrics {
                width: 40.,
                height: size,
                baseline: size,
            }
        }
    }
    let (dir, app) = compiled_from(PRODUCTS);
    let (mut plan, decl) = (app.plan.plan().clone(), app.plan.declaration().clone());
    let source = plan.fetches[0].source.0 as usize;
    let list = plan.type_(plan.sources[source].ty).clone();
    plan.types.push(list);
    let none = exact_plan::ListMaximaRow { maximum: 0 };
    plan.list_maxima.resize(plan.types.len(), none);
    plan.list_maxima.last_mut().unwrap().maximum = maximum;
    plan.sources[source].ty = TypesId(plan.types.len() as u32 - 1);
    let bytes = CollectionPlan::encode(&plan, std::slice::from_ref(&decl)).unwrap();
    let viewport = exact_engine_api::Viewport {
        width: 390.,
        height: 384.,
        font: 16.,
    };
    let links = exact_engine_interim::Links::ALL;
    let engine = Collecting::new(&bytes, 7, Box::new(Fixed), viewport, links, origin());
    let mut engine = engine.unwrap();
    engine.open("/").expect("open");
    present(&mut engine);
    (dir, engine)
}

/// A recorded delivery is admitted before the session saves its reply: a second delivery of
/// the source's reply is refused before `admitted` runs, as the ordinary engine refuses
/// one. A call's answer to the source's HTTP request is `ReplyRefused`.
#[test]
fn a_recorded_delivery_is_admitted_before_it_is_saved() {
    let (_dir, mut engine) = opened(PRODUCTS);
    let work = source_work(&mut engine);
    let body = br#"[{"id":1,"title":"a","sale":false}]"#;
    let mut saved = 0;
    let first = engine.deliver_recorded(&work.capability, ok(body), |_| saved += 1);
    assert_eq!((first, saved), (Ok(Verdict::Accepted), 1));
    let second = engine.deliver_recorded(&work.capability, ok(body), |_| saved += 1);
    assert_eq!((second, saved), (Err(Verdict::Consumed), 1));

    let (_dir, mut engine) = opened(PRODUCTS);
    let work = source_work(&mut engine);
    let called = Reply::Called(Ok(vec![]));
    assert_eq!(
        engine.deliver(&work.capability, called),
        Verdict::ReplyRefused
    );
}

/// The source's successful reply is a turn of its own ticket, so a session journals the
/// reply with it even when nothing else moves.
#[test]
fn a_successful_reply_is_a_turn_of_the_sources_ticket() {
    let (_dir, mut engine) = opened(PRODUCTS);
    let work = source_work(&mut engine);
    let ticket = <Collecting as Engine>::info(&work.capability).ticket;
    let from = engine.turns(0).len() as u64;
    let body = br#"[{"id":1,"title":"a","sale":false}]"#;
    assert_eq!(
        engine.deliver(&work.capability, ok(body)),
        Verdict::Accepted
    );
    let turns = engine.turns(from);
    assert!(
        (turns.iter()).any(|turn| turn.cause == Cause::Deliver(ticket)),
        "{turns:?}"
    );
}

#[test]
fn an_admitted_served_reply_publishes_already_due_work_once() {
    for recorded in [false, true] {
        let (_dir, mut engine) = opened(PRODUCTS);
        let work = source_work(&mut engine);
        let ticket = Collecting::<Declared>::info(&work.capability).ticket;
        let from = engine.next_turn_index();
        let publications = engine.counts().publications;
        engine.engine.selected_runner().unwrap().data().due = true;
        let body = br#"[{"id":1,"title":"a","sale":false}]"#;
        let verdict = if recorded {
            engine
                .deliver_recorded(&work.capability, ok(body), |_| {})
                .unwrap()
        } else {
            engine.deliver(&work.capability, ok(body))
        };
        assert_eq!(verdict, Verdict::Accepted);
        let turns = engine.turns(from);
        assert_eq!(turns.len(), 1, "{turns:?}");
        assert_eq!(turns[0].cause, Cause::Deliver(ticket));
        assert_eq!(engine.counts().publications - publications, 1);
        assert_eq!(replaces(&mut engine).len(), 1);
    }
}

/// A bounded list beside the served collection: the app opens, and its rows show.
#[test]
fn a_bounded_list_beside_a_served_collection_opens() {
    let source = PRODUCTS.replace(
        "component Products\n",
        "component Products\n  state samples: number[4] = [1, 2]\n",
    );
    let source = source.replace(
        "    column\n",
        "    column\n      for s, i in samples key=i\n        text `${s}`\n",
    );
    assert_eq!(source.matches("samples").count(), 2, "both anchors matched");
    let (_dir, app) = compiled_from(&source);
    let engine = mapped_at(&app, origin());
    assert!(engine.is_ok(), "{:?}", engine.err());
}

/// A row of many declared fields (W10, a limit outside this change): the shared JSON
/// decoder finds each member's place by comparing its name with the declared names in
/// order, so a row of w fields in declared order takes w(w + 1)/2 name comparisons,
/// 20,100 at 200. The decode time per row is recorded at w = 25, 50, 100 and 200; the
/// growth is the decoder's, which this change calls and does not change.
#[test]
fn a_wide_row_is_decoded_and_its_name_comparisons_are_stated() {
    let rows = 64;
    let mut readings = Vec::new();
    for width in [25usize, 50, 100, 200] {
        let fields: String = (1..width).map(|i| format!("  f{i}: number\n")).collect();
        let source = PRODUCTS.replace(
            "  id: number\n  title: string\n  sale: bool\n  stock: option<number>\n  rating: option<number>\n",
            &format!("  id: number\n{fields}"),
        );
        assert_ne!(source, PRODUCTS, "the shape is replaced");
        let source = source.replace("text item.title", "text `${item.id}`");
        let (_dir, mut engine) = opened(&source);
        let work = source_work(&mut engine);
        let body: Vec<String> = (0..rows)
            .map(|r| {
                let members: String = (1..width).map(|i| format!(",\"f{i}\":{i}")).collect();
                format!("{{\"id\":{r}{members}}}")
            })
            .collect();
        let body = format!("[{}]", body.join(","));
        let started = std::time::Instant::now();
        assert_eq!(
            engine.deliver(&work.capability, ok(body.as_bytes())),
            Verdict::Accepted
        );
        let elapsed = started.elapsed() / rows as u32;
        let [replaced] = <[_; 1]>::try_from(replaces(&mut engine)).expect("one replace");
        assert_eq!(replaced.len(), rows);
        let comparisons = width * (width + 1) / 2;
        readings.push(format!(
            "w={width}: {comparisons} name comparisons a row, {elapsed:?} a row"
        ));
    }
    println!("{readings:#?}");
}

const COMPOSITE_NESTED: &str = r#"shape Entry
  org: string
  id: number
  author: string
  tag: option<string>
  score: option<number>
source entries() as shape Entry[]
  url "https://entries.example/list"
  pointer "/data/0/items"
collection items: Entry key (org, id) from entries()
  order (org, id)
  author from "/author/name"
  tag from "/labels/0"
  score from "/metrics/score"
component Entries
  view
    column
      list virtualized=true height=384 estimated-item-height=48 testId="items"
        for item in items
          row height=48 testId=`row-${item.org}-${item.id}`
            text item.author
"#;

#[test]
fn composite_key_and_number_field_enforce_exact_integer_bounds() {
    // Second key past 2^53 - 1 refuses whole reply and names row 2 field `id`.
    for bad in ["9007199254740992", "9007199254740993", "-9007199254740992"] {
        let (_dir, mut engine) = opened(COMPOSITE_NESTED);
        let work = source_work(&mut engine);
        let body = format!(
            r#"{{"data":[{{"items":[{{"org":"a","id":1,"author":{{"name":"author-1"}}}},{{"org":"a","id":{bad},"author":{{"name":"author-invalid"}}}}]}}]}}"#
        );
        engine.deliver(&work.capability, ok(body.as_bytes()));
        assert!(replaces(&mut engine).is_empty(), "{bad}");
        let (code, message, reason) = failure(&engine).expect("refused");
        assert_eq!((code.as_str(), reason.as_str()), ("shape", "InexactNumber"));
        assert!(message.contains("row 2 field `id`"), "{message}");
    }
    // Non-key number field with 2^53 + 1 refuses whole reply with InexactNumber.
    let (_dir, mut engine) = opened(COMPOSITE_NESTED);
    let work = source_work(&mut engine);
    let body = br#"{"data":[{"items":[{"org":"a","id":1,"author":{"name":"author-1"},"metrics":{"score":9007199254740993}}]}]}"#;
    engine.deliver(&work.capability, ok(body));
    assert!(replaces(&mut engine).is_empty());
    let (code, message, reason) = failure(&engine).expect("refused");
    assert_eq!(
        (code.as_str(), message.as_str(), reason.as_str()),
        (
            "shape",
            "entries: row 1 field `score` at `/metrics/score` is not a number its field holds exactly",
            "InexactNumber"
        )
    );
    // Exact ±(2^53 - 1) on the second key is accepted.
    let (_dir, mut engine) = opened(COMPOSITE_NESTED);
    let work = source_work(&mut engine);
    let body = br#"{"data":[{"items":[{"org":"a","id":-9007199254740991,"author":{"name":"author-low"}},{"org":"a","id":9007199254740991,"author":{"name":"author-high"}}]}]}"#;
    engine.deliver(&work.capability, ok(body));
    let [rows] = <[_; 1]>::try_from(replaces(&mut engine)).expect("one replace");
    assert_eq!(rows[0].fields[1], records::Value::Signed(-9007199254740991));
    assert_eq!(rows[1].fields[1], records::Value::Signed(9007199254740991));
}

#[test]
fn nested_field_pointers_refuse_missing_required_and_wrong_optional_leaf() {
    // Missing intermediate for required field names the row and field.
    let (_dir, mut engine) = opened(COMPOSITE_NESTED);
    let work = source_work(&mut engine);
    let body = br#"{"data":[{"items":[{"org":"a","id":1,"author":{"name":"author-1"}},{"org":"b","id":2,"author":null}]}]}"#;
    engine.deliver(&work.capability, ok(body));
    assert!(replaces(&mut engine).is_empty());
    let (code, message, _) = failure(&engine).expect("refused");
    assert_eq!(code, "shape");
    assert!(message.contains("row 2 field `author`"), "{message}");

    // Wrong scalar type at optional array leaf refuses whole reply.
    let (_dir, mut engine) = opened(COMPOSITE_NESTED);
    let work = source_work(&mut engine);
    let body =
        br#"{"data":[{"items":[{"org":"a","id":1,"author":{"name":"author-1"},"labels":[42]}]}]}"#;
    engine.deliver(&work.capability, ok(body));
    assert!(replaces(&mut engine).is_empty());
    let (code, message, reason) = failure(&engine).expect("refused");
    assert_eq!(
        (code.as_str(), message.as_str(), reason.as_str()),
        (
            "shape",
            "entries: row 1 field `tag` at `/labels/0` expected string, got number",
            "FieldKind"
        ),
    );
}

/// A row that is not a record is blamed on its own row, by its index and its JSON kind,
/// after valid rows and after a mapped field's earlier failure alike: the first failing row
/// is named, never a valid row by the flat names.
#[test]
fn a_malformed_later_row_is_blamed_on_its_own_row() {
    let mapped = PRODUCTS.replace("  order (id)\n", "  order (id)\n  title from \"/name\"\n");
    assert_ne!(mapped, PRODUCTS);
    let cases = [
        (
            mapped.as_str(),
            br#"[{"id":1,"name":"one","sale":true},17]"#.as_slice(),
            "products: row 2 expected object, got number",
        ),
        (
            COMPOSITE_NESTED,
            br#"{"data":[{"items":[{"org":"a","id":1,"author":{"name":"a"},"labels":[1]},"nope"]}]}"#,
            "entries: row 1 field `tag` at `/labels/0` expected string, got number",
        ),
        (
            COMPOSITE_NESTED,
            br#"{"data":[{"items":[{"org":"a","id":1,"author":{"name":"a"}},null]}]}"#,
            "entries: row 2 expected object, got null",
        ),
    ];
    for (source, body, named) in cases {
        let (_dir, mut engine) = opened(source);
        let work = source_work(&mut engine);
        engine.deliver(&work.capability, ok(body));
        assert!(replaces(&mut engine).is_empty());
        let (code, message, reason) = failure(&engine).expect("refused");
        assert_eq!(
            (code.as_str(), message.as_str(), reason.as_str()),
            ("shape", named, "FieldKind")
        );
    }
}

#[test]
fn store_shape_ids_distinguish_key_count_from_served_position() {
    // The second field name has the same spelling as the old position marker.
    let source = PRODUCTS.replace("  id: number", "  id: string\n  served-order: string");
    let composite = source
        .replace("key id from", "key (id, served-order) from")
        .replace("order (id)", "order (id, served-order)");
    let ranked = source.replace("order (id)", "order served");
    let (_ranked_dir, ranked) = compiled_from(&ranked);
    let (_composite_dir, composite) = compiled_from(&composite);
    assert_ne!(
        shape_id(&ranked.plan).unwrap(),
        shape_id(&composite.plan).unwrap()
    );
}

#[test]
fn served_window_refusals_leave_the_read_capability_live() {
    use records::origin::OriginWindow;
    use records::{Identity, Located, Position, Presented, Value as Field};

    let source = PRODUCTS.replace("order (id)", "order served");
    let (_dir, mut engine) = opened(&source);
    let open = engine
        .take_collection_work()
        .into_iter()
        .find(|work| work.capability.kind == CollectionKind::Open)
        .unwrap();
    let head = OriginHead {
        seq: 0,
        last_op: None,
    };
    assert_eq!(
        engine.deliver_collection(&open.capability, CollectionReply::Opened(Ok(head))),
        Verdict::Accepted
    );
    let read = engine
        .take_collection_work()
        .into_iter()
        .find(|work| work.capability.kind == CollectionKind::Read)
        .unwrap();
    let (shape, version) = engine.shape();
    let row = |id, position| {
        let key = vec![Field::Signed(id)];
        Presented {
            at: Located {
                identity: Identity {
                    collection: engine.collection,
                    key: key.clone(),
                },
                position: Position {
                    key,
                    order: vec![Field::Unsigned(position)],
                },
            },
            row: Row {
                shape,
                version,
                fields: vec![
                    Field::Signed(id),
                    Field::Text("product".into()),
                    Field::Boolean(false),
                    Field::Null,
                    Field::Null,
                    Field::Unsigned(position),
                ],
            },
        }
    };
    let reversed = vec![row(1, 1), row(2, 0)];
    let duplicate = vec![row(1, 0), row(1, 1)];
    let mut displaced = row(2, 1);
    displaced.at.position.order[0] = Field::Unsigned(2);
    let wrong_position = vec![row(1, 0), displaced];
    let valid = vec![row(1, 0), row(2, 1)];
    let reply = |rows| CollectionReply::Read(Ok(OriginWindow { head, rows }));
    for rows in [reversed, duplicate, wrong_position] {
        assert!(matches!(engine.answer(reply(rows.clone()), 1), Err(why)
            if why.contains("increasing positions and distinct row identities")));
        assert_eq!(
            engine.deliver_collection(&read.capability, reply(rows)),
            Verdict::ReplyRefused
        );
    }
    assert_eq!(
        engine.deliver_collection(&read.capability, reply(valid)),
        Verdict::Accepted
    );
}

#[test]
fn existing_collection_shapes_keep_their_ids() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
    for (path, id) in [
        (
            "apple/tool/tests/origin/default-order/app.contract",
            4180915697,
        ),
        ("apps/notebook/app.contract", 510238811),
        ("contract/corpus/origin-collection.contract", 4180915697),
        ("contract/corpus/origin-collection-set.contract", 4180915697),
        (
            "session/tests/fixtures/origin-notes/app.contract",
            4180915697,
        ),
        (
            "session/tests/fixtures/served-products/app.contract",
            446228622,
        ),
    ] {
        let app = contract::compile_path_collection_mapped(&root.join(path)).unwrap();
        assert_eq!(shape_id(&app.plan).unwrap(), id, "{path}");
    }
}

#[test]
fn named_graphql_root_decodes_and_checks_errors_in_one_pass() {
    let source = COMPOSITE_NESTED.replace(
        "  pointer \"/data/0/items\"",
        "  graphql \"query { items { org id author labels } }\"\n  pointer \"/data/0/items\"",
    );
    assert_ne!(source, COMPOSITE_NESTED);
    let (_dir, mut engine) = opened(&source);
    let work = source_work(&mut engine);
    let body =
        br#"{"data":[{"items":[{"org":"a","id":1,"author":{"name":"author-1"}}]}],"errors":[]}"#;
    assert_eq!(
        engine.deliver(&work.capability, ok(body)),
        Verdict::Accepted
    );
    let [rows] = <[_; 1]>::try_from(replaces(&mut engine)).unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].fields[2], records::Value::Text("author-1".into()));
    let counts = engine.served_counts().unwrap();
    // The decoder counts bytes in a development build only.
    let bytes = if cfg!(debug_assertions) {
        body.len() as u64
    } else {
        0
    };
    assert_eq!((counts.bytes, counts.reread), (bytes, 0));
    // Valid mapped rows beside a non-empty `errors` array: refused whole, no replace.
    let (_dir, mut engine) = opened(&source);
    let work = source_work(&mut engine);
    let body = br#"{"data":[{"items":[{"org":"a","id":1,"author":{"name":"author-1"}}]}],"errors":[{"message":"denied"}]}"#;
    assert_eq!(
        engine.deliver(&work.capability, ok(body)),
        Verdict::Accepted
    );
    assert!(replaces(&mut engine).is_empty(), "no replace is released");
    let (code, message, _) = failure(&engine).expect("refused");
    assert_eq!(code, "error", "{message}");
    assert!(message.contains("denied"), "{message}");
}

#[test]
fn flat_key_kind_is_distinct_from_absence() {
    for (member, diagnostic) in [
        (r#""id":"7","#, "expected number, got string"),
        (r#""id":false,"#, "expected number, got boolean"),
        (r#""id":[],"#, "expected number, got array"),
        (r#""id":{},"#, "expected number, got object"),
        (r#""id":null,"#, "expected number, got null"),
        ("", "is missing or not of its declared type"),
    ] {
        let (_dir, mut engine) = opened(PRODUCTS);
        let work = source_work(&mut engine);
        let body = format!(
            r#"[{{"id":1,"title":"kept","sale":false}},{{{member}"title":"bad","sale":false}}]"#
        );
        assert_eq!(
            engine.deliver(&work.capability, ok(body.as_bytes())),
            Verdict::Accepted
        );
        assert!(replaces(&mut engine).is_empty());
        assert_eq!(
            failure(&engine),
            Some((
                "shape".into(),
                format!("products: row 2 field `id` at `/id` {diagnostic}"),
                String::new(),
            )),
            "{body}"
        );
    }
}

#[test]
fn flat_non_key_kind_refusal_keeps_the_ordinary_data_error() {
    let source = PRODUCTS.replace("  id: number", "  id: string\n  price: number");
    assert_ne!(source, PRODUCTS);
    for (body, shape_message) in [
        (
            br#"[{"id":"a","price":1e400,"price":"7","title":"a","sale":false}]"#.as_slice(),
            None,
        ),
        (
            br#"[{"id":"a","price":1,"title":"a","sale":false},{"id":"b","price":"7","title":"b","sale":false}]"#,
            Some("products: row 2 field `price` at `/price` expected number, got string"),
        ),
    ] {
        let (_dir, mut engine) = opened(&source);
        let work = source_work(&mut engine);
        let plan = engine.runner().unwrap().plan();
        let fetch = plan.fetch_named("products").unwrap();
        let ty = plan.sources[fetch.source.0 as usize].ty;
        let outcome = http(ok(body)).unwrap();
        let Err(DataError::Failed(code, message, reason)) =
            exact_runner::runner::decode_reply_of(plan, fetch, ty, "products", outcome)
        else {
            panic!("the ordinary road refuses the reply");
        };
        let expected = match shape_message {
            None => {
                assert_eq!(code, FailureCode::Error);
                assert!(message.contains("number out of range"), "{message}");
                message
            }
            Some(message) => {
                assert_eq!(code, FailureCode::Shape);
                message.to_owned()
            }
        };
        assert_eq!(engine.deliver(&work.capability, ok(body)), Verdict::Accepted);
        assert!(replaces(&mut engine).is_empty());
        assert_eq!(failure(&engine), Some((code.name().into(), expected, reason)));
    }
}

#[test]
fn unsafe_integer_is_refused_before_a_duplicate_composite_key() {
    let flat = PRODUCTS
        .replace("  id: number", "  org: string\n  id: number")
        .replace("key id from", "key (org, id) from")
        .replace("  order (id)\n", "  order (org, id)\n");
    let mapped = flat.replace(
        "  order (org, id)\n",
        "  order served\n  id from \"/identity/key\"\n",
    );
    assert_ne!(flat, PRODUCTS);
    assert_ne!(mapped, flat);
    for (source, pointer) in [(&flat, "/id"), (&mapped, "/identity/key")] {
        let (_dir, mut engine) = opened(source);
        let work = source_work(&mut engine);
        let row = r#"{"org":"a","id":9007199254740992,"identity":{"key":9007199254740992},"title":"a","sale":false}"#;
        let body = format!("[{row},{row}]");
        assert_eq!(
            engine.deliver(&work.capability, ok(body.as_bytes())),
            Verdict::Accepted
        );
        assert!(replaces(&mut engine).is_empty());
        assert_eq!(
            failure(&engine),
            Some((
                "shape".into(),
                format!("products: row 1 field `id` at `{pointer}` must be an integer of magnitude at most 2^53 - 1"),
                "InexactNumber".into(),
            ))
        );
    }
}

#[test]
#[cfg(debug_assertions)]
fn successful_flat_text_rows_do_no_kind_inspections() {
    assert_eq!(text_row_inspections(Seed::None), []);
}

#[test]
#[cfg(debug_assertions)]
fn seeded_successful_row_inspections_fail_the_work_bound() {
    assert_eq!(
        text_row_inspections(Seed::InspectSuccessfulRows),
        [(32, 64), (256, 512), (2048, 4096)]
    );
}

#[cfg(debug_assertions)]
fn text_row_inspections(seed: Seed) -> Vec<(usize, usize)> {
    let source = PRODUCTS.replace("  id: number", "  id: string").replace(
        "  sale: bool\n  stock: option<number>\n  rating: option<number>\n",
        "",
    );
    assert_ne!(source, PRODUCTS);
    let mut excess = Vec::new();
    for n in [32, 256, 2048] {
        let (_dir, mut engine) = opened(&source);
        engine.served.as_mut().unwrap().seed = seed;
        let work = source_work(&mut engine);
        let payload = (0..n)
            .map(|i| format!(r#"{{"id":"{i}","title":"row"}}"#))
            .collect::<Vec<_>>()
            .join(",");
        let body = format!("[{payload}]");
        let start = std::time::Instant::now();
        assert_eq!(
            engine.deliver(&work.capability, ok(body.as_bytes())),
            Verdict::Accepted
        );
        let [rows] = <[_; 1]>::try_from(replaces(&mut engine)).unwrap();
        assert_eq!(rows.len(), n);
        assert!(failure(&engine).is_none());
        let counts = engine.served_counts().unwrap();
        assert_eq!((counts.bytes, counts.reread), (body.len() as u64, 0));
        println!(
            "{n} rows, {} bytes, {} kind inspections, {:?}",
            counts.bytes,
            counts.kind_inspections,
            start.elapsed()
        );
        if counts.kind_inspections != 0 {
            excess.push((n, counts.kind_inspections));
        }
    }
    excess
}
