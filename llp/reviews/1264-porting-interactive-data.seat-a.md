seat-a · 2026-12-12 · Family and runtime withheld under the repository privacy rule · Independent, read-only packet review.

## 2026-12-12 · Round 1

Document packet SHA-256 `6a34d2b3a74e22d3b64d08cfb2c06a84cb069f9225269a37427b3d65e26372d5`

**Assessment**

LLP 1264 is solid research that separates language checks, build admission, and runtime behavior (R1), ties each gap to a discriminating check at `95db8eff9` (R2), and identifies ownership lifetime as the core issue (R3). Nothing fundamental blocks scoped RFCs for a viable first implementation covering online screens with outlet-owned reads, root-coordinated writes, and bounded live text. That first slice, however, is not full application parity, which still requires sign-in, restart durability, offline queues, and gesture input.

**Fundamental Concerns**

1. **Root-hoisted writes do not scale to complex mutations (R3, R4.1).** R3 assumes hoisting durable writes to a root action solves visit cancellation, and R4.1 tests only one settings save. Yet R1 cites an offline queue and R2 notes a four-write, six-state section was omitted rather than hoisted. This misses a keyed outbox or durable command handle that outlives a visit while reporting status and errors to any active view. Without testing this limit, an RFC may pass a simple settings screen while turning real apps into monolithic roots. Remedy: test the omitted multi-write section and a failed-write retry flow against both root hoisting and a keyed outbox before standardizing.

2. **Unintegrated candidates and external ports weaken the baseline (R1, R2, R4.1).** R1 notes both ports sit outside the test corpus on older revisions, while R2 and R4.1 rely on unmerged candidates (`ce4f63f71`, `44df1ce8d`) for subsection reads and strict preview checks. Assuming these candidates compose cleanly with `95db8eff9` and match current refusals risks writing RFCs against stale failures or hidden interactions. Remedy: add minimal in-corpus fixtures on `95db8eff9` and run the R2 checks with both candidates integrated together before drafting RFCs.

3. **Transport-presentation separation omits delta accumulation (R3, R4.2, R4.3).** R3 prefers bounded transport records and complete view values, assuming this avoids repeated prefix work. It misses the layer that accumulates deltas into a complete value, enforces memory caps, and handles reconnect replay or reset. Leaving this unspecified risks unbounded buffers or full re-parses on every update. Remedy: extend R4.3 to measure delta-to-snapshot accumulation, memory limits, and reconnect reset before choosing between request extensions and subscriptions.

4. **Parity boundaries remain blurred (Scope, R1, Confidence and limits).** Mixing single-screen online blockers with sign-in, restart durability, and gestures invites RFCs to over-scope or over-claim parity. Remedy: state explicitly that initial RFCs target the online interactive slice, deferring auth, offline queues, and gestures to separate research.

**Closing**

- **Decision:** Proceed to scoped RFCs for the viable first implementation after running the validation remedies above. Nothing fundamental blocks the direction.
- **Confidence:** Moderate-high.
- **Blocking open question:** Can root-coordinated writes support multi-write forms with error feedback and retry without creating a monolithic root, or is a keyed durable-operation primitive required before the first mutation RFC?

## 2026-12-13 · Round 2

Document packet SHA-256 `13917be8c3fde2abc331e3c53046f65c56d51ebc2eb33549dd3e06aabeb28775`

### Assessment

This research builds a solid foundation for a viable first implementation of the scoped online slice while rightly rejecting any claim of full application parity. Its strongest evidence lies in separating port outcomes in R1, defining falsifiable checks in R2, running a controlled same-base experiment in R3 (`caa7d78c9` vs `45683fc52`), and grounding design choices in visit and write ownership in R4. Full parity remains distant because authentication, restart durability, gesture drivers, native host mismatches, and whole-app compatibility are unverified.

Nothing fundamental blocks the overall direction. Four concerns should be resolved before writing RFCs.

### Fundamental Concerns

1. **R3 and R2: Static test coverage mistaken for runtime lifecycle proof.**
   R3 passes engine, static publication, and CLI tests, yet R2's discriminating checks depend on asynchronous browser timing, concurrent visits, and Back navigation. Relying on R3 assumes visit ownership holds under network races and history transitions. This matters because an RFC locked to static tests can miss stale continuations or host presenter refusals. **Remedy:** Run R2's concurrent-visit, stale-response, and Back checks in a browser harness on the combined tree before drafting the routing RFC.

2. **R5 (Save ownership): Missed middle ground for multi-edit screens.**
   R5 compares only a single-flight root slot against a restart-durable log (LLP 1203), missing an in-memory keyed map at the root. A single slot assumes the reconstructed four-edit section can block or serialize independent edits. Baking a single-slot pattern into the first RFC risks poor responsiveness or an early API rewrite. **Remedy:** Evaluate an in-memory keyed root table, or specify how single-flight handles a second edit while one is unresolved and verify it on the four-edit scenario.

3. **R5 (Live reply) and R2: Conflicting link scope and unmeasured representation.**
   R2's check verifies link destinations in live replies, whereas R5 describes a text-only profile where links confer no actions and leaves closed styled-run data versus shipping the existing parser undecided. Leaving this open without measurements risks a second parser dialect or unmeasured bundle bloat. **Remedy:** Decide whether interactive links are in scope, measure the isolated bundle cost of the existing parser, and pick one contract before the RFC.

4. **R5 (Ordered updates): Unverified backend support for cursor history.**
   Preferring cursor pages assumes the target service keeps sequence-numbered history, though R1 notes real backends sit outside the test corpus. If the target only pushes events, a cursor-first RFC cannot connect without immediately adding stream support. **Remedy:** Verify cursor support on the target service, or define a client sequence buffer that decouples view updates from polling versus push.

### Closing

**Decision:** Proceed toward RFCs for the online slice after closing the gaps above. Nothing fundamental blocks the direction, provided RFCs claim only the online slice and not full parity.
**Confidence:** High.
**Blocking open questions:** Does the target service expose cursor history, and must live replies render interactive links?
