//! Static external schema import (`"kind": "schema"`, LLP 1203 D4):
//! shapes, read sources, mutations, and compatibility metadata lowered into
//! `Plan::types`, `Plan::fields`, `Plan::sources`, `Plan::source_params`, and
//! `Plan::modules`, with W1 seeded refusals for type mismatches and malformed
//! schema descriptors.

use exact_plan::TypeKind;
use serde_json::{json, Value};
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};

const NOTES_SCHEMA: &str = r#"{
  "kind": "schema",
  "name": "notes_backend",
  "compatibility": {
    "version": "1.0.0",
    "capabilities": ["read", "mutate"]
  },
  "shapes": {
    "Note": {
      "id": "string",
      "title": "string",
      "done": "bool"
    },
    "NotesRead": {
      "status": "enum<loading|ready|denied|absent>",
      "items": "Note[]"
    }
  },
  "sources": [
    {
      "name": "notes_list",
      "live": true,
      "params": {
        "limit": "number",
        "filter": "option<string>"
      },
      "result": "NotesRead",
      "refusals": ["PERMISSION_DENIED"]
    }
  ],
  "mutations": [
    {
      "name": "notes_create",
      "params": {
        "title": "string"
      },
      "result": "Note",
      "refusals": ["VALIDATION_FAILED"]
    },
    {
      "name": "notes_clear",
      "result": null
    }
  ]
}"#;

const VALID_APP: &str = r#"use Note, NotesRead, notes_list, notes_create, notes_clear from "./schema.exact.json"

component App
  resource notes = notes_list(limit=10) as shape NotesRead
  mutation created as shape Note
  action add(title: string)
    send created = notes_create(title=title)
  action clear
    notes_clear()
  view
    column
      text notes.status
      for note in notes.items key=note.id
        text note.title
      button press=clear
        text "Clear"
"#;

struct TempApp(PathBuf);

impl TempApp {
    fn new(label: &str) -> Self {
        static SEQ: AtomicUsize = AtomicUsize::new(0);
        let seq = SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "exact3-external-schema-{label}-{}-{seq}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("app.json"),
            r#"{"app":{"id":"com.example.schematest","name":"SchemaTest"}}"#,
        )
        .unwrap();
        Self(dir)
    }

    fn write(&self, rel: &str, body: &str) -> PathBuf {
        let path = self.0.join(rel);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).unwrap();
        }
        std::fs::write(&path, body).unwrap();
        path
    }
}

impl Drop for TempApp {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[test]
fn external_schema_json_compiles_into_plan_and_rust_bindings() {
    let app = TempApp::new("valid");
    app.write("schema.exact.json", NOTES_SCHEMA);
    let entry = app.write("app.contract", VALID_APP);

    let (plan, call_records) = contract::compile_path_for_rust(&entry).unwrap();

    // Imported shapes land in Plan::types and Plan::fields.
    let note_type = plan
        .types
        .iter()
        .find(|t| t.kind == TypeKind::Record && plan.str(t.name).starts_with("Note"))
        .expect("Note shape in Plan::types");
    let note_fields: Vec<&str> = note_type
        .fields
        .iter()
        .map(|id| plan.str(plan.fields[id.0 as usize].name))
        .collect();
    assert_eq!(note_fields, ["done", "id", "title"]);

    let read_type = plan
        .types
        .iter()
        .find(|t| t.kind == TypeKind::Record && plan.str(t.name).starts_with("NotesRead"))
        .expect("NotesRead shape in Plan::types");
    let read_fields: Vec<&str> = read_type
        .fields
        .iter()
        .map(|id| plan.str(plan.fields[id.0 as usize].name))
        .collect();
    assert_eq!(read_fields, ["items", "status"]);

    // Imported sources and mutations land in Plan::sources, Plan::source_params, and Plan::modules.
    let list_module = plan
        .modules
        .iter()
        .find(|m| plan.str(m.declared) == "notes_list")
        .expect("notes_list module row");
    assert_eq!(plan.str(list_module.package), "notes_backend");
    assert!(list_module.live);
    let list_source = &plan.sources[list_module.source.0 as usize];
    assert_eq!(list_source.params.len, 1);
    let list_meta: Value = serde_json::from_str(plan.str(list_module.substitute)).unwrap();
    assert_eq!(list_meta["schema"], "notes_backend");
    assert_eq!(list_meta["compatibility"]["version"], "1.0.0");
    assert_eq!(list_meta["refusals"], json!(["PERMISSION_DENIED"]));

    let create_module = plan
        .modules
        .iter()
        .find(|m| plan.str(m.declared) == "notes_create")
        .expect("notes_create module row");
    assert!(!create_module.live);
    let create_source = &plan.sources[create_module.source.0 as usize];
    assert_eq!(create_source.params.len, 1);

    let clear_module = plan
        .modules
        .iter()
        .find(|m| plan.str(m.declared) == "notes_clear")
        .expect("notes_clear module row");
    let clear_meta: Value = serde_json::from_str(plan.str(clear_module.substitute)).unwrap();
    assert_eq!(clear_meta["effect"], true);

    // `contract::rust` and `contract::module_rust` both succeed cleanly from one authority (P15).
    let rust = contract::rust(&plan, &call_records).unwrap();
    assert!(rust.contains("pub trait ContractValue"), "{rust}");
    assert!(rust.contains("pub title: ::std::string::String,"), "{rust}");
    assert!(
        rust.contains("pub done: ::core::primitive::bool,"),
        "{rust}"
    );
    assert!(
        rust.contains("pub status: ::std::string::String,"),
        "{rust}"
    );

    let mod_rust = contract::module_rust(&plan).unwrap();
    assert!(mod_rust.contains("pub mod notes_backend {"), "{mod_rust}");
    assert!(mod_rust.contains("notes_list"), "{mod_rust}");
    assert!(mod_rust.contains("notes_create"), "{mod_rust}");
}

#[test]
fn external_schema_package_exact_json_imports_cleanly() {
    let app = TempApp::new("package");
    app.write(
        "node_modules/@fixture/notes/package.json",
        r#"{"name":"@fixture/notes","version":"1.0.0","exports":{".":"./exact.json"}}"#,
    );
    app.write("node_modules/@fixture/notes/exact.json", NOTES_SCHEMA);
    let entry = app.write(
        "app.contract",
        &VALID_APP.replace("./schema.exact.json", "@fixture/notes"),
    );

    let (plan, call_records) = contract::compile_path_for_rust(&entry).unwrap();
    assert!(plan
        .modules
        .iter()
        .any(|m| plan.str(m.declared) == "notes_list"));
    assert!(plan
        .modules
        .iter()
        .any(|m| plan.str(m.declared) == "notes_create"));
    let rust = contract::rust(&plan, &call_records).unwrap();
    assert!(
        rust.contains("pub done: ::core::primitive::bool,"),
        "{rust}"
    );
}

#[test]
fn seeded_nonexistent_field_and_wrong_argument_types_are_refused() {
    let app = TempApp::new("type-refusals");
    app.write("schema.exact.json", NOTES_SCHEMA);

    // Seed 1: accessing a nonexistent field on an imported shape.
    let bad_field = app.write(
        "bad_field.contract",
        &VALID_APP.replace("note.title", "note.missingField"),
    );
    let err = contract::compile_path(&bad_field).unwrap_err();
    assert!(
        err.message.contains("missingField"),
        "expected missingField refusal, got: {err}"
    );

    // Seed 2: wrong argument type passed to an imported source.
    let bad_source_arg = app.write(
        "bad_source_arg.contract",
        &VALID_APP.replace("notes_list(limit=10)", "notes_list(limit=\"ten\")"),
    );
    let err = contract::compile_path(&bad_source_arg).unwrap_err();
    assert!(
        err.message.contains("number") || err.message.contains("string"),
        "expected type mismatch refusal for source arg, got: {err}"
    );

    // Seed 3: wrong argument type passed to an imported mutation.
    let bad_mutation_arg = app.write(
        "bad_mutation_arg.contract",
        &VALID_APP.replace("notes_create(title=title)", "notes_create(title=42)"),
    );
    let err = contract::compile_path(&bad_mutation_arg).unwrap_err();
    assert!(
        err.message.contains("string") || err.message.contains("number"),
        "expected type mismatch refusal for mutation arg, got: {err}"
    );

    // Seed 4: missing required source parameter.
    let missing_param = app.write(
        "missing_param.contract",
        &VALID_APP.replace("notes_list(limit=10)", "notes_list()"),
    );
    let err = contract::compile_path(&missing_param).unwrap_err();
    assert_eq!(err.id, "contract-module-argument", "{err}");
    assert!(err.message.contains("limit"), "{err}");

    // Seed 5: calling a mutation as a resource source.
    let wrong_kind = app.write(
        "wrong_kind.contract",
        "use Note, notes_create from \"./schema.exact.json\"\ncomponent App\n  resource bad = notes_create(title=\"hi\") as shape Note\n  view\n    text bad.title\n",
    );
    let err = contract::compile_path(&wrong_kind).unwrap_err();
    assert_eq!(err.id, "contract-module-kind", "{err}");
}

#[test]
fn seeded_malformed_schema_descriptors_are_refused_loudly() {
    let cases: &[(&str, &str, &str)] = &[
        (
            "missing-name",
            r#"{"kind":"schema","shapes":{"Note":{"id":"string"}}}"#,
            "name",
        ),
        (
            "empty-name",
            r#"{"kind":"schema","name":"   ","shapes":{"Note":{"id":"string"}}}"#,
            "name",
        ),
        (
            "bad-compat-not-object",
            r#"{"kind":"schema","name":"notes","compatibility":"1.0.0"}"#,
            "compatibility",
        ),
        (
            "bad-compat-missing-version",
            r#"{"kind":"schema","name":"notes","compatibility":{"capabilities":["read"]}}"#,
            "compatibility.version",
        ),
        (
            "bad-compat-unknown-key",
            r#"{"kind":"schema","name":"notes","compatibility":{"version":"1.0","extra":true}}"#,
            "unknown key",
        ),
        (
            "bad-compat-empty-capability",
            r#"{"kind":"schema","name":"notes","compatibility":{"version":"1.0","capabilities":[""]}}"#,
            "capabilities",
        ),
        (
            "unknown-source-result-shape",
            r#"{"kind":"schema","name":"notes","shapes":{"Note":{"id":"string"}},"sources":[{"name":"list","result":"GhostShape"}]}"#,
            "GhostShape",
        ),
        (
            "unknown-source-param-shape",
            r#"{"kind":"schema","name":"notes","shapes":{"Note":{"id":"string"}},"sources":[{"name":"list","params":{"q":"UnknownFilter"},"result":"Note"}]}"#,
            "UnknownFilter",
        ),
        (
            "invalid-mutation-param-type",
            r#"{"kind":"schema","name":"notes","shapes":{"Note":{"id":"string"}},"mutations":[{"name":"create","params":{"x":"not_a_type"},"result":"Note"}]}"#,
            "not_a_type",
        ),
        (
            "duplicate-source-names",
            r#"{"kind":"schema","name":"notes","shapes":{"Note":{"id":"string"}},"sources":[{"name":"list","result":"Note"},{"name":"list","result":"Note"}]}"#,
            "duplicate operation `list`",
        ),
        (
            "duplicate-across-source-and-mutation",
            r#"{"kind":"schema","name":"notes","shapes":{"Note":{"id":"string"}},"sources":[{"name":"sync","result":"Note"}],"mutations":[{"name":"sync","result":"Note"}]}"#,
            "duplicate operation `sync`",
        ),
        (
            "missing-source-result",
            r#"{"kind":"schema","name":"notes","shapes":{"Note":{"id":"string"}},"sources":[{"name":"list"}]}"#,
            "result",
        ),
        (
            "non-array-sources",
            r#"{"kind":"schema","name":"notes","sources":{"list":{"result":"string"}}}"#,
            "array",
        ),
    ];

    for (label, schema, expected) in cases {
        let app = TempApp::new(label);
        app.write("schema.exact.json", schema);
        let entry = app.write(
            "app.contract",
            "use Note from \"./schema.exact.json\"\ncomponent App\n  view\n    text \"hi\"\n",
        );
        let err = contract::compile_path(&entry).expect_err(&format!(
            "case `{label}` must be refused loudly, but compiled"
        ));
        assert_eq!(err.id, "contract-use-declaration", "case `{label}`: {err}");
        assert!(
            err.message.contains(expected),
            "case `{label}` expected `{expected}` in: {err}"
        );
    }
}
