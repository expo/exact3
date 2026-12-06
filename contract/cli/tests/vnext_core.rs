//! End-to-end tests for Contract vNext Slice 4 (`LLP 1216.000` D2/F4):
//! explicit `app` root, unified `check` and collapsed test steps, unified `operation`
//! lowering, structural grouped `list`, CST `format_vnext`, and `P15` vocabulary package audit.

use exact_kernel::{Kernel, PropId, PropValue, ViewId};
use exact_plan::Value;
use exact_runner::{DataError, DataSource, Runner};

struct Empty;
impl DataSource for Empty {
    fn query(&mut self, _: &str, _: &[Value]) -> Result<Value, DataError> {
        Ok(Value::list(Vec::new()))
    }
}

fn text_by_id(r: &Runner<Empty>, id: &str) -> String {
    fn walk(r: &Runner<Empty>, view: ViewId, target: &str) -> Option<ViewId> {
        let node = r.kernel().node(view)?;
        if let Some(PropValue::Str(s)) = node.props.get(PropId::TestId) {
            if s.as_str() == target {
                return Some(view);
            }
        }
        for child in node.children() {
            if let Some(found) = walk(r, child, target) {
                return Some(found);
            }
        }
        None
    }
    let view = r
        .roots()
        .into_iter()
        .find_map(|root| walk(r, root, id))
        .unwrap_or_else(|| panic!("missing testId `{id}`"));
    match r.kernel().node(view).unwrap().props.get(PropId::Text) {
        Some(PropValue::Str(s)) => s.to_string(),
        _ => String::new(),
    }
}

#[test]
fn explicit_app_root_works_regardless_of_component_order_and_refuses_duplicate() {
    let src = r#"component Helper(label: string)
  view
    text(label, testId="out")

app MainApp
  view
    Helper(label="explicit-root")
"#;
    let plan = contract::compile(src).unwrap_or_else(|e| panic!("compile failed: {e}"));
    let r = Runner::boot(
        plan,
        Empty,
        Kernel::with_monospace(),
        Default::default(),
        "/",
    )
    .unwrap();
    assert_eq!(text_by_id(&r, "out"), "explicit-root");

    let dup = "app A\n  view\n    text(\"a\")\napp B\n  view\n    text(\"b\")\n";
    let err = contract::compile(dup).unwrap_err();
    assert_eq!(err.id, "syntax-duplicate-declaration", "{err}");
}

#[test]
fn unified_check_and_collapsed_test_steps_parse_cleanly() {
    let test_src = r#"test "counter flow"
  world viewport=390x844
  world locale="en-US"
  replay 42
  at "/counter"
  tap "inc"
  advance 250
  advance settle
  expect text "count" == "1"

check "non-negative"
  count >= 0

check after "inc" "monotonic"
  count == old(count) + 1

check never refuses "sound"
"#;
    let file = contract_syntax::parse(test_src).expect("parse vNext test/check");
    assert_eq!(file.tests.len(), 1);
    assert_eq!(file.tests[0].steps.len(), 8);
    assert_eq!(file.properties.len(), 3);
}

#[test]
fn structural_grouped_list_and_unified_operation_compile_end_to_end() {
    let src = r#"shape Note
  id: string
  title: string

operation updateTitle(id: string, title: string)
  require title.bytes > 0 else "empty"
  let row = note.get(id) else "missing"
  set row.title = title

app Settings
  view
    list
      section
        header
          text("General")
        row
          text("Notifications")
"#;
    let plan = contract::compile(src).unwrap_or_else(|e| panic!("compile failed: {e}"));
    // Structural grouped `list` containing `section` sets `listStyle="inset-grouped"`
    // without touching CSS `appearance`.
    let has_grouped = plan.strings.iter().any(|s| s == "inset-grouped");
    assert!(
        has_grouped,
        "structural `list` containing `section` should derive inset-grouped chrome"
    );

    // Also verify `operation` directly against an `origin` collection declaration.
    let coll_src = r#"shape Note
  id: string
  title: string

collection notes: Note key id origin
  order (id)

operation updateTitle(id: string, title: string)
  require title.bytes > 0 else "empty"
  let row = notes.get(id) else "missing"
  set row.title = title

app Settings
  view
    text("ok")
"#;
    let file = contract_syntax::parse(coll_src).expect("parse collection + operation");
    let ops = contract_lower::operation::compile_operations(&file).expect("compile operations");
    assert_eq!(ops.len(), 1);
    assert_eq!(ops[0].codes, ["empty", "missing"]);
}

#[test]
fn cst_format_vnext_and_migrate_vnext_preserve_comments_and_upgrade_legacy_forms() {
    let legacy = r#"// keep comment
component App
  state ok = true
  derive ready = not ok or ok and true
  view
    list appearance="grouped"
      text "Title" role="heading" aria-level=2
"#;
    let migrated = contract_syntax::migrate::migrate_vnext(legacy).expect("migrate_vnext");
    assert!(migrated.contains("// keep comment"), "{migrated}");
    assert!(
        migrated.contains("listStyle=\"inset-grouped\""),
        "{migrated}"
    );
    assert!(migrated.contains("h2(\"Title\")"), "{migrated}");
    assert!(migrated.contains("!ok || ok && true"), "{migrated}");

    let formatted = contract_syntax::fmt::format_vnext(&migrated).expect("format_vnext");
    assert!(formatted.contains("// keep comment"), "{formatted}");
    contract_syntax::parse(&formatted).expect("formatted source parses cleanly");
}
