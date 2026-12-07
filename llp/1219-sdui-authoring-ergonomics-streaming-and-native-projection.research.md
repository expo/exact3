# LLP 1219: Refining Exact 3 server-driven UI for agent authoring, streaming push, and full native tree projection

**Type:** Research
**Status:** Recorded, 2026-12-06
**Systems:** `sdui/wire/`, `sdui/host/`, `sdui/server/`, `sdui/apple/`, `sdui/android/`, `web/src/sdui/`, `apps/sdui-demo/`, `apps/notes/`
**Related:** LLP 0000, LLP 1020, LLP 1115, LLP 1172 (P1, P3, P9, P10, P11, P12, P13, P15, P17, P18), LLP 1172.011, LLP 1172.013, LLP 1172.014, LLP 1177.010, LLP 1190, LLP 1191, LLP 1192, LLP 1206, LLP 1207, LLP 1210, LLP 1210.000, LLP 1216, LLP 1217, LLP 1218

## Summary

[LLP 1210.000](1210.000-reactive-documents-and-streamed-widgets.rfc.md) shipped a verified vertical slice across `sdui/`, `web/src/sdui/`, `apple/`, `android/`, and `apps/sdui-demo/` (`03fb8cd28`, 12,771 lines, **0 B** delta on Web, iOS, and Android `hello`). The core security and performance split—disjoint `FirstParty` (`X3RS`) vs. `Sandboxed` (`X3WD`) wire profiles, a non-Turing-complete `WidgetCellGraph` + acyclic `FormulaExpr` DAG, binary `VectorRecord` charts, and a hardened Tier 2b WebView/iframe detent sheet—holds up cleanly on real Web, iOS Simulator, and Android Emulator runs.

Auditing the shipped implementation at `03fb8cd28` against competing server-driven UI paradigms (evaluated strictly by mechanism) and multi-turn AI agent authoring workflows (`LLP 1218`, `LLP 1216`) exposes **four concrete gaps** where existing server-UI paradigms still outperform our current slice:

1. **Imperative server authoring & manual index plumbing (`sdui/server/src/sdk.rs`):** `ScreenBuilder` (`sdk.rs:158-347`) requires hand-tracking `u16` parent indices (`column(u16::MAX)` → `row(root)`), leaves `style_rule = 0` and `style_ir = []` empty on every frame (`sdk.rs:281, 312`), forces callers to assemble `EnvelopeManifest` by hand instead of extracting it from a compiled `.contract` `Plan` (`P15`), and lacks a declarative template compiler that automatically splits static skeletons from named dynamic slots to emit tens-of-bytes `SlotDelta` diffs.
2. **Opaque diagnostics and missing agent self-repair loop in `X3WD` JSONL (`sdui/server/src/jsonl.rs`):** Nearly every malformed input—typos in `kind` or `fmt`, unknown `cell`/`table`/`series` references, missing keys, or bad JSON—collapses into a bare `WireError::InvalidTag` (`jsonl.rs:60-64, 94, 148, 364, 385, 406`) with zero line number, field path, spelling hint, or repair fix (`P13`). Incremental `"patch"` ops (`LLP 1210.000` D4.2) are not yet lowered, semantic Forma style presets do not emit binary `StyleIr`, and there is no canonical compact agent schema prompt card (`P15`) or headless dry-run snapshot verifier.
3. **Single-frame fetch transport instead of live multi-frame streaming & incremental DOM/native patching (`web/src/sdui/surface-host.mjs`, `sdui/host/src/ffi.rs`):** `mountRemoteSurface` (`surface-host.mjs:6-20`) decodes one `Frame` per `fetch()`, rebuilds the entire remote DOM on every action instead of applying incremental `SlotDelta` patches in place, omits `Accept-Exact-Envelope` header negotiation, and does not stream length-prefixed multi-frame binary responses (`Init` → `Skeleton` → progressive `SlotDelta` / deferred slot completions) over chunked HTTP or persistent push streams. Native FFI (`ffi.rs`, `jni.rs`) similarly delivers single frames without a streaming length-prefixed demuxer or incremental `SlotDelta` push path.
4. **Flat text demos instead of reusable styled native tree projection (`sdui/host/src/scene_project.rs`, `sdui/apple/SduiBridge.swift`, `apps/sdui-demo/`):** Although `ProjectedScene` (`scene_project.rs:95-233`) already projects real `CoreSession` slots with full node kinds, parent links, slider bounds, chart specs, client-island refs, and actions, `ProjectedNode` omits decoded Forma semantic style tokens, and neither Swift nor Android ships a reusable declarative tree view consuming `ProjectedScene` (`ExactSduiTreeView`). As a result, `apps/sdui-demo/ios/SduiDemoViewController.swift` and `apps/sdui-demo/android/SduiDemoMainActivity.java` render `copyProjectedTexts()` into static labels and hardcode demo-specific native sliders and buttons rather than letting `X3RS` and `X3WD` frames drive the full interactive native tree.

---

## 1. Comparative Paradigm Analysis (By Architectural Mechanism)

Evaluating six server-driven UI paradigms purely by mechanism against Exact 3's binding constraints (`rules/RULES.md`, `LLP 1206`, `LLP 1218`):

| Mechanism | Where It Excels | Structural Limitation | What Exact 3 Should Adopt (and Reject) |
|---|---|---|---|
| **1. Server-component tree streaming with typed client-island boundaries** | Unified declarative authoring across server and client; automatic island prop typechecking; progressive async slot streaming; preserves client island state across server refreshes and actions. | Assumes trusted first-party server code and a client JS/reconciler runtime; unsuitable for prompt-injection-hostile streamed widgets; weak offline cold start without snapshot caching. | **Adopt:** Declarative server screen templates compiled from one table, automatic `EnvelopeManifest::from_plan(&plan)` (`P15`), typed TS/Rust action + island bindings, and progressive multi-frame deferred slot streaming. **Reject:** Server I/O inside `.contract` or arbitrary downloaded client code. |
| **2. Stateful server-actor push with fingerprinted static skeleton + sparse indexed diffs** | Tiny live update payloads (tens of bytes per diff); one stateful server loop pushing live telemetry, feeds, and collaborative updates without schema duplication. | Every local control interaction pays network RTT (80–200+ ms on mobile); breaks 120 Hz local scrubbing/sliders and offline use unless paired with local client state. | **Adopt:** Automatic template compilation into fingerprinted `(Skeleton, NamedSlotMap)` plus a multi-frame binary stream (`X3RS` `Init` → `Skeleton` → sparse `SlotDelta` push) that updates DOM/native slots in place without tearing down focus or islands. **Reject:** Routing high-frequency local widget gestures over the network. |
| **3. Hypermedia fragment streaming over HTTP/SSE** | Extreme simplicity; minimal client runtime; works with any backend language; progressive rendering over plain chunked HTTP/SSE. | Web/DOM-centric; mobile apps fall back to WebViews for main surfaces, losing native scroll/gesture/accessibility craft (`LLP 1115`). | **Adopt:** Framing multi-frame `X3RS`/`X3WD` streams over standard chunked HTTP (`application/vnd.exact.x3rs+stream`) and SSE/base64 or binary fetch `ReadableStream` so any backend language can stream progressive frames with zero proprietary broker. |
| **4. Downloaded dynamic VM projecting onto native views** | Full Turing-complete dynamic business logic deployed OTA while rendering real native UIKit/Android views. | Store policy risk (`LLP 1172.014` E7) for untrusted code; high VM memory/cold-start tax per widget; redundant with Exact's signed TUF OTA (`LLP 1172.014`, `LLP 1193`) + `ibex3` (`LLP 1208`). | **Reject** for streamed widgets; keep signed OTA + `ibex3` for first-party dynamic logic and keep `X3WD` strictly non-Turing-complete. |
| **5. Expression-DAG declarative native cards** | Battle-tested 60/120 Hz native rendering across iOS, Android, and Web; zero JS VM overhead; local reactive variables and conditional visibility without server round-trips. | Historically verbose hand-written JSON; lacks first-party client-island composition, binary `VectorRecord` chart/math/diagram leaves, and structured agent repair diagnostics. | **Adopt & surpass:** Keep `X3WD` `WidgetCellGraph` + `FormulaExpr` DAG, add binary `StyleIr` Forma token presets, incremental `"patch"` ops, a `<= 1,500 B` single-source agent schema card, and structured `{line, field, code, message, fix}` diagnostics with 1-edit spelling suggestions. |
| **6. Out-of-process sandboxed WebView/iframe artifacts** | Unlimited imperative canvas/WebGL/bespoke HTML capability with OS process isolation. | Catastrophic RAM/scroll/accessibility regression if mounted inline inside recycled mobile chat lists. | **Keep** strictly as Tier 2b detent-sheet escape hatch (`LLP 1020`, `LLP 1210.000` D7). |

---

## 2. Empirical Audit of Agent Authoring & Runtime Friction (at `03fb8cd28`)

### 2.1 `X3RS` First-Party Server Authoring (`sdui/server/src/sdk.rs`)
- **Manual parent-index bookkeeping:** Building a 12-node screen in `sdui/server/src/demo.rs:55-120` requires threading mutable `u16` indices across every call (`let root = b.column(u16::MAX); let header = b.row(root);`). One wrong parent index causes silent mis-parenting or `CyclicParent` failures—high defect density for both humans and coding agents (`LLP 1218` §1).
- **No static-vs-dynamic slot compilation:** `ScreenBuilder` encodes literal text directly into `WireNode`s. Updating a single counter or live metric forces re-encoding and re-sending the entire `Skeleton` (508 B in `apps/sdui-demo`) and re-creating DOM/native subtrees instead of sending a ~28 B `SlotDelta` frame.
- **Hand-authored `EnvelopeManifest`:** `sdui/server/src/sdk.rs:24-67` requires duplicating component names, props, slots, Forma tokens, and action names manually instead of deriving them directly from a compiled `.contract` `Plan` (`P15`, `P18`).
- **Unstyled binary frames:** `sdk.rs:281, 312` and `jsonl.rs:261` emit `style_rule: 0` and empty `style_ir`, forcing Web CSS and native host views to guess visual hierarchy rather than applying pre-validated semantic Forma tokens (`surface`, `tone`, `emphasis`, `padding`, `gap`, `align`).

### 2.2 `X3WD` Agent Authoring & Repair (`sdui/server/src/jsonl.rs`)
- **Zero-context refusal errors:** `JsonlCompiler::feed_line` returns `Result<Vec<StreamFrame>, WireError>`. Across 25 error sites in `jsonl.rs:60-520`, 19 return bare `WireError::InvalidTag` without identifying line number, op, field, offending value, or valid alternatives. Under `LLP 1218`'s agent-loop metric, an opaque refusal forces 2–4 blind retry turns instead of 1 deterministic repair.
- **No incremental `"patch"` op:** Follow-up edits (e.g., an assistant refining a chart range, adding a KPI row, or tuning a formula after a user prompt) must re-emit the entire widget JSONL from scratch instead of patching cells, calcs, or nodes while preserving live user cell state.
- **No compact single-source schema card or dry-run verifier:** Agents authoring `X3WD` widgets today must read Rust compiler code (`jsonl.rs`, `expr_parser.rs`) to discover exact op names, `NodeKind` names, `NumFmt` tokens, and budget caps. A single-source schema card (`<= 1,500 B`) plus a deterministic `dry_run_widget(jsonl)` returning `{ ok, skeleton_id, wire_bytes, nodes, cells, preview_texts, diagnostics }` closes the edit-verify loop in microseconds without launching a browser or simulator.

### 2.3 Streaming Push & In-Place Slot Patching (`web/src/sdui/`, `sdui/host/`)
- **Single-frame Web hydration:** `web/src/sdui/surface-host.mjs:6-20` decodes one `Frame` per HTTP response. On every Server Action or section switch, `patchRemoteDom` (`web/src/sdui/host-core.mjs:250-310`) wipes and rebuilds the container except preserved islands, losing input focus on non-island controls and preventing live server-pushed `SlotDelta` streams.
- **No length-prefixed stream demuxer across Rust/Web/iOS/Android:** Neither `sdui/host/src/ffi.rs`, `sdui/host/src/jni.rs`, nor `web/src/sdui/host-core.mjs` exposes a standard length-prefixed binary stream decoder (`[u32_le frame_len][frame_bytes]...`, bounded by cumulative `DecodeBudget`) for progressive `Init` → `Skeleton` → `SlotDelta` → `Done` streaming over chunked HTTP or SSE/WebSocket.
- **Missing `Accept-Exact-Envelope` and `keep` revalidation in Web hydrator:** `surface-host.mjs:17` sends only `Accept: application/vnd.exact.x3rs+bin`—omitting `Accept-Exact-Envelope` and client-side `keep` snapshot caching (instant cold paint + background revalidation).

### 2.4 Reusable Styled Native Tree Projection (`sdui/host/`, `sdui/apple/`, `sdui/android/`)
- **Hardcoded demo UI vs. server-driven native trees:** `ProjectedScene` (`sdui/host/src/scene_project.rs:95-233`) already holds the complete interactive tree (`nodeIdx`, `parentIdx`, `tag`, `text`, `label`, `value`, `boundCell`, `min`/`max`/`step`, `island`, `chart`, `action`). Yet:
  - `ProjectedNode` does not carry decoded semantic Forma style metadata (`style_rule` → `StyleTokens`), so native hosts cannot style cards, headings, captions, tones, gaps, or alignment from the server frame.
  - Neither `sdui/apple/SduiBridge.swift` nor `sdui/android/ExactSduiBridge.kt` / `apps/sdui-demo/android/` provides a reusable native tree renderer (`ExactSduiTreeView`) that maps every `ProjectedNode` directly onto native UIKit / Android View primitives (`UIStackView`/`LinearLayout`, `UILabel`/`TextView`, `UIButton`/`Button`, `UISlider`/`SeekBar`, `UISwitch`/`Switch`, `UITextField`/`EditText`, `VectorView`/`VectorChartView`, and registered Client Island views) and routes user events directly back into `setWidgetNumberCell` / `pressWidgetNode` / `onServerAction`!

---

## 3. Candidate Refinement Directions for Panel Review

To make Exact 3's SDUI stack both best-in-class technically and exceptionally ergonomic for AI agents while preserving **0 B delta on `hello`** across Web, iOS, and Android (`P9`), we propose four concrete candidate areas for panel brainstorming and scoping into focused sub-RFCs:

1. **Candidate A — Declarative Server Screen Templates, Auto-Extracted `EnvelopeManifest`, and Semantic `StyleIr` Presets:**
   - A compact declarative screen-template syntax/IR for `X3RS` (usable identically from Rust, TypeScript, or JSON) compiled once into a fingerprinted `(Skeleton, NamedSlotMap)` so handlers update live screens via sparse `SlotDelta` patches by slot name (`screen.patch(&[("clicks", 4), ("status", "Updated")])`).
   - `EnvelopeManifest::from_plan(&exact_plan::Plan)` extracting Client `ComponentDef` signatures, Forma tokens, and declared actions directly from compiled `.contract` plans (`P15`), plus richer generated TypeScript/Rust stubs.
   - Compact closed semantic Forma style presets (`surface`, `tone`, `emphasis`, `padding`, `gap`, `align`) lowered to binary `StyleIr` rules (`1190/shipped-ir`, zero runtime CSS parser) for both `X3RS` and `X3WD`.
2. **Candidate B — Agent-First `X3WD` Authoring, Actionable Diagnostics, Incremental `patch`, and Headless Dry-Run Eval:**
   - Replace bare `WireError::InvalidTag` in `JsonlCompiler` with structured `JsonlDiagnostic { line, op, field, code, message, fix }` including 1-edit spelling suggestions (`P13`), while keeping fail-closed `WireError` on binary decode.
   - Implement incremental `"patch"` op (`cell`, `calc`, `node` text/props updates preserving live user cell state).
   - Generate a `<= 1,500 B` single-source agent schema card (`widget_schema_card()`) from the canonical op/node/fmt/style tables (`P15`), plus a deterministic `dry_run_widget()` / `eval_agent_roundtrip` harness verifying zero-browser single-turn repair and wire-byte budgets (`LLP 1216.002` discipline).
3. **Candidate C — Multi-Frame Binary Streaming (`X3RS` + `X3WD`), In-Place `SlotDelta` Patching, Optimistic Actions, and `keep` Stale-While-Revalidate:**
   - Standard length-prefixed binary stream framing (`[u32_le len][frame]`, bounded by `DecodeBudget`) demuxed identically in `exact-sdui-wire`, `exact-sdui-host` (C-ABI `exact_sdui_feed_stream_bytes` + JNI), and `web/src/sdui/host-core.mjs` / `surface-host.mjs` (incremental `ReadableStream` chunk decoding).
   - True in-place DOM `SlotDelta` patching (updating only changed `data-x3-slot` text/value bindings without tearing down surrounding DOM, focus, or client islands), `Accept-Exact-Envelope` header negotiation, optimistic pending indicator during `ServerAction`, and opt-in `keep` snapshot caching.
4. **Candidate D — Full Styled Native Tree Renderer (`ExactSduiTreeView`) on iOS and Android:**
   - Extend `ProjectedScene` with decoded semantic `StyleTokens` (`style_rule` → compact structured tokens, zero raw CSS) and interactive control state (`boolValue`, `numberValue`, `options`, `selectedIndex`).
   - Ship reusable opt-in `ExactSduiTreeView` on Apple UIKit (`sdui/apple/`) and Android Views (`sdui/android/` / `apps/sdui-demo/android/`) driven 100% by `ProjectedScene` JSON + `VectorView`/`VectorChartView` + registered native Client Island builders—deleting hardcoded demo sliders/buttons from `apps/sdui-demo` so all 3 platforms genuinely render arbitrary server-driven `X3RS` and `X3WD` trees from the same binary frames!

---

## 4. Open Questions for the Review Panel

1. **Authoring format for `X3RS` templates:** Should declarative `X3RS` screen templates use a nested JSON/Rust-macro/TS-builder AST lowered at startup into `(Skeleton, NamedSlotMap)`, a flat indented DSL, or both? What minimizes agent authoring errors and diff noise while keeping zero new runtime dependencies?
2. **Binary `StyleIr` vs. semantic style tokens on the wire:** Should `sdui/wire` carry full `exact-core::StyleIr` byte blobs inside `Frame::Skeleton.style_ir`, or a compact closed binary `StylePresetTable` that lowers directly to `exact-core::StyleIr` on native and CSSOM token classes on Web (keeping `web/src/sdui/host-core.mjs` strictly under the `4.5 KiB Br` budget)?
3. **Incremental DOM/native patching identity:** Should `SlotDelta` address nodes by `u16` wire node index (`slot_idx`) or explicit stable `slot_id` hashes, and how should `SlotDelta` interact with `Skeleton` version transitions without race conditions under reordered streams?
4. **Native `ExactSduiTreeView` vs. direct `Applier` / `SessionView` integration:** In the near term, is an opt-in `ProjectedScene`-driven native UIKit/Android view tree (reusing `VectorView` / `VectorChartView` and registering `.contract` Client Island views) the right `P9`-clean boundary, or should `X3RS` project directly into `exact-scene` `Revision` rows?
5. **Scope & budget discipline:** Which parts of Candidates A–D should be adopted into concrete sub-RFCs (`LLP 1219.000`–`1219.002`), what should be deferred, and what strict byte/line ceilings must hold (`0 B` on Web/iOS/Android `hello`, Web `host-core` ≤ 4.5 KiB Br, interactive widget closure ≤ 6.5 KiB Br)?

---

## 5. Disposition and Adopted Sub-RFCs

Following independent multi-perspective design review (`llp/reviews/1219-brainstorm.md`), the candidate work resolves into three concrete sub-RFCs and explicit cuts/deferrals:

| Candidate / Item | Disposition | Governing Sub-RFC / Rationale |
|---|---|---|
| Closed packed binary `SPT1` `StylePresetTable` (6 × 4-bit Forma nibbles, `<= 64` entries) banning raw `SIR1` in `X3WD` | **Adopt** | [LLP 1219.000](1219.000-declarative-sdui-templates-style-presets-and-agent-repair.rfc.md) D1 (~200 B Br on Web; eliminates visual escape/dialog spoofing) |
| Nested declarative `X3RS` `ScreenTemplate` + auto-diffing `ScreenSession::diff` + `EnvelopeManifest::from_plan(&Plan)` | **Adopt** | [LLP 1219.000](1219.000-declarative-sdui-templates-style-presets-and-agent-repair.rfc.md) D2–D3 (`P1`, `P15`, zero manual `u16` parent indices) |
| Structured `JsonlDiagnostic` + strict `UNKNOWN_FIELD` refusal + 1-edit fixes + compiler-only `"patch"` + `<= 1,500 B` schema card + `dry_run_widget()` | **Adopt** | [LLP 1219.000](1219.000-declarative-sdui-templates-style-presets-and-agent-repair.rfc.md) D4 (`P13`, `P15`, 1-turn agent self-repair) |
| Length-prefixed `[u32_le len][frame]` binary streaming (`StreamDecoder`), per-stream `DecodeBudget`, `RemoteRegion` soundness fixes, in-place `SlotDelta` DOM patching, `Idempotency-Key` + `aria-busy` | **Adopt** | [LLP 1219.001](1219.001-bounded-sdui-streaming-and-in-place-slot-deltas.rfc.md) D1–D3 (`P1`, `P12`, `P14`) |
| Per-arena `ProjectedScene` (`profile`, `style`, `numberValue`, `boolValue`, `chartIndex`), stable `node_idx` slots, `VectorView.update(record:)`, profile-split keyed `ExactSduiTreeView` on iOS & Android | **Adopt** | [LLP 1219.002](1219.002-profile-split-keyed-native-sdui-tree-projection.rfc.md) D1–D3 (`P9`: 0 B `hello`, 120 Hz zero-teardown) |
| Raw `StyleIr` (`SIR1`) in `X3WD`; wire-level `"patch"` frames; flat `X3RS` DSL; optimistic server-slot data rollback; SSE/base64 framing | **Cut** | Security/containment holes, `P12`/`P17`, `rules/DEFERRED.md`, and Web Brotli budget |
| Web disk-cached `keep` persistence; WebSocket push brokers; binary `ProjectedScene` FFI; direct `exact-scene` SDUI `Revision` rows; controls beyond settled set | **Defer** | Wait for concrete shipping consumer + device measurement (`rules/RULES.md` §Scope, `rules/DEFERRED.md`) |
