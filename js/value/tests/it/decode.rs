use exact_js_value::{
    from_json, from_json_text, reply_from_json_slice, reply_from_json_text, Shape,
};
use exact_plan::Value;
use serde_json::Value as Json;

fn legacy(text: &str, shape: &Shape) -> Result<Value, String> {
    serde_json::from_str(text)
        .map_err(|e| e.to_string())
        .and_then(|json| from_json(&json, shape))
}

fn equal(actual: Result<Value, String>, expected: Result<Value, String>, context: &str) {
    // Value's ordinary PartialEq treats -0 as +0. The wire bytes don't.
    assert_eq!(
        actual.map(|v| v.to_bytes()),
        expected.map(|v| v.to_bytes()),
        "{context}"
    );
}

fn record() -> Shape {
    Shape::record(vec![
        ("name".into(), Shape::String),
        ("count".into(), Shape::Number),
        ("enabled".into(), Shape::option(Shape::Bool)),
    ])
}

#[test]
fn direct_decode_matches_the_existing_shape_and_json_rules() {
    let shapes = [
        Shape::Unit,
        Shape::Bool,
        Shape::Number,
        Shape::String,
        Shape::option(Shape::Number),
        Shape::option(Shape::option(Shape::String)),
        Shape::list(Shape::option(Shape::Number)),
        Shape::record(vec![]),
        record(),
        Shape::list(record()),
        Shape::record(vec![
            ("name".into(), Shape::String),
            ("name".into(), Shape::String),
        ]),
    ];
    let values = [
        "null",
        "true",
        "false",
        "0",
        "-0",
        "-0.0",
        "1.0",
        "1e-9999",
        "-1e-9999",
        "9007199254740993",
        "18446744073709551615",
        "18446744073709551616",
        "-9223372036854775808",
        "-9223372036854775809",
        "1.7976931348623157e308",
        "1e309",
        "1e9999",
        "NaN",
        "Infinity",
        "01",
        "1.",
        "+1",
        "--1",
        "1e",
        "",
        " ",
        "null true",
        "[",
        "[1,]",
        "{\"x\":}",
        "{\"x\":0,}",
        r#""plain""#,
        r#""\u0000é😀\u2028\u2029\"\\\n\t""#,
        r#""\ud83d\ude00""#,
        r#""\ud800""#,
        r#""\udfff""#,
        r#""\x00""#,
        "[]",
        "[1, null, -0, 1.25]",
        "[1, false, 1e9999]",
        "{}",
        r#"{"name":"one","count":2,"enabled":false}"#,
        r#"{"enabled":null,"count":-0,"name":"last"}"#,
        r#"{"name":2,"name":"last","count":2,"enabled":true}"#,
        r#"{"name":{"wrong":[0,false]},"name":"last","count":2,"enabled":true}"#,
        r#"{"name":"first","name":2,"count":2,"enabled":true}"#,
        r#"{"name":"first","count":2,"count":3,"enabled":true}"#,
        r#"{"name":"first","count":2,"enabled":true,"z":0,"a":1,"z":2}"#,
        r#"{"count":false,"z":0,"name":4,"enabled":true}"#,
        r#"{"name":"one","enabled":true,"z":0}"#,
        r#"{"name":"one","count":2,"enabled":null,"extra":1e9999}"#,
        r#"{"name":1e9999,"name":"last","count":2,"enabled":true}"#,
        r#"{"name":"one","extra":true}"#,
    ];
    for shape in &shapes {
        for text in values {
            equal(
                from_json_text(text, shape),
                legacy(text, shape),
                &format!("{shape:?}: {text}"),
            );
        }
    }
}

#[test]
fn nested_duplicate_errors_can_be_overwritten_and_error_order_is_declared_order() {
    let shape = Shape::record(vec![
        ("first".into(), Shape::list(record())),
        ("second".into(), Shape::Number),
    ]);
    for text in [
        r#"{"first":[{"name":5}],"first":[],"second":1}"#,
        r#"{"first":[{"name":5}],"second":1}"#,
        r#"{"second":null,"first":[{"name":5}]}"#,
        r#"{"first":[],"second":1,"extra":false,"extra":{}}"#,
    ] {
        equal(from_json_text(text, &shape), legacy(text, &shape), text);
    }
}

#[test]
fn recursion_limit_also_applies_inside_discarded_values_and_envelopes() {
    for depth in [63, 64, 65, 125, 126, 127, 128, 129, 140] {
        let text = format!("{}0{}", "[".repeat(depth), "]".repeat(depth));
        let mut shape = Shape::Number;
        for _ in 0..depth {
            shape = Shape::list(shape);
        }
        for shape in [&shape, &Shape::Bool] {
            equal(from_json_text(&text, shape), legacy(&text, shape), &text);
            compare_reply(&format!(r#"{{"tag":0,"value":{text}}}"#), shape);
            compare_reply(&format!(r#"{{"tag":2,"extra":{text}}}"#), shape);
        }
    }
}

fn compare_reply(text: &str, shape: &Shape) {
    let expected = serde_json::from_str::<Json>(text);
    for actual in [
        reply_from_json_text(text, shape),
        reply_from_json_slice(text.as_bytes(), shape),
    ] {
        match (&expected, actual) {
            (Ok(json), Ok(reply)) => {
                equal(
                    reply.value,
                    from_json(json.get("value").unwrap_or(&Json::Null), shape),
                    text,
                );
                let mut fields = json.clone();
                if let Json::Object(fields) = &mut fields {
                    fields.remove("value");
                }
                assert_eq!(reply.fields, fields, "{text}");
            }
            (Err(expected), Err(actual)) => {
                assert_eq!(actual.to_string(), expected.to_string(), "{text}")
            }
            (expected, _) => panic!("envelope parse mismatch for {text}: expected {expected:?}"),
        }
    }
}

#[test]
fn envelopes_keep_metadata_errors_missing_values_and_last_duplicate_values() {
    for shape in [Shape::Unit, Shape::Number, record()] {
        for text in [
            "null",
            "0",
            "-0",
            "0.5",
            "true",
            r#""text""#,
            "[]",
            "[0]",
            "{}",
            r#"{"tag":0}"#,
            r#"{"tag":0,"value":null}"#,
            r#"{"tag":0,"value":false,"value":12}"#,
            r#"{"tag":0,"value":{},"value":{"name":"yes","count":1,"enabled":null}}"#,
            r#"{"tag":0,"value":12,"tag":2,"message":"no","writes":[["x","y"]]}"#,
            r#"{"tag":0,"value":12,"extra":1e9999}"#,
            r#"{"tag":0,"value":1e9999,"value":12}"#,
            r#"{"tag":0,"value":12} []"#,
        ] {
            compare_reply(text, &shape);
        }
    }
    assert!(reply_from_json_slice(b"{\"tag\":0,\"value\":\"\xff\"}", &Shape::String).is_err());
}

#[test]
fn nested_hand_built_record_shapes_keep_the_json_oracle_behavior() {
    let records = [
        Shape::record(vec![]),
        record(),
        Shape::record(vec![
            ("name".into(), Shape::String),
            ("name".into(), Shape::String),
        ]),
        Shape::record(vec![
            ("name".into(), Shape::String),
            ("name".into(), Shape::Number),
        ]),
    ];
    let texts = [
        "null",
        "[]",
        "{}",
        r#"{"name":"one"}"#,
        r#"{"name":1,"name":"last"}"#,
        r#"{"name":"one","count":2,"enabled":false}"#,
        r#"{"enabled":null,"count":-0,"name":"last"}"#,
        r#"{"name":"one","extra":1e9999}"#,
        r#"{"name":"one","extra":0}"#,
    ];
    for shape in &records {
        for text in texts {
            for (shape, text) in [
                (shape.clone(), text.to_string()),
                (Shape::option(shape.clone()), text.to_string()),
                (Shape::list(shape.clone()), format!("[{text},{text}]")),
                (
                    Shape::record(vec![
                        ("child".into(), shape.clone()),
                        ("sibling".into(), record()),
                    ]),
                    format!(
                        r#"{{"sibling":{{"enabled":true,"count":2,"name":"ok"}},"child":{text}}}"#
                    ),
                ),
            ] {
                equal(from_json_text(&text, &shape), legacy(&text, &shape), &text);
                compare_reply(&format!(r#"{{"tag":0,"value":{text}}}"#), &shape);
            }
        }
    }
    // A hand-built shape can be deeper than plan shapes, even with a tiny answer.
    // Shape inspection must not introduce a new depth refusal.
    for depth in [63, 64, 65, 128, 1024] {
        let mut shape = record();
        for _ in 0..depth {
            shape = Shape::option(shape);
        }
        for text in ["null", r#"{"name":"one","count":2,"enabled":true}"#] {
            equal(from_json_text(text, &shape), legacy(text, &shape), text);
            compare_reply(&format!(r#"{{"tag":0,"value":{text}}}"#), &shape);
        }
    }
}

#[test]
fn tiny_answers_keep_wide_unused_shapes_and_missing_envelopes_compatible() {
    for width in [0, 1, 64, 128, 4096] {
        let mut fields: Vec<_> = (0..width)
            .map(|i| (format!("field{i}"), Shape::String))
            .collect();
        for duplicate in [false, true] {
            if duplicate && width > 1 {
                fields[width - 1].0 = fields[0].0.clone();
            }
            for (shape, text) in [
                (Shape::list(Shape::record(fields.clone())), "[]"),
                (Shape::option(Shape::record(fields.clone())), "null"),
            ] {
                equal(from_json_text(text, &shape), legacy(text, &shape), text);
                for envelope in [
                    format!(r#"{{"tag":0,"value":{text}}}"#),
                    r#"{"tag":3,"call":1}"#.into(),
                    r#"{"tag":0}"#.into(),
                ] {
                    compare_reply(&envelope, &shape);
                }
            }
        }
    }
    // Exhausting the optional scan cannot hide a late duplicate field name.
    let mut fields: Vec<_> = (0..128)
        .map(|i| (format!("field{i}"), Shape::Number))
        .collect();
    fields[127].0 = fields[126].0.clone();
    let shape = Shape::record(fields);
    let text = format!(
        "{{{}}}",
        (0..127)
            .map(|i| format!("\"field{i}\":{i}"))
            .collect::<Vec<_>>()
            .join(",")
    );
    equal(from_json_text(&text, &shape), legacy(&text, &shape), &text);
    compare_reply(&format!(r#"{{"tag":0,"value":{text}}}"#), &shape);
}

#[test]
fn shared_plan_type_dag_builds_each_type_row_once_and_shares_subshapes() {
    use exact_js_value::PlanShapes;
    use exact_plan::builder::PlanBuilder;
    use exact_plan::TypeKind;
    use std::collections::HashSet;
    use std::sync::Arc;

    // 20 nested record levels where each level references the previous level twice:
    // 2^20 = 1,048,576 unshared nodes, but only 21 distinct plan type rows.
    const DEPTH: usize = 20;
    let mut builder = PlanBuilder::new(0, 0);
    let mut ty = builder.primitive(TypeKind::Number);
    for level in 0..DEPTH {
        let name = format!("Pair{level}");
        ty = builder.record(&name, &[("left", ty), ("right", ty)]);
    }
    let opt_top = builder.option(ty);
    let list_top = builder.list(ty);
    let root = builder.record(
        "Root",
        &[("opt", opt_top), ("list", list_top), ("direct", ty)],
    );
    let plan = builder.finish().expect("valid DAG plan");

    let mut shapes = PlanShapes::new(&plan);
    let shape = shapes.shape(root).expect("DAG shape builds without blowup");
    assert_eq!(
        shapes.constructions(),
        DEPTH + 4,
        "each unique plan type row (1 primitive + {DEPTH} pairs + option + list + root) constructs once"
    );
    assert_eq!(Shape::from_plan(&plan, root).unwrap(), shape);

    // Count unique composite allocations reachable from `shape`: each distinct record/option/list
    // allocation appears once even though the tree expansion has > 3 * 2^20 paths.
    fn collect_unique(shape: &Shape, records: &mut HashSet<usize>, wrappers: &mut HashSet<usize>) {
        match shape {
            Shape::Record(fields) => {
                if records.insert(fields.as_ptr() as usize) {
                    for (_, child) in fields {
                        collect_unique(child, records, wrappers);
                    }
                }
            }
            Shape::Option(inner) | Shape::List(inner) => {
                if wrappers.insert(Arc::as_ptr(inner) as usize) {
                    collect_unique(inner, records, wrappers);
                }
            }
            Shape::Number | Shape::Bool | Shape::String | Shape::Unit => {}
        }
    }
    let mut records = HashSet::new();
    let mut wrappers = HashSet::new();
    collect_unique(&shape, &mut records, &mut wrappers);
    assert_eq!(
        records.len(),
        DEPTH + 1,
        "one shared field slice per record row"
    );
    assert_eq!(
        wrappers.len(),
        1,
        "option(Pair19) and list(Pair19) share one Arc<Shape> for Pair19"
    );

    // Verify direct structural sharing between left and right at every level.
    let mut cursor = match &shape {
        Shape::Record(fields) => &fields[2].1,
        other => panic!("expected root record, got {other:?}"),
    };
    for level in (0..DEPTH).rev() {
        let Shape::Record(fields) = cursor else {
            panic!("expected Pair{level} record");
        };
        assert_eq!(fields.len(), 2);
        if level > 0 {
            let (Shape::Record(left), Shape::Record(right)) = (&fields[0].1, &fields[1].1) else {
                panic!("expected Pair{} children", level - 1);
            };
            assert_eq!(
                left.as_ptr(),
                right.as_ptr(),
                "left and right fields at level {level} must share one RecordFields allocation"
            );
        }
        cursor = &fields[0].1;
    }

    // Sharing across repeated sources/calls in one PlanShapes keeps total constructions linear.
    let again = shapes.shape(ty).expect("cached type row");
    assert_eq!(shapes.constructions(), DEPTH + 4);
    assert_eq!(
        &again,
        match &shape {
            Shape::Record(fields) => &fields[2].1,
            _ => unreachable!(),
        }
    );

    // Depth bound (> 64) still applies accurately even when a subshape was cached at shallow depth.
    let mut deep_builder = PlanBuilder::new(0, 0);
    let mut sub = deep_builder.primitive(TypeKind::Number);
    for i in 0..40 {
        sub = deep_builder.record(&format!("Sub{i}"), &[("a", sub), ("b", sub)]);
    }
    let mut deep_branch = sub;
    for i in 0..25 {
        deep_branch = deep_builder.record(&format!("Wrap{i}"), &[("next", deep_branch)]);
    }
    // `shallow` visits `sub` first at depth 1 (total 41 <= 64), then `deep` visits `sub` at depth
    // 26 (total 66 > 64) and must still be refused.
    let combined = deep_builder.record("Combined", &[("shallow", sub), ("deep", deep_branch)]);
    let deep_plan = deep_builder.finish().expect("valid deep plan");
    let err = Shape::from_plan(&deep_plan, combined).unwrap_err();
    assert!(
        err.contains("deeper than 64"),
        "expected depth limit refusal, got {err}"
    );
}
