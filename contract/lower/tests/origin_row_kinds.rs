//! The row fields the checker admits for an origin collection lower to the
//! kinds an origin holds: a string, number or bool type row, which the
//! engine's row fields and the runner's capture both require.

use contract_lower::{lower_with_collection_port, LoweredPlan};
use exact_plan::TypeKind;

const HELD: &str = r#"type Note = {
  id: string,
  count: number,
  done: bool,
  mood: enum<"calm", "loud">,
  owner: Id<Person>,
  rank: Id<Person, number>,
}
collection notes: Note key id origin:
  order (id)
component Notes:
  action remove:
    write notes.remove("k")
  view:
    column:
      button "Remove" press=remove
      list virtualized=true height=384 estimated-item-height=48:
        for n in notes:
          row height=48:
            text n.id
"#;

#[test]
fn every_admitted_row_field_lowers_to_a_held_kind() {
    let file = contract_syntax::parse(HELD).unwrap();
    let checked = contract_types::check(&file, contract_lower::tags::style).unwrap();
    let analysis = contract_analyze::check(&checked).unwrap();
    let LoweredPlan::Collection(plan, _) =
        lower_with_collection_port(&checked, &analysis, None).unwrap()
    else {
        panic!("a collection selects its envelope");
    };
    let inner = plan.plan();
    let kinds: Vec<TypeKind> = (inner.type_(plan.declaration().shape).fields.iter())
        .map(|id| inner.type_(inner.field(id).ty).kind)
        .collect();
    assert_eq!(
        kinds,
        [
            TypeKind::String,
            TypeKind::Number,
            TypeKind::Bool,
            TypeKind::String,
            TypeKind::String,
            TypeKind::Number,
        ]
    );
}
