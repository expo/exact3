//! Arrange payloads preserve exact string keys; physical admission is Runner-owned.
use crate::exact_runner::{DataError, DataSource, Event, Runner};
use crate::exact_runner::Kernel;
use exact_kernel_style::PropId;
use exact_plan::{EventKind, Value};

struct Rows;
impl DataSource for Rows {
    fn query(&mut self, _: &str, _: &[Value]) -> Result<Value, DataError> {
        Ok(Value::list(vec![Value::str(""), Value::str("a,🦀\n")]))
    }
}
fn source(params: &str, target: &str, callback: &str) -> String {
    format!("component App\n  state received = \"initial\"\n  resource rows = rows() as shape string[]\n  action receive({params})\n    received = item\n  view\n    list id=\"arrange\" virtualized=true height=200 reorderdrop={callback} testId=\"list\"\n      for x in rows key=x\n        column reorderFor={target} testId=`grip-${{x}}`\n          text x\n")
}
#[test]
fn reorder_prop_event_roundtrip_and_exact_payload_types() {
    let p = contract::compile(&source(
        "item: string, before: option<string>",
        "\"arrange\"",
        "receive",
    ))
    .unwrap();
    let p = exact_plan::Plan::decode(&p.encode()).unwrap();
    let mut r = Runner::boot(p, Rows, Kernel::with_monospace(), Default::default(), "/").unwrap();
    assert_eq!(PropId::from_name("reorderFor").unwrap() as u16, 77);
    assert_eq!(EventKind::from_name("reorderdrop").unwrap() as u8, 17);
    let list = r
        .kernel()
        .node_by_key(r.kernel().find_by_test_id("list")[0])
        .unwrap()
        .id;
    assert_eq!(r.handlers_of(list), vec![EventKind::Reorderdrop]);
    r.dispatch(
        list,
        Event::ReorderDrop {
            item: "a,🦀\n".into(),
            before: Some(String::new()),
        },
    )
    .unwrap();
    assert_eq!(r.slot("received"), Some(&Value::str("a,🦀\n")));
    assert_eq!(EventKind::Transformrelease as u8, 16);
    assert_eq!(PropId::TransformDragFor as u16, 76);
}
#[test]
fn reorder_handler_rejects_wrong_option_and_key_types_after_currying() {
    for params in [
        "item: number, before: option<string>",
        "item: string, before: string",
        "item: string, before: option<number>",
        "item: string",
    ] {
        let invalid = source(params, "\"arrange\"", "receive")
            .replace("received = item", "received = \"constant\"");
        let error = contract::compile(&invalid).unwrap_err().to_string();
        assert!(
            error.contains("handler-type")
                || error.contains("handler-payload")
                || error.contains("handler-arity"),
            "{error}"
        );
    }
    assert!(contract::compile(&source(
        "item: string, before: option<string>",
        "12",
        "receive"
    ))
    .is_err());
    contract::compile(&source(
        "origin: string, item: string, before: option<string>",
        "\"arrange\"",
        "receive(\"curried\")",
    ))
    .unwrap();
}

#[test]
fn reorderdrop_refuses_a_numeric_index_as_the_row_key() {
    let src = r#"component App
  state rows = ["a", "b", "c", "d", "e", "f", "g", "h"]
  state dropped = ""
  action receive(item: string, before: option<string>)
    dropped = item
  view
    list id="arrange" testId="list" virtualized=true height=100 reorderdrop=receive
      for name in rows key=rows.indexOf(name)
        column reorderFor="arrange" testId=`grip-${name}` height=20
          text name
"#;
    let e = contract::compile(src).unwrap_err();
    assert_eq!(
        (e.id.as_str(), e.message.as_str(), e.span.line, e.span.col),
        (
            "lower-reorder-key",
            "`reorderdrop` passes row keys as strings, so key this `for` by a string that identifies the item, not by a `number`",
            8,
            33,
        )
    );
}

#[test]
fn numeric_keys_remain_valid_for_collections_without_reorderdrop() {
    let base = source(
        "item: string, before: option<string>",
        "\"arrange\"",
        "receive",
    );
    let numeric = base
        .replace("shape string[]", "shape number[]")
        .replace("text x", "text `${x}`");
    assert_eq!(
        contract::compile(&numeric).unwrap_err().id,
        "lower-reorder-key"
    );
    let plain = numeric.replace(" reorderdrop=receive", "");
    contract::compile(&plain).unwrap();
    contract::compile(&base.replace("shape string[]", r#"shape enum<"0", "1">[]"#)).unwrap();
}
