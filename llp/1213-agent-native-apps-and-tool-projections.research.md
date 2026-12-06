# LLP 1213: Agent-native apps, zero-byte capability manifests, and deterministic operation projections

**Type:** Research
**Status:** Recorded, 2026-12-05
**Systems:** `store/operation/`, `contract/cli/`, `web/`, `agent/mcp/`
**Related:** LLP 0000, LLP 1111, LLP 1114.008, LLP 1115, LLP 1133.023, LLP 1172 (P1, P3, P9, P10, P11, P12, P13, P15, P17, P18), LLP 1172.007, LLP 1172.011, LLP 1172.015, LLP 1172.016, LLP 1172.025, LLP 1177.010, LLP 1193, LLP 1203.002, LLP 1206, LLP 1207, LLP 1209; sub-RFCs LLP 1213.000, LLP 1213.001, LLP 1213.002

## Summary

Applications built with Exact 3 serve both people and AI agents acting on a person's behalf. This research note evaluates whether an Exact 3 application should ship an always-on Model Context Protocol (MCP) server or an HTTP API endpoint by default, audits the agent-facing seams already present in `origin/main`, and defines the architecture that lets Exact 3 apps expose structured, verifiable, zero-overhead agent surfaces across every host.

Shipping an always-on MCP server or HTTP API daemon by default is the wrong primitive for four concrete reasons:

1. **Platform deployment reality:** Static web publications (`LLP 1172.011`) are plain files on a CDN with no server; iOS and Android suspend or terminate background listening sockets within seconds; default localhost HTTP ports on desktop invite port collisions, firewall prompts, and CSRF or DNS-rebinding exposure.
2. **Pay for what you use (`P9`) and zero singletons (`P12`):** Static web routes hold a 0 B script ceiling (`LLP 1172.011` E1), and native hello binaries hold tight byte ratchets (`LLP 1172.006`). Bundling an always-on network server or tool daemon into apps that declare no external agent surface breaks `P9` and risks process-wide mutable state (`P12`).
3. **Agent UX and tool-selection degradation:** Multi-app agents lose selection accuracy as cumulative tool schemas pass roughly 30–50 definitions. Agents also spend most turns reading state to locate entity identities (`Id<Shape>`), parsing prose errors, and waiting for UI mutations to settle. Auto-wrapping screen-local component `action`s (such as `NoteDetail.save` reading ephemeral `Draft.Editing` state in `apps/notes/app.contract`) leaks UI choreography into headless callers and forks semantics (`P11`).
4. **Indirect prompt injection and confused-deputy risk:** Exposing every mutating action on an ambient authenticated endpoint allows untrusted text inside application data (notes, messages, shared records) to trigger irreversible writes or exfiltrate private rows without human confirmation.

Exact 3 already owns the stronger primitive across [LLP 1172.016](1172.016-beyond-the-window-at-full-speed.rfc.md) E1/E2 and [LLP 1203.002](1203.002-a-rule-of-the-apps-own-is-a-declared-operation.rfc.md): **every navigable state is a canonical URL (`P10`), and every external actuation is a declared tool or closed `operation` compiled from one table (`P15`) and projected onto each host's native assistant surface (`LLP 1115`).**

---

## 1. Audit of existing agent-facing seams in `exact3`

Auditing the `origin/main` source tree separates what Exact 3 already implements from the concrete gaps that limit agent interoperability:

| Seam | Current state in `exact3` | Gap audited |
|---|---|---|
| Contract `tool` declarations | `contract/syntax/src/parser/tool.rs` and `contract/lower/src/tools.rs` parse and lower `tool NAME reads\|writes\|destroys [additive] [idempotent] [closed] "DESC" = ACTION [returns ...] [fails when ...] [available when ...]` into `plan/tables/format.json` (`Plan::tools`), statically refusing UI-only or unsafe commands (`tool-command`, `tool-reads-command`). | No fresh Exact 3 build-time manifest exports `Plan::tools`, `Plan::routes`, `Plan::query_params`, and `Plan::types` as one canonical machine-readable document (`P15`, `P18`). |
| Tool faces, doors, and digests | `contract/cli/src/faces.rs` and `contract/cli/src/reach.rs` compute canonical SHA-256 `face_digest` values, enforce door membership (`apple`, `android`, `web`), preserve parameter `entity` kinds, and refuse `destroys` tools on doors without confirmation (`intents-destroys-door`). | Only the copied `host/web-js/calls.js` binds WebMCP (`document.modelContext`). Fresh `web/` (`exact-static-web`) emits no opt-in `.well-known/exact-agent.json` sidecar and no deterministic WebMCP, Apple App Intents, Android AppFunctions, or progressive-MCP projections. |
| Closed `operation` interpreter (`LLP 1203.002`) | `store/operation/` (`exact-operation`) is a `#![no_std]`, `#![forbid(unsafe_code)]`, zero-dependency bounded interpreter (`evaluate`) recording ordered `reads()` and net `changes()` over immutable `Reads` snapshots (`Evaluation<u32>` = 3,616 B), with a Wasm twin (`store/operation-web/`). | `exact-operation` lacks (a) static `EffectClass` and collection footprint extraction from `Form`, (b) side-effect-free `dry_run` with streaming SHA-256 `CommitReceipt` and fail-closed TOCTOU `verify_receipt`, (c) policy-filtered `probe_affordances`, and (d) least-privilege `DelegationPolicy` gating. |
| Local MCP bridge (`LLP 1111`) | `llp/1111` is a stub; no session-scoped, progressive-discovery stdio MCP bridge exists over `AgentManifest` and `exact-operation`. | Multi-app agents lack a constant-tool-count (`describe`, `probe`, `dry_run`, `invoke`) stdio MCP transport enforcing `DelegationPolicy`, TOCTOU receipts, optional host approval gates, canonical handoff URLs, and host-only delegation audit logs. |

---

## 2. Dispositions

The findings divide into three dispositions under `rules/RULES.md`, `rules/DEFERRED.md` (with an owner waiver for the opt-in `agent/mcp` bridge crate), and [LLP 1206](1206-exact3-values.principle.md):

### 2.1 Adopted now (three interlocking sub-RFCs, 0 B default cost)

1. **[LLP 1213.000](1213.000-operation-dry-run-receipts-and-affordances.rfc.md) — Deterministic operation dry-run, hash-bound commit receipts, affordance probing, and delegation envelopes (`store/operation/`):**
   - Extends `#![no_std]`, zero-dependency `exact-operation` without growing `Evaluation<Row>` stack size (keeping 3,616 B on x86-64 and Wasm): adds `Form::bytes`, `Form::footprint` (`EffectClass::ReadOnly` vs. `Mutating`), `Change::diffs(reads)`, streaming SHA-256 `dry_run` + fail-closed `verify_receipt`, policy-filtered `probe_affordances`, and `DelegationPolicy` / `authorize_and_evaluate`.
2. **[LLP 1213.001](1213.001-build-time-agent-manifest-and-projections.rfc.md) — Zero-byte build-time agent capability manifests and cross-platform projections (`contract/cli/`, `web/`):**
   - Derives one canonical `AgentManifest` at build time from `exact_plan::Plan` (`app_id`, `routes` with RFC 6570 `url_template` and `format.json` policies, `query_params`, `shapes`, and `tools` with recomputed `face_digest` and `exact_runner::tools::sends`-verified annotations), projects it deterministically onto progressive MCP, WebMCP, Apple App Intents, and Android AppFunctions, and adds opt-in `.well-known/exact-agent.json` public-scoped static web emission via `web::build_with_agent_manifest` (0 B added to default builds and zero existing ratchets touched).
3. **[LLP 1213.002](1213.002-progressive-stdio-mcp-operation-bridge.rfc.md) — Session-scoped progressive-discovery stdio MCP bridge over declared operations (`agent/mcp/`):**
   - Adds an opt-in, `#![forbid(unsafe_code)]`, zero-singleton (`P12`) stdio JSON-RPC 2.0 / MCP (`2025-03-26`) crate linked by zero shipping app binaries (`0 B` under `P9`), serving `tools/list` from `1213.001`'s single-source constant progressive tool table (`describe`, `probe`, `dry_run`, `invoke`, extended with `query` by `LLP 1216.001`), enforcing `DelegationPolicy`, epoch-bound receipt verification, mandatory host `ApprovalGate`, bounded frame reads, traversal-safe `P10` handoff URLs, and a host-only delegation audit ring.

### 2.2 Bookmarked for post-beta / 1.0 GA (no code built ahead of authorization)

- **Native OS assistant codegen (`LLP 1172.016` step 7):** Generating Swift `AppIntent` structs for iOS/macOS and Kotlin `AppFunctions` bindings for Android from `LLP 1213.001`'s descriptors once manifest-declared extension packaging (`LLP 1172.016` E10) lands.
- **SSR content negotiation and Streamable HTTP MCP:** Serving `Accept: text/markdown` or `application/json` route snapshots and opt-in Streamable HTTP MCP on SSR/edge web hosts using `LLP 1172.011` E3's single data snapshot and `LLP 1213.001`'s manifest.
- **DOM/AX async-settle and refusal projection (`LLP 1172.015`, `LLP 1114.008`):** Projecting `pending(...)` to `aria-busy`, `failure(...).code` to structured error attributes, and Contract actions to `aria-actions`, `UIAccessibilityCustomAction`, and `AccessibilityNodeInfo` actions once unified control writers settle.
- **Durable delegation ledger and `shape` taint labels:** Persisting `LLP 1213.002`'s delegation audit log across launches in Exact's byte store (`LLP 1172.026`) and carrying external-origin taint metadata on `shape` fields to require step-up confirmation when writes depend on untrusted content.

### 2.3 Rejected patterns

| Pattern | Reason rejected in Exact 3 |
|---|---|
| Always-on MCP or HTTP daemon inside every app binary | Violates `P9` (0 B unused cost), unsupported by static web, iOS, and Android background lifecycles, and creates ambient localhost attack surface (`P12`, `P13`). |
| Auto-exposing UI component `action`s as external APIs | Component actions depend on ephemeral screen state (`Draft.Editing`, focus, mounted views); headless invocation forks semantics (`P11`) and bypasses business guards (`LLP 1203.002` §1). |
| Flat per-action static MCP tool catalogs by default | Exporting dozens of tools per app degrades multi-app tool selection and bloats prompt context; progressive discovery (`describe`, `probe`, `dry_run`, `invoke`) stays O(1) in tool definitions. |
| Untyped prose error strings for agent retries | Forces callers to guess whether to retry or abort; Exact 3 uses closed refusal codes (`LLP 1203.002`), typed certainty envelopes (`LLP 1213.001`), and exhaustive `DelegationDenial` variants (`P13`). |
