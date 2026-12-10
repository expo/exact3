//! LLP 1216.002 D2–D3 test-only multi-turn workflow evaluation, deterministic byte ceiling
//! checks, microsecond latency telemetry, and standalone `exact-agent-mcp` CLI binary tests.

use std::cell::Cell;
use std::collections::BTreeMap;
use std::convert::Infallible;
use std::path::Path;
use std::process::Command;
use std::time::Instant;

use contract::agent_manifest::agent_manifest;
use exact_agent_mcp::{
    ApprovalRequest, CommittedChange, ContextSnapshot, McpSession, OperationHost,
    OwnedDelegationPolicy, OwnedValue, QueryPage, QueryRequest, QueryRow, RegisteredOperation,
    RegisteredQuery,
};
use exact_operation::form::{Builder, Checked, Compare as Cmp, Fields, Instruction, Type};
use exact_operation::{EffectCeiling, Evaluation, Held, Reads, Value as OpValue};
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

fn rename_note_checked() -> Checked {
    use Instruction::*;
    let mut b = Builder::new(&[Type::Text, Type::Text], 2);
    for &inst in &[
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
    ] {
        b.push(inst).unwrap();
    }
    Checked::new(b.finish().unwrap()).unwrap()
}

#[derive(Default)]
struct EvalHost {
    rows: BTreeMap<(u16, String), BTreeMap<u32, OwnedValue>>,
    commits: usize,
    query_calls: Cell<usize>,
    last_approval_diff_count: Cell<usize>,
}

impl EvalHost {
    fn seed(&mut self, id: &str, title: &str, status: &str, secret: &str) {
        self.rows.insert(
            (0, id.to_string()),
            BTreeMap::from([
                (0, OwnedValue::Text(title.to_string())),
                (1, OwnedValue::Text(status.to_string())),
                (3, OwnedValue::Text(secret.to_string())),
            ]),
        );
    }
}

struct EvalSnapshot<'a>(&'a BTreeMap<(u16, String), BTreeMap<u32, OwnedValue>>);

impl<'a> Reads<'a> for EvalSnapshot<'a> {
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
        Ok(Held::Yes(
            self.0.keys().position(|(c, k)| *c == collection && k == id),
        ))
    }

    fn field(&self, row: Self::Row, field: u32) -> Option<OpValue<'a>> {
        self.0.values().nth(row)?.get(&field).map(|v| match v {
            OwnedValue::Text(s) => OpValue::Text(s.as_str()),
            OwnedValue::Int(n) => OpValue::Int(*n),
            OwnedValue::Bool(b) => OpValue::Bool(*b),
        })
    }
}

impl OperationHost for EvalHost {
    type Row = usize;
    type ReadError = Infallible;
    type Snapshot<'a> = EvalSnapshot<'a>;

    fn snapshot(&self) -> Self::Snapshot<'_> {
        EvalSnapshot(&self.rows)
    }

    fn approve(&self, request: &ApprovalRequest<'_>) -> Result<(), String> {
        self.last_approval_diff_count.set(request.diffs.len());
        assert!(!request.diffs.is_empty());
        assert_eq!(request.handoff_url, Some("/notes/n01"));
        Ok(())
    }

    fn commit(&mut self, _operation: &str, changes: &[CommittedChange]) -> Result<(), String> {
        self.commits += 1;
        for ch in changes {
            let [OwnedValue::Text(id)] = ch.key.as_slice() else {
                return Err("expected text key".into());
            };
            let row = self.rows.get_mut(&(ch.collection, id.clone())).unwrap();
            for (f, v) in &ch.fields {
                row.insert(*f, v.clone());
            }
        }
        Ok(())
    }

    fn query(&self, request: &QueryRequest<'_>) -> Result<QueryPage, String> {
        self.query_calls.set(self.query_calls.get() + 1);
        let rows: Vec<QueryRow> = self
            .rows
            .iter()
            .filter(|((c, id), _)| *c == 0 && request.cursor.is_none_or(|cur| id.as_str() > cur))
            .take(request.max_rows)
            .map(|((c, id), fields)| QueryRow {
                collection: *c,
                key: vec![OwnedValue::Text(id.clone())],
                fields: fields.iter().map(|(&f, v)| (f, v.clone())).collect(),
                cursor: Some(id.clone()),
            })
            .collect();
        Ok(QueryPage {
            rows,
            next_cursor: None,
        })
    }
}

fn call_and_measure(session: &mut McpSession<EvalHost>, req: Value) -> (Value, usize) {
    let raw = session.handle_line(&req.to_string()).expect("reply");
    let len = raw.len();
    (serde_json::from_str(&raw).unwrap(), len)
}

#[test]
fn seeded_eval_harness_verifies_workflow_and_byte_budgets() {
    let eval_struct_bytes = core::mem::size_of::<Evaluation<u32>>();
    assert_eq!(eval_struct_bytes, 3_616);

    let mut plan = contract::compile(NOTES_CONTRACT).unwrap();
    plan.app_id = "com.exact.notes".into();
    let manifest = agent_manifest(&plan).unwrap();

    let mut host = EvalHost::default();
    host.seed("n01", "Quarterly Review Draft", "open", "SECRET_KEY_A");
    host.seed("n02", "Architecture Notes", "open", "SECRET_KEY_B");
    host.seed("n03", "Release Checklist", "open", "SECRET_KEY_C");
    host.seed("n04", "Budget Tracker", "open", "SECRET_KEY_D");

    let policy = OwnedDelegationPolicy {
        ceiling: EffectCeiling::RequireReceiptForWrites,
        allowed_collections: Some(vec![0]),
        max_changed_rows: 2,
        max_changed_fields: 4,
    };
    let mut session = McpSession::new(manifest, policy, "eval-agent", host);
    session.set_collection_name(0, "notes");
    session.set_field_name(0, 0, "title");
    session.set_field_name(0, 1, "status");
    session.set_field_name(0, 3, "secret");
    session.redact_field(0, 3);
    session
        .register_operation(RegisteredOperation {
            name: "rename_note".into(),
            description: "Rename an open note.".into(),
            form: rename_note_checked(),
            param_names: vec!["id".into(), "title".into()],
            refusal_codes: vec!["NOT_FOUND".into(), "LOCKED".into()],
            handoff_route: Some("/notes/:id".into()),
        })
        .unwrap();
    session
        .register_query(RegisteredQuery {
            name: "list_notes".into(),
            description: "List notes.".into(),
            read_collections: vec![0],
            params: vec![],
        })
        .unwrap();
    session
        .register_query(RegisteredQuery {
            name: "restricted".into(),
            description: "Restricted collection.".into(),
            read_collections: vec![9],
            params: vec![],
        })
        .unwrap();
    session
        .set_context(Some(ContextSnapshot {
            active_route: "/notes/n01".into(),
            query_params: BTreeMap::new(),
            selection: vec!["n01".into()],
        }))
        .unwrap();

    let t0 = Instant::now();
    let mut max_turn_bytes = 0usize;
    let mut total_bytes = 0usize;
    let mut record = |len: usize| {
        max_turn_bytes = max_turn_bytes.max(len);
        total_bytes += len;
    };

    // 1. Cold start: initialize + tools/list
    let (_, l) = call_and_measure(
        &mut session,
        json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}),
    );
    record(l);
    let (tools_resp, tools_list_bytes) = call_and_measure(
        &mut session,
        json!({"jsonrpc":"2.0","id":2,"method":"tools/list","params":{}}),
    );
    assert_eq!(tools_resp["result"]["tools"].as_array().unwrap().len(), 5);
    assert!(
        tools_list_bytes <= 3_072,
        "tools/list exceeded 3072 B budget: {tools_list_bytes} B"
    );
    record(tools_list_bytes);

    // 2. Discovery: describe(overview) + describe(queries) + describe(operation)
    let (ov, l) = call_and_measure(
        &mut session,
        json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"describe","arguments":{"scope":"overview"}}}),
    );
    assert_eq!(ov["result"]["structuredContent"]["queries"], 2);
    record(l);

    let (qs, l) = call_and_measure(
        &mut session,
        json!({"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"describe","arguments":{"scope":"queries"}}}),
    );
    assert_eq!(qs["result"]["structuredContent"]["total"], 2);
    record(l);

    let (opd, l) = call_and_measure(
        &mut session,
        json!({"jsonrpc":"2.0","id":5,"method":"tools/call","params":{"name":"describe","arguments":{"scope":"operation","name":"rename_note"}}}),
    );
    assert_eq!(
        opd["result"]["structuredContent"]["operation"]["name"],
        "rename_note"
    );
    record(l);

    // 3. Context: exact://context
    let (ctx, l) = call_and_measure(
        &mut session,
        json!({"jsonrpc":"2.0","id":6,"method":"resources/read","params":{"uri":"exact://context"}}),
    );
    let ctx_val: Value =
        serde_json::from_str(ctx["result"]["contents"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(ctx_val["active_route"], "/notes/n01");
    assert_eq!(ctx_val["commit_epoch"], 0);
    record(l);

    // 4. Paginated query under tight max_bytes + redacted secrets + denied collection read
    let (q1, l) = call_and_measure(
        &mut session,
        json!({"jsonrpc":"2.0","id":7,"method":"tools/call","params":{"name":"query","arguments":{"query":"list_notes","args":{},"max_bytes":700}}}),
    );
    assert!(!q1.to_string().contains("SECRET_KEY_"));
    let cur1 = q1["result"]["structuredContent"]["next_cursor"]
        .as_str()
        .expect("cursor for page 2")
        .to_string();
    record(l);

    let (q2, l) = call_and_measure(
        &mut session,
        json!({"jsonrpc":"2.0","id":8,"method":"tools/call","params":{"name":"query","arguments":{"query":"list_notes","args":{},"cursor":cur1,"max_bytes":2048}}}),
    );
    assert!(!q2.to_string().contains("SECRET_KEY_"));
    assert_eq!(q2["result"]["structuredContent"]["truncated"], false);
    record(l);

    let before_denied_calls = session.host().query_calls.get();
    let (q_denied, l) = call_and_measure(
        &mut session,
        json!({"jsonrpc":"2.0","id":9,"method":"tools/call","params":{"name":"query","arguments":{"query":"restricted","args":{}}}}),
    );
    assert_eq!(
        q_denied["result"]["structuredContent"]["denial"],
        "collection_not_allowed"
    );
    assert_eq!(session.host().query_calls.get(), before_denied_calls);
    record(l);

    // 5. probe + dry_run
    let (pr, l) = call_and_measure(
        &mut session,
        json!({"jsonrpc":"2.0","id":10,"method":"tools/call","params":{"name":"probe","arguments":{"candidates":[{"operation":"rename_note","args":{"id":"n01","title":"Quarterly Review Final"}}]}}}),
    );
    assert_eq!(
        pr["result"]["structuredContent"]["results"][0]["status"],
        "ready"
    );
    record(l);

    let t_dry = Instant::now();
    let (dry1, l) = call_and_measure(
        &mut session,
        json!({"jsonrpc":"2.0","id":11,"method":"tools/call","params":{"name":"dry_run","arguments":{"operation":"rename_note","args":{"id":"n01","title":"Quarterly Review Final"}}}}),
    );
    let dry_micros = t_dry.elapsed().as_micros();
    let stale_receipt = dry1["result"]["structuredContent"]["receipt"]
        .as_str()
        .unwrap()
        .to_string();
    record(l);

    // 6. Synthetic TOCTOU fault injection -> receipt_drifted, zero commits
    session
        .host_mut()
        .rows
        .get_mut(&(0, "n01".into()))
        .unwrap()
        .insert(0, OwnedValue::Text("Human Edit".into()));
    let (drifted, l) = call_and_measure(
        &mut session,
        json!({"jsonrpc":"2.0","id":12,"method":"tools/call","params":{"name":"invoke","arguments":{"operation":"rename_note","args":{"id":"n01","title":"Quarterly Review Final"},"receipt":stale_receipt}}}),
    );
    assert_eq!(
        drifted["result"]["structuredContent"]["denial"],
        "receipt_drifted"
    );
    assert_eq!(
        drifted["result"]["structuredContent"]["detail"]["next_action"],
        "re_run_dry_run"
    );
    assert_eq!(session.host().commits, 0);
    record(l);

    // 7. Re-dry_run + invoke + verify post-commit exact://context commit_epoch == 1
    let (dry2, l) = call_and_measure(
        &mut session,
        json!({"jsonrpc":"2.0","id":13,"method":"tools/call","params":{"name":"dry_run","arguments":{"operation":"rename_note","args":{"id":"n01","title":"Quarterly Review Final"}}}}),
    );
    let fresh_receipt = dry2["result"]["structuredContent"]["receipt"]
        .as_str()
        .unwrap()
        .to_string();
    record(l);

    let (inv, l) = call_and_measure(
        &mut session,
        json!({"jsonrpc":"2.0","id":14,"method":"tools/call","params":{"name":"invoke","arguments":{"operation":"rename_note","args":{"id":"n01","title":"Quarterly Review Final"},"receipt":fresh_receipt}}}),
    );
    assert_eq!(inv["result"]["structuredContent"]["committed"], true);
    assert_eq!(session.host().commits, 1);
    assert_eq!(session.host().last_approval_diff_count.get(), 1);
    assert_eq!(session.commit_audit_log().len(), 1);
    record(l);

    let (ctx2, l) = call_and_measure(
        &mut session,
        json!({"jsonrpc":"2.0","id":15,"method":"resources/read","params":{"uri":"exact://context"}}),
    );
    let ctx2_val: Value =
        serde_json::from_str(ctx2["result"]["contents"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(ctx2_val["commit_epoch"], 1);
    record(l);

    let elapsed_micros = t0.elapsed().as_micros();
    eprintln!(
        "LLP 1216 eval telemetry: eval_struct={eval_struct_bytes} B, tools_list={tools_list_bytes} B, max_turn={max_turn_bytes} B, total={total_bytes} B, dry_run={dry_micros} us, workflow={elapsed_micros} us"
    );
    assert!(
        max_turn_bytes <= 4_096,
        "turn response exceeded 4096 B budget: {max_turn_bytes} B"
    );

    // 8. Exercise standalone `exact-agent-mcp` CLI binary on apps/notes and failure cases.
    let bin = env!("CARGO_BIN_EXE_exact-agent-mcp");
    let notes_dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../apps/notes");
    for proj in ["manifest", "public", "mcp", "webmcp", "apple", "android"] {
        let out = Command::new(bin)
            .args([
                "manifest",
                notes_dir.to_str().unwrap(),
                "--projection",
                proj,
            ])
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "exact-agent-mcp manifest --projection {proj} failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        let parsed: Value = serde_json::from_slice(&out.stdout).unwrap();
        if proj == "mcp" {
            assert_eq!(parsed["tools"].as_array().unwrap().len(), 5);
            assert_eq!(parsed["resources"].as_array().unwrap().len(), 3);
        }
    }

    for bad_args in [
        vec!["unknown"],
        vec!["manifest", "/nonexistent/exact3/app/dir"],
        vec![
            "manifest",
            notes_dir.to_str().unwrap(),
            "--projection",
            "bogus",
        ],
    ] {
        let bad = Command::new(bin).args(&bad_args).output().unwrap();
        assert_eq!(bad.status.code(), Some(2));
        assert!(!bad.stderr.is_empty());
    }
}
