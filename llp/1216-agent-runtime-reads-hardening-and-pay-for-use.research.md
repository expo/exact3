# LLP 1216: Post-1213 agent runtime reads, approval integrity, and pay-for-what-you-use boundaries

**Type:** Research
**Status:** Recorded, 2026-12-05
**Systems:** `store/operation/`, `contract/cli/`, `web/`, `cli/`, `agent/mcp/`
**Related:** LLP 0000, LLP 1111, LLP 1115, LLP 1172 (P1, P3, P9, P10, P11, P12, P13, P15, P17, P18), LLP 1172.006, LLP 1172.011, LLP 1172.016, LLP 1172.025, LLP 1177.010, LLP 1203.002, LLP 1206, LLP 1207, LLP 1208, LLP 1209, LLP 1213, LLP 1213.000, LLP 1213.001, LLP 1213.002; sub-RFCs LLP 1216.000, LLP 1216.001, LLP 1216.002

## Summary

[LLP 1213](1213-agent-native-apps-and-tool-projections.research.md) established the build-time and closed-operation foundation for agent-usable Exact 3 applications (`store/operation`, `contract/cli`, `web`, and opt-in `agent/mcp`) at 0 B cost to shipping app binaries (`P9`) and 0 B cost to `ibex3` (`LLP 1208`). This research note evaluates the full space of post-1213 follow-on work — agent read/query surfaces, approval security, platform bindings, batch/sandbox execution, and CLI wiring — strictly through Exact 3's pay-for-what-you-use (`P9`), zero-singleton (`P12`), and simplicity discipline.

Three concrete findings govern what to build now versus what to skip:

1. **Closing three live gaps unlocks end-to-end agent execution at 0 B shipping cost:**
   - **Missing read path:** `LLP 1213.002` exposes static schemas (`describe`) and mutations (`probe`, `dry_run`, `invoke`), leaving an agent unable to search records for entity identities or read the user's active `P10` route and selection on turn 1.
   - **Approval blindness and audit/replay eviction:** `OperationHost::approve` receives only row and field counts instead of verified `before -> after` diffs and decoded arguments; read traffic (`probe`/`dry_run`) shares the same 128-entry `audit_log` ring as commits (allowing 129 probes to evict write history); `DelegationPolicy` lacks cumulative per-session caps; and the 128-entry `consumed_receipts` ring cannot block A-B-A replay past 128 commits without binding `commit_epoch` into `CommitReceipt`.
   - **Runnable wiring and measurement:** `web::build_with_agent_manifest` is not yet reachable from `exact --static-web build`, and `agent/mcp` has no standalone opt-in CLI manifest dumper or deterministic multi-turn byte/latency test suite.
2. **`ibex3`, `store/operation-web`, and default shipping binaries must remain strictly untouched (`0 B` delta):**
   - `ibex3` (`LLP 1208`) owns TypeScript data execution; agent capability discovery, dry-run receipts, redaction, and MCP bridging sit strictly on the compiled Contract `Plan` and closed `exact-operation` IR — zero bytes and zero cycles enter `ibex3`.
   - `store/operation-web` holds a tight **5,703 Brotli byte** ceiling (`store/operation-web/tests/operation.test.mjs`) because dead-code elimination strips `sha256` and `agent.rs` from `exact_operation_web.wasm`. Adding agent or SHA-256 exports to `store/operation-web` would tax every web app that never uses WebMCP.
   - `exact-cli` (`cli/tables/operations.toml`) enforces strict `verbs` and `help_bytes` budgets. Wiring `--agent-manifest` into `exact --static-web build` uses the already-linked `exact-static-web` crate (0 new deps, 0 `operations.toml` bytes), while the opt-in manifest runner belongs in `agent/mcp` as its own binary so `exact-cli` stays lean (`P9`).
3. **Speculative complexity without a live consumer is skipped:**
   - Zero shipping apps declare Contract `tool` entries today. Generating iOS `AppIntents.swift`, Android `AppFunctionService`, WebMCP JS shims, batch-plan VMs, delta-overlay sandboxes, or Contract taint grammar before dogfooding live read+write agent sessions would add maintenance cost ahead of evidence.

---

## 1. Evaluation of candidate post-1213 capabilities

| Candidate | Value right now | Byte / perf impact on `ibex3` & shipping apps | Disposition |
|---|---|---|---|
| Nonce-bound `CommitReceipt` (`*_with_nonce`), deleting redundant `consumed_receipts`, verified `ApprovalRequest` diffs, isolated commit audit ring, cumulative `SessionBudget`, and actionable drift diagnostics | High — closes blind approvals, write-audit eviction, >128-commit A-B-A replay, and slow-drip mutations while simplifying replay state | **0 B** in `ibex3`, `hello`, default `web`, and `store/operation-web` (`Evaluation<u32>` stays **3,616 B**, 0 heap allocs) | **Adopt (`LLP 1216.000`)** |
| Constant 5th MCP tool `query` (cursor-safe, byte-bounded), canonical `exact://context` resource (`set_context`), and per-field redaction | High — unblocks turn 1 record discovery and active-screen context without tool explosion or secret leaks | **0 B** in `ibex3`, `hello`, default `web`, and `store/operation-web`; 0 new deps in `contract/cli` | **Adopt (`LLP 1216.001`)** |
| `exact --static-web build --agent-manifest` + standalone opt-in `exact-agent-mcp manifest` CLI binary + test-only deterministic byte/latency eval suite | High — turns libraries into runnable CLI workflows with measured byte and microsecond budgets without adding production apparatus | **0 B** in `ibex3`, `hello`, default static web builds, and `cli/tables/operations.toml`; 0 new deps in `exact-cli` | **Adopt (`LLP 1216.002`)** |
| WebMCP `navigator.modelContext` runtime shim (`store/operation-web` + ES module) | Medium later; zero shipping web apps declare `tool`s today | Would threaten `store/operation-web`'s 5,703 Brotli B ceiling unless split into a separate link unit | **Defer** until a shipping web app declares `tool`s |
| Generated iOS `AppIntents.swift` (`Links.swift`) & Android `ACTION_VIEW` / Java `AppFunctionService` | Medium later; zero shipping mobile apps declare `tool`s today | Would add `contract` dep to `android/tool` and build-tool surface with zero consumers | **Defer** until a shipping mobile app declares `tool`s |
| Unified Contract `operation` bytecode lowering into `Plan` | Medium later; awaits closed `operation` adoption in shipping apps | Compiler surface expansion without a live app consumer | **Defer** (`LLP 1203.002` + real app first) |
| Batch plans (`dry_run_batch`/`invoke_batch`), multi-step delta-overlay sandboxes, optimistic act-then-undo, Contract taint syntax | Speculative until live agent traces show approval fatigue or multi-step bottlenecks | Adds overlay VM / Contract grammar complexity before evidence | **Defer** until dogfooding traces justify |
| In-app HTTP/SSE MCP server, desktop daemon, A2A Agent Cards, OpenAPI, remote OAuth/Macaroons, heuristic prompt-injection filters, Gradle/Kotlin Android codegen | Low / negative — conflicts with `P9`, `P12`, static web, mobile suspension, and `rules/DEFERRED.md` | High permanent runtime/build cost | **Reject** |

---

## 2. Adopted sub-RFCs and byte/performance discipline

1. **[LLP 1216.000](1216.000-nonce-receipts-verified-approvals-and-session-budgets.rfc.md)** (`store/operation/`, `agent/mcp/`):
   - Adds optional 64-bit snapshot-nonce receipt binding (`dry_run_with_nonce`, `dry_run_authorized_with_nonce`, `verify_receipt_with_nonce`, `probe_affordances_with_nonce`, `authorize_and_evaluate_with_nonce`) in `#![no_std]` `exact-operation` while preserving exact 1213.000 digests when `nonce` is `None`, keeping `Evaluation<u32>` at 3,616 B with zero heap allocations.
   - Replaces the 128-entry `consumed_receipts` ring with O(1) `commit_epoch` nonce binding; upgrades `ApprovalRequest` with engine-verified `VerifiedDiff`s, decoded arguments, and `handoff_url`; isolates `commit_audit_log()` from read traffic; enforces cumulative `SessionBudget` across all post-init `tools/call` and `resources/read` requests; and returns actionable drift metadata (`actual_verdict`, `actual_refusal_code`, `commit_epoch`, `next_action`) without weakening fail-closed `clear_changes()`.
2. **[LLP 1216.001](1216.001-policy-scoped-agent-queries-context-and-redaction.rfc.md)** (`contract/cli/`, `agent/mcp/`):
   - Extends `contract::agent_manifest::mcp_progressive_tools()` from 4 to 5 constant tools by adding `query` (`describe`, `probe`, `dry_run`, `invoke`, `query`, with `describe.scope` extended to include `"queries"` and `project_mcp_progressive()` `resources` extended to include `"exact://context"`) with zero new crate dependencies.
   - Adds policy-gated `RegisteredQuery` execution (non-empty collection allowlist enforced before host reads, capped `max_rows` and `cursor`, per-row cursor-safe `max_bytes` pagination without row skipping), validated `McpSession::set_context(...)` feeding `exact://context` (segment-wise `:param` route matching against `manifest.routes`), and per-field redaction (`redact_field(collection, field)`) scrubbing sensitive values across `dry_run` and `query` outputs.
3. **[LLP 1216.002](1216.002-opt-in-web-manifest-cli-and-agent-eval-runner.rfc.md)** (`web/`, `cli/`, `agent/mcp/`):
   - Exports `web::build_recorded_with_agent_manifest` (keeping `web/src/lib.rs` well under the 1,500-line cap, 0 B change to default builds) and wires `--agent-manifest` into `exact --static-web build` (refusing `--fragment` + `--agent-manifest` fail-closed, 0 new deps, 0 `operations.toml` budget spent).
   - Adds a lean standalone opt-in binary `exact-agent-mcp manifest <APP_DIR>` inside `agent/mcp` and a test-only deterministic multi-turn workflow suite (`agent/mcp/tests/eval.rs`) tracking serialized turn bytes, `Evaluation<u32>` stack size, and microsecond latency telemetry so `exact-cli`, `ibex3`, and shipping apps pay **0 B** when unused.

---

## 3. Byte and performance tracking invariants

Every sub-RFC under LLP 1216 is gated against five quantitative bars:

- **`ibex3` delta:** **0 bytes**, **0 files touched**.
- **Shipping `hello` / default static web delta:** **0 bytes** (`web::build` output is byte-for-byte identical; zero web ratchets modified).
- **`store/operation` stack and heap bar:** `size_of::<Evaluation<u32>>() == 3616` bytes, **0 heap allocations** across `dry_run_with_nonce`, `verify_receipt_with_nonce`, `probe_affordances_with_nonce`, and `authorize_and_evaluate_with_nonce`.
- **`store/operation-web` WASM bar:** **0 bytes** added to `exact_operation_web.wasm` (remains within its 5,703 Brotli byte ceiling via dead-code elimination).
- **Deterministic MCP payload budgets (test-only harness):** `tools/list` for the 5-tool table `<= 3,072 B`, typical `query`/`dry_run`/`invoke` turn responses `<= 4,096 B`, with microsecond latency reported as telemetry without flaky wall-clock CI assertions.
