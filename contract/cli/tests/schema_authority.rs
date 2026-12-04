//! End-to-end single-schema-authority tests (`1201/one-shape-source`, LLP 1201 D1):
//! proves that ONE compiled `Plan` (`Plan::types`, `Plan::sources`, `Plan::source_params`)
//! drives:
//! 1. Typed Rust bindings (`contract::rust_shapes`, zero JS/JSON dependencies),
//! 2. TypeScript declarations (`contract::typescript`),
//! 3. `exact_js_value::Shape::from_plan` projections,
//! 4. Type-directed boundary input generation (`contract::boundary::boundary_values` / `boundary_source_calls`),
//! 5. Door admission predicates (`contract::boundary::admit_json_for_type`).

use contract::boundary::{admit_json_for_type, boundary_source_calls, boundary_values};
use contract::{compile, rust, typescript};
use exact_js_value::{from_json, to_json, Shape};
use serde_json::json;

const SAMPLE_CONTRACT: &str = r#"
shape Task
  id: string
  title: string
  priority: number
  done: bool
  note: option<string>
  status: enum<"open", "closed", "archived">

component App
  state filter: enum<"open", "closed", "archived"> = "open"
  state limit = 10
  resource tasks = listTasks(filter, limit) as shape Task[] else empty()
  view
    column
      for t in tasks.slice(0, 10) key=t.id
        text t.title
"#;

#[test]
fn single_plan_drives_rust_ts_js_value_boundary_fuzzer_and_admission() {
    let plan = compile(SAMPLE_CONTRACT).expect("sample contract should compile");

    // 1. Rust bindgen emits typed structs + Sources trait + dispatch_source with zero JS/JSON deps.
    let rs = rust(&plan, &Default::default()).expect("rust bindgen");
    assert!(rs.contains("pub struct Task"), "{rs}");
    assert!(rs.contains("pub trait Sources"), "{rs}");
    assert!(rs.contains("fn list_tasks("), "{rs}");
    assert!(rs.contains("pub fn dispatch_source"), "{rs}");
    assert!(
        !rs.contains("serde_json") && !rs.contains("exact_js_value"),
        "Rust bindgen must remain free of JS/JSON dependencies"
    );

    // 2. TypeScript bindgen emits matching fields, enum union, and source signature.
    let dts = typescript(&plan).expect("typescript bindgen");
    assert!(dts.contains("\"id\""), "{dts}");
    assert!(dts.contains("\"title\""), "{dts}");
    assert!(dts.contains("\"priority\""), "{dts}");
    assert!(dts.contains("\"open\""), "{dts}");
    assert!(dts.contains("\"closed\""), "{dts}");
    assert!(dts.contains("\"archived\""), "{dts}");
    assert!(dts.contains("listTasks"), "{dts}");

    // 3. `exact_js_value::Shape` + boundary fuzzer + admission all agree on every generated value.
    let list_source = plan
        .sources
        .iter()
        .find(|s| plan.str(s.name) == "listTasks")
        .expect("listTasks source row");
    let ret_shape = Shape::from_plan(&plan, list_source.ty).expect("Shape::from_plan");
    let generated = boundary_values(&plan, list_source.ty).expect("boundary_values");
    assert!(
        generated.len() >= 3,
        "expected empty + singleton + pair list cases"
    );

    for candidate in &generated {
        admit_json_for_type(&plan, list_source.ty, candidate)
            .unwrap_or_else(|e| panic!("boundary value failed admission: {e} for {candidate}"));
        let plan_val = from_json(candidate, &ret_shape)
            .unwrap_or_else(|e| panic!("exact_js_value::from_json rejected {candidate}: {e}"));
        let roundtrip = to_json(&plan_val, &ret_shape)
            .unwrap_or_else(|e| panic!("exact_js_value::to_json failed: {e}"));
        admit_json_for_type(&plan, list_source.ty, &roundtrip)
            .unwrap_or_else(|e| panic!("roundtrip value failed admission: {e}"));
    }

    // 4. Boundary source calls cover every enum variant and numeric edge (`0`, `-0`, safe int max/min).
    let calls = boundary_source_calls(&plan, "listTasks").expect("boundary_source_calls");
    assert!(
        calls.iter().any(|args| args[0] == json!("open"))
            && calls.iter().any(|args| args[0] == json!("closed"))
            && calls.iter().any(|args| args[0] == json!("archived")),
        "boundary_source_calls must cover all declared enum variants: {calls:?}"
    );
    assert!(
        calls
            .iter()
            .any(|args| args[1].as_f64() == Some(9_007_199_254_740_991.0)),
        "boundary_source_calls must include JS safe-integer boundary: {calls:?}"
    );
}

#[test]
fn seeded_invalid_values_and_enum_drift_are_refused_by_admission() {
    let plan = compile(SAMPLE_CONTRACT).expect("sample contract should compile");
    let list_source = plan
        .sources
        .iter()
        .find(|s| plan.str(s.name) == "listTasks")
        .expect("listTasks source row");
    let task_ty = plan.types[list_source.ty.0 as usize]
        .elem
        .expect("list element type");

    // Seeded invalid enum variant refused.
    let bad_enum = json!({
        "id": "t1",
        "title": "Ship",
        "priority": 1,
        "done": false,
        "note": null,
        "status": "deleted"
    });
    let err = admit_json_for_type(&plan, task_ty, &bad_enum).expect_err("bad enum refused");
    assert!(err.contains("deleted"), "{err}");

    // Seeded wrong field type refused.
    let bad_type = json!({
        "id": "t1",
        "title": "Ship",
        "priority": "high",
        "done": false,
        "note": null,
        "status": "open"
    });
    let err = admit_json_for_type(&plan, task_ty, &bad_type).expect_err("wrong type refused");
    assert!(err.contains("finite number"), "{err}");

    // Seeded missing required field refused.
    let missing_field = json!({
        "id": "t1",
        "priority": 1,
        "done": false,
        "note": null,
        "status": "open"
    });
    let err =
        admit_json_for_type(&plan, task_ty, &missing_field).expect_err("missing field refused");
    assert!(err.contains("title"), "{err}");

    // Seeded unknown extra field refused.
    let extra_field = json!({
        "id": "t1",
        "title": "Ship",
        "priority": 1,
        "done": false,
        "note": null,
        "status": "open",
        "injected": true
    });
    let err = admit_json_for_type(&plan, task_ty, &extra_field).expect_err("extra field refused");
    assert!(err.contains("injected"), "{err}");

    // Seeded schema evolution propagates identically across Rust, TS, and admission.
    let evolved = SAMPLE_CONTRACT
        .replace("title: string", "heading: string")
        .replace("t.title", "t.heading");
    let evolved_plan = compile(&evolved).expect("evolved contract compiles");
    assert!(rust(&evolved_plan, &Default::default())
        .unwrap()
        .contains("pub heading:"));
    assert!(typescript(&evolved_plan).unwrap().contains("\"heading\""));
    assert!(!typescript(&evolved_plan).unwrap().contains("\"title\""));
}
