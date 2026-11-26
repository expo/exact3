# LLP 1189 panel review: OpenAI

- **Family:** OpenAI
- **Model:** gpt-6.2-astra, reasoning effort high
- **Invocation:** `codex exec -m gpt-6.2-astra -c model_reasoning_effort="high" --sandbox read-only --skip-git-repo-check` on expo-build-1000, prompt on the command line, stdin closed
- **Blindness:** the panelist received only the reviewer instructions and the RFC text; it saw no other panelist's review.

## Round 1

- **Date:** 2026-11-26
- **Target:** `llp/1189-exact-rust-js-vm-and-aot-ts-compiler.rfc.md`, sha256 `e47d47eac8a2d44af0a0dd442106f1c882057ba802da739c90e06f28f20ae46c` (uncommitted draft on `feat/explore-js-engine`, base `092fe8472`)

### Review (verbatim)

Bet A is the right first experiment. Running existing JavaScript packages is a requirement that a typed-only compiler cannot meet, and one bytecode format gives Exact a credible path to specialize typed code later. The RFC is less convincing when it treats a second execution tier as necessarily having different semantics or assumes inline caches recover most of the benefit of types. The main obstacle to acceptance is that the proposed slice can pass while leaving Exact’s reasons for owning an engine unproved, particularly replay across host effects, bounded failure, and compatible SDK execution.

## MATERIAL concerns

1. **Snapshot and failure semantics need a turn boundary.** A capability identifies a permitted operation, but two pending calls can use the same capability and complete in reverse order. Restoring heap pages also cannot undo an HTTP request already sent, and retiring a realm can lose state from earlier successful calls. Define when snapshots are legal, who drains jobs, and what happens to pre-call state, queued jobs, and issued effects after a limit failure. Add the missing `deliver` operation with stable request identities and a rule for stale completions after restore or fork. Test two requests on one capability, a limit after dispatch, and replay of reversed completions. Verify the resulting state **and the number of external effects**.

2. **Handles and allocation-count GC are insufficient to guarantee the snapshot digest.** A page table can share an out-of-page mutable backing store across forks. Native layout, unordered traversal, weak collection, and platform `Intl` results can also change the digest or subsequent behavior. Specify which mutable storage participates in CoW, a canonical snapshot encoding, and deterministic tracing and cleanup rules, including `WeakRef` job-lifetime retention and `WeakMap` ephemerons. Pin or record observable locale, time-zone, and host inputs. For launch snapshots, define how the build detects session-dependent initialization and discards the entire attempted evaluation before launch fallback. Compare cold evaluation with restored execution on all three targets, including a fork that mutates an existing buffer.

3. **The byte cap and fuel need enforceable accounting rules.** Requested arena capacity, externally retained bytes, and process RSS are different quantities. A small view can retain a large allocation, and a one-byte write can allocate a 64 KiB CoW page while a checkpoint pins the original. Likewise, checking fuel at built-in entry cannot interrupt a long-running sort or matcher once it starts. Define ownership and reservation rules for shared pages, buffer owners, VM stacks, collector scratch, and transient reallocations. Specify fallible allocation paths, bounded fuel-check intervals inside built-ins and straight-line bytecode, and the treatment of host work. Test near-cap fork writes and exhaustion *during* a built-in. Measure RSS growth from a stated process baseline separately from charged capacity. The change from a 100 ms deadline to deterministic fuel with a seconds-scale backstop also needs explicit acceptance as a contract change.

4. **The bridge promises observable behavior that its representations do not establish.** Writing a string into an existing numeric field can preserve its shape, so a shape match establishes slot locations but cannot validate an answer’s field values. An ordinary `ArrayBuffer` has no read-only mode, and indexed access on a detached typed array can yield `undefined` while a `DataView` operation throws. Specify recursive value validation or enforce typed-slot invariants on every mutation. Give record views and buffers an owner that survives escape into a closure, a queued job, or a snapshot. Choose copy-on-write, copying, or an explicit host view with defined semantics. Test a retained row after cursor advance and two aliased views across mutation and detachment.

5. **The build-time profile and optional built-ins need a sound reachability rule.** `"abc".match("b")` can require the intrinsic regular-expression machinery without a `RegExp` literal or global reference. Aliases and reflection also defeat purely syntactic checks for dynamic constructors and global lookup. Specify conservative dependencies for intrinsic operations, how the build handles uses it cannot resolve, and how the runtime enforces exclusions. Publish the required built-in set in each bytecode artifact and check it against the installed binary on update. A versioned loader also needs explicit validation of operands, jumps, and indices before execution. Exercise an update that introduces a previously omitted built-in.

6. **The conformance and SDK gates allow material regressions to pass.** `raw` is a Test262 harness flag, not a language exclusion. An aggregate 95% across selected directories can hide a broken feature even when every example in the matrix passes. Define the applicable strict and module variants, negative-test phases, async completion, harness capabilities, and reviewed exclusions. Require zero unexplained failures in required behavior and publish individual accepted deviations. Pin actual SDKs, versions, bundler settings, host shims, and representative operations with expected outputs, errors, and host-call traces. Include module cycles and live bindings, top-level `await`, promise thenable assimilation, cancellation, and binary-buffer behavior. Resolve the ES2024 profile’s treatment of resizable buffers, currently deferred. Where a baseline lacks a feature, use the specified behavior as the oracle.

7. **The benchmark bars do not yet yield a replacement decision.** Timing an external-process baseline against an in-process candidate could measure IPC. J2’s tenfold ratio can pass because the new engine’s JSON path is slow, even if the direct bridge misses Exact’s 2 ms budget. Section 9 also omits the seam, launch, and restore bars from its explicit replacement conditions. Define equivalent in-engine timing boundaries, pinned builds and inputs, cold and warm runs, result checks, and host-specific measurement methods. Measure J2 against the existing production path and give it an absolute latency target at a stated payload size. For J8 include snapshot bytes, mapping, and first-touch cost through the first useful result. Make each required bar explicit and bound the decision window when throughput lands between 1.0× and 1.3× QuickJS-NG or another required bar persistently fails.

8. **Phase 2 puts the expensive language work before the experiments that could invalidate the design.** S1–S6 build much of a frontend, object model, and standard library before testing whether mutable storage can be forked, charged, and interrupted. Start with hand-assembled bytecode, one closure, one mutable record and backing store, one queued job, and one pending host call. Demonstrate fork isolation, replay, and cap and fuel failure through the public API, then add the frontend and run one pinned SDK operation early. Treat the line ceilings as points for scope review and account for the reference interpreter and harness. Set a time or effort limit for the experiment and state which guarantees QuickJS-NG would have to demonstrate before it could replace Hermes as the fallback.

## Detail concerns

1. Keep D4 gated, but authorize a bounded prototype so its 1.5× trigger can actually be measured. Use two workloads with identified specialization opportunities, account for guard and fallback costs, and check identical results under wrong annotations. A shared-semantics second tier is technically possible even if its cost makes it unattractive.
2. Narrow E1’s four-shape promise to eligible ordinary-object accesses. Dictionary objects, accessors, proxies, and indexed properties need distinct paths. A prebuilt shape also needs a preseeded cache entry to guarantee a first-access hit.
3. Specify the 64-bit value encoding, including NaN normalization on entry to the value representation, preservation of `-0`, handle reuse, and the distinction between numeric values and observable raw buffer bytes.
4. For WTF-8, define code-unit length, indexing and slicing across a surrogate pair, and concatenation of separately produced surrogate halves. Charge the lazy UTF-16 index to the realm and its construction to the running call.
5. Reassess the low risk ratings for promises, weak collections, and `Date`. Each interacts with host or replay policy. Private fields also require brand checks and must remain invisible to ordinary symbol reflection.

VERDICT: NOT READY


## Round 2

- **Date:** 2026-11-26
- **Target:** `llp/1189-exact-rust-js-vm-and-aot-ts-compiler.rfc.md`, sha256 `7124132a6cadf365a8dc004ed19f5a2478f63ac393963622551f2c2abc873060` (revised draft after Round 1)
- **Blindness:** received only its own Round 1 review and the revised RFC; saw no other panelist's review.

### Review (verbatim)

Bet A is the right first experiment. Exact needs to run the JavaScript that packages ship, and a single interpreter gives it a place to test snapshots, containment, and the value bridge before investing in typed specialization. The revision makes the bridge substantially more credible and puts the heap and host-call experiments first. I would withhold acceptance because the design still permits a failed call to erase earlier successful state, a restored call to exhaust a budget that the original would pass, and an unsafe specialization to return a wrong answer.

## Round 1 MATERIAL concerns: status

1. **PARTLY RESOLVED.** Turn boundaries, request identities, and effect counts are explicit. Failure isolation, restore generations, and completion of an asynchronous export still lack a consistent contract.
2. **PARTLY RESOLVED.** Fixed-width pages, backing-store CoW, ephemeron tracing, and build-time fallback address much of the concern. Omitting charged caches from snapshots leaves a direct counterexample to restore equality.
3. **PARTLY RESOLVED.** The RFC distinguishes canonical charge from real allocation, meters built-in loops, and explicitly proposes changing E17. Snapshot-holder exhaustion and the claimed physical-memory bound still lack enforceable rules.
4. **RESOLVED.** Recursive answer validation, retained plan owners, identity-preserving materialization, and per-buffer CoW address the bridge issues. The row-retention and aliased-view tests exercise the observable behavior.
5. **PARTLY RESOLVED.** The artifact manifest, loader verification, and update check are substantive improvements. Computed access to intrinsic methods can still evade the release dependency rule.
6. **PARTLY RESOLVED.** The Test262 harness rules and compatibility inventory are stronger. The text supplies no reproducible SDK fixtures and still allows unexplained failures outside SDK-required directories.
7. **PARTLY RESOLVED.** In-process baselines, an absolute J2 target, and first-touch timing on J8 improve the comparison. The host-specific gates cannot be applied as written.
8. **PARTLY RESOLVED.** S1 now tests the highest-risk machinery first, with an eight-week initial window and explicit fallback criteria. Some measurements precede their dependencies, and a failed G1 has no deadline for its redesign.

## MATERIAL concerns

1. **“Fails the running call alone” conflicts with realm retirement.** Let call A set a counter and return successfully. If call B exhausts fuel, the default restart loses A’s counter. Restoring an older checkpoint can also cause a retried call to issue an effect already sent after that checkpoint. D9 amends the budgets but leaves this semantic change unstated. Choose rollback to the preceding committed turn or explicitly amend E17 and the property table to permit state loss. Define the generation change on *restore*, how recorded completions are delivered to the new generation, and which issued effects replay suppresses. Test A, then B posting an effect and failing, then a late completion and a retry. Assert the counter, the completion disposition, and the external effect count.

2. **The public door cannot express the success path for an asynchronous SDK export.** If an export awaits `fetch`, its first turn can finish with an empty microtask queue and an unresolved promise. `call -> Result<Value, Failure>` provides no pending invocation identity, and `deliver` specifies no way to return that export’s eventual shaped answer. This leaves the bridge, snapshot, and failure attribution undefined for a central workload. Specify a pending call result, or an equivalent host-facing completion protocol, including ownership of the answer shape and fuel across turns. Exercise two overlapping exported calls through suspension, snapshot, reverse-order delivery, and settlement.

3. **A charged cache omitted from the snapshot breaks restore equality.** Warm a non-ASCII string’s UTF-16 index, snapshot, and run an indexing call with just enough fuel for the warm path. The restored realm must rebuild the index and charge the call for construction. It can fail where the original succeeds. Its lower initial charge can also change the collection threshold and the behavior of weak references. Preserve the state that determines logical charges and collection decisions, or make those charges independent of cache warmth. Include the collector threshold and allocator reuse state in the restore contract. Compare original, forked, decoded, and cold-versus-launch executions on tight budgets across all three targets, checking results, fuel, charge, and weak observations.

4. **The memory bound has no owner at its hardest point.** A write to an already-private page shared with a checkpoint charges the copy to the snapshot holder. E4 gives that holder no budget or failure path, while S1 expects a fork write to exhaust a cap. Separately, non-moving pages can retain one small live object apiece. Measurements at two heap sizes cannot establish the promised `1.25 × charge + 256 KiB` physical bound under fragmentation. Define separate realm and snapshot-holder reservations, who fails before a CoW allocation, and how execution continues if the holder cannot pay. Distinguish host-buffer materialization from snapshot CoW in S1. Exercise sparse pages, repeated pinned forks, and transient copies with a counting allocator, and state process RSS as a separate measurement.

5. **Optional-unit inference still changes valid program behavior.** A module can obtain `"match"` from an input and invoke `"abc"[key]("b")` without a `match` property name or computed *global* access in its bytecode. The core string method can then require an omitted `RegExp` unit. Development observations cannot establish that all release inputs were covered. Make unresolved method access retain the possible intrinsic dependencies, or specify an enforceable restricted profile for such calls. Test an execution path absent from development traces in both a fresh release and an update.

6. **D4’s argument-shape guard is unsound.** `{x: 1}` and `{x: "1"}` can have the same shape. A specialized `o.x + 1` can therefore pass its entry guard and perform numeric addition where JavaScript requires concatenation. A callback can also mutate `x` after a successful entry check. Require proofs or value guards for each unboxing assumption and guard invalidation across mutations and re-entry. Test both examples, including fallback after an observable side effect. The 1.5× prototype should time the specialization with those checks enabled.

7. **The compatibility gate cannot yet be reproduced or interpreted as profile conformance.** The matrix says it is pinned but identifies most entries only by category and supplies no exact package versions, bundle settings, fixtures, or expected traces. The percentage and better-baseline escape clauses also permit unexplained failures in required profile behavior outside the matrix’s directories. Supply the fixture manifest, including the S7 operation and a real cancellation trace. Require every selected failure to be classified, with an explicit reviewed deviation for each accepted mismatch. Keep percentages as progress measures. Include Exact’s frozen shared prototypes in the profile used by the harness.

8. **The exit gates need an executable measurement schedule.** G2 requires every bar to be read on Linux, while J2 and J8 specify an iPhone 12. G3 repeats the conflict for each host. S3 measures the typed-array J7 before S5 implements typed arrays. G1 can also authorize the expensive tail after measuring a badly failing seam or launch result without acting on it. Give each bar a named machine, build, timing boundary, and gate. For J2, specify the fields the callee consumes so lazy views and Hermes host objects perform equivalent work. Move J7 after S5, state which J2 and J8 outcomes warrant continued investment at G1, and date the single permitted redesign when G1 fails.

## Detail concerns

1. Narrow E1’s four-comparison guarantee to warmed, eligible cached accesses. A first miss still needs lookup, and prototype hits also require checking validity.
2. The hybrid comparison overstates the need for identical representations. A second tier can preserve JavaScript semantics through guards, runtime helpers, and deoptimization. Its engineering cost and limited update reach are sufficient reasons to defer it.
3. Specify a public dispatch operation and budget for queued host tasks, including finalization cleanup. S1 should distinguish a promise job drained before a snapshot from a host task that survives it.
4. Give synchronous host work, collector rescans, and large CoW copies a bounded-work or interruption policy. None of them is bounded merely by checking bytecode fuel. Record the device-class fuel budget with a replay so the failure boundary can be reproduced.
5. J8 should use a fixture whose clean top-level initialization demonstrably produces a launch snapshot. Add a fallback fixture that catches a refused host operation in JavaScript and verify that the attempted build-time evaluation is still discarded whole.

VERDICT: NOT READY

