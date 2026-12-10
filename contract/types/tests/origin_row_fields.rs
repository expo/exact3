//! An origin holds each row field as a string, number or bool in this slice
//! (LLP 1172.026.006): any other field of the collection's row shape is
//! refused at its declaration, every one, before anything runs.

use contract_syntax::parse;
use contract_types::TypeError;

const COLLECTION: &str = "collection notes: Note key id origin\n  order (id)\n";
const APP: &str =
    "component Notes\n  action drop\n    write notes.remove(\"k\")\n  view\n    text \"ok\"\n";

/// A source whose row shape has `fields` after its key and title, then the
/// `declared` types they name, with or without the collection that holds it.
fn source(declared: &str, fields: &str, collection: bool) -> String {
    let collection = if collection { COLLECTION } else { "" };
    format!(
        "type Note = {{\n  id: string\n  title: string\n{fields}}}\n{declared}{collection}{APP}"
    )
}

fn refusals(src: &str) -> Vec<TypeError> {
    let file = parse(src).unwrap_or_else(|e| panic!("{e:?}\n{src}"));
    contract_types::check_all(&file, false, |_| false, None)
        .err()
        .unwrap_or_default()
}

/// Each kind an origin cannot hold, as a field declared on line 4, and the
/// declarations it names.
const UNHELD: [(&str, &str, &str); 5] = [
    ("option", "", "  subtitle: option<string>\n"),
    (
        "record",
        "type Inner = {\n  a: string,\n}\n",
        "  subtitle: Inner\n",
    ),
    ("list", "", "  subtitle: string[]\n"),
    ("bounded list", "", "  subtitle: string[4]\n"),
    ("unit", "", "  subtitle: unit\n"),
];

#[test]
fn each_field_an_origin_cannot_hold_is_refused_at_its_declaration() {
    for (kind, declared, field) in UNHELD {
        let all = refusals(&source(declared, field, true));
        let at: Vec<_> = all
            .iter()
            .map(|e| (e.id, e.span.line, e.span.col))
            .collect();
        assert_eq!(at, [("type-collection-field", 4, 3)], "{kind}: {all:#?}");
        for named in ["`subtitle`", "`notes`", "string, number or bool"] {
            assert!(all[0].message.contains(named), "{kind}: {}", all[0].message);
        }
    }
}

#[test]
fn two_unheld_fields_are_two_refusals() {
    let src = source("", "  subtitle: option<string>\n  tags: string[]\n", true);
    let at: Vec<_> = refusals(&src)
        .iter()
        .map(|e| (e.id, e.span.line, e.message.contains("`tags`")))
        .collect();
    assert_eq!(
        at,
        [
            ("type-collection-field", 4, false),
            ("type-collection-field", 5, true)
        ]
    );
}

#[test]
fn the_same_shape_with_no_collection_is_checked_as_before() {
    for (kind, declared, field) in UNHELD {
        let app = "component Notes\n  view\n    text \"ok\"\n";
        let src =
            format!("type Note = {{\n  id: string\n  title: string\n{field}}}\n{declared}{app}");
        let all = refusals(&src);
        assert!(all.is_empty(), "{kind}: {all:#?}");
    }
}

#[test]
fn held_kinds_are_admitted() {
    // A string enum and an `Id` are carried as a string or a number.
    let fields = "  count: number\n  done: bool\n  mood: enum<\"calm\", \"loud\">\n  owner: Id<Person>\n  rank: Id<Person, number>\n";
    let all = refusals(&source("", fields, true));
    assert!(all.is_empty(), "{all:#?}");
}

/// A placement refusal (the window in a second sibling instance) stops the check; the
/// field refusal collected before it stands beside it.
#[test]
fn a_placement_refusal_keeps_the_field_refusal_before_it() {
    let list = "    list virtualized=true height=384 estimated-item-height=48\n      for n in notes\n        row height=48\n          text n.id\n";
    let src = format!(
        "type Note = {{\n  id: string,\n  tags: string[],\n}}\n{COLLECTION}component Notes:\n  view:\n    column:\n      Rows()\n      Rows()\ncomponent Rows:\n  view:\n{list}"
    );
    let ids: Vec<&str> = refusals(&src).iter().map(|e| e.id).collect();
    assert_eq!(ids, ["type-collection-field", "type-collection-window"]);
}
