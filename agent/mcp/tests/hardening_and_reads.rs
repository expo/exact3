//! LLP 1216.000 & LLP 1216.001 W1 falsification tests: verified approval diffs, isolated commit
//! audit ring, cumulative session budgets, unbounded epoch-nonce replay resistance, actionable
//! drift diagnostics, policy-scoped cursor-safe queries, validated `exact://context`, and
//! field-level redaction.

use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::convert::Infallible;

use contract::agent_manifest::{agent_manifest, AgentManifest};
use exact_agent_mcp::{
    ApprovalRequest, CommittedChange, ContextError, ContextSnapshot, McpSession, OperationHost,
    OwnedDelegationPolicy, OwnedValue, QueryPage, QueryRequest, QueryRow, RegisterError,
    RegisteredOperation, RegisteredQuery, SessionBudget, VerifiedDiff, AUDIT_CAP, COMMIT_AUDIT_CAP,
    MAX_QUERY_ROWS,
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

/// Update secret field 3 on collection 0 (requires field 1 == "open").
fn rotate_secret_checked() -> Checked {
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
                fields: Fields::new(&[3]),
            },
        ],
    )
}

#[derive(Clone, Debug)]
struct CapturedApproval {
    operation: String,
    arguments: Vec<(String, OwnedValue)>,
    diffs: Vec<VerifiedDiff>,
    handoff_url: Option<String>,
}

#[derive(Default)]
struct RichHost {
    rows: BTreeMap<(u16, String), BTreeMap<u32, OwnedValue>>,
    post_approve_rows: Option<BTreeMap<(u16, String), BTreeMap<u32, OwnedValue>>>,
    approve_switched: Cell<bool>,
    commits: usize,
    query_calls: Cell<usize>,
    approvals: RefCell<Vec<CapturedApproval>>,
    reject_if_title: Option<String>,
    buggy_query_collection: Option<u16>,
    buggy_query_overflow: bool,
    omit_row_cursors: bool,
}

impl RichHost {
    fn seed_note(&mut self, id: &str, title: &str, status: &str, secret: Option<&str>) {
        let mut fields = BTreeMap::from([
            (0, OwnedValue::Text(title.to_string())),
            (1, OwnedValue::Text(status.to_string())),
        ]);
        if let Some(s) = secret {
            fields.insert(3, OwnedValue::Text(s.to_string()));
        }
        self.rows.insert((0, id.to_string()), fields);
    }

    fn set_field(&mut self, id: &str, field: u32, val: OwnedValue) {
        self.rows
            .get_mut(&(0, id.to_string()))
            .expect("row")
            .insert(field, val);
    }

    fn arm_mid_approval_mutation(&mut self, id: &str, field: u32, val: OwnedValue) {
        let mut mutated = self.rows.clone();
        mutated
            .get_mut(&(0, id.to_string()))
            .expect("row")
            .insert(field, val);
        self.post_approve_rows = Some(mutated);
        self.approve_switched.set(false);
    }

    fn active_rows(&self) -> &BTreeMap<(u16, String), BTreeMap<u32, OwnedValue>> {
        if self.approve_switched.get() {
            self.post_approve_rows.as_ref().unwrap_or(&self.rows)
        } else {
            &self.rows
        }
    }

    fn title(&self, id: &str) -> String {
        match self
            .active_rows()
            .get(&(0, id.to_string()))
            .and_then(|m| m.get(&0))
        {
            Some(OwnedValue::Text(s)) => s.clone(),
            _ => String::new(),
        }
    }
}

struct RichSnapshot<'a>(&'a BTreeMap<(u16, String), BTreeMap<u32, OwnedValue>>);

impl<'a> Reads<'a> for RichSnapshot<'a> {
    type Row = usize;
    type Error = Infallible;

    fn key(
        &self,
        collection: u16,
        key: &[OpValue<'a>],
    ) -> Result<Held<Option<Self::Row>>, Self::Error> {
        let [OpValue::Text(id)] = key else {
            return Ok(Held::Yes(None));
        };
        let pos = self.0.keys().position(|(c, k)| *c == collection && k == id);
        Ok(Held::Yes(pos))
    }

    fn field(&self, row: Self::Row, field: u32) -> Option<OpValue<'a>> {
        let map = self.0.values().nth(row)?;
        map.get(&field).map(|v| match v {
            OwnedValue::Text(s) => OpValue::Text(s.as_str()),
            OwnedValue::Int(n) => OpValue::Int(*n),
            OwnedValue::Bool(b) => OpValue::Bool(*b),
        })
    }
}

impl OperationHost for RichHost {
    type Row = usize;
    type ReadError = Infallible;
    type Snapshot<'a> = RichSnapshot<'a>;

    fn snapshot(&self) -> Self::Snapshot<'_> {
        RichSnapshot(self.active_rows())
    }

    fn approve(&self, request: &ApprovalRequest<'_>) -> Result<(), String> {
        self.approvals.borrow_mut().push(CapturedApproval {
            operation: request.operation.to_string(),
            arguments: request.arguments.to_vec(),
            diffs: request.diffs.to_vec(),
            handoff_url: request.handoff_url.map(str::to_string),
        });
        if self.post_approve_rows.is_some() {
            self.approve_switched.set(true);
        }
        if let Some(ref forbidden) = self.reject_if_title {
            for diff in request.diffs {
                for f in &diff.fields {
                    if f.after == OwnedValue::Text(forbidden.clone()) {
                        return Err("human rejected suspicious title diff".into());
                    }
                }
            }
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

    fn query(&self, request: &QueryRequest<'_>) -> Result<QueryPage, String> {
        self.query_calls.set(self.query_calls.get() + 1);
        if self.buggy_query_overflow {
            let rows = (0..=MAX_QUERY_ROWS)
                .map(|i| QueryRow {
                    collection: 0,
                    key: vec![OwnedValue::Text(format!("n{i}"))],
                    fields: vec![(0, OwnedValue::Text("x".into()))],
                    cursor: Some(format!("c{i}")),
                })
                .collect();
            return Ok(QueryPage {
                rows,
                next_cursor: None,
            });
        }
        if let Some(bad_col) = self.buggy_query_collection {
            return Ok(QueryPage {
                rows: vec![QueryRow {
                    collection: bad_col,
                    key: vec![OwnedValue::Text("leak".into())],
                    fields: vec![(0, OwnedValue::Text("secret".into()))],
                    cursor: Some("c0".into()),
                }],
                next_cursor: None,
            });
        }
        let status_filter = request
            .arguments
            .iter()
            .find(|(k, _)| k == "status")
            .and_then(|(_, v)| match v {
                OwnedValue::Text(s) => Some(s.as_str()),
                _ => None,
            });
        let matching: Vec<QueryRow> = self
            .active_rows()
            .iter()
            .filter(|((c, id), fields)| {
                if *c != 0 {
                    return false;
                }
                if let Some(after_id) = request.cursor {
                    if id.as_str() <= after_id {
                        return false;
                    }
                }
                match status_filter {
                    Some(st) => fields.get(&1) == Some(&OwnedValue::Text(st.to_string())),
                    None => true,
                }
            })
            .take(request.max_rows)
            .map(|((c, id), fields)| QueryRow {
                collection: *c,
                key: vec![OwnedValue::Text(id.clone())],
                fields: fields.iter().map(|(&f, v)| (f, v.clone())).collect(),
                cursor: if self.omit_row_cursors {
                    None
                } else {
                    Some(id.clone())
                },
            })
            .collect();
        Ok(QueryPage {
            rows: matching,
            next_cursor: None,
        })
    }
}

fn rpc(session: &mut McpSession<RichHost>, req: Value) -> Value {
    let raw = session
        .handle_line(&req.to_string())
        .expect("expected JSON-RPC response");
    serde_json::from_str(&raw).expect("valid JSON response")
}

fn init(session: &mut McpSession<RichHost>) {
    let resp = rpc(
        session,
        json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "initialize",
            "params": { "protocolVersion": "2025-03-26", "clientInfo": { "name": "test" } }
        }),
    );
    assert_eq!(resp["result"]["protocolVersion"], "2025-03-26");
}

fn base_session(host: RichHost) -> McpSession<RichHost> {
    let policy = OwnedDelegationPolicy {
        ceiling: EffectCeiling::RequireReceiptForWrites,
        allowed_collections: Some(vec![0]),
        max_changed_rows: 4,
        max_changed_fields: 8,
    };
    let mut session = McpSession::new(test_manifest(), policy, "agent-1", host);
    session.set_collection_name(0, "notes");
    session.set_field_name(0, 0, "title");
    session.set_field_name(0, 1, "status");
    session.set_field_name(0, 3, "api_secret");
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
            name: "rotateSecret".into(),
            description: "Rotate a note's secret token.".into(),
            form: rotate_secret_checked(),
            param_names: vec!["id".into(), "secret".into()],
            refusal_codes: vec!["NOT_FOUND".into(), "LOCKED".into()],
            handoff_route: Some("/notes/:id".into()),
        })
        .unwrap();
    session
}

#[test]
fn seeded_approval_request_carries_verified_diffs() {
    let mut host = RichHost {
        reject_if_title: Some("$10,000".into()),
        ..Default::default()
    };
    host.seed_note("n1", "$10", "open", None);
    let mut session = base_session(host);
    init(&mut session);

    // 1. Suspicious edit is rejected by host approve() inspecting VerifiedDiff.after.
    let dry_bad = rpc(
        &mut session,
        json!({
            "jsonrpc": "2.0", "id": 2, "method": "tools/call",
            "params": { "name": "dry_run", "arguments": { "operation": "renameNote", "args": { "id": "n1", "title": "$10,000" } } }
        }),
    );
    let bad_receipt = dry_bad["result"]["structuredContent"]["receipt"]
        .as_str()
        .unwrap()
        .to_string();
    let denied = rpc(
        &mut session,
        json!({
            "jsonrpc": "2.0", "id": 3, "method": "tools/call",
            "params": { "name": "invoke", "arguments": { "operation": "renameNote", "args": { "id": "n1", "title": "$10,000" }, "receipt": bad_receipt } }
        }),
    );
    assert_eq!(denied["result"]["isError"], true);
    assert_eq!(
        denied["result"]["structuredContent"]["denial"],
        "approval_denied"
    );
    assert_eq!(session.host().commits, 0);

    // Verify exact engine-verified diff, arguments, and handoff_url passed to approve().
    let captured = session.host().approvals.borrow();
    assert_eq!(captured.len(), 1);
    assert_eq!(captured[0].operation, "renameNote");
    assert_eq!(captured[0].handoff_url.as_deref(), Some("/notes/n1"));
    assert_eq!(
        captured[0].arguments,
        vec![
            ("id".into(), OwnedValue::Text("n1".into())),
            ("title".into(), OwnedValue::Text("$10,000".into())),
        ]
    );
    assert_eq!(captured[0].diffs.len(), 1);
    assert_eq!(
        captured[0].diffs[0].collection_name.as_deref(),
        Some("notes")
    );
    assert_eq!(
        captured[0].diffs[0].fields[0].field_name.as_deref(),
        Some("title")
    );
    assert_eq!(
        captured[0].diffs[0].fields[0].before,
        Some(OwnedValue::Text("$10".into()))
    );
    assert_eq!(
        captured[0].diffs[0].fields[0].after,
        OwnedValue::Text("$10,000".into())
    );
    assert!(!captured[0].diffs[0].fields[0].redacted);
}

#[test]
fn seeded_commit_audit_isolation_session_budgets_and_unbounded_replay() {
    let mut host = RichHost::default();
    host.seed_note("n1", "Initial", "open", None);
    let mut session = base_session(host);
    // Raise budget temporarily to exercise >128 commits + 150 read calls.
    session.set_session_budget(SessionBudget {
        max_calls: 600,
        max_commits: 140,
        max_total_changed_rows: 200,
        max_total_changed_fields: 200,
    });
    init(&mut session);

    // 1. Capture receipt0 at epoch 0 ("Initial" -> "ToggleA"), commit it.
    let dry0 = rpc(
        &mut session,
        json!({
            "jsonrpc": "2.0", "id": 2, "method": "tools/call",
            "params": { "name": "dry_run", "arguments": { "operation": "renameNote", "args": { "id": "n1", "title": "ToggleA" } } }
        }),
    );
    let receipt0 = dry0["result"]["structuredContent"]["receipt"]
        .as_str()
        .unwrap()
        .to_string();
    let inv0 = rpc(
        &mut session,
        json!({
            "jsonrpc": "2.0", "id": 3, "method": "tools/call",
            "params": { "name": "invoke", "arguments": { "operation": "renameNote", "args": { "id": "n1", "title": "ToggleA" }, "receipt": receipt0.clone() } }
        }),
    );
    assert_eq!(inv0["result"]["structuredContent"]["committed"], true);
    assert_eq!(session.commit_audit_log().len(), 1);

    // 2. Flood 150 probe calls (> AUDIT_CAP = 128); verify commit_audit_log still holds commit #1!
    for i in 0..(AUDIT_CAP + 22) {
        let _ = rpc(
            &mut session,
            json!({
                "jsonrpc": "2.0", "id": 100 + i, "method": "tools/call",
                "params": { "name": "probe", "arguments": { "candidates": [{ "operation": "renameNote", "args": { "id": "n1", "title": "Other" } }] } }
            }),
        );
    }
    assert_eq!(session.commit_audit_log().len(), 1);
    assert_eq!(
        session
            .commit_audit_log()
            .front()
            .unwrap()
            .receipt
            .as_deref(),
        Some(receipt0.as_str())
    );

    // 3. Perform 130 more commits (> 128 old ring cap), then restore "Initial" (A-B-A) and prove
    // receipt0 from epoch 0 is STILL rejected in O(1) via commit_epoch nonce!
    for i in 0..130 {
        let next_title = format!("V{i}");
        let d = rpc(
            &mut session,
            json!({
                "jsonrpc": "2.0", "id": 1000 + i * 2, "method": "tools/call",
                "params": { "name": "dry_run", "arguments": { "operation": "renameNote", "args": { "id": "n1", "title": next_title } } }
            }),
        );
        let r = d["result"]["structuredContent"]["receipt"]
            .as_str()
            .unwrap()
            .to_string();
        let inv = rpc(
            &mut session,
            json!({
                "jsonrpc": "2.0", "id": 1001 + i * 2, "method": "tools/call",
                "params": { "name": "invoke", "arguments": { "operation": "renameNote", "args": { "id": "n1", "title": next_title }, "receipt": r } }
            }),
        );
        assert_eq!(inv["result"]["structuredContent"]["committed"], true);
    }
    assert_eq!(session.commit_epoch(), 131);
    assert_eq!(session.commit_audit_log().len(), COMMIT_AUDIT_CAP);

    session.host_mut().seed_note("n1", "Initial", "open", None);
    let replay = rpc(
        &mut session,
        json!({
            "jsonrpc": "2.0", "id": 5000, "method": "tools/call",
            "params": { "name": "invoke", "arguments": { "operation": "renameNote", "args": { "id": "n1", "title": "ToggleA" }, "receipt": receipt0 } }
        }),
    );
    assert_eq!(replay["result"]["isError"], true);
    assert_eq!(
        replay["result"]["structuredContent"]["denial"],
        "receipt_drifted"
    );
    assert_eq!(
        replay["result"]["structuredContent"]["detail"]["commit_epoch"],
        131
    );
    assert_eq!(session.host().commits, 131);

    // 4. Test cumulative SessionBudget limits: max_commits, max_total_changed_rows, and max_calls
    // (covering tools/call, malformed tools/call, and resources/read).
    let mut host2 = RichHost::default();
    host2.seed_note("n1", "A", "open", None);
    let mut bounded = base_session(host2);
    bounded.set_session_budget(SessionBudget {
        max_calls: 5,
        max_commits: 1,
        max_total_changed_rows: 1,
        max_total_changed_fields: 1,
    });
    init(&mut bounded);

    // Call 1: dry_run
    let d1 = rpc(
        &mut bounded,
        json!({
            "jsonrpc": "2.0", "id": 10, "method": "tools/call",
            "params": { "name": "dry_run", "arguments": { "operation": "renameNote", "args": { "id": "n1", "title": "B" } } }
        }),
    );
    let r1 = d1["result"]["structuredContent"]["receipt"]
        .as_str()
        .unwrap()
        .to_string();
    // Call 2: invoke -> commits (1/1)
    let c1 = rpc(
        &mut bounded,
        json!({
            "jsonrpc": "2.0", "id": 11, "method": "tools/call",
            "params": { "name": "invoke", "arguments": { "operation": "renameNote", "args": { "id": "n1", "title": "B" }, "receipt": r1 } }
        }),
    );
    assert_eq!(c1["result"]["structuredContent"]["committed"], true);

    // Call 3: dry_run for 2nd write
    let d2 = rpc(
        &mut bounded,
        json!({
            "jsonrpc": "2.0", "id": 12, "method": "tools/call",
            "params": { "name": "dry_run", "arguments": { "operation": "renameNote", "args": { "id": "n1", "title": "C" } } }
        }),
    );
    let r2 = d2["result"]["structuredContent"]["receipt"]
        .as_str()
        .unwrap()
        .to_string();
    // Call 4: invoke hits max_commits (1/1) with structured non-recoverable detail!
    let c2 = rpc(
        &mut bounded,
        json!({
            "jsonrpc": "2.0", "id": 13, "method": "tools/call",
            "params": { "name": "invoke", "arguments": { "operation": "renameNote", "args": { "id": "n1", "title": "C" }, "receipt": r2 } }
        }),
    );
    assert_eq!(c2["result"]["isError"], true);
    assert_eq!(
        c2["result"]["structuredContent"]["denial"],
        "session_budget_exceeded"
    );
    assert_eq!(
        c2["result"]["structuredContent"]["detail"]["dimension"],
        "max_commits"
    );
    assert_eq!(
        c2["result"]["structuredContent"]["detail"]["recoverable"],
        false
    );
    assert_eq!(bounded.host().commits, 1);

    // Call 5: resources/read consumes the 5th call; Call 6: resources/read & tools/call both fail!
    let rr = rpc(
        &mut bounded,
        json!({"jsonrpc":"2.0","id":14,"method":"resources/read","params":{"uri":"exact://context"}}),
    );
    assert!(rr["result"]["contents"].is_array());

    let rr_over = rpc(
        &mut bounded,
        json!({"jsonrpc":"2.0","id":15,"method":"resources/read","params":{"uri":"exact://context"}}),
    );
    assert_eq!(rr_over["error"]["code"], -32002);
    assert!(rr_over["error"]["message"]
        .as_str()
        .unwrap()
        .contains("session_budget_exceeded"));

    let tc_over = rpc(
        &mut bounded,
        json!({
            "jsonrpc": "2.0", "id": 16, "method": "tools/call",
            "params": { "name": "describe", "arguments": { "scope": "overview" } }
        }),
    );
    assert_eq!(tc_over["result"]["isError"], true);
    assert_eq!(
        tc_over["result"]["structuredContent"]["denial"],
        "session_budget_exceeded"
    );
    assert_eq!(
        tc_over["result"]["structuredContent"]["detail"]["dimension"],
        "max_calls"
    );
}

#[test]
fn seeded_drift_reports_actionable_context_without_replacement_receipt() {
    let mut host = RichHost::default();
    host.seed_note("n1", "Draft", "open", None);
    let mut session = base_session(host);
    init(&mut session);

    // 1. Pre-approval drift that turns Changed into Refused(LOCKED).
    let dry = rpc(
        &mut session,
        json!({
            "jsonrpc": "2.0", "id": 2, "method": "tools/call",
            "params": { "name": "dry_run", "arguments": { "operation": "renameNote", "args": { "id": "n1", "title": "Updated" } } }
        }),
    );
    let receipt = dry["result"]["structuredContent"]["receipt"]
        .as_str()
        .unwrap()
        .to_string();

    session
        .host_mut()
        .set_field("n1", 1, OwnedValue::Text("locked".into()));
    let drifted = rpc(
        &mut session,
        json!({
            "jsonrpc": "2.0", "id": 3, "method": "tools/call",
            "params": { "name": "invoke", "arguments": { "operation": "renameNote", "args": { "id": "n1", "title": "Updated" }, "receipt": receipt } }
        }),
    );
    let sc = &drifted["result"]["structuredContent"];
    assert_eq!(drifted["result"]["isError"], true);
    assert_eq!(sc["committed"], false);
    assert_eq!(sc["denial"], "receipt_drifted");
    assert_eq!(sc["detail"]["actual_verdict"], "refused");
    assert_eq!(sc["detail"]["actual_refusal_code"], "LOCKED");
    assert_eq!(sc["detail"]["commit_epoch"], 0);
    assert_eq!(sc["detail"]["next_action"], "adjust_args");
    assert!(sc.get("receipt").is_none());
    assert!(sc["detail"].get("receipt").is_none());
    assert_eq!(session.host().commits, 0);

    // 2. Post-approval TOCTOU drift during approve() -> re_run_dry_run, zero commits.
    session
        .host_mut()
        .set_field("n1", 1, OwnedValue::Text("open".into()));
    let dry2 = rpc(
        &mut session,
        json!({
            "jsonrpc": "2.0", "id": 4, "method": "tools/call",
            "params": { "name": "dry_run", "arguments": { "operation": "renameNote", "args": { "id": "n1", "title": "Final" } } }
        }),
    );
    let receipt2 = dry2["result"]["structuredContent"]["receipt"]
        .as_str()
        .unwrap()
        .to_string();
    session
        .host_mut()
        .arm_mid_approval_mutation("n1", 0, OwnedValue::Text("RaceEdit".into()));

    let drifted2 = rpc(
        &mut session,
        json!({
            "jsonrpc": "2.0", "id": 5, "method": "tools/call",
            "params": { "name": "invoke", "arguments": { "operation": "renameNote", "args": { "id": "n1", "title": "Final" }, "receipt": receipt2 } }
        }),
    );
    let sc2 = &drifted2["result"]["structuredContent"];
    assert_eq!(drifted2["result"]["isError"], true);
    assert_eq!(sc2["denial"], "receipt_drifted");
    assert_eq!(sc2["detail"]["actual_verdict"], "changed");
    assert_eq!(sc2["detail"]["next_action"], "re_run_dry_run");
    assert!(sc2.get("receipt").is_none());
    assert_eq!(session.host().commits, 0);
    assert_eq!(session.host().title("n1"), "RaceEdit");
}

#[test]
fn seeded_query_enforces_policy_and_byte_bounds() {
    let mut host = RichHost::default();
    for i in 1..=6 {
        host.seed_note(
            &format!("n{i:02}"),
            &format!("Note number {i} with enough text to test pagination"),
            "open",
            None,
        );
    }
    let mut session = base_session(host);

    // Empty read_collections refused at registration.
    assert_eq!(
        session.register_query(RegisteredQuery {
            name: "empty".into(),
            description: "Bad".into(),
            read_collections: vec![],
            params: vec![],
        }),
        Err(RegisterError::EmptyReadCollections)
    );

    session
        .register_query(RegisteredQuery {
            name: "listNotes".into(),
            description: "List notes by status.".into(),
            read_collections: vec![0],
            params: vec![("status".into(), Type::Text)],
        })
        .unwrap();
    session
        .register_query(RegisteredQuery {
            name: "secretAudit".into(),
            description: "Read restricted collection 7.".into(),
            read_collections: vec![7],
            params: vec![],
        })
        .unwrap();
    init(&mut session);

    // 1. Disallowed collection fails statically with 0 host.query calls.
    let denied = rpc(
        &mut session,
        json!({
            "jsonrpc": "2.0", "id": 2, "method": "tools/call",
            "params": { "name": "query", "arguments": { "query": "secretAudit", "args": {} } }
        }),
    );
    assert_eq!(denied["result"]["isError"], true);
    assert_eq!(
        denied["result"]["structuredContent"]["denial"],
        "collection_not_allowed"
    );
    assert_eq!(session.host().query_calls.get(), 0);

    // 2. Paginate all 6 notes under tight max_bytes (480 B) using per-row cursors -> 0 skipped!
    let mut cursor: Option<String> = None;
    let mut seen_ids = Vec::new();
    let mut pages = 0;
    loop {
        pages += 1;
        let mut qargs = json!({
            "query": "listNotes",
            "args": { "status": "open" },
            "max_bytes": 480
        });
        if let Some(c) = &cursor {
            qargs["cursor"] = Value::String(c.clone());
        }
        let resp = rpc(
            &mut session,
            json!({ "jsonrpc": "2.0", "id": 10 + pages, "method": "tools/call", "params": { "name": "query", "arguments": qargs } }),
        );
        assert_eq!(resp["result"]["isError"], false);
        let text = resp["result"]["content"][0]["text"].as_str().unwrap();
        assert!(
            text.len() <= 480,
            "query page exceeded max_bytes: {}",
            text.len()
        );
        let sc = &resp["result"]["structuredContent"];
        for row in sc["rows"].as_array().unwrap() {
            assert_eq!(row["collection_name"], "notes");
            seen_ids.push(row["key"][0].as_str().unwrap().to_string());
        }
        if let Some(next) = sc["next_cursor"].as_str() {
            assert_eq!(sc["truncated"], true);
            cursor = Some(next.to_string());
        } else {
            assert_eq!(sc["truncated"], false);
            break;
        }
    }
    assert!(pages >= 2, "expected multi-page cursor traversal");
    assert_eq!(seen_ids, vec!["n01", "n02", "n03", "n04", "n05", "n06"]);

    // 3. Without per-row cursors, mid-page truncation suppresses next_cursor and reports omitted_in_page.
    session.host_mut().omit_row_cursors = true;
    let no_cursor = rpc(
        &mut session,
        json!({
            "jsonrpc": "2.0", "id": 40, "method": "tools/call",
            "params": { "name": "query", "arguments": { "query": "listNotes", "args": { "status": "open" }, "max_bytes": 480 } }
        }),
    );
    let nsc = &no_cursor["result"]["structuredContent"];
    assert_eq!(nsc["truncated"], true);
    assert!(nsc["omitted_in_page"].as_u64().unwrap() > 0);
    assert!(nsc["next_cursor"].is_null());
    assert_eq!(nsc["hint"], "retry_with_larger_max_bytes");

    // 4. Row 0 exceeding max_bytes returns item_too_large.
    let too_small = rpc(
        &mut session,
        json!({
            "jsonrpc": "2.0", "id": 41, "method": "tools/call",
            "params": { "name": "query", "arguments": { "query": "listNotes", "args": { "status": "open" }, "max_bytes": 256 } }
        }),
    );
    assert_eq!(too_small["result"]["isError"], true);
    assert_eq!(
        too_small["result"]["structuredContent"]["error"],
        "item_too_large"
    );

    // 5. Buggy host returning unauthorized collection or > MAX_QUERY_ROWS fails closed.
    session.host_mut().buggy_query_collection = Some(9);
    let bad_col = rpc(
        &mut session,
        json!({
            "jsonrpc": "2.0", "id": 42, "method": "tools/call",
            "params": { "name": "query", "arguments": { "query": "listNotes", "args": { "status": "open" } } }
        }),
    );
    assert_eq!(bad_col["result"]["isError"], true);
    assert_eq!(
        bad_col["result"]["structuredContent"]["error"],
        "host_policy_violation"
    );

    session.host_mut().buggy_query_collection = None;
    session.host_mut().buggy_query_overflow = true;
    let bad_count = rpc(
        &mut session,
        json!({
            "jsonrpc": "2.0", "id": 43, "method": "tools/call",
            "params": { "name": "query", "arguments": { "query": "listNotes", "args": { "status": "open" } } }
        }),
    );
    assert_eq!(bad_count["result"]["isError"], true);
    assert_eq!(
        bad_count["result"]["structuredContent"]["error"],
        "host_policy_violation"
    );
}

#[test]
fn seeded_context_resource_validates_p10_route() {
    let mut session = base_session(RichHost::default());
    init(&mut session);

    // 1. Default context is unavailable.
    let empty = rpc(
        &mut session,
        json!({"jsonrpc":"2.0","id":2,"method":"resources/read","params":{"uri":"exact://context"}}),
    );
    let parsed_empty: Value =
        serde_json::from_str(empty["result"]["contents"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(parsed_empty["available"], false);
    assert_eq!(parsed_empty["commit_epoch"], 0);

    // 2. Concrete route `/notes/42` matches `/notes/:id` in manifest.routes.
    session
        .set_context(Some(ContextSnapshot {
            active_route: "/notes/42".into(),
            query_params: BTreeMap::from([("tab".into(), "edit".into())]),
            selection: vec!["42".into()],
        }))
        .unwrap();
    let active = rpc(
        &mut session,
        json!({"jsonrpc":"2.0","id":3,"method":"resources/read","params":{"uri":"exact://context"}}),
    );
    let parsed: Value =
        serde_json::from_str(active["result"]["contents"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(parsed["available"], true);
    assert_eq!(parsed["active_route"], "/notes/42");
    assert_eq!(parsed["query_params"]["tab"], "edit");
    assert_eq!(parsed["selection"], json!(["42"]));
    assert_eq!(parsed["commit_epoch"], 0);

    // 3. Traversal, undeclared routes, control bytes, and oversized selection are rejected.
    assert!(matches!(
        session.set_context(Some(ContextSnapshot {
            active_route: "/notes/../secret".into(),
            query_params: BTreeMap::new(),
            selection: vec![],
        })),
        Err(ContextError::InvalidRoute(_))
    ));
    assert!(matches!(
        session.set_context(Some(ContextSnapshot {
            active_route: "/admin/panel".into(),
            query_params: BTreeMap::new(),
            selection: vec![],
        })),
        Err(ContextError::InvalidRoute(_))
    ));
    assert!(matches!(
        session.set_context(Some(ContextSnapshot {
            active_route: "/notes/42".into(),
            query_params: BTreeMap::from([("k".into(), "bad\nval".into())]),
            selection: vec![],
        })),
        Err(ContextError::InvalidEntry(_))
    ));
    assert!(matches!(
        session.set_context(Some(ContextSnapshot {
            active_route: "/notes/42".into(),
            query_params: BTreeMap::new(),
            selection: (0..100).map(|i| format!("id-{i}")).collect(),
        })),
        Err(ContextError::TooManySelectionItems { .. })
    ));
}

#[test]
fn seeded_redacted_fields_never_leak_to_agent() {
    let mut host = RichHost::default();
    host.seed_note("n1", "PublicTitle", "open", Some("SUPER_SECRET_TOKEN_999"));
    let mut session = base_session(host);
    session.redact_field(0, 3);
    session
        .register_query(RegisteredQuery {
            name: "listNotes".into(),
            description: "List notes.".into(),
            read_collections: vec![0],
            params: vec![],
        })
        .unwrap();
    init(&mut session);

    // 1. query scrubs field 3 to "[redacted]" with redacted: true.
    let q = rpc(
        &mut session,
        json!({
            "jsonrpc": "2.0", "id": 2, "method": "tools/call",
            "params": { "name": "query", "arguments": { "query": "listNotes", "args": {} } }
        }),
    );
    let q_str = q.to_string();
    assert!(!q_str.contains("SUPER_SECRET_TOKEN_999"));
    let fields = q["result"]["structuredContent"]["rows"][0]["fields"]
        .as_array()
        .unwrap();
    let secret_field = fields.iter().find(|f| f["field"] == 3).unwrap();
    assert_eq!(secret_field["value"], "[redacted]");
    assert_eq!(secret_field["redacted"], true);

    // 2. dry_run scrubs both before and after on field 3, while still minting exact receipt.
    let dry = rpc(
        &mut session,
        json!({
            "jsonrpc": "2.0", "id": 3, "method": "tools/call",
            "params": { "name": "dry_run", "arguments": { "operation": "rotateSecret", "args": { "id": "n1", "secret": "NEW_SECRET_777" } } }
        }),
    );
    let dry_str = dry.to_string();
    assert!(!dry_str.contains("SUPER_SECRET_TOKEN_999"));
    assert!(!dry_str.contains("NEW_SECRET_777"));
    let diff = &dry["result"]["structuredContent"]["changes"][0]["fields"][0];
    assert_eq!(diff["before"], "[redacted]");
    assert_eq!(diff["after"], "[redacted]");
    assert_eq!(diff["redacted"], true);
    let receipt = dry["result"]["structuredContent"]["receipt"]
        .as_str()
        .unwrap()
        .to_string();

    // 3. Mutating the redacted field externally STILL triggers TOCTOU receipt_drifted!
    session
        .host_mut()
        .set_field("n1", 3, OwnedValue::Text("ROTATED_EXTERNALLY".into()));
    let drifted = rpc(
        &mut session,
        json!({
            "jsonrpc": "2.0", "id": 4, "method": "tools/call",
            "params": { "name": "invoke", "arguments": { "operation": "rotateSecret", "args": { "id": "n1", "secret": "NEW_SECRET_777" }, "receipt": receipt } }
        }),
    );
    assert_eq!(drifted["result"]["isError"], true);
    assert_eq!(
        drifted["result"]["structuredContent"]["denial"],
        "receipt_drifted"
    );
    assert!(!drifted.to_string().contains("ROTATED_EXTERNALLY"));
    assert_eq!(session.host().commits, 0);

    // 4. Fresh dry_run + invoke passes redacted: true on ApprovalRequest and commits cleanly.
    let dry2 = rpc(
        &mut session,
        json!({
            "jsonrpc": "2.0", "id": 5, "method": "tools/call",
            "params": { "name": "dry_run", "arguments": { "operation": "rotateSecret", "args": { "id": "n1", "secret": "NEW_SECRET_777" } } }
        }),
    );
    let r2 = dry2["result"]["structuredContent"]["receipt"]
        .as_str()
        .unwrap()
        .to_string();
    let inv = rpc(
        &mut session,
        json!({
            "jsonrpc": "2.0", "id": 6, "method": "tools/call",
            "params": { "name": "invoke", "arguments": { "operation": "rotateSecret", "args": { "id": "n1", "secret": "NEW_SECRET_777" }, "receipt": r2 } }
        }),
    );
    assert_eq!(inv["result"]["structuredContent"]["committed"], true);
    let approvals = session.host().approvals.borrow();
    assert_eq!(approvals.len(), 1);
    assert!(approvals[0].diffs[0].fields[0].redacted);
}
