//! A count or index an author's source sizes becomes an instruction operand
//! whole or is refused by name (`lower-operand-limit`), never truncated; and
//! a collection's row is refused at its declaration past what a field read
//! addresses (`type-collection-width`, `ROW_FIELDS`).

use contract_lower::{lower_with_collection_port, LowerError, OPERAND_LIMIT};
use exact_plan::collection::ROW_FIELDS;

/// A shape `Wide` of `count` string fields named `f0`, `f1`, …, with field
/// `key` named `id`, then `rest` (a collection, a component).
fn wide(count: usize, key: Option<usize>, rest: &str) -> String {
    let mut source = String::from("type Wide = {\n");
    for at in 0..count {
        if Some(at) == key {
            source.push_str("  id: string\n");
        } else {
            source.push_str(&format!("  f{at}: string\n"));
        }
    }
    source.push_str("}\n");
    source + rest
}

const COLLECTION: &str = "collection wides: Wide key id origin\n  order (id)\n";

/// A component whose only write is `action`, its list showing `shown`.
fn component(action: &str, shown: &str) -> String {
    format!(
        "component Wides
  {action}
  view
    column
      list virtualized=true height=384 estimated-item-height=48
        for w in wides
          row height=48
            text w.{shown}
"
    )
}

fn lowered(source: &str) -> Result<(), Vec<LowerError>> {
    let file = contract_syntax::parse(source).unwrap_or_else(|e| panic!("{e:?}"));
    let checked = contract_types::check(&file, contract_lower::tags::style)
        .unwrap_or_else(|e| panic!("{e:?}"));
    let analysis = contract_analyze::check(&checked).unwrap();
    lower_with_collection_port(&checked, &analysis, None).map(|_| ())
}

/// The line of the source that holds `text`, counted from 1.
fn line_of(source: &str, text: &str) -> u32 {
    let at = source.lines().position(|line| line.contains(text));
    at.unwrap_or_else(|| panic!("no line holds {text:?}")) as u32 + 1
}

#[test]
#[ignore = "full width: cargo test -p contract-lower --test operand_limits -- --ignored"]
fn a_collection_row_past_what_a_field_read_addresses_is_refused_at_its_declaration() {
    let last = ROW_FIELDS;
    let write = format!("action save(w: Wide)\n    write wides.set(w.id, f{last}=\"new\")");
    let rest = format!("{COLLECTION}{}", component(&write, &format!("f{last}")));
    let source = wide(ROW_FIELDS + 1, Some(0), &rest);
    let file = contract_syntax::parse(&source).unwrap();
    let Err(refused) = contract_types::check(&file, contract_lower::tags::style) else {
        panic!("a row of {} fields was admitted", ROW_FIELDS + 1);
    };
    assert_eq!(refused.id, "type-collection-width", "{refused:?}");
    assert_eq!(
        refused.span.line,
        line_of(&source, "collection wides"),
        "{refused:?}"
    );
    assert!(
        refused.message.contains("65537 fields"),
        "{}",
        refused.message
    );
}

#[test]
#[ignore = "full width: cargo test -p contract-lower --test operand_limits -- --ignored"]
fn an_ordinary_shape_read_past_what_the_instruction_holds_is_refused_where_it_is_read() {
    let last = ROW_FIELDS;
    let rest = format!(
        "component Pick
  state picked = \"\"
  action pick(w: Wide)
    picked = w.f{last}
  view
    column
      text picked
"
    );
    let source = wide(ROW_FIELDS + 1, None, &rest);
    let refused = lowered(&source).unwrap_err();
    assert_eq!(refused.len(), 1, "{refused:?}");
    assert_eq!(refused[0].id, OPERAND_LIMIT, "{refused:?}");
    assert_eq!(
        refused[0].span.line,
        line_of(&source, "picked = w."),
        "{refused:?}"
    );
    assert!(
        refused[0].message.contains(&format!("`f{last}`")),
        "{}",
        refused[0].message
    );
}

/// A set of every field of a row of `count` fields whose key is last, after
/// `lets` local bindings in its action.
fn set_of_every_field(count: usize, lets: usize) -> String {
    let mut action = String::from("action saveAll(w: Wide)\n");
    for at in 0..lets {
        action.push_str(&format!("    let held{at} = \"h\"\n"));
    }
    action.push_str("    write wides.set(w.id");
    for at in 0..count - 1 {
        action.push_str(&format!(", f{at}=\"v{at}\""));
    }
    action.push(')');
    let rest = format!("{COLLECTION}{}", component(action.trim_end(), "id"));
    wide(count, Some(count - 1), &rest)
}

#[test]
#[ignore = "full width: cargo test -p contract-lower --test operand_limits -- --ignored"]
fn a_set_that_holds_more_locals_than_an_instruction_addresses_is_refused_by_name() {
    // Each field ahead of the key is held in a local until the key is loaded:
    // a set of every field of the widest row with its key last holds 65,535,
    // which is every local a body has; one `let` before it is one too many.
    let source = set_of_every_field(ROW_FIELDS, 1);
    let refused = lowered(&source).unwrap_err();
    assert_eq!(refused.len(), 1, "{refused:?}");
    assert_eq!(refused[0].id, OPERAND_LIMIT, "{refused:?}");
    assert_eq!(
        refused[0].span.line,
        line_of(&source, "write wides.set"),
        "{refused:?}"
    );
    lowered(&set_of_every_field(ROW_FIELDS, 0)).unwrap();
}
