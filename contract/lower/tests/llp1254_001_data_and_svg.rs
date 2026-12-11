//! LLP 1254.001 tests:
//! - D1: Inline `data NAME: T = expr` constants lower through `static_data` into a
//!       single shared root derive (`@data_NAME`), work in standalone text compiles,
//!       and refuse non-constant initializers and assignments.
//! - D2: Non-constant `if`/`elif`/`else` children inside `<svg>` are hoisted out of
//!       `<svg>` when all arms are plain SVG geometry, so dynamic icon selection
//!       lowers cleanly without closed-enum gating or baker changes.

fn compile_plan(src: &str) -> Result<exact_plan::Plan, String> {
    let file = contract_syntax::parse(src).map_err(|e| format!("parse: {e:?}"))?;
    let checked = contract_types::check(&file, contract_lower::tags::style)
        .map_err(|e| format!("types: {e:?}"))?;
    let analysis = contract_analyze::check(&checked).map_err(|e| format!("analyze: {e:?}"))?;
    let (plan, _) = contract_lower::lower_all(
        &checked,
        &analysis,
        None,
        true,
        contract_lower::Profile::Web,
        None,
    )
    .map_err(|e| format!("lower: {e:?}"))?;
    Ok(plan)
}

#[test]
fn inline_data_constant_lowers_to_single_shared_root_derive() {
    let src = r#"
type FolderItem = {
  id: string,
  label: string,
}

data FOLDERS: FolderItem[] = [
  FolderItem(id="all", label="All Notes"),
  FolderItem(id="inbox", label="Inbox"),
]

component App:
  derive count = FOLDERS.length
  view:
    column:
      text `${count}`
      for f in FOLDERS key=f.id:
        text f.label
"#;

    let plan = compile_plan(src).expect("inline data constant must compile");
    let data_derives: Vec<_> = plan
        .derives
        .iter()
        .filter(|d| plan.str(d.name) == "@data_FOLDERS")
        .collect();
    assert_eq!(
        data_derives.len(),
        1,
        "multiple references to inline data FOLDERS must share one @data_FOLDERS root derive"
    );
}

#[test]
fn inline_data_refuses_non_constant_initializer_and_mutation() {
    let non_const = r#"
fn make() -> number = 42
data BAD: number = make()

component App:
  view:
    text `${BAD}`
"#;
    let err = compile_plan(non_const).expect_err("non-constant inline data must be refused");
    assert!(
        err.contains("data-const-expr"),
        "expected data-const-expr error, got: {err}"
    );

    let assign = r#"
data LIMIT: number = 10

component App:
  action bump:
    LIMIT = 20
  view:
    button press=bump:
      text `${LIMIT}`
"#;
    let err = compile_plan(assign).expect_err("assigning to inline data must be refused");
    assert!(
        err.contains("assign") || err.contains("const") || err.contains("state"),
        "expected assignment refusal, got: {err}"
    );
}

#[test]
fn dynamic_svg_conditional_hoists_into_static_vector_arms() {
    let src = r#"
component App:
  state kind = "plus"
  action flip:
    kind = kind == "plus" ? "dot" : "other"
  view:
    button(press=flip, aria-label="Flip icon"):
      Icon(name=kind)

component Icon(name: string):
  view:
    svg(width=16, height=16, viewBox="0 0 24 24", fill="none", stroke="currentColor"):
      if name == "plus":
        line(x1=12, y1=5, x2=12, y2=19)
        line(x1=5, y1=12, x2=19, y2=12)
      elif name == "dot":
        circle(cx=12, cy=12, r=5)
      else:
        rect(x=4, y=4, width=16, height=16)
"#;

    let plan =
        compile_plan(src).expect("dynamic if/elif/else inside <svg> must hoist and lower cleanly");
    // Each arm should have its own `<svg>` node inside a conditional region (zero nested
    // conditional regions left inside any `<svg>` node).
    assert!(
        !plan.regions.is_empty(),
        "expected hoisted conditional regions for dynamic <svg> arms"
    );
}
