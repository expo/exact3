//! Which fields the JS target gives `fieldValue` and `filterInput` (field.rs).

const SOURCE: &str = r#"component App
  state digits = "40"
  state draft = ""
  state shown = "kept"
  state on = false
  action editDigits(v: string)
    digits = v.split("").filter(c => "0123456789".includes(c)).join("")
  action keepDraft(v: string)
    draft = v
  action noWrite(v: string)
    let n = 1
  action keepOn(v: bool)
    on = v
  view
    column
      input value=digits input=editDigits testId="digits" aria-label="Digits"
      textarea value=digits input=editDigits testId="area" aria-label="Area"
      input value=shown input=noWrite testId="still" aria-label="Still"
      input value=shown testId="bare" aria-label="Bare"
      input input=keepDraft testId="unbound" aria-label="Unbound"
      input type="checkbox" checked=on input=keepOn testId="box" aria-label="Box"
"#;

/// A text field with a bound `value` and a writing `input` action takes both;
/// one whose action writes nothing, one with no `input` action, one with no
/// bound `value` (nothing to show again) and a checkbox take neither.
#[test]
fn only_a_text_field_with_a_writing_input_action_filters() {
    let js = crate::emit::emit(&contract::compile(SOURCE).unwrap(), false, false)
        .unwrap()
        .js;
    assert_eq!(js.matches(".$field=fieldValue(").count(), 2, "{js}");
    assert_eq!(js.matches("filterInput(").count(), 2, "{js}");
    let still = js.find("\"still\"").expect("the still field");
    let bare = js.find("\"bare\"").expect("the bare field");
    let unbound = js.find("\"unbound\"").expect("the unbound field");
    let field_at = js.rfind(".$field=fieldValue(").unwrap();
    let filter_at = js.rfind("filterInput(").unwrap();
    assert!(
        field_at < still && field_at < bare && filter_at < unbound,
        "{js}"
    );
}
