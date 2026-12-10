//! `set` on an origin collection, from its source to the decoded plan site
//! (LLP 1203.001 §3, LLP 1172.026.006 §2).

use contract_lower::{lower_with_collection_port, LowerError, LoweredPlan};
use exact_plan::collection::{Admission, CollectionPlan, Operation};
use exact_plan::{Opcode, Plan, TypesId};

const SET: &str = include_str!("../../corpus/origin-collection-set.contract");
const PUT: &str = include_str!("../../corpus/origin-collection.contract");

fn lower(source: &str) -> Result<LoweredPlan, Vec<LowerError>> {
    let file = contract_syntax::parse(source).unwrap_or_else(|e| panic!("{e:?}"));
    let checked = contract_types::check(&file, contract_lower::tags::style)
        .unwrap_or_else(|e| panic!("{e:?}"));
    let analysis = contract_analyze::check(&checked).unwrap();
    lower_with_collection_port(&checked, &analysis, None)
}

fn selected(source: &str) -> (CollectionPlan, Vec<u8>) {
    let LoweredPlan::Collection(plan, bytes) = lower(source).unwrap() else {
        panic!("a collection declaration must select an envelope");
    };
    let opened = CollectionPlan::decode(&bytes, Admission::Open).unwrap();
    assert_eq!(opened, plan);
    (opened, bytes)
}

/// The record type an argument builds: its last instruction before `Return`.
fn built_type(plan: &Plan, code: &[u8]) -> TypesId {
    let [.., op, a, b, c, d, ret] = code else {
        panic!("an argument builds a record");
    };
    assert_eq!((*op, *ret), (Opcode::Record as u8, Opcode::Return as u8));
    let ty = TypesId(u32::from_le_bytes([*a, *b, *c, *d]));
    assert!((ty.0 as usize) < plan.types.len());
    ty
}

fn field_names(plan: &Plan, ty: TypesId) -> Vec<&str> {
    let fields = plan.type_(ty).fields.iter();
    fields.map(|id| plan.str(plan.field(id).name)).collect()
}

#[test]
fn the_formatter_keeps_the_set_corpus() {
    assert_eq!(contract_syntax::fmt::format(SET).unwrap(), SET);
}

#[test]
fn the_set_corpus_decodes_to_a_set_site_with_the_key_and_its_field_numbers() {
    let (opened, _) = selected(SET);
    let plan = opened.plan();
    let decl = opened.declaration();
    let site = decl
        .sites
        .iter()
        .find(|site| plan.str(plan.action(site.action).name) == "save")
        .unwrap();
    assert_eq!(site.operation, Operation::Set);
    let title = field_names(plan, decl.shape)
        .iter()
        .position(|name| *name == "title")
        .unwrap() as u32;
    assert_eq!(opened.set_fields(site), Some(vec![title]));
    // The key first, then the named fields: every field of `Note`, so the row itself.
    let ty = built_type(plan, plan.code(site.argument));
    assert_eq!(field_names(plan, ty), ["id", "title"]);
    assert_eq!(ty, decl.shape);
    for other in decl.sites.iter().filter(|s| s.operation != Operation::Set) {
        assert_eq!(opened.set_fields(other), None);
    }
}

#[test]
fn notes_with_set_moves_one_byte_of_its_put_envelope() {
    let (put, put_bytes) = selected(PUT);
    let (set, set_bytes) = selected(SET);
    assert_eq!(put_bytes.len(), set_bytes.len());
    let moved: Vec<_> = (0..put_bytes.len())
        .filter(|&i| put_bytes[i] != set_bytes[i])
        .map(|i| (put_bytes[i], set_bytes[i]))
        .collect();
    // The save site's operation; its argument code is the put's, shared.
    assert_eq!(moved, [(Operation::Put as u8, Operation::Set as u8)]);
    assert_eq!(put.plan(), set.plan());
    println!(
        "Notes envelope with put and with set: {} bytes",
        set_bytes.len()
    );
}

const NOTE3: &str = "type Note = {\n  id: string,\n  title: string,\n  body: string,\n}\n";

fn three(statements: &str) -> String {
    let decl = "collection notes: Note key id origin\n  order (id)\n";
    let view = "  view\n    list virtualized=true height=384 estimated-item-height=48\n      for n in notes\n        row height=48\n          text n.title\n";
    format!("{NOTE3}{decl}component Notes\n  state draft = \"\"\n  action edit(n: Note)\n{statements}{view}")
}

#[test]
fn a_set_of_some_fields_builds_one_draft_per_field_set() {
    let source = three(concat!(
        "    write notes.set(n.id, body=draft)\n",
        "    write notes.set(n.id, body=n.title)\n",
        "    write notes.set(n.id, body=draft, title=draft)\n",
        "    write notes.set(n.id, title=draft)\n",
    ));
    let (opened, _) = selected(&source);
    let plan = opened.plan();
    let sites = &opened.declaration().sites;
    let numbers: Vec<_> = sites
        .iter()
        .map(|s| opened.set_fields(s).unwrap())
        .collect();
    assert_eq!(numbers, [vec![2], vec![2], vec![1, 2], vec![1]]);
    let types: Vec<_> = sites
        .iter()
        .map(|s| built_type(plan, plan.code(s.argument)))
        .collect();
    assert_eq!(field_names(plan, types[0]), ["id", "body"]);
    assert_eq!(types[0], types[1], "one draft for one field set");
    assert_eq!(field_names(plan, types[2]), ["id", "title", "body"]);
    assert_eq!(types[2], opened.declaration().shape);
    assert_eq!(field_names(plan, types[3]), ["id", "title"]);
    assert_eq!(plan.str(plan.type_(types[3]).name), "#collection-set");
}

#[test]
fn a_set_draft_puts_the_key_first_when_the_row_does_not() {
    let source = three("    write notes.set(n.id, title=draft, body=draft)\n").replace(
        "  id: string,\n  title: string,\n",
        "  title: string,\n  id: string,\n",
    );
    let (opened, _) = selected(&source);
    let plan = opened.plan();
    let site = &opened.declaration().sites[0];
    assert_eq!(opened.set_fields(site), Some(vec![0, 2]));
    let ty = built_type(plan, plan.code(site.argument));
    assert_eq!(field_names(plan, ty), ["id", "title", "body"]);
    assert_ne!(ty, opened.declaration().shape);
}

#[test]
fn a_ninth_point_through_sets_is_refused_where_a_ninth_put_is() {
    for write in [
        "    write notes.put(Note(id=n.id, title=draft, body=draft))\n",
        "    write notes.set(n.id, title=draft)\n",
    ] {
        let eight = three(&write.repeat(8));
        assert_eq!(selected(&eight).0.declaration().sites.len(), 8);
        let nine = three(&write.repeat(9));
        let errors = lower(&nine).unwrap_err();
        assert_eq!(errors[0].id, "lower-collection-write-limit", "{write}");
        assert_eq!(errors[0].span.line, 19, "{write}");
        assert!(errors[0].message.contains("split the turn"));
    }
}
