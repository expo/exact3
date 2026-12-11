//! LLP 1254.000 D3: `lower-termination-bound` on an unbounded state list suggests
//! declaring a bounded list type (`state items: Item[256] = ...`), and adding that
//! bound clears the warning without `.slice(...)` at every call site.

fn lower_warnings(src: &str) -> Vec<contract_lower::LowerError> {
    let file = contract_syntax::parse(src).expect("source must parse");
    let checked =
        contract_types::check(&file, contract_lower::tags::style).expect("source must type-check");
    let analysis = contract_analyze::check(&checked).expect("source must analyze");
    let (plan, mapped) = contract_lower::lower_all(
        &checked,
        &analysis,
        None,
        true,
        contract_lower::Profile::Web,
        None,
    )
    .expect("source must lower");
    contract_lower::termination::plan_warnings_mapped(&plan, mapped.as_ref().expect("mapped sites"))
}

#[test]
fn unbounded_state_list_warning_suggests_bounded_list_type_and_bound_clears_it() {
    let unbounded = r#"
type Item = {
  id: number,
  name: string,
}

component App:
  state items: Item[] = [Item(id=1, name="a")]
  derive count = items.filter(x => x.id > 0).length
  action add:
    items = items.concat([Item(id=2, name="b")])
  view:
    button press=add:
      text `${count}`
"#;

    let warnings = lower_warnings(unbounded);
    let term_warnings: Vec<_> = warnings
        .iter()
        .filter(|w| w.id == "lower-termination-bound")
        .collect();
    assert!(
        !term_warnings.is_empty(),
        "expected lower-termination-bound warning on unbounded state list"
    );
    assert!(
        term_warnings
            .iter()
            .any(|w| w.message.contains("state items: Item[256] = ...")),
        "expected bounded-list remedy suggestion, got: {term_warnings:?}"
    );

    let bounded = r#"
type Item = {
  id: number,
  name: string,
}

component App:
  state items: Item[256] = [Item(id=1, name="a")]
  derive count = items.filter(x => x.id > 0).length
  action add:
    items = items.concat([Item(id=2, name="b")]).slice(0, 256)
  view:
    button press=add:
      text `${count}`
"#;

    let bounded_warnings: Vec<_> = lower_warnings(bounded)
        .into_iter()
        .filter(|w| w.id == "lower-termination-bound")
        .collect();
    assert!(
        bounded_warnings.is_empty(),
        "bounded state list Item[256] should clear lower-termination-bound warnings, got: {bounded_warnings:?}"
    );
}
