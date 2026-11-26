# LLP 1189 panel review: xAI

- **Family:** xAI
- **Model:** grok-4.7
- **Invocation:** `grok --single <prompt> -m grok-4.7`, with a ban on shell commands and tools in the prompt
- **Blindness:** the panelist received only the reviewer instructions and the RFC text; it saw no other panelist's review.

## Round 1

- **Date:** 2026-11-26
- **Target:** `llp/1189-exact-rust-js-vm-and-aot-ts-compiler.rfc.md`, sha256 `e47d47eac8a2d44af0a0dd442106f1c882057ba802da739c90e06f28f20ae46c` (uncommitted draft on `feat/explore-js-engine`, base `092fe8472`)

### Review (verbatim)

The direction is right and decisive: one Rust register VM, with typed lowering kept as a later pass over the same bytecode and gated on a real speedup, is a fair rejection of a second semantics and of Bet B as a standalone engine. Dynamic SDKs force JavaScript semantics, TypeScript's unsoundness keeps the guards, and iOS update rules rule out a JIT or native codegen. The sketch (register frames off the native stack, shapes and inline caches, handle-based values, build-time bytecode, a strict profile) matches the four requirements, and the RFC is honest that `RegExp`, `Intl`, and the SDK tail are most of the work.

The design does not yet entail its own headline invariants. A faithful implementation of the snapshot and cap prose can still fail restore, cross-host digest, and containment. The oracles are mostly concrete and fair to QuickJS-NG and Hermes, but the gates leave a band where the bet neither replaces Hermes nor stops, and Phase 2 proves the risky claims only after the heap and the profile have been built the wrong way around.

### MATERIAL concerns

1. **The snapshot is not a closed image of the realm.** E3 copies a page table of 64 KiB arena pages and separately names the job queue, pending host calls, and fuel. Shapes, atoms, interned strings, inline-cache feedback, and the module environment are realm-global and are not in that set. Record views, WTF-8 strings that share plan allocations, and host-backed `ArrayBuffer`s alias memory outside the arenas, with no rule for when an escaped view is promoted or how a checkpoint rebinds those aliases. Restore-equal and the cross-host digest are the reason to build this instead of adopting QuickJS-NG; as specified, reopening a checkpoint can dangle or omit live state, and the explorer fork only works while the original process still holds the foreign bytes. **Fix:** Define one versioned snapshot schema that covers every realm-local table, require arena pages to contain only fixed-width little-endian fields and 32-bit handles, and require any escaping string, record view, or buffer to be copied into arenas before the call returns and before `snapshot`, or stored as a content-addressed reference into the plan image that the checkpoint already records.

2. **Cross-host byte identity does not follow from "64-bit NaN-boxed words" and "canonical NaNs."** `1189/snapshot-digest` requires identical bytes on x86-64, arm64, and wasm32. Rust struct layout still inserts `usize`, padding, and enum discriminants that differ on wasm32; hardware and Wasm `f64` ops differ in NaN payloads unless every operation canonicalizes; mark bits written into object headers during GC dirty shared CoW pages and survive into the digest. **Fix:** Make the page ABI normative (explicit widths, no native pointers, canonical NaN after every numeric op, GC marks stored outside object pages) and digest that encoding, not raw Rust memory. Add a seed that fails if a mark or a non-canonical NaN changes a page the mutator did not write.

3. **The byte cap and the uncatchable limit are each defined in conflicting ways.** E4 says the charge equals capacities the realm requested, that a counting allocator must match that charge byte for byte, and that resident memory may sit at the cap plus 8 MiB. Those three cannot hold once 64 KiB chunks, CoW page copies, UTF-16 indexes, the VM stack, or GC mark stacks exist. Over-cap behavior collects before terminating, but collection itself allocates, so a limit failure can abort inside GC with no intact snapshot to restore. "try cannot catch" does not say whether `finally`, iterator close, or `using` disposal run; if they run they can loop past the fuel cap, and if they do not, a fuel failure is not the language semantics the differential oracle compares against. **Fix:** Publish one equation — committed bytes, including arena slack, indexes, stack, and pages made private by CoW, with a reserved GC margin inside the cap — and state that a limit termination unwinds without user `catch`/`finally`, using only engine-owned cleanup. Point the containment bar at that equation.

4. **Q1 breaks the determinism the rest of the RFC decides.** The recommendation is platform `Intl` where a public formatter exists and pure Rust elsewhere, at confidence 55. Platform formatters differ by OS, so the same module leaves different strings and different snapshot digests on the hosts named in `1189/snapshot-digest`. `Date.parse` of non-ISO strings is implementation-defined, so "settle a differential disagreement from the specification" has no answer for a large class of results. **Fix:** Decide, before acceptance, that `Intl` and `Date` formatting/parsing are pure Rust with data sliced at build, and that implementation-defined ECMAScript cases are an explicit Exact profile table. Narrow E3 only if that table says so.

5. **The gates do not partition the outcome, and Phase 2 proves the risky claims too late.** Replacement demands a 1.3× geomean plus size, memory, containment, 95% Test262, and the SDK matrix. Abandonment fires only after `async`, generators, and `RegExp`, and only if the geomean is below QuickJS-NG or zod 4 and `effect` do not run. Anything in between — including a slice whose snapshots diverge, or an engine that is 1.1× QuickJS and over the size cap — neither ships nor stops. Inside the slice, arenas and builtins land in S3–S5, while charging and CoW are retrofits at S7–S8. The profile ban on computed `globalThis[x]`, plus `Function.prototype.toString` and async generators, is what will decide whether zod and `effect` can run, and it is checkable when the parser exists, but the matrix is not an S1 exit. **Fix:** Add slice gates that stop or redesign before the tail if S8's digest/restore fails or J1 is slower than QuickJS-NG. State that missing the replacement bars after the named tail is abandonment unless a single dated re-measure is recorded. Make "bundle the SDK matrix and list every E6 refusal" an S1 check, and build the heap as refcounted pages with charging on from the first allocation.

### Detail concerns

1. Objects have no dictionary-mode fallback, so a megamorphic transition tree can grow without bound inside the cap. The realm-wide cache after four shapes is still a hash lookup; `1189/register-ic` should say "no shape-tree walk" if that is the real bar.
2. Fuel is checked on back-edges only, so a basic block overruns the budget. Builtin costs need a normative table in UTF-16 code units (or Unicode scalar values), not an ambiguous "code unit," and a posted host call must not burn fuel while it waits.
3. The answer path when an object does not have the declared shape is unspecified, as is record-view identity across copy-on-write promotion.
4. The launch snapshot is not versioned against the VM page ABI, so an engine update and an over-the-air bytecode bundle can disagree. Build-time top-level evaluation also needs the same fuel cap so a package cannot hang the build.
5. The Test262 harness list is too small for the Promise, `RegExp`, and `Proxy` directories behind the 95% bar. Pin the denominator as the filtered test ids for a named revision, and predeclare how implementation-defined cases are scored.
6. J8 does not fix the module, so a heavy top-level makes "faster than Hermes on an iPhone 12" automatic. The throughput geomean can hide a weak `RegExp` behind J1. J2 is measured only against `exact-js`'s own JSON seam.
7. Async generators and `for await` are absent from the tail table, though the realtime and GraphQL matrix entries need them. `structuredClone` is a large algorithm listed as one host global. CommonJS-to-module conversion is assumed to happen in the bundler and should be stated, with one CJS package in the matrix.
8. W7 tests generator and `try`/`finally` control flow in the slice while the closing paragraph says Phase 2 builds no generators. The syntax and VM ceilings (4,500 and 6,500 lines) are tight enough that Promise, `Map`, and inline caches will pressure the slice into cut semantics.
9. `WeakRef` and `FinalizationRegistry` cleanup is "at allocation counts" without a rule for how those jobs interleave with E9's microtask drain. That ordering is observable and must be in the profile table the differential harness uses.

VERDICT: NOT READY


## Round 2

- **Date:** 2026-11-26
- **Target:** `llp/1189-exact-rust-js-vm-and-aot-ts-compiler.rfc.md`, sha256 `7124132a6cadf365a8dc004ed19f5a2478f63ac393963622551f2c2abc873060` (revised draft after Round 1)
- **Blindness:** received only its own Round 1 review and the revised RFC; saw no other panelist's review.

### Review (verbatim)

The revision is decisive and mostly sound: one Rust register VM, with typed lowering kept as a later pass over the same bytecode and gated on a measured speedup, is a fair rejection of Bet B and of a second semantics. Intl, Date, the charge table, limit unwind, page ABI, and Phase 2 order now match the invariants they are meant to enforce, and the gates finally partition continue, one re-measure, and stop. The snapshot and the door still contradict the claims that justify the engine. An encoded checkpoint omits state the limits account for, and a fork's generation is defined so the completion replay the explorer requires is refused. Those two gaps are enough to hold acceptance.

## Round 1 MATERIAL concerns: status

1. **PARTLY RESOLVED.** Realm tables, the little-endian page ABI, and content encoding for record views and host buffers are now specified. Shared string bytes are still outside that content rule, and charged UTF-16 indexes are still omitted from the encoded snapshot.
2. **RESOLVED.** The digest is over a pointer-free page encoding, marks sit outside those pages, NaNs are canonicalised when they become values, and S1 checks that on x86-64, arm64, and wasm32.
3. **RESOLVED.** One canonical charge table, a separate overhead bound, a GC reserve that rescans rather than allocating, and a limit unwind that runs only engine-owned cleanup.
4. **RESOLVED.** `Intl` is pure Rust with data sliced at build, `Date.parse` and local time are profile answers, and the differential harness scores by that table.
5. **RESOLVED.** G1 and G2 each end in continue, one dated re-measure, or stop, and the charged copy-on-write heap is S1, before the parser.

## MATERIAL concerns

1. **The encoded snapshot still drops state that E4 and E5 account for.** UTF-16 indexes are charged to the realm, and building one spends the running call's fuel, but they are defined as caches outside the encoded snapshot and are only rebuilt on a later indexed access. An in-memory fork keeps the live index pages; a reopened checkpoint does not. `1189/restore-equal` compares answers and effects, and the fuel oracle compares fresh hosts, so neither fails when a continuation near the cap succeeds in the original realm and dies after restore. Strings have the same hole from the other side: pass-through text may share a plan allocation, while the content rule names only record views and host buffers. Pages may not hold a native pointer, so those bytes have no legal place in the encoding. A primitive string read out of a view and stored in the heap can restore as a dangling or empty string. **Fix:** Put every charged byte in the versioned encoding, or rebuild existing indexes inside decode, charge that rebuild to the snapshot, and drop the source realm's indexes at the turn boundary so source, fork, and restore start the next turn identical. Add shared string bytes to the same content rule as record views and host buffers. Make S1 assert that `charged_bytes()` and `fuel_spent()` match across those three on one continuation trace.

2. **The generation check refuses the fork replay the snapshot is for.** A fork is a new realm generation, pending requests keep the generation of the realm that issued them, and `deliver` refuses a completion from another generation. Section 5.9 and S1 require a fork and a restore to replay recorded completions, including two completions on one capability in reverse order, without sending the host call again. A completion stamped with the pre-fork generation fails the door on the fork. Retargeting it to the fork's generation breaks the rule that the stamp is the issuer's. **Fix:** Specify that a fork copies the pending-request table, that each copy is deliverable once to that fork under the fork's generation, and that "ended" is per realm. The completion that is refused and spent is one whose request is not pending on the target realm. A limit retirement bumps the generation so late completions for the retired realm miss. Make that the S1 generation seed.

## Detail concerns

1. Name the canonical quiet-NaN bits in the page ABI so wasm32 and arm64 cannot each "canonicalise" to a different payload.
2. State the size-class sequence that makes 1.25× plus 256 KiB feasible. Point the containment probe at the per-realm counting allocator. Copy-on-write pages stay on the snapshot holder's books.
3. `queueMicrotask` has to enqueue on the realm's microtask queue. Implementing it as an `ibex2` host service turns microtasks into host turns and changes `Promise` ordering.
4. Put `Math.random` and `crypto.getRandomValues` in §5.11 as one pinned PRNG of the session seed.
5. The only named guard form is `typeof window !== "undefined"`. List the feature-detect forms that are admitted, and make S2 report every refusal on the SDK corpus, including the packages that produced the 83 banned-global errors, before S3.
6. One `Intl` locale has no size bar, so a formatting app can pass G3 with data larger than the core the gate measures. Give that line a number.
7. `1189/byte-cap` says a past-cap allocation fails the running call alone. E5a then retires the realm. Align the property with E5a: the process and other realms survive, and this realm does not.
8. J2 and J8 are specified "on the iPhone 12" while G3 requires every bar on the host being replaced. Say which numbers are per-host measurements and which are mobile-only.
9. The conformance escape "no more failures than the better baseline" should be limited to the same test ids. Otherwise a weak directory passes because a baseline is also weak.
10. A shared host buffer needs an exclusivity rule across the module thread and the host. The first write copies, and the host may not touch those bytes while a realm still shares them.
11. A wall-time backstop hit should be recorded as a fuel-table bug, distinct from `limit: fuel`, so a slow device cannot again fail a call the fuel budget accepted.

VERDICT: NOT READY

