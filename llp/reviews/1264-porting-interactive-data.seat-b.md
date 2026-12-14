seat-b · 2026-12-12 · Family and runtime withheld under the repository privacy rule · Independent, read-only packet review with tools disabled.

## 2026-12-12 · Round 1

Document packet SHA-256 `6a34d2b3a74e22d3b64d08cfb2c06a84cb069f9225269a37427b3d65e26372d5`

## Assessment

The research is honest and well framed. R1 separates the language check, the build and the user outcome. R2 pairs each gap with a falsifying check. R3 correctly names a use within a visit as the unit of ownership.

The weakness is linkage. The port stopped at `6ca83616f`, the gaps are read at `95db8eff9`, and both candidates sit on other revisions. No R2 row is tied to a port failure reproduced on one revision inside the test corpus.

The evidence supports a first implementation: a settings screen with a subsection read, a root save and live plain text. It does not support a parity claim, and the document says so.

## Concerns

1. **R3 and R4.1, save on close.** The assumption is that a root action is enough. The only support is a section that moved 35 lines. The section with four writes, one read and six state values was omitted, and it is the falsifier. Lost replies and the offline queue are deferred, yet a write that outlives its screen is exactly where they matter. Remedy: make the omitted section the measurement example. Specify where pending and failed state surfaces after a pop, and include one lost reply.

2. **R1, R2 row 4 and R4.1, strict preview.** The candidate assumes preview admission equals build admission. R1 records the language check passing while the web build stopped, and a mobile host check passing styles the builder refused. Another oracle adds another place to disagree. Remedy: one admission function per host shared by check, preview and publish, with a corpus test that fails on any divergence.

3. **R2 row 6 and R4.2, mutable formatting.** The refusal in `web/src/markup-row.rs` is treated as a gap, but it may be a boundary. Fixed text is authored. A reply after publication is runtime data, so link destinations and embedded markup need a trust policy. The structured alternative needs a parser somewhere else, which risks two dialects. Remedy: state the trust model and permitted subset first. Then require differential tests against fixed publication for both arms.

4. **R2 row 7 and R4.3, ordered source.** The missed alternative is a cursor read. A snapshot loses events. A one-answer read of bounded records after a cursor does not, and it can reuse existing key and cancellation rules. No screen in either port is cited as needing a stream. Remedy: add the cursor read as a third arm under the same check. Cite a real screen that needs push delivery before proposing a subscription.

## Decision

Proceed to RFCs for subsection reads and admission checking once both candidates sit on one revision. Keep formatting and ordered sources as experiments. Nothing fundamental blocks the direction. Confidence is moderate overall and high on the ownership analysis.

One question blocks the save RFC only. When a write outlives its screen and its reply is lost, who owns the retry and where does the person see the result?

## 2026-12-13 · Round 2

Document packet SHA-256 `13917be8c3fde2abc331e3c53046f65c56d51ebc2eb33549dd3e06aabeb28775`

## Assessment

The direction is sound and the document is candid about its limits. R4's unit of ownership, one use in one visit, and its split of transport from presentation are the right frame. The evidence is thinner than the confidence statement implies: four tests for two needs, source reading for the other five, and an unexecuted protocol trace for saves. A viable first implementation is one online settings screen and one reply view against a scripted service. Nothing here supports parity with the full app, its signed-in service, its offline queue or any native host.

## Concerns

1. **R3 and Confidence: the experiment shows admission, not ownership.** The control fails "at the nested placement diagnostic before completing the visit checks", so the visit assertions discriminate nothing. The tests came from the candidate tree. Only three filters ran, so regressions from combining the candidates are unmeasured. Remedy: run R2's discriminating checks as fixtures with delayed, dropped and reordered replies. Add a mutation control that keys the lifted read by URL and must fail. Run the full suites and a browser pass on the combined tree.

2. **R5 save ownership: the root slot rests on an unexamined service and an unspecified busy rule.** The backend is outside the corpus, yet the choice assumes idempotent operations or a usable reconciliation read. The omitted section has four writes. The document never says whether an edit against a busy slot is refused, queued or coalesced, and save on close hits exactly that case. A queue is a log without durability. The slot also outlives the session, so a captured write could be retried under another principal. Remedy: specify the slot state machine, bind each operation to its principal, and execute the lost-reply trace with one non-idempotent write.

3. **R1 and R2: no census of what still blocks.** R1 asks that each refusal be rechecked on the current compiler, and no recheck appears. Nineteen of 41 screens are unattributed, and the stops in the 89-source port now appear covered. R4 also requires declarative outlets, while the reported sections sat in hand-written loops. Remedy: republish both ports on the combined tree and tabulate refusals by cause and screen count, or land a reduced reconstruction of the omitted section in the corpus.

4. **R4 and R5 live output: "complete value" is undefined for a growing reply.** An accumulated prefix reparsed on each page repeats work and shifts meaning, the fault R4 attributes to per-chunk parsing. Polling has no stated driver, interval or latency budget, although a declared read returns once. Remedy: make the record the unit of formatting, specify the poll driver and its retirement, and state the latency at which push becomes mandatory.

## Decision

Nothing fundamental blocks the direction. Revise, then proceed. RFCs for nested read ownership and the strict check can follow once concern 1 closes. Hold the save and update RFCs until concerns 2 and 4 are answered. Confidence: moderate.

Blocking question: does the target service offer operation keys and sequence history? Without them the retry rule and cursor pages both lose their premise.
