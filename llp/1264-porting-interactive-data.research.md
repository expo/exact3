# LLP 1264: Porting an interactive data application

**Type:** Research
**Status:** Draft
**Systems:** Contract, routes, CLI, Core, web, Markdown, sources
**Related:** LLP 1172.000 E14, LLP 1172.013 E9 and E15, LLP 1191 D1, LLP 1208 D1, LLP 1212 D2, LLP 1241, LLP 1258.003, LLP 1260, LLP 1262
**Scope:** An online screen with reads, writes and live text. Authentication, restart recovery and gesture parity require separate qualification.

## Findings

### R1. A port has at least three independent outcomes

A diary port spans roughly 5,600 lines of Contract, 6,000 lines of TypeScript, a signed-in service and an offline queue. On revision `6ca83616f` the language check passed after edits. The web build stopped at the data layer. A welcome screen with supplied inputs ran alone on the simulator. None of those results establishes that a person can open settings, save and return to their old place. This is one reported port. Its source and backend are outside the test corpus.

The porter generated declarations for 89 sources. The publisher then passed its data checks and stopped at viewport reads, a clock, animation and an edit handler that captured a row argument. This separates a migration cost from missing target behavior. An independent 41-screen port reported 22 screens running and an iOS check that passed styles the builder refused. Those observations concern the reported revisions. Recheck each refusal on the current compiler before changing it.

### R2. Which limits remain

The following are source observations at `95db8eff9`. The last column names a check that can disprove the reading. Passing one row says nothing about a complete port.

| Need | Evidence | Discriminating check |
| --- | --- | --- |
| Split pure computation among modules, read by key, run a pure mutation | `web/AUTHORING.md` and `web/src/app_data_esm.rs` describe named exports, local imports and one answer per call. The app supplies HTTP through declared sources and persists rows through collections. | Change a key while a read is outstanding. Retire and reuse it. Only the new answer may win. |
| Own a read in a settings section | `contract/syntax/src/inline/owned.rs` gives a direct outlet screen a visit. A subsection inside a hand-written stack loop has no such owner. A separate candidate at `ce4f63f71` lifts stable nested reads through an outlet. | Mount two subsection uses and two visits. Pop while the second pair is pending. Verify both earlier answers and count outgoing requests. |
| Save as the screen closes | A section in a repeated or removable location cannot own an in-flight mutation. One reported section moved about 35 lines to the root. A second with four writes, one read and six state values was omitted. | Save, pop, revisit and deliver the first response. A new visit must not receive the old continuation. Check durable state separately. |
| Check a screen before launching | A valid expression can lack a representation in the selected engine or presenter. Host checks exist. A strict preview candidate at `44df1ce8d` asks the preview admission path about the current buffer. | Check and open the same buffer. Repeat an unsupported construct at two ranges. Distinguish a language check from a host check. |
| React to time, preferences and row edits | `web/AUTHORING.md`, `web/src/viewport_topology.rs` and `web/tests/routed-input-mutation-browser.test.mjs` now cover a clock, color preference, reduced motion and a route ID passed with a changed value. Browser text size has a fixed fallback. | Mount two copies, edit the second and inspect its request. Recheck on Back. A supported keyframe says nothing about a gesture driver. |
| Format a reply after publication | `web/src/markup.rs` can settle literals and fixed expressions. `web/src/markup-row.rs` refuses mutable Markdown. Live plain text already works. | Give a reply two distinct formatted values after first paint. Compare the accepted text and emphasis with the existing reader. Check that a link stays inert. |
| Receive a sequence of updates | A declared JSON read returns once. Browser globals such as `EventSource` remain outside pure TypeScript. LLP 1172.000 E14 specifies a stream's lifetime. | Send two ordered changes to the same key in one read, split one across reads, then retire one of two observers. Count deliveries separately from paints. |

### R3. Same-base experiment

Use `95db8eff9` as the base, then combine `ce4f63f71` and `44df1ce8d` in that order. Copy the three test files from the combined tree onto the base for the control. No production code changes in the control. The resulting Git trees start with `caa7d78c9` and `45683fc52`. Run each row with `cargo test --locked -p` followed by the arguments shown. A filter selecting zero tests is an invalid run.

| Arguments | Original code | Combined code |
| --- | --- | --- |
| `exact-core-engine --test declarative_scene_1209 visit_owned_route_resources` | 1 failed at the nested placement diagnostic before completing the visit checks | 1 passed |
| `exact-static-web --test declarative_routing_1209 visit_owned_route_resources` | 1 failed to publish the subsection | 1 passed |
| `exact-cli --test process -- strict_check_reports_preview_refusals host_fact_refusals_locate` | 2 failed, including exit zero on incompatible declarations | 2 passed |

All four surrounding test binaries passed on the combined tree (8 scene, 3 routing, 10 process and 19 table tests). Those counts include the four selected tests. The failure at admission on the control cannot by itself prove correct behavior after admission.

A separate browser probe on the combined tree used two subsections per visit. Each requested its own number or that number plus ten. In development and release builds A → B → A issued six requests. The second A showed its own pair of answers at the same URL. Back restored B. Push A again, hold its two requests, go Back and attempt delivery in reverse order. B kept its answers and Back restored the original A. Eight requests in total in each mode. An adjacent push of the current location is deliberately a no-op (`route/src/router.rs`). A negative control that always answered with the first version for a URL failed on the second A in release. That control exercises detection of stale values. A cancelled reply need never reach the client, so the browser observation alone cannot show how an already enqueued continuation is handled.

This does not run the original app, validate native components or qualify a production build. Preview and each named host must check their own actual admission rules. A green language check alone promises none of them.

### R4. The unit of ownership determines the fix

A request belongs to a particular use in a particular visit. A URL can recur. A component name can occur twice in one screen. A settings write can outlive both. An example with one screen and a fast server hides all three distinctions.

First use the declarative outlet and preserve existing visit identity. Keep durable writes in a root action or collection and let a screen request them. Cancellation of a local observer cannot undo a server write. Check that the migration example survives two concurrent visits before introducing a new per-row or component mutation lifetime. An arbitrary loop needs its own identity and removal rules under LLP 1191. Pagination under LLP 1262 answers a different question.

For live output, vary transport and presentation independently. A delayed single reply already needs formatting. An ordered log already needs delivery even if it is plain text. Parsing each network chunk as a complete document couples two unrelated lifetimes, repeats work on prefixes and changes the meaning of split input. Prefer a complete value at the view boundary and bounded records at the transport boundary. Measure the cost of both separately against a page using neither.

### R5. Choices for the online slice

**Save ownership.** Reconstruct the omitted section as four independently requested edits, one subsection read and six state fields. Compare one operation in a root slot with a keyed durable log under LLP 1203. Trace submit A, commit on the server, lose the reply, pop, visit B, recover A. A component-only slot disappears. A root slot suffices across navigation if the application serializes the writes, captures an immutable target and value, and exposes pending or unresolved status at the root. It fails across restart. A keyed log preserves unresolved writes across restart when the driver commits the intent before sending and the server recognizes the operation key. Local durability alone cannot distinguish a lost reply from a lost request.

Choose the root slot for the online test with a visible single-flight rule. Retry only an operation the server makes idempotent, with the same identity and payload. Otherwise use the service’s resolution protocol. Keep the edit controls in their section. The comparison above is a protocol trace, not a storage measurement. Allow the next visit to edit while refusing its submit in both the UI and the action. Keep a reference to the first operation across navigation. Bind it to one session, abandon it at sign-out and never replay it as a new user. For non-idempotent writes the test service exposes a terminal receipt per operation. A missing receipt means unknown. An explicit resolution request can atomically void an unseen reference, preventing a delayed submission. Without that capability leave the outcome unresolved. Simultaneous pending writes would justify a keyed in-memory map with one such state machine per key. Only survival across restart needs local durability. Neither warrants changing the lifetime of every Contract mutation.

**Live reply.** Treat service text as data. A delayed reply already needs formatting with no stream. A fixed choice among authored strings can be parsed at build time. Arbitrary replies cannot. Compare a closed data shape for styled text runs with shipping the existing Markdown parser only to callers. Exercise strong emphasis, inline code and literal punctuation. For a text-only profile, links, atoms and raw markup confer no actions. Reject unsupported structure or present its original text visibly. Compare the accepted subset against the existing reader. A second parser with a different dialect is a poor trade.

A standalone size probe compiled `markdown/src/lib.rs` as an rlib and a cdylib exporting only a count of `exact_markdown::pieces(text)` with Rust 1.94.0, edition 2021, wasm32-unknown-unknown, opt-level z, abort on panic and stripped symbols. The result was 150,654 bytes, 46,938 bytes after default Brotli compression. This includes allocation and excludes DOM glue. It is neither the incremental cost in an existing Wasm app nor an argument against an optional rich editor. Choose service-side conversion to inert typed text with a bounded number of runs for this slice. A record is one complete authored message or log line. Never interpret a network chunk or a growing prefix as a document.

**Ordered updates.** A build log and a table shared across editors need changes between snapshots. A cursor read returns an ordered bounded page after a sequence number using existing declared sources. It needs durable history and service cooperation. It adds a request per poll. A server that only pushes events cannot use this path unchanged. Its event stream needs the existing request authority, incremental framing, idle handling and cancellation under LLP 1172.000 E14. Keep that protocol distinct from a single JSON answer. Compare these three inputs with two successive edits to one key. A final-state snapshot loses the first edit. A cursor page and two ordered events can retain both.

Neither reported service establishes a history API or an operation receipt. Use a scripted service that guarantees both. Keep sequence validation independent of transport. For a user-requested history view, one explicit refresh starts at most one read. There is no timer and no guarantee of automatic delivery. A requirement to show a change without a refresh, or to connect to the reported push-only endpoint, rules out that choice. Prefer cursor pages where history exists. The consumer advances only through a contiguous prefix of validated records. A repeated sequence must not append twice. A gap or expired cursor forces a fresh snapshot. Bound the retained text and records independently, replace the window on reset, and render only complete values. Check retirement during a pending read. Qualify a push transport separately before claiming it replaces polling.

### R6. What the reconstructed screens establish

The settings reconstruction in `web/tests/routes/settings.contract` needs two changes to the reported placement. Replace the manual loop with a declarative outlet. Keep just the operation and its receipt at the root. The four payloads reach the intended field with the expected target, operation and base. Back leaves the root able to resolve a lost acknowledgement. Two operations on the same revision from separate editors yield one commit and one rejection. A dropped append followed by a lost resolution reply is safe to resolve again. Only the scripted service provides this guarantee. Its atomic rejection prevents the delayed append from taking effect.

A forced reload affects the entire lifted family. The settings app has exactly one mounted member and can replace a pending read without erasing drafts. More editors under one root would require either paying for all their reloads or a way to refresh just one member.

The history viewer in `web/tests/routes/replies.contract` shows two distinct edits in one response, retains eight entries across nine records and accepts a lower sequence only when a requested snapshot changes the feed. A malformed response leaves the cursor in place. The producer and browser use the same four text vectors. Run `cargo test -p exact-markdown` and `bun test web/tests/routed-input-mutation-browser.test.mjs`. The browser exercises both development and release publication. Neither the producer nor the viewer provides automatic delivery.

## Decision

Exact authoring has three independent changes for a reduced diary settings screen and a reply viewer (study dated 2026-12-13). Test visit ownership and write recovery together under LLP 1264.000. Align preview diagnostics under LLP 1264.001. Exercise ordered history and rich text under LLP 1264.002. No original screen census can be reproduced from the available sources. Keep the full ports and an actual subscription outside the pass criteria.

## Confidence and limits

High confidence in the four measured differences, moderate confidence that a serialized root slot fits an online form, and low confidence in whole-app compatibility. The 89 declarations measure a migration experiment. They give no success rate for live calls. Scope the implementation to the online slice and measure behavior, data lost on retirement, bundle cost and the limits of each substitute independently.
