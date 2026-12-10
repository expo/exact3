//! LLP 1213.001 D1–D2: build-time agent capability manifest and deterministic platform projections.

use contract::agent_manifest::{
    agent_manifest, mcp_progressive_tools, project_android_appfunctions, project_apple_intents,
    project_mcp_progressive, project_webmcp, public_web_manifest,
};
use serde_json::json;

const APP_SOURCE: &str = r#"routes nav:
  notes "/":
    note "/notes/:id"
  notfound

type Note = {
  id: string,
  title: string,
}

type InternalAudit = {
  secret: string,
}

component App:
  state count = 0
  state activeTitle = ""
  derive q = searchParam(top(nav), "q")
  tool listCount reads "Read the note count." = peek
    returns count
  tool addNote writes additive closed "Add a note by title." = addNote
    returns activeTitle
  tool renameNote writes "Rename an existing note." = renameNote
    available when count > 0
  tool purgeNote destroys "Permanently delete a note." = purgeNote
  action peek:
    count = count
  action addNote(title: string):
    activeTitle = title
    count = count + 1
  action renameNote(id: string, title: string):
    activeTitle = title
  action purgeNote(id: string):
    count = 0
  action uiOnlyDraft(text: string):
    activeTitle = text
  view:
    main:
      for e in stack(nav) key=e.id:
        if e.name == "notes":
          text `${q}`
        if e.name == "note":
          text e.params.id
        if e.name == "notfound":
          text e.url
"#;

fn compile_with_faces(source: &str, faces: serde_json::Value) -> exact_plan::Plan {
    let mut plan = contract::compile(source).expect("compile app");
    plan.app_id = "com.example.notes".into();
    if let Some(map) = faces.as_object() {
        for (idx, tool) in plan.tools.clone().iter().enumerate() {
            let name = plan.str(tool.name).to_string();
            if let Some(face) = map.get(&name) {
                let mut face = face.clone();
                let digest = contract::faces::face_digest(&plan, idx, &face);
                if let Some(obj) = face.as_object_mut() {
                    obj.insert("digest".into(), json!(digest));
                }
                plan.set_tool_face(idx, &face.to_string());
            }
        }
    }
    plan
}

#[test]
fn seeded_agent_manifest_excludes_undeclared_actions_and_pins_digest() {
    let faces = json!({
        "listCount": { "title": "Count Notes", "doors": ["apple", "android", "web"] },
        "addNote": { "title": "Add Note", "doors": ["apple", "android", "web"] },
        "renameNote": {
            "title": "Rename Note",
            "doors": ["apple", "android", "web"],
            "parameters": {
                "id": { "entity": "Note", "description": "Target note id" }
            }
        },
        "purgeNote": { "title": "Purge Note", "doors": ["apple"] }
    });
    let plan = compile_with_faces(APP_SOURCE, faces.clone());
    let manifest = agent_manifest(&plan).expect("build agent manifest");

    assert_eq!(manifest.schema_version, 1);
    assert_eq!(manifest.app_id, "com.example.notes");
    assert_eq!(manifest.manifest_digest.len(), 64);

    // Routes exclude `notfound`, preserve RFC 6570 url_template, and match format.json policies.
    assert_eq!(manifest.routes.len(), 2);
    assert_eq!(manifest.routes[0].name, "notes");
    assert_eq!(manifest.routes[0].url_template, "/{?q}");
    assert_eq!(manifest.routes[0].render, "client");
    assert_eq!(manifest.routes[0].activate, "inferred");
    assert_eq!(manifest.routes[1].name, "note");
    assert_eq!(manifest.routes[1].path_params, vec!["id"]);
    assert_eq!(manifest.routes[1].url_template, "/notes/{id}{?q}");
    assert_eq!(manifest.query_params, vec!["q"]);

    // Undeclared UI component action `uiOnlyDraft` is strictly excluded from manifest.tools.
    let tool_names: Vec<&str> = manifest.tools.iter().map(|t| t.name.as_str()).collect();
    assert_eq!(
        tool_names,
        vec!["listCount", "addNote", "renameNote", "purgeNote"]
    );
    assert!(!tool_names.contains(&"uiOnlyDraft"));

    // Verify annotations and entity metadata.
    let list_count = &manifest.tools[0];
    assert!(list_count.annotations.read_only_hint);
    assert!(!list_count.annotations.consequential_hint);
    assert!(!list_count.annotations.untrusted_content_hint);

    let add_note = &manifest.tools[1];
    assert!(!add_note.annotations.read_only_hint);
    assert!(!add_note.annotations.consequential_hint); // additive + closed
    assert!(add_note.annotations.untrusted_content_hint); // returns string

    let rename = &manifest.tools[2];
    assert!(rename.has_available_guard);
    assert!(rename.annotations.consequential_hint);
    assert_eq!(
        rename.parameter_entities.get("id").map(String::as_str),
        Some("Note")
    );

    // Seed 1: mutating a tool description changes manifest_digest.
    let alt_source = APP_SOURCE.replace("Read the note count.", "Read the total note count.");
    let alt_plan = compile_with_faces(&alt_source, faces);
    let alt_manifest = agent_manifest(&alt_plan).expect("alt manifest");
    assert_ne!(manifest.manifest_digest, alt_manifest.manifest_digest);

    // Seed 2: tampered pre-stamped face.digest fails closed.
    let mut tampered = plan.clone();
    tampered.set_tool_face(
        0,
        &json!({ "title": "Count Notes", "doors": ["web"], "digest": "00".repeat(32) }).to_string(),
    );
    let err = agent_manifest(&tampered).unwrap_err();
    assert!(
        err.contains("face digest mismatch"),
        "unexpected error: {err}"
    );
}

#[test]
fn seeded_platform_projections_enforce_doors_and_destroys_policy() {
    let faces = json!({
        "listCount": { "title": "Count Notes", "doors": ["apple", "android", "web"] },
        "addNote": { "title": "Add Note", "doors": ["web"] },
        "renameNote": {
            "title": "Rename Note",
            "doors": ["apple", "android", "web"],
            "parameters": { "id": { "entity": "Note" } }
        },
        // Even if a face lists android/web on a destroys tool, projections fail closed.
        "purgeNote": { "title": "Purge Note", "doors": ["apple", "android", "web"] }
    });
    let plan = compile_with_faces(APP_SOURCE, faces);
    let manifest = agent_manifest(&plan).expect("manifest");

    // 1. Progressive MCP always exports exactly the 5 fixed front-door tools.
    let mcp = project_mcp_progressive(&manifest);
    assert_eq!(mcp["tools"], json!(mcp_progressive_tools()));
    assert_eq!(mcp["tools"].as_array().unwrap().len(), 5);
    assert_eq!(mcp["summary"]["tool_count"], 4);

    // 2. WebMCP excludes `destroys` and keeps `faceDigest` outside `tool`.
    let webmcp = project_webmcp(&manifest);
    let web_names: Vec<&str> = webmcp
        .iter()
        .map(|entry| entry["tool"]["name"].as_str().unwrap())
        .collect();
    assert_eq!(web_names, vec!["listCount", "addNote", "renameNote"]);
    assert!(webmcp[0]["tool"].get("faceDigest").is_none());
    assert!(webmcp[0]["faceDigest"].as_str().unwrap().len() == 64);

    // 3. Apple App Intents keeps `destroys` with requiresConfirmation=true and entity metadata.
    let apple = project_apple_intents(&manifest);
    let apple_names: Vec<&str> = apple
        .iter()
        .map(|entry| entry["name"].as_str().unwrap())
        .collect();
    assert_eq!(apple_names, vec!["listCount", "renameNote", "purgeNote"]);
    assert_eq!(apple[0]["requiresConfirmation"], false);
    assert_eq!(apple[1]["requiresConfirmation"], true);
    assert_eq!(apple[1]["parameterEntities"]["id"], "Note");
    assert_eq!(apple[2]["requiresConfirmation"], true);

    // 4. Android AppFunctions excludes `destroys`.
    let android = project_android_appfunctions(&manifest);
    let android_names: Vec<&str> = android
        .iter()
        .map(|entry| entry["name"].as_str().unwrap())
        .collect();
    assert_eq!(android_names, vec!["listCount", "renameNote"]);
    assert_eq!(android[0]["isReadOnly"], true);
    assert_eq!(android[1]["isReadOnly"], false);

    // 5. Public web manifest drops `destroys`, non-web tools, and unreferenced internal shapes.
    let public = public_web_manifest(&manifest);
    let pub_tools: Vec<&str> = public.tools.iter().map(|t| t.name.as_str()).collect();
    assert_eq!(pub_tools, vec!["listCount", "addNote", "renameNote"]);
    assert!(
        !public.shapes.iter().any(|s| s.name == "InternalAudit"),
        "internal-only shape must not leak into public web manifest"
    );
    assert_ne!(public.manifest_digest, manifest.manifest_digest);
}

#[test]
fn seeded_mcp_progressive_tools_includes_bounded_query() {
    let tools = mcp_progressive_tools();
    let names: Vec<&str> = tools.iter().map(|t| t["name"].as_str().unwrap()).collect();
    assert_eq!(
        names,
        vec!["describe", "probe", "dry_run", "invoke", "query"]
    );

    // Verify describe scope enum includes "queries" and stays strict.
    let describe_scopes = tools[0]["inputSchema"]["properties"]["scope"]["enum"]
        .as_array()
        .unwrap();
    assert!(describe_scopes.contains(&json!("queries")));
    assert_eq!(
        tools[0]["inputSchema"]["additionalProperties"],
        json!(false)
    );

    // Verify query tool schema and MCP 2025-03-26 read-only annotations.
    let query_tool = &tools[4];
    assert_eq!(
        query_tool["inputSchema"]["required"],
        json!(["query", "args"])
    );
    assert_eq!(
        query_tool["inputSchema"]["additionalProperties"],
        json!(false)
    );
    assert_eq!(
        query_tool["inputSchema"]["properties"]["max_bytes"]["minimum"],
        json!(256)
    );
    assert_eq!(
        query_tool["inputSchema"]["properties"]["max_bytes"]["maximum"],
        json!(32768)
    );
    assert_eq!(
        query_tool["annotations"],
        json!({
            "readOnlyHint": true,
            "destructiveHint": false,
            "idempotentHint": true,
            "openWorldHint": false
        })
    );

    // Verify tools/list serialized byte size stays compact (<= 3072 B).
    let tools_bytes = serde_json::to_vec(&tools).unwrap().len();
    assert!(
        tools_bytes <= 3_072,
        "progressive MCP tools table grew too large: {tools_bytes} bytes"
    );

    // Verify project_mcp_progressive advertises exact://context alongside manifest and routes.
    let plan = compile_with_faces(APP_SOURCE, json!({}));
    let manifest = agent_manifest(&plan).expect("manifest");
    let mcp = project_mcp_progressive(&manifest);
    assert_eq!(
        mcp["resources"],
        json!(["exact://manifest", "exact://routes", "exact://context"])
    );
}
