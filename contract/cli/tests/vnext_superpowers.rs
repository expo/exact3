//! End-to-end tests for Contract vNext Slice 5 (`LLP 1217.000` D6, `LLP 1213` §2.3, `LLP 1172.014`):
//! - Compile-time `budget(...)` checking with `P19` causal blame (0 B runtime cost)
//! - Unified `action ... when <cond> expose(...)` -> runtime guard + MCP/WebMCP manifest +
//!   static refusal of UI choreography and ephemeral viewport state (`LLP 1213` §2.3)
//! - `--same-plan` byte-identical refactor proof, `--against` OTA/rollback compatibility,
//!   `--hot-classify` minimal restart classification, and lossless CST structural edits.

use contract::agent_manifest;
use contract::plan_compat::{
    check_ota_compatibility, check_same_plan, classify_hot_edit, HotEditClass,
};
use exact_kernel::Kernel;
use exact_plan::Value;
use exact_runner::{DataError, DataSource, Runner, Viewport};

#[derive(Default)]
struct NoopData;

impl DataSource for NoopData {
    fn query(&mut self, _: &str, _: &[Value]) -> Result<Value, DataError> {
        Ok(Value::Unit)
    }
}

#[test]
fn budget_checks_pass_with_zero_plan_overhead_and_refuse_with_p19_blame() {
    let base = r#"app StaticCard
  view
    column
      text("Hello offline world")
"#;
    let budgeted = r#"app StaticCard
  budget(js=0, timers=0, requests<=0, offline=true)
  view
    column
      text("Hello offline world")
"#;
    // Budget annotations emit 0 B to the compiled Plan (P9).
    let receipt = check_same_plan(base, budgeted).expect("both compile");
    assert!(
        receipt.same_plan,
        "budget(...) must emit 0 B to Plan: {:?}",
        receipt.differences
    );

    // W1: `budget(js=0)` refuses interactive handlers with P19 blame.
    let bad_js = r#"app InteractiveCard
  budget(js=0)
  state n = 0
  action bump
    n = n + 1
  view
    button("Bump", press=bump)
"#;
    let err = contract::compile(bad_js).unwrap_err().to_string();
    assert!(err.contains("lower-budget"), "{err}");
    assert!(err.contains("press=bump"), "{err}");

    // W1: `budget(timers<=0)` refuses scheduled timers with P19 blame.
    let bad_timer = r#"app TickingCard
  budget(timers<=0)
  state n = 0
  action tick
    n = n + 1
  task heartbeat mount
    every(1000, tick)
  view
    text(`${n}`)
"#;
    let err = contract::compile(bad_timer).unwrap_err().to_string();
    assert!(err.contains("lower-budget"), "{err}");
    assert!(err.contains("heartbeat"), "{err}");

    // W1: `budget(requests<=1)` refuses excess request surfaces with P19 blame.
    let bad_reqs = r#"shape Item
  id: string

app ChattyApp
  budget(requests<=1)
  resource items = fetchItems() as shape Item[]
  mutation save as shape Item
  view
    text(`${items.length}`)
"#;
    let err = contract::compile(bad_reqs).unwrap_err().to_string();
    assert!(err.contains("lower-budget"), "{err}");
    assert!(err.contains("items") && err.contains("save"), "{err}");

    // W1: `budget(offline=true)` refuses remote fetch resources without `keep`.
    let bad_offline = r#"shape Item
  id: string

api RemoteApi
  url "https://api.example.com"
  source listItems() as shape Item[]
    get "/items"

app OfflineApp
  budget(offline=true)
  resource items = listItems() else empty()
  view
    text(`${items.length}`)
"#;
    let err = contract::compile(bad_offline).unwrap_err().to_string();
    assert!(err.contains("lower-budget"), "{err}");
    assert!(
        err.contains("offline=true") && err.contains("items"),
        "{err}"
    );
}

#[test]
fn action_when_expose_guards_execution_projects_manifest_and_refuses_ui_choreography() {
    let src = r#"app NotesToolApp
  state armed = false
  state deleted = ""
  action arm
    armed = true
  action deleteNote(id: string) when armed expose(destroys, "Delete a note by id", returns=deleted)
    deleted = id
  view
    column
      text(deleted, testId="deleted")
"#;
    let plan = contract::compile(src).unwrap_or_else(|e| panic!("compile failed: {e}"));
    assert_eq!(plan.tools.len(), 1);
    assert_eq!(plan.str(plan.tools[0].name), "deleteNote");
    assert_eq!(plan.str(plan.tools[0].consequence), "destroys");
    assert!(plan.tools[0].available.is_some());
    assert!(plan.tools[0].returns.is_some());

    // Build the LLP 1213.001 agent capability manifest + WebMCP projection.
    let manifest = agent_manifest::agent_manifest(&plan).expect("manifest builds");
    assert_eq!(manifest.tools.len(), 1);
    let tool = &manifest.tools[0];
    assert_eq!(tool.name, "deleteNote");
    assert_eq!(tool.consequence, "destroys");
    assert!(tool.has_available_guard);
    assert!(tool.annotations.consequential_hint);
    assert!(!tool.annotations.read_only_hint);
    assert_eq!(
        tool.input_schema["properties"]["id"]["type"],
        serde_json::json!("string")
    );
    let mcp = agent_manifest::project_mcp_progressive(&manifest);
    assert_eq!(mcp["summary"]["tool_count"], serde_json::json!(1));
    // Per LLP 1213.001 D2, `destroys` tools are withheld from WebMCP browser registration.
    assert!(agent_manifest::project_webmcp(&manifest).is_empty());

    // Runtime verification: `when armed` guards the action body.
    let mut runner = Runner::boot(
        plan,
        NoopData,
        Kernel::with_monospace(),
        Viewport::default(),
        "/",
    )
    .expect("boot");
    runner
        .act("deleteNote", vec![Value::str("n-1")])
        .expect("guarded call");
    assert_eq!(runner.slot("deleted").and_then(Value::as_str), Some(""));

    runner.act("arm", vec![]).expect("arm");
    runner
        .act("deleteNote", vec![Value::str("n-1")])
        .expect("armed call");
    assert_eq!(runner.slot("deleted").and_then(Value::as_str), Some("n-1"));

    // W1 (LLP 1213 §2.3): `expose(...)` statically refuses UI choreography (`focus`).
    let bad_focus = r#"app FocusToolApp
  state title = ""
  action focusTitle expose(writes, "Focus the title field")
    title = "focused"
    focus("title_input")
  view
    input(aria-label="Title", id="title_input", value=title)
"#;
    let err = contract::compile(bad_focus).unwrap_err().to_string();
    assert!(err.contains("tool-ui-choreography"), "{err}");

    // W1 (LLP 1213 §2.3): `expose(...)` statically refuses reading ephemeral `exactViewport` state.
    let bad_viewport = r#"shape ViewportInfo
  width: number

app ViewportToolApp
  state lastWidth = 0
  resource vp = exactViewport() as shape ViewportInfo
  action snapWidth expose(writes, "Copy viewport width")
    lastWidth = vp.width
  view
    text(`${lastWidth}`)
"#;
    let err = contract::compile(bad_viewport).unwrap_err().to_string();
    assert!(err.contains("tool-ui-choreography"), "{err}");
}

#[test]
fn same_plan_ota_compatibility_and_hot_edit_classification() {
    // 1. `--same-plan`: formatting/comment/Option A' equivalence produces byte-identical Plan.
    let v1 = r#"component Counter
  state count = 0
  action inc
    count = count + 1
  view
    column
      text `${count}`
      button "Add" press=inc
"#;
    let v1_refactored = r#"// Refactored to Option A' parentheses
app Counter
  state count = 0
  action inc
    count = count + 1
  view
    column
      text(`${count}`)
      button("Add", press=inc)
"#;
    let same = check_same_plan(v1, v1_refactored).expect("both compile");
    assert!(
        same.same_plan,
        "expected identical Plan: {:?}",
        same.differences
    );
    assert_eq!(same.before_sha256, same.after_sha256);

    let v1_semantic = r#"app Counter
  state count = 1
  action inc
    count = count + 2
  view
    column
      text(`${count}`)
      button("Add", press=inc)
"#;
    let diff = check_same_plan(v1, v1_semantic).expect("both compile");
    assert!(!diff.same_plan);
    assert!(!diff.differences.is_empty());

    // 2. `--against`: OTA + rollback compatibility.
    let shipped_src = r#"routes nav
  tab home "/"
    detail "/items/:id"

app Shop
  state theme = "light" persist
  state notes = 0
  action readNotes expose(reads, "Read note count")
    notes = notes
  view
    text(theme)
"#;
    let additive_src = r#"routes nav
  tab home "/"
    detail "/items/:id"
    settings "/settings"

app Shop
  state theme = "light" persist
  state notes = 0
  state banner = "welcome"
  action readNotes expose(reads, "Read note count")
    notes = notes
  view
    text(theme)
"#;
    let shipped = contract::compile(shipped_src).expect("shipped compiles");
    let additive = contract::compile(additive_src).expect("additive compiles");
    let ok_ota = check_ota_compatibility(&shipped, &additive);
    assert!(ok_ota.compatible, "{:#?}", ok_ota.breaking_changes);

    // Breaking OTA: persisted slot type change + removed route + escalated tool consequence.
    let breaking_src = r#"routes nav
  tab home "/"

app Shop
  state theme = 1 persist
  state notes = 0
  action readNotes expose(destroys, "Escalated tool")
    notes = 0
  view
    text(`${theme}`)
"#;
    let breaking = contract::compile(breaking_src).expect("breaking compiles");
    let bad_ota = check_ota_compatibility(&shipped, &breaking);
    assert!(!bad_ota.compatible);
    assert!(bad_ota
        .breaking_changes
        .iter()
        .any(|c| c.category == "persisted-slot" && c.symbol == "theme"));
    assert!(bad_ota
        .breaking_changes
        .iter()
        .any(|c| c.category == "route" && c.symbol == "/items/:id"));
    assert!(bad_ota
        .breaking_changes
        .iter()
        .any(|c| c.category == "tool" && c.symbol == "readNotes"));

    // 3. `--hot-classify`: NoOp, StyleOnly, ViewReconcile, ActionReload, FullSessionRestart.
    let base_hot = r##"app HotDemo
  state count = 0
  action inc
    count = count + 1
  view
    column
      text("Title", color="#111111")
      button("Add", press=inc)
"##;
    let noop = classify_hot_edit(base_hot, &format!("// note\n{base_hot}")).unwrap();
    assert_eq!(noop.class, HotEditClass::NoOp);
    assert!(noop.zero_restart);

    let style_edit = base_hot.replace("#111111", "#222222");
    let style_cls = classify_hot_edit(base_hot, &style_edit).unwrap();
    assert_eq!(style_cls.class, HotEditClass::StyleOnly);
    assert!(style_cls.zero_restart);

    let view_edit = base_hot.replace("\"Title\"", "\"Updated Title\"");
    let view_cls = classify_hot_edit(base_hot, &view_edit).unwrap();
    assert_eq!(view_cls.class, HotEditClass::ViewReconcile);
    assert!(view_cls.zero_restart);

    let action_edit = base_hot.replace("count + 1", "count + 5");
    let action_cls = classify_hot_edit(base_hot, &action_edit).unwrap();
    assert_eq!(action_cls.class, HotEditClass::ActionReload);
    assert!(action_cls.zero_restart);

    let state_edit = base_hot.replace("state count = 0", "state count = 0\n  state extra = \"x\"");
    let state_cls = classify_hot_edit(base_hot, &state_edit).unwrap();
    assert_eq!(state_cls.class, HotEditClass::FullSessionRestart);
    assert!(!state_cls.zero_restart);
    assert!(state_cls
        .affected_symbols
        .iter()
        .any(|s| s == "state:extra"));
}

#[test]
fn cst_structural_edit_preserves_comments_and_compiles() {
    let src = "// File header comment\napp Counter\n  // State comment\n  state count = 0\n  // Action comment\n  action inc\n    count = count + 1\n  view\n    button(\"Add\", press=inc)\n";
    let cst = contract_syntax::cst::parse_cst(src);
    let addrs = cst.addresses();
    let action_addr = addrs
        .iter()
        .find(|a| a.contains("action") && a.contains("inc"))
        .cloned()
        .unwrap_or_else(|| panic!("expected action:inc address in {addrs:?}"));
    let edited = cst
        .replace_at(&action_addr, "  action inc\n    count = count + 10\n")
        .expect("CST replace_at succeeded");
    assert!(edited.contains("// File header comment"), "{edited}");
    assert!(edited.contains("// State comment"), "{edited}");
    assert!(edited.contains("// Action comment"), "{edited}");
    assert!(edited.contains("count = count + 10"), "{edited}");
    contract::compile(&edited)
        .unwrap_or_else(|e| panic!("edited file failed to compile: {e}\n{edited}"));
}
