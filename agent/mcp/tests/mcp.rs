//! LLP 1213.002 W1 falsification tests: progressive 4-tool MCP surface, receipt-gated commits,
//! replay/TOCTOU/approval protection, traversal-safe handoff URLs, host-only audit ring, and
//! bounded stdio framing.

use std::cell::Cell;
use std::collections::BTreeMap;
use std::convert::Infallible;
use std::io::Cursor;

use contract::agent_manifest::{agent_manifest, mcp_progressive_tools, AgentManifest};
use exact_agent_mcp::{
    ApprovalRequest, CommittedChange, McpSession, OperationHost, OwnedDelegationPolicy, OwnedValue,
    QueryPage, QueryRequest, RegisterError, RegisteredOperation, AUDIT_CAP, MAX_FRAME_BYTES,
};
use exact_operation::form::{Builder, Checked, Compare as Cmp, Fields, Instruction, Type};
use exact_operation::{EffectCeiling, Held, Reads, Value as OpValue};
use serde_json::{json, Value};

const NOTES_CONTRACT: &str = r#"routes nav:
  notes "/":
    note "/notes/:id"
  notfound

type Note = {
  id: string,
  title: string,
}

component App:
  view:
    main:
      for e in stack(nav) key=e.id:
        if e.name == "notes":
          text "Notes"
        if e.name == "note":
          text e.params.id
        if e.name == "notfound":
          text e.url
"#;

fn test_manifest() -> AgentManifest {
    let mut plan = contract::compile(NOTES_CONTRACT).expect("compile notes");
    plan.app_id = "com.example.notes".into();
    agent_manifest(&plan).expect("manifest")
}

fn build_form(params: &[Type], codes: u8, code: &[Instruction<'_>]) -> Checked {
    let mut builder = Builder::new(params, codes);
    for &inst in code {
        builder.push(inst).expect("push instruction");
    }
    Checked::new(builder.finish().expect("finish form")).expect("checked")
}

/// Rename note (collection 0, key Text id, require field 1 == "open" (code 1), set field 0 = title).
fn rename_note_checked() -> Checked {
    use Instruction::*;
    build_form(
        &[Type::Text, Type::Text],
        2,
        &[
            Param(0),
            Key {
                collection: 0,
                arity: 1,
                slot: 0,
                absent: 0,
            },
            Field {
                slot: 0,
                field: 1,
                ty: Type::Text,
            },
            Text("open"),
            Compare(Cmp::Eq),
            Require { code: 1 },
            Param(1),
            Set {
                collection: 0,
                slot: 0,
                fields: Fields::new(&[0]),
            },
        ],
    )
}

/// Read-only check on collection 0.
fn check_note_checked() -> Checked {
    use Instruction::*;
    build_form(
        &[Type::Text],
        2,
        &[
            Param(0),
            Key {
                collection: 0,
                arity: 1,
                slot: 0,
                absent: 0,
            },
            Field {
                slot: 0,
                field: 1,
                ty: Type::Text,
            },
            Text("open"),
            Compare(Cmp::Eq),
            Require { code: 1 },
        ],
    )
}

/// Operation touching secret collection 7 (used to prove static collection allowlist enforcement).
fn secret_collection_checked() -> Checked {
    use Instruction::*;
    build_form(
        &[Type::Text],
        1,
        &[
            Param(0),
            Key {
                collection: 7,
                arity: 1,
                slot: 0,
                absent: 0,
            },
        ],
    )
}

/// Multi-row write touching two notes in collection 0 (for row budget check).
fn two_row_write_checked() -> Checked {
    use Instruction::*;
    build_form(
        &[Type::Text, Type::Text, Type::Text],
        2,
        &[
            Param(0),
            Key {
                collection: 0,
                arity: 1,
                slot: 0,
                absent: 0,
            },
            Param(1),
            Key {
                collection: 0,
                arity: 1,
                slot: 1,
                absent: 1,
            },
            Param(2),
            Set {
                collection: 0,
                slot: 0,
                fields: Fields::new(&[0]),
            },
            Param(2),
            Set {
                collection: 0,
                slot: 1,
                fields: Fields::new(&[0]),
            },
        ],
    )
}

#[derive(Default)]
struct InMemoryHost {
    rows: BTreeMap<(u16, String), BTreeMap<u32, OwnedValue>>,
    key_calls: Cell<usize>,
    commits: usize,
    deny_approval: Option<String>,
}

struct InMemorySnapshot<'a>(&'a InMemoryHost);

impl<'a> Reads<'a> for InMemorySnapshot<'a> {
    type Row = usize;
    type Error = Infallible;

    fn key(
        &self,
        collection: u16,
        key: &[OpValue<'a>],
    ) -> Result<Held<Option<Self::Row>>, Self::Error> {
        self.0.key_calls.set(self.0.key_calls.get() + 1);
        let [OpValue::Text(id)] = key else {
            return Ok(Held::Yes(None));
        };
        let pos = self
            .0
            .rows
            .keys()
            .position(|(c, k)| *c == collection && k == id);
        Ok(Held::Yes(pos))
    }

    fn field(&self, row: Self::Row, field: u32) -> Option<OpValue<'a>> {
        let map = self.0.rows.values().nth(row)?;
        map.get(&field).map(|v| match v {
            OwnedValue::Text(s) => OpValue::Text(s.as_str()),
            OwnedValue::Int(n) => OpValue::Int(*n),
            OwnedValue::Bool(b) => OpValue::Bool(*b),
        })
    }
}

impl OperationHost for InMemoryHost {
    type Row = usize;
    type ReadError = Infallible;
    type Snapshot<'a> = InMemorySnapshot<'a>;

    fn snapshot(&self) -> Self::Snapshot<'_> {
        InMemorySnapshot(self)
    }

    fn approve(&self, _request: &ApprovalRequest<'_>) -> Result<(), String> {
        if let Some(reason) = &self.deny_approval {
            return Err(reason.clone());
        }
        Ok(())
    }

    fn commit(&mut self, _operation: &str, changes: &[CommittedChange]) -> Result<(), String> {
        self.commits += 1;
        for change in changes {
            let [OwnedValue::Text(id)] = change.key.as_slice() else {
                return Err("expected single text key".into());
            };
            let entry = self
                .rows
                .get_mut(&(change.collection, id.clone()))
                .ok_or_else(|| "missing row at commit".to_string())?;
            for (field, val) in &change.fields {
                entry.insert(*field, val.clone());
            }
        }
        Ok(())
    }

    fn query(&self, _request: &QueryRequest<'_>) -> Result<QueryPage, String> {
        Err("no queries configured on InMemoryHost".into())
    }
}

impl InMemoryHost {
    fn seed_note(&mut self, id: &str, title: &str, status: &str) {
        self.rows.insert(
            (0, id.to_string()),
            BTreeMap::from([
                (0, OwnedValue::Text(title.to_string())),
                (1, OwnedValue::Text(status.to_string())),
            ]),
        );
    }

    fn title(&self, id: &str) -> &str {
        match self.rows.get(&(0, id.to_string())).and_then(|m| m.get(&0)) {
            Some(OwnedValue::Text(s)) => s.as_str(),
            _ => "",
        }
    }
}

fn rpc(session: &mut McpSession<InMemoryHost>, req: Value) -> Value {
    let raw = session
        .handle_line(&req.to_string())
        .expect("expected JSON-RPC response");
    serde_json::from_str(&raw).expect("valid JSON response")
}

fn init(session: &mut McpSession<InMemoryHost>) {
    let resp = rpc(
        session,
        json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}),
    );
    assert_eq!(resp["result"]["protocolVersion"], "2025-03-26");
}

#[test]
fn seeded_constant_tool_surface_and_bounded_describe() {
    let policy = OwnedDelegationPolicy {
        ceiling: EffectCeiling::RequireReceiptForWrites,
        allowed_collections: Some(vec![0]),
        max_changed_rows: 4,
        max_changed_fields: 8,
    };
    let mut session = McpSession::new(test_manifest(), policy, "agent-1", InMemoryHost::default());

    // Register 12 distinct operations to verify tools/list stays constant at 4.
    for i in 0..12 {
        session
            .register_operation(RegisteredOperation {
                name: format!("op_{i:02}"),
                description: format!("Declared operation number {i} for pagination verification."),
                form: rename_note_checked(),
                param_names: vec!["id".into(), "title".into()],
                refusal_codes: vec!["NOT_FOUND".into(), "LOCKED".into()],
                handoff_route: Some("/notes/:id".into()),
            })
            .unwrap();
    }

    // Registration rejects invalid handoff_route and duplicate names fail-closed.
    assert!(matches!(
        session.register_operation(RegisteredOperation {
            name: "bad_route".into(),
            description: "Bad".into(),
            form: rename_note_checked(),
            param_names: vec!["id".into(), "title".into()],
            refusal_codes: vec!["A".into(), "B".into()],
            handoff_route: Some("/notes/:missing".into()),
        }),
        Err(RegisterError::InvalidHandoffRoute(_))
    ));
    assert!(matches!(
        session.register_operation(RegisteredOperation {
            name: "op_00".into(),
            description: "Dup".into(),
            form: rename_note_checked(),
            param_names: vec!["id".into(), "title".into()],
            refusal_codes: vec!["A".into(), "B".into()],
            handoff_route: None,
        }),
        Err(RegisterError::DuplicateName(_))
    ));

    init(&mut session);

    // tools/list returns exactly the 5 single-source progressive tools.
    let list = rpc(
        &mut session,
        json!({"jsonrpc":"2.0","id":2,"method":"tools/list","params":{}}),
    );
    assert_eq!(list["result"]["tools"], json!(mcp_progressive_tools()));
    assert_eq!(list["result"]["tools"].as_array().unwrap().len(), 5);

    // resources/list and resources/read return MCP 2025-03-26 envelopes.
    let res_list = rpc(
        &mut session,
        json!({"jsonrpc":"2.0","id":3,"method":"resources/list","params":{}}),
    );
    assert_eq!(res_list["result"]["resources"].as_array().unwrap().len(), 3);

    let res_read = rpc(
        &mut session,
        json!({"jsonrpc":"2.0","id":4,"method":"resources/read","params":{"uri":"exact://routes"}}),
    );
    let text = res_read["result"]["contents"][0]["text"].as_str().unwrap();
    let parsed_routes: Value = serde_json::from_str(text).unwrap();
    assert_eq!(parsed_routes["routes"].as_array().unwrap().len(), 2);

    // describe paginates at complete item boundaries within max_bytes (never byte-slicing JSON).
    let mut offset = 0usize;
    let mut seen_names = Vec::new();
    loop {
        let page = rpc(
            &mut session,
            json!({
                "jsonrpc": "2.0",
                "id": 10 + offset,
                "method": "tools/call",
                "params": {
                    "name": "describe",
                    "arguments": {
                        "scope": "operations",
                        "offset": offset,
                        "max_bytes": 900
                    }
                }
            }),
        );
        assert_eq!(page["result"]["isError"], false);
        let text = page["result"]["content"][0]["text"].as_str().unwrap();
        assert!(text.len() <= 900, "page exceeded max_bytes: {}", text.len());
        let sc = &page["result"]["structuredContent"];
        for item in sc["items"].as_array().unwrap() {
            seen_names.push(item["name"].as_str().unwrap().to_string());
        }
        if let Some(next) = sc["next_offset"].as_u64() {
            assert_eq!(sc["truncated"], true);
            offset = next as usize;
        } else {
            assert_eq!(sc["truncated"], false);
            break;
        }
    }
    assert_eq!(seen_names.len(), 12);

    // Audit scope is strictly host-only (refused via MCP describe).
    let audit_err = rpc(
        &mut session,
        json!({
            "jsonrpc": "2.0",
            "id": 99,
            "method": "tools/call",
            "params": { "name": "describe", "arguments": { "scope": "audit" } }
        }),
    );
    assert_eq!(audit_err["error"]["code"], -32602);
}

#[test]
fn seeded_invoke_refuses_drifted_receipt_and_preserves_store() {
    let mut host = InMemoryHost::default();
    host.seed_note("n1", "Draft", "open");
    host.seed_note("n2", "Second", "open");
    let policy = OwnedDelegationPolicy {
        ceiling: EffectCeiling::RequireReceiptForWrites,
        allowed_collections: Some(vec![0]),
        max_changed_rows: 1,
        max_changed_fields: 2,
    };
    let mut session = McpSession::new(test_manifest(), policy, "agent-sec", host);
    session
        .register_operation(RegisteredOperation {
            name: "renameNote".into(),
            description: "Rename an open note.".into(),
            form: rename_note_checked(),
            param_names: vec!["id".into(), "title".into()],
            refusal_codes: vec!["NOT_FOUND".into(), "LOCKED".into()],
            handoff_route: Some("/notes/:id".into()),
        })
        .unwrap();
    session
        .register_operation(RegisteredOperation {
            name: "peekSecret".into(),
            description: "Touch disallowed collection 7.".into(),
            form: secret_collection_checked(),
            param_names: vec!["id".into()],
            refusal_codes: vec!["MISSING".into()],
            handoff_route: None,
        })
        .unwrap();
    session
        .register_operation(RegisteredOperation {
            name: "renameTwo".into(),
            description: "Rename two notes at once.".into(),
            form: two_row_write_checked(),
            param_names: vec!["a".into(), "b".into(), "title".into()],
            refusal_codes: vec!["A_MISSING".into(), "B_MISSING".into()],
            handoff_route: None,
        })
        .unwrap();
    init(&mut session);

    // 1. Disallowed collection is denied statically in BOTH probe and dry_run with zero Reads::key calls.
    session.host().key_calls.set(0);
    let probe_denied = rpc(
        &mut session,
        json!({
            "jsonrpc": "2.0", "id": 2, "method": "tools/call",
            "params": { "name": "probe", "arguments": { "candidates": [{ "operation": "peekSecret", "args": { "id": "s1" } }] } }
        }),
    );
    assert_eq!(
        probe_denied["result"]["structuredContent"]["results"][0]["status"],
        "denied"
    );
    assert_eq!(
        probe_denied["result"]["structuredContent"]["results"][0]["denial"],
        "collection_not_allowed"
    );
    assert_eq!(session.host().key_calls.get(), 0);

    let dry_denied = rpc(
        &mut session,
        json!({
            "jsonrpc": "2.0", "id": 3, "method": "tools/call",
            "params": { "name": "dry_run", "arguments": { "operation": "peekSecret", "args": { "id": "s1" } } }
        }),
    );
    assert_eq!(dry_denied["result"]["isError"], true);
    assert_eq!(
        dry_denied["result"]["structuredContent"]["denial"],
        "collection_not_allowed"
    );
    assert_eq!(session.host().key_calls.get(), 0);

    // 2. Missing receipt on mutating invoke fails with receipt_required.
    let no_receipt = rpc(
        &mut session,
        json!({
            "jsonrpc": "2.0", "id": 4, "method": "tools/call",
            "params": { "name": "invoke", "arguments": { "operation": "renameNote", "args": { "id": "n1", "title": "Final" } } }
        }),
    );
    assert_eq!(no_receipt["result"]["isError"], true);
    assert_eq!(
        no_receipt["result"]["structuredContent"]["denial"],
        "receipt_required"
    );
    assert_eq!(
        no_receipt["result"]["structuredContent"]["committed"],
        false
    );

    // 3. Obtain dry_run receipt, then mutate store (TOCTOU drift) before invoke.
    let dry = rpc(
        &mut session,
        json!({
            "jsonrpc": "2.0", "id": 5, "method": "tools/call",
            "params": { "name": "dry_run", "arguments": { "operation": "renameNote", "args": { "id": "n1", "title": "Final" } } }
        }),
    );
    let stale_receipt = dry["result"]["structuredContent"]["receipt"]
        .as_str()
        .unwrap()
        .to_string();

    session.host_mut().seed_note("n1", "ChangedByHuman", "open");
    let drifted = rpc(
        &mut session,
        json!({
            "jsonrpc": "2.0", "id": 6, "method": "tools/call",
            "params": { "name": "invoke", "arguments": { "operation": "renameNote", "args": { "id": "n1", "title": "Final" }, "receipt": stale_receipt } }
        }),
    );
    assert_eq!(drifted["result"]["isError"], true);
    assert_eq!(
        drifted["result"]["structuredContent"]["denial"],
        "receipt_drifted"
    );
    assert_eq!(drifted["result"]["structuredContent"]["committed"], false);
    assert!(drifted["result"]["structuredContent"]["detail"]
        .get("actual_receipt")
        .is_none());
    assert_eq!(session.host().title("n1"), "ChangedByHuman");
    assert_eq!(session.host().commits, 0);

    // 4. Fresh receipt blocked by host ApprovalGate -> approval_denied, zero commits.
    let dry2 = rpc(
        &mut session,
        json!({
            "jsonrpc": "2.0", "id": 7, "method": "tools/call",
            "params": { "name": "dry_run", "arguments": { "operation": "renameNote", "args": { "id": "n1", "title": "Final" } } }
        }),
    );
    let receipt2 = dry2["result"]["structuredContent"]["receipt"]
        .as_str()
        .unwrap()
        .to_string();
    session.host_mut().deny_approval = Some("user declined".into());
    let unapproved = rpc(
        &mut session,
        json!({
            "jsonrpc": "2.0", "id": 8, "method": "tools/call",
            "params": { "name": "invoke", "arguments": { "operation": "renameNote", "args": { "id": "n1", "title": "Final" }, "receipt": receipt2.clone() } }
        }),
    );
    assert_eq!(unapproved["result"]["isError"], true);
    assert_eq!(
        unapproved["result"]["structuredContent"]["denial"],
        "approval_denied"
    );
    assert_eq!(session.host().commits, 0);

    // 5. Host approves -> commit succeeds; A-B-A restore + replaying receipt2 -> receipt_replayed!
    session.host_mut().deny_approval = None;
    let committed = rpc(
        &mut session,
        json!({
            "jsonrpc": "2.0", "id": 9, "method": "tools/call",
            "params": { "name": "invoke", "arguments": { "operation": "renameNote", "args": { "id": "n1", "title": "Final" }, "receipt": receipt2.clone() } }
        }),
    );
    assert_eq!(committed["result"]["isError"], false);
    assert_eq!(committed["result"]["structuredContent"]["committed"], true);
    assert_eq!(session.host().title("n1"), "Final");
    assert_eq!(session.host().commits, 1);

    // Restore old state ("A -> B -> A") and attempt to replay receipt2 -> rejected via commit_epoch nonce!
    session.host_mut().seed_note("n1", "ChangedByHuman", "open");
    let replayed = rpc(
        &mut session,
        json!({
            "jsonrpc": "2.0", "id": 10, "method": "tools/call",
            "params": { "name": "invoke", "arguments": { "operation": "renameNote", "args": { "id": "n1", "title": "Final" }, "receipt": receipt2 } }
        }),
    );
    assert_eq!(replayed["result"]["isError"], true);
    assert_eq!(
        replayed["result"]["structuredContent"]["denial"],
        "receipt_drifted"
    );
    assert_eq!(
        replayed["result"]["structuredContent"]["detail"]["commit_epoch"],
        1
    );
    assert_eq!(session.host().commits, 1);

    // 6. RowBudgetExceeded (2 rows > max 1) fails closed.
    let dry_two = rpc(
        &mut session,
        json!({
            "jsonrpc": "2.0", "id": 11, "method": "tools/call",
            "params": { "name": "dry_run", "arguments": { "operation": "renameTwo", "args": { "a": "n1", "b": "n2", "title": "Same" } } }
        }),
    );
    let r_two = dry_two["result"]["structuredContent"]["receipt"]
        .as_str()
        .unwrap()
        .to_string();
    let over = rpc(
        &mut session,
        json!({
            "jsonrpc": "2.0", "id": 12, "method": "tools/call",
            "params": { "name": "invoke", "arguments": { "operation": "renameTwo", "args": { "a": "n1", "b": "n2", "title": "Same" }, "receipt": r_two } }
        }),
    );
    assert_eq!(over["result"]["isError"], true);
    assert_eq!(
        over["result"]["structuredContent"]["denial"],
        "row_budget_exceeded"
    );
    assert_eq!(session.host().commits, 1);
}

#[test]
fn seeded_handoff_url_and_bounded_audit_ring() {
    let mut host = InMemoryHost::default();
    host.seed_note("note 1", "Before", "open");
    host.seed_note("..", "DotDot", "open");

    let policy = OwnedDelegationPolicy {
        ceiling: EffectCeiling::RequireReceiptForWrites,
        allowed_collections: Some(vec![0]),
        max_changed_rows: 2,
        max_changed_fields: 4,
    };
    let mut session = McpSession::new(test_manifest(), policy.clone(), "delegate-a", host);
    session.set_collection_name(0, "notes");
    session.set_field_name(0, 0, "title");
    session
        .register_operation(RegisteredOperation {
            name: "renameNote".into(),
            description: "Rename a note.".into(),
            form: rename_note_checked(),
            param_names: vec!["id".into(), "title".into()],
            refusal_codes: vec!["NOT_FOUND".into(), "LOCKED".into()],
            handoff_route: Some("/notes/:id".into()),
        })
        .unwrap();
    session
        .register_operation(RegisteredOperation {
            name: "checkNote".into(),
            description: "Check whether a note is open.".into(),
            form: check_note_checked(),
            param_names: vec!["id".into()],
            refusal_codes: vec!["NOT_FOUND".into(), "LOCKED".into()],
            handoff_route: Some("/notes/:id".into()),
        })
        .unwrap();
    init(&mut session);

    // dry_run returns human-readable collection_name, field_name, before/after diff, and encoded handoff_url.
    let dry = rpc(
        &mut session,
        json!({
            "jsonrpc": "2.0", "id": 2, "method": "tools/call",
            "params": { "name": "dry_run", "arguments": { "operation": "renameNote", "args": { "id": "note 1", "title": "After" } } }
        }),
    );
    let sc = &dry["result"]["structuredContent"];
    assert_eq!(sc["handoff_url"], "/notes/note%201");
    assert_eq!(sc["changes"][0]["collection_name"], "notes");
    assert_eq!(sc["changes"][0]["fields"][0]["field_name"], "title");
    assert_eq!(sc["changes"][0]["fields"][0]["before"], "Before");
    assert_eq!(sc["changes"][0]["fields"][0]["after"], "After");
    let receipt = sc["receipt"].as_str().unwrap().to_string();

    // Commit and verify store + handoff_url.
    let inv = rpc(
        &mut session,
        json!({
            "jsonrpc": "2.0", "id": 3, "method": "tools/call",
            "params": { "name": "invoke", "arguments": { "operation": "renameNote", "args": { "id": "note 1", "title": "After" }, "receipt": receipt } }
        }),
    );
    assert_eq!(inv["result"]["structuredContent"]["committed"], true);
    assert_eq!(
        inv["result"]["structuredContent"]["handoff_url"],
        "/notes/note%201"
    );
    assert_eq!(session.host().title("note 1"), "After");

    // Traversal segment ".." yields handoff_url: null instead of "/notes/..".
    let dot_dry = rpc(
        &mut session,
        json!({
            "jsonrpc": "2.0", "id": 4, "method": "tools/call",
            "params": { "name": "dry_run", "arguments": { "operation": "checkNote", "args": { "id": ".." } } }
        }),
    );
    assert!(dot_dry["result"]["structuredContent"]["handoff_url"].is_null());

    // ReadOnly invoke succeeds without a receipt and skips commit.
    let ro = rpc(
        &mut session,
        json!({
            "jsonrpc": "2.0", "id": 5, "method": "tools/call",
            "params": { "name": "invoke", "arguments": { "operation": "checkNote", "args": { "id": "note 1" } } }
        }),
    );
    assert_eq!(ro["result"]["isError"], false);
    assert_eq!(ro["result"]["structuredContent"]["effect"], "read_only");
    assert_eq!(ro["result"]["structuredContent"]["committed"], false);
    assert!(ro["result"]["structuredContent"].get("unchanged").is_none());
    assert_eq!(session.host().commits, 1);

    // Run > AUDIT_CAP invocations and confirm bounded ring + P12 isolation from a second session.
    let mut other = McpSession::new(
        test_manifest(),
        policy,
        "delegate-b",
        InMemoryHost::default(),
    );
    init(&mut other);
    for i in 0..(AUDIT_CAP + 15) {
        let _ = rpc(
            &mut session,
            json!({
                "jsonrpc": "2.0", "id": 100 + i, "method": "tools/call",
                "params": { "name": "invoke", "arguments": { "operation": "checkNote", "args": { "id": "note 1" } } }
            }),
        );
    }
    assert_eq!(session.audit_log().len(), AUDIT_CAP);
    assert_eq!(other.audit_log().len(), 0);
    let last = session.audit_log().back().unwrap();
    assert_eq!(last.delegate_id, "delegate-a");
    assert!(last.seq > AUDIT_CAP as u64);
}

#[test]
fn seeded_malformed_and_oversized_frames_fail_closed() {
    let policy = OwnedDelegationPolicy {
        ceiling: EffectCeiling::AllowBoundedWrites,
        allowed_collections: Some(vec![0]),
        max_changed_rows: 2,
        max_changed_fields: 4,
    };
    let mut session = McpSession::new(
        test_manifest(),
        policy,
        "agent-proto",
        InMemoryHost::default(),
    );
    session
        .register_operation(RegisteredOperation {
            name: "checkNote".into(),
            description: "Check note.".into(),
            form: check_note_checked(),
            param_names: vec!["id".into()],
            refusal_codes: vec!["NOT_FOUND".into(), "LOCKED".into()],
            handoff_route: None,
        })
        .unwrap();

    // 1. Pre-initialize tools/list is refused with -32002; notification returns None
    // and notifications/initialized before initialize MUST NOT initialize the session.
    let pre = rpc(
        &mut session,
        json!({"jsonrpc":"2.0","id":"pre-1","method":"tools/list","params":{}}),
    );
    assert_eq!(pre["id"], "pre-1");
    assert_eq!(pre["error"]["code"], -32002);
    assert!(session
        .handle_line(r#"{"jsonrpc":"2.0","method":"notifications/cancelled","params":{}}"#)
        .is_none());
    assert!(session
        .handle_line(r#"{"jsonrpc":"2.0","method":"notifications/initialized","params":{}}"#)
        .is_none());
    let still_uninit = rpc(
        &mut session,
        json!({"jsonrpc":"2.0","id":"pre-2","method":"tools/list","params":{}}),
    );
    assert_eq!(still_uninit["error"]["code"], -32002);

    // 2. serve_stdio handles an oversized (>64 KiB) frame cleanly, drains to newline, and serves the next frame.
    let mut stream = String::new();
    stream.push_str(&"x".repeat(MAX_FRAME_BYTES + 2048));
    stream.push('\n');
    stream.push_str("{not valid json\n");
    stream.push_str(r#"{"jsonrpc":"1.0","id":2,"method":"ping"}"#);
    stream.push('\n');
    stream.push_str(r#"{"jsonrpc":"2.0","id":3,"method":"initialize","params":{}}"#);
    stream.push('\n');
    stream.push_str(r#"{"jsonrpc":"2.0","id":4,"method":"unknown/method","params":{}}"#);
    stream.push('\n');
    stream.push_str(
        r#"{"jsonrpc":"2.0","id":5,"method":"resources/read","params":{"uri":"exact://nope"}}"#,
    );
    stream.push('\n');
    stream.push_str(
        r#"{"jsonrpc":"2.0","id":6,"method":"tools/call","params":{"name":"nope","arguments":{}}}"#,
    );
    stream.push('\n');
    stream.push_str(r#"{"jsonrpc":"2.0","id":7,"method":"tools/call","params":{"name":"invoke","arguments":{"operation":"checkNote","args":{"id":123,"extra":true},"receipt":"not-hex"}}}"#);
    stream.push('\n');

    let mut out = Vec::new();
    session
        .serve_stdio(Cursor::new(stream.as_bytes()), &mut out)
        .unwrap();
    let lines: Vec<Value> = String::from_utf8(out)
        .unwrap()
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    assert_eq!(lines.len(), 8);
    assert_eq!(lines[0]["error"]["code"], -32600); // oversized
    assert_eq!(lines[1]["error"]["code"], -32700); // malformed JSON
    assert_eq!(lines[2]["error"]["code"], -32600); // bad jsonrpc version
    assert_eq!(lines[3]["result"]["protocolVersion"], "2025-03-26"); // clean recovery!
    assert_eq!(lines[4]["error"]["code"], -32601); // unknown method
    assert_eq!(lines[5]["error"]["code"], -32002); // unknown resource URI
    assert_eq!(lines[6]["error"]["code"], -32602); // unknown tool
    assert_eq!(lines[7]["result"]["isError"], true); // bad receipt / args
    assert_eq!(session.host().commits, 0);
}
