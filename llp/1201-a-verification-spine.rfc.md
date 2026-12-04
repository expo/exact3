# LLP 1201: A verification spine: five interfaces shared by the verifier, the data layer and the core rewrites

**Type:** RFC
**Status:** Draft, 2026-11-29
**Systems:** `plan/`, `contract/`, `model/`, `explore/`, `session/verify/`, `store/faults/`, `data/actor-api/`, `engine/api/`, `engine/core/`, `engine/core-plan/`, `engine/core-engine/`, `js/vm-api/`, `js/vm/`, `js/bridge/`, `js/admit/`, `js/api/`, `js/runtime/`, `layout/`, `game/physics/`, `toolchain/`
**Related:** LLP 1196 (D1 to D5, §2, §4, §5.2, §7), LLP 1196.000 (§3, §4.1), LLP 1192 (D1 to D3), LLP 1194 (D1, D2), LLP 1198 (D3, D5), LLP 1189 (D1, D4 to D7, D9, §2, §5, §7, §8, §9, §11, §12), LLP 1190 (C1, C2, C3, C4, C5, C6, C7, C9, C10), LLP 1186 (E3, E8, E11, E12, §5.4, §7, §9), LLP 1188 (D3, D7), LLP 1187 (D6), LLP 1172.024 (V2, V13, V14), LLP 1172.005 (E11, E12, E14, E17, E20), LLP 1172.026.005, LLP 1177 (§8), LLP 1177.010 (W1, W2, W7, W10), LLP 1183.008.002, LLP 1203 (D1), LLP 1203.000, LLP 1207 (D4); P3, P9, P11, P12, P13, P14, P15, P16, P17
**Scope:** Five shared interfaces and the amendment each cited LLP owes. No plan, gate, budget or order of work of any of them.

## Properties

| Id | Statement | Check | Status |
|---|---|---|---|
| `1201/one-shape-source` | A source's bindings, typed layouts and wire frames name its shape by the digest of its declaration, every single edit of a declaration changes that digest, a binding whose digest differs from the plan's is refused by source name before any call, and an answer whose lowered type differs from the plan row, or whose inactive variant fields, found by the tag's slot range in the row, are not at their typed zero, fails its call by field path (S1). | — | unmeasured |
| `1201/joint-canonical-state` | In each owner's fixture domain every two states whose canonical projections are equal agree on every outcome and stay equal under every schedule continuation to the stated bound, the projection with any one classified member left out fails that check, the pairs S2 names project equal, and a walk that reaches an owner without a projection reports `Tested`, whether or not it merges (S2). | — | unmeasured |
| `1201/one-schedule` | One schedule file replays to the same outcomes and joint projection on every run, process and target, each step's outcome is the one its subject's oracle prescribes for that state and step, and every counterexample that `explore`, `explore-engine`, `explore-runner` and `store/faults` keep, and every scenario of `data/actor-api/tests/explorer.rs`, replays from a file of the one grammar to the same finding (S3). | — | unmeasured |
| `1201/tier-derived` | A source's tier is derived for that source alone from its lifetime, its state and the grants it reaches, a walk memoizes a source only when a check establishes each of the three and reads the memo only after every admission the uncached call makes, and a fact the derivation cannot see is printed on the receipt as an assumption (S4). | — | unmeasured |
| `1201/receipt-executors` | A receipt names the configuration each claim ran on, and a claim's verdict holds for another configuration only where the two are equal in everything its observations read, or on the traces where the claim was checked and a named equivalence record found equal every observation the verdict reads, a held verdict crossing as `Tested` and a falsified one as falsified, and is otherwise `not-run` with `coverage: incomplete` (S5). | — | unmeasured |

## Summary

Verification stops at an app's data logic. LLP 1196, with LLP 1192 and LLP 1194, makes a Contract program verifiable: exact-state exploration, typed ids and payload enums, static footprints, certified linear checks, protocol predicates and receipts that state their evidence. It models a Rust or TypeScript data module by its protocol (D4) and leaves the module's heap outside the exact state (D1a item 2). Six moves carry verification into that logic: generated bindings; effect tiers; deterministic simulation with faults; one joint exact state over UI, actor and store; contracts with fuzzing and cross-target parity; and isolation and migration checks.

Those moves meet five rewrites of core systems at the same state owners, seams and evidence: LLP 1186 (layout and text), LLP 1187 (GPU executors), LLP 1188 (rigid-body physics), LLP 1189 (a JavaScript VM) and LLP 1190 (the engine core). This document fixes the five interfaces they share. For each it names the producer, the consumers, what exists, the amendment each LLP owes and the check. It schedules no work and merges no plans. Each rewrite keeps its own gates. If one stops, its state owner stays `opaque` (S2) and the other interfaces stand.

Each interface is a rule and a check. Where a decision names members (the state a projection carries, the steps and setup of a schedule, the facts behind a tier, the elements of a configuration), the names are those known at this commit, each with its file, and the list makes no claim to be complete. Completeness is what the section's check establishes, to the bounds that check states. The owner of each amendment carries its list as code under that check.

What the tree shows, which the decisions rest on:

1. **The exact-state merge is closed over five crates of one engine.** `runner/`, `engine/interim/`, `engine/host/`, `scene/` and `kernel/` supply `canonical()` (LLP 1196 D1a), and `session/verify` walks `engine/interim` alone: the constructor a host hands it returns `Interim` (`session/verify/src/lib.rs`, `Built::Host`). LLP 1190 retires three of the five (`engine/interim`, copied `runner/`, copied `kernel/`) once its corpus has migrated and its gates pass, and requires that a core product's dependency closure reach neither `exact-runner` nor `exact-kernel` (C7; Slice 1). That requirement is unmet for the engine adapter: `engine/core-engine` depends on `exact-kernel` and on `engine/core-link`, which depends on `exact-kernel` and `exact-runner`, and `engine/core/tests/dep_gate.rs` checks `exact-core` and `exact-core-http` only. `hello` is the first plan that may move to the core (LLP 1190, Phase 2) and the first app granted `Exhaustive` under the merge (LLP 1196 S0). A plan the build selects the core for is walked on the other engine. Walked on the core, it reaches owners with no projection, so by LLP 1196 D1a item 4 no claim of it is `Exhaustive` there (LLP 1190 C10; LLP 1196 §7, question 3).
2. **Exploration needs a canonical projection and deterministic replay from each state owner, not image bytes** (LLP 1196 D1a; LLP 1172.024 V14). LLP 1189's image is equal for equal histories and is not such a projection (§5.3).
3. **Schedule steps are declared in five places**: `model/src/protocol.rs` (`Command`, which `explore/` drives); `store/faults` (`Step` and its crash-image choices); `data/actor-api/tests/explorer.rs` (LLP 1192 D1.5's schedules as test code); `session/verify`'s world, with LLP 1196 D4's bounded reorder; and `engine/core-engine/tests/comparison/replies.rs` (the core's reply comparison).
4. **A verifier run and a shipped app can differ in executor on three layers.** The plan engine is `engine/interim` or the core, selected per plan at generation (LLP 1190). A data module runs as native Rust, in thin Hermes (the provisional default) or a small C interpreter (the interim and CI backend; LLP 1198 D5), in a browser's engine on the web, or in `exact-js` (LLP 1189), which no product links. Layout runs in the copied kernel's solver, in the core's own solver on the 1/64 px grid, in the `layout/` solvers, or in a browser, selected per plan by the generated registry (LLP 1186 §9; LLP 1190 C10).
5. **LLP 1189 §9 records a stop.** G1 failed its re-measure after the one redesign pass: the engine stops as the replacement for Hermes, the snapshot (E3) and deterministic fuel (E5) are given up for the native engine, and G2 and G3 do not open. §12 converts the VM in place, with stages D1, O1, C1 and F1 built. This document uses `exact-js` only as a verification executor, which no product links. §9 gives it no such role, so no one owes an amendment to LLP 1189 until §9 gives it one (Q1). Each such amendment below is marked *conditional*.

## 1. Where each move lands

| Move | Rests on | Already in an LLP | New |
|---|---|---|---|
| 1. Generated Rust and TypeScript bindings | S1 | LLP 1189 D5, §5.2; LLP 1190 C6; LLP 1196 D2 | The generator; one shape digest |
| 2. Pure, deterministic and external tiers | S4 | LLP 1192 D1.1, D1.3, D3; LLP 1198 D3; LLP 1189 §5.3, §5.8 | The tier derived for each source from lifetime, state and reached grants; the refusing door offered to hosts (conditional) |
| 3. Deterministic simulation with faults | S3, S4 | `model/`, `explore/`, `store/faults`; LLP 1192 D1.5; LLP 1196 D4 | One file grammar; an actor and, conditionally, a realm as subjects |
| 4. Joint exact state over UI, actor and store | S2 | LLP 1196 D1a; LLP 1172.024 V14 | Projections for the core, the actor door, a collection and, conditionally, a realm |
| 5. Contracts, fuzzing, cross-target parity, proof | S1, S5 | LLP 1196 D4, D3b; LLP 1189 §7 | An input generator from shapes; parity as an equivalence record of S5 |
| 6. Account isolation and migration checks | S2, S3 | LLP 1192 D1.4 (epoch fencing); LLP 1188 D7 as a pattern | Their own documents (§5) |
| The visual oracle gap | S5 | LLP 1186 §7; LLP 1196 D5b | `layout/` as a hostless geometry executor (Q3) |
| A wider certifier, id symmetry on real apps, the rest of lowering validation | None | LLP 1196 D3b, D2a, D5a | Independent of the rewrites |

## 2. Decisions

Each decision states the interface, what establishes its completeness, who produces and consumes it, what each LLP has, what changes, and the check. This document governs no path. Each amendment lands in its own LLP, in the change that builds it.

### S1. One source of shapes

**Interface.** A source's argument and answer shapes are declared once, in `app.contract` (`source name(params) as shape T`). The Contract compiler derives three things from that declaration:

- *The plan row.* One row of the plan's `sources` table: `name`, `params` and `ty`. Its types are lowered. `Id<T, string>` is a string and `Id<T, number>` a number, so the row does not hold the entity `T`. A payload `enum` is one record: field `$`, a string enum of the variant names, then every variant's fields, the inactive ones at their typed zero (`contract/lower/src/tagged_enums.rs`). The row holds, for each tag, the range of slots its variant owns, so the row alone says which slots are inactive under a tag.
- *The shape digest.* SHA-256 over the declared shape, not the lowered one: field names in declared order; each field's type, with an id's entity and carrier and a string enum's values in declared order; each variant's name and payload in declared order; list maxima and optionality; recursively. A wire frame, a bytecode artifact and a binding each name a shape by this digest.
- *The bindings.* The Rust trait and the TypeScript interface that an app's data module implements, generated from the declared shape, each carrying the digest.

The plan row is the input to the run-time check of an answer at the seam and to the typed layout the VM builds before the first call. The declared shape is the input to the bindings, the digest and the generator of test inputs.

Each layer distinguishes what its input holds:

| Layer | Reads | Refuses | Cannot refuse |
|---|---|---|---|
| The Rust build | The generated trait: a newtype for each id entity, an enum for each payload enum | A misspelt source name; one entity's id where another's is declared; a variant the declaration lacks; a field of the wrong type | A wrong string made into an id at ingress |
| The TypeScript build | The generated interface: a branded type for each id entity, a union discriminated on `$` | The same, in code that keeps its types | Anything behind a cast or `any` |
| Load of a binding | The binding's digest against the plan's | Any difference of declaration: entities exchanged, a string enum's value changed, a variant dropped, fields reordered or renamed | Nothing about a value |
| The seam at run time | The row's lowered type | A wrong kind, a record of the wrong length, a field of the wrong lowered type, a list past its maximum, a tag outside `$`'s values, a slot outside the tag's range not at its typed zero, a non-finite number, each by field path | Two ids of one carrier exchanged; two fields of one lowered type exchanged |

An id's entity is therefore a property of generated code at build and of declarations at load. No run-time check of a value sees it. Field order is a property of the declaration alone: a Rust initializer and a TypeScript object literal name their fields, and the bridge reads an answer by its layout's named slots, so the order of keys in a literal is not observed.

**Completeness.** The digest is complete when every edit of a declaration changes it. Two things establish that. The digest function matches the compiler's checked type without a wildcard arm, so a new form of type does not compile until it is hashed. And a check applies every single edit to each declaration of a generated family (a field renamed, two fields reordered, a field's type, an id's entity or carrier, a string enum's value, a variant's name or payload, a list maximum, optionality) and requires a different digest. The table's last column is the known set of differences no layer refuses; the check's passing controls pin each.

**Produces and consumes.** The Contract compiler produces the row and the digest. The binding generator (new, in the toolchain) reads the compiler's checked declaration. `js/bridge`, the core's settlement, the actor passthrough and the input generator consume the row and the digest.

**Exists.**

- LLP 1189 D5 and §5.2: values cross by declared shape. An answer is read slot by slot, each field checked against its declared type, and a mismatch fails the call by field path. `start_call` takes `arg_shapes` and `answer_shape` (§8). `1189/no-json-seam` holds. D4.1 states one hidden class per record type the `sources` table declares. `js/vm/src/views.rs` builds a typed layout per declared shape: a record's layout holds the hidden class its sequence of keys reaches and a layout for each field, so `{x: number}` and `{x: string}` share one hidden class and differ in layout.
- LLP 1190 C6: an app source's answer is checked against its target's type at settlement, before anything is reserved or staged. A mistyped answer is spent with `CommitRefused`. Admission refuses a row declared unlike its source (`resources.signature`, `send.signature`, `fetches.signature`).
- `plan/src/value.rs`: `Value::conforms` checks a record by position, each slot against its own type, a list against its maximum, and a string type with listed values by membership. It does not compare an enum record's inactive slots with its tag. Contract's own constructor writes them at their typed zero. `contract/types/src/tagged_enums.rs` names each slot `Variant__field` and computes each variant's offset (`enum_variant_offset`); the plan's type row holds the names and no range. A name may contain `_`, and nothing refuses a collision: `A(b__n: number)` beside `A__b`, and `A` beside `A__b(n: number)`, lower to one row with the tags `A` and `A__b` and the slot `A__b__n`, and a 7 in that slot under tag `A` is valid in the first declaration alone.
- LLP 1192 D1.4 specifies that the store worker verifies `Value::conforms`, the decode budget and list maxima before a write. `data/actor-api` takes the payload check as a validator its caller supplies, and its test fixture accepts any non-empty UTF-8. Frames carry a 32-bit `shape_id` (`engine/wire/tables/actor_v2.toml`).
- LLP 1196 D2: `Id<T>` with a wire carrier per site, and payload-bearing `enum` lowered to a tagged `Value::Record`, on the web to `{ $: tag, ... }`. D4: optional `response_predicates` on module and actor schemas, those marked `admission` checked at `deliver`. D3b: `requires` on actions and components, erased and discharged at call sites.
- Missing: generated bindings. On the Hermes path the native adapters of `js/value` hold `serde_json` values (LLP 1189 §2). LLP 1189 interns layouts in artifact order (§8) and LLP 1192 does not say what a `shape_id` identifies, so a shape has two identities and neither is its declaration.

**Changes.**

- LLP 1196 D2 defines the shape digest, and states how `Id<T, number>`, `Id<T, string>` and a payload `enum` appear in a binding: in Rust a newtype and an enum, in TypeScript a branded type and a union discriminated on `$`, each a view of the one lowered record. A binding exposes the active variant's fields only and writes the inactive ones at their typed zero. D2b's lowering puts each tag's slot range on the enum's type row, as `enum_variant_offset` computes it, and the seam checks every slot outside the tag's range against its typed zero, so an enum value has one record, the one Contract constructs. No check recovers a variant from a slot's name. The compiler refuses a declaration whose lowered slot names collide, such as `A(b__n: number)` beside `A__b(n: number)`.
- LLP 1189 §5.2 (conditional) gains the row for a payload enum: one declared record type and one typed layout, with `$` checked as a string enum and the inactive fields checked against the tag. D4.1 counts typed layouts, not hidden classes. D4 otherwise stands as written. The generated TypeScript types are D4.1's plan-declared shapes at the seam. They do not make annotations inside a module sound, so D4.2's guards and its prototype still decide any lowering inside a module. §8's artifact names each layout by its digest.
- LLP 1192 D1 states that a `shape_id` stands for a shape's digest, exchanged when a stream opens, and that a grant's `permitted_shape_id` binds that digest.
- A postcondition on a source's reply is a `response_predicate` (LLP 1196 D4). No keyword is added (P17).
- A source has no precondition. LLP 1196 D3b admits `requires` on actions and components only, `SourceDecl` has no such clause, and no resource or send site discharges one. A source assumes nothing of its arguments beyond their shapes. A guard on what is passed is a `requires` on the calling action, and it discharges nothing inside the source.

**Check.** One source with an `Id<Note>` argument and an answer holding an `Id<User, string>`, a string enum, a payload enum `Clean` or `Editing(n: number)`, and a bounded list. Each seed (W1) names the layer that refuses it:

- A misspelt source name, an `Id<User>` passed where an `Id<Note>` is declared, and a constructed variant the declaration lacks each fail the Rust build and the TypeScript build.
- Every single edit of the declaration changes the digest, `enum<"ok","fail">` against `enum<"ok","error">` among them. A binding generated from the edited declaration is refused at load by source name, on every carrier: Rust, the Hermes path, the web worker and, conditionally, `exact-js`.
- An answer with a field of the wrong lowered type, a list past its maximum or a tag outside `$`'s values fails at the seam by field path, on every carrier. So does a `Clean` whose inactive `Editing__n` slot holds 7, set after the binding was generated.
- For `A(b__n: number)` beside `A__b`, a 7 in slot `A__b__n` under tag `A` is accepted. For `A` beside `A__b(n: number)`, whose names and types lower alike, it is refused, by the range. `A(b__n: number)` beside `A__b(n: number)` does not compile.
- Two controls pass, and pin the limit: an answer whose string id belongs to another entity is accepted at the seam, and an object literal with its keys in another order is accepted.
- The bridge holds one typed layout for each record type of the plan, a payload enum counting one. `{x: number}` and `{x: string}` may share a hidden class, and each layout refuses the other's value.

### S2. Canonical state is a projection at a joint boundary

**Interface.** Every state owner a walk can reach supplies a canonical projection at a joint boundary, under LLP 1196 D1a's rules. The joint state is the tuple of projections with the world's queued answers. `session/verify` merges two joint states only when their tuples are equal bit for bit. Two obligations bind every projection:

- *Sound.* If two joint states project equal, every schedule suffix over S3's alphabet gives the same outcome at each step from both. An outcome is what a step returns across a door: a verdict, a settled answer or failure including a limit failure, the operations posted with their arguments, a published revision, the rows a store holds. Two outcomes are compared under the projection's renaming of tickets, request ids and scene ids.
- *Merging.* Each pair the check names projects equal. A projection that never merges is sound, and a constant one always merges, so each obligation is stated and checked apart.

One rule gives soundness, and it is D1a's: a field is renamed, reduced to a relation or left out only when every later reader of it reads what the projection keeps. A counter, a number, a capacity or a meter with any other reader is `included` raw.

A joint boundary is a point where the engine has no open turn and an empty input queue, each realm is between turns with an empty microtask queue, each actor has no store call in flight and each store has no open batch. A realm's queued host tasks and pending calls, and an actor's strict effects between their stages, are state at a boundary and are projected.

This adopts one half of LLP 1172.024 V14: two sessions that reach one state by different orders hash equal, independent of allocation order and visit ids. It does not discharge V14's cost half, a hash kept in time proportional to a commit's writes and a fork that costs what it later changes (LLP 1196 D1a item 3 and §4 item 1). A projection is a comparison form and is never restored from. A walk returns to a state by replay from launch (LLP 1196.000, Summary item 1), or by a fork where every reached owner has one.

**Completeness.** A list of fields in prose does not show that a projection is sound: the next field with a reader is found by reading the code. Four instruments establish it, and an owner's amendment carries its classification as code under all four. An owner whose classification is not under them is `opaque`.

1. *Totality.* The projection destructures every struct it reads without `..` and matches every record kind without a wildcard arm, so a new field or kind does not compile until it is classified. The closed table of statics and thread-locals covers every crate the walked owners link, not five named crates.
2. *Continuation.* In each owner's fixture domain, every two states reachable within a stated bound whose projections are equal are continued with every step the alphabet offers, to a stated depth. Each step's outcome, and the two projections after it, must agree. The check is exhaustive within its fixtures and bounds and establishes nothing beyond them; the receipt prints both.
3. *Seeded omission.* Each `included` member has a seed: the projection with that member left out, two states that differ only in it, and a suffix that reads it. The continuation check must fail the seeded projection.
4. *Replay.* The same path gives the same projection and outcomes twice, after an unrelated walk, and in a fresh process. A difference names an input the owner reads from the process or the system. Replay finds an input that varies between runs and no other; one that is stable on a host is found by S5's check of host doubles.

In an app's walk LLP 1196 D1a's sampled replay of merged states stays the backstop. A failure there shows an omission; a pass does not show completeness.

**Produces and consumes.** Each state owner produces its own projection: the crates of the engine the walk runs, the actor door, a collection, and conditionally a realm. `session/verify` consumes them and does only renaming, ordering, hashing and comparison (LLP 1196 D1a).

**What exploration needs from an owner** (LLP 1196 D1a, by item):

1. A total classification. Each field is `included`, `derived`, `boundary-invariant`, `excluded` or `opaque` (item 1).
2. Renaming where every reader reads a relation. A stored stamp is its validity relation to its counter, tickets are renamed preserving order, and an interned handle is projected by content. A counter with an uncovered reader is included raw (item 1).
3. Exact values. A number keeps its binary64 bits, `+0` and `-0` distinct. Lookup is by a 256-bit hash, with exact bit-level equality on every bucket hit (item 3).
4. No process state outside one closed table (item 1).
5. Replay determinism. The same path gives a byte-identical projection, also after an unrelated walk in the process (seeded check iv).
6. A falsification backstop: sampled merged states are replayed and compared (item 3).
7. An honest default. An owner without a projection is `opaque` and a walk that reaches it stays `Tested` (items 1 and 4). Module heaps, native handles and live subscriptions are outside checkpoints and forks (item 2).

It does not need image bytes, a restorable form or a cheap fork.

**Exists.**

- *Runner path.* LLP 1196 D1a; `1196/exact-state-merge` holds. `Evidence::of` grants `Exhaustive` to a walk that is not cut and either merged nothing (`Merge::Path`) or merged under `Merge::ExactState` without degradation (`session/verify/api/src/lib.rs`). D1a item 4 grants `Exhaustive` in either mode only when no `opaque` member was reached and every state-owning crate is classified. The code tests that under `Merge::ExactState` alone: the walk records a reached `opaque` member only in that mode (`session/verify/src/walk.rs`), and `Evidence::of` reads the record only there. D1a's statics gate scans the five crates.
- *Core.* LLP 1190 states no projection. C5 gives two things a projection needs: refusal restores membership and allocation identity exactly, and monotonic clocks and dedup marks are outside the rollback image, with issued numbers burned on refusal. C5 also asks that the canonical state observation under `kernel_bytes` be preserved. Slots are addressed by slot and generation and reused after acknowledgement (C1), so a slot number records the order of removals. The engine a host constructs is `CoreEngine` (`engine/core-engine/src/lib.rs`). It holds an `exact_core_plan::Session` (`engine/core-plan/src/state.rs`), which holds the `CoreSession` (`engine/core`) beside a clock, the mounted sites and the plan state. `Session::retained` prints, in development builds, what the plan session keeps beyond its slots as text two sessions of one state agree on.
- *JavaScript realm.* LLP 1189 §5.3 gives `snapshot`, `fork`, `encode` and restore at a turn boundary. The encoded image is a serialisation, in a fixed order, of every live page, large record, free list, the collector threshold, the realm tables, the pending call tables, queued host tasks and session inputs. It records page frontiers, occupied slot prefixes and free-list order (§8), and the realm's state includes its fuel counter. Property descriptors, accessors and integrity flags are records of their own (image version 6), and weak associations are rows of a realm table apart from the objects (`js/vm/src/lib.rs`, `weak`). A snapshot or a fork reserves its bytes against a holder budget the session shares (`js/vm/src/heap.rs`, `reserve_holder`). After stage H1 the image holds the handle table and the arena words (§12.3). `1189/snapshot-digest` is SHA-256 over the encoding. The encoding records allocation state, so two histories that reach one state need not encode alike, and LLP 1189 does not say they do. The table below sets it against the seven needs.
- *Actor door and collections.* LLP 1192 D1 defines the actor contract in `data/actor-api/`, where the strict-effect state machine and the actor door are plain values; it has no projection. `store/collection-slice/` (`exact-store-collection`) is retired per LLP 1207 D4 (effective-row overlay and durable outbox moved above the collection into `sync/` by LLP 1203 D1, rekey is not needed while keys are drawn on the client per LLP 1203.000, secondary orders and counted prefixes are not owed by `store/collection` per LLP 1203 D1, and the resident bound is deferred). `store/collection/` (`exact-collection`, LLP 1172.026.005) is the single collection crate; this document assigns it no projection.
- *Physics.* LLP 1188 keeps one saved representation for checkpoint, fork, save and migration, and a load followed by a save reproduces the saved bytes (`1188/edited-continuation`). It does not state that two creation orders save alike. It supplies no projection.
- *Boundaries.* Each document defines its own: LLP 1196 D1a asserts quiescent values at a merge boundary; LLP 1189 §5.3 allows a snapshot only with no frame running and an empty microtask queue; LLP 1190 C5 holds one writer from admission to commit or refusal. None defines the joint one.

| Need (LLP 1196 D1a) | LLP 1189's image |
|---|---|
| 1. Total classification | None. One encoding holds content, meters and allocation state together. |
| 2. Renaming | None. Handle numbers, free-list order and request ids are written as minted. |
| 3. Exact values | Yes: every NaN is one quiet NaN and `-0` is kept (§5.3). |
| 4. No process state | Yes: nothing is process-wide and mutable (§5.3). |
| 5. Replay determinism | Yes on one target: on its checked replay, answers, charge and fuel match across the original, a fork and a restored realm (`1189/restore-equal` holds). Across the three targets `1189/snapshot-digest` is unmeasured. |
| 6. Falsification backstop | The verifier's own. A fork shortens its replay. |
| 7. Honest default | A module heap is outside a fork (V14), and stays so on Hermes, on the small C interpreter and in a browser. |

**Changes.** Each amendment below carries the members known at this commit. The amendment's code is the list; the four instruments decide whether it is complete.

*The core.* LLP 1190 gains a property: the core's state owners supply `canonical()` under D1a and the four instruments. The owners are `CoreEngine`, the plan session it holds and the `CoreSession` that session holds. `engine/host/` and `scene/` keep the projections they have. Each of the three destructures its struct without `..` and composes the projection of the one it holds. A member behind `dyn` or `Any` (the work book, a region's program and its kept rows) is projected by the link that made it, through a function the generated links carry in verify builds only, or is `opaque`.

`CoreEngine`'s fields at this commit (`engine/core-engine/src/lib.rs`) are `plan`, `viewport`, `links`, `measure`, `column`, `session`, `url`, `queue`, `receiver`, `turns`, `clock`, `scene`, `reply_epoch`, `generation`, `sites`, `numbers`, `last`, `entries`, `publication`, `held`, `seed` and `check`. The known class of each:

- `included`: `url`; `scene`, `last` and `publication`; `numbers`; `entries`.
- `included`: `viewport`, a width and a height (`Constraints`). `open` lays the plan out at it, and `resize` compares its argument with it and does nothing when they are equal. After `open` the session holds the geometry and a take does not read the field.
- `included` raw: `generation`, and the stamp and generation of `reply_epoch`. `generation` is written into the header of every published revision (`publisher.rs`), and a completion is compared with the reply epoch's values and answers `StaleGeneration` on a mismatch (`engine/api/src/reply_authority.rs`). `reply_epoch` is held only for a plan that needs data. Both are minted from the process-wide counter `NEXT_CONSTRUCTION`, the reply generation through a randomly keyed hasher, so two fresh constructions differ in them with no capability outstanding. The counter is a row of the statics table. Under a schedule both are a function of the setup's seed and the construction's ordinal in the file (S3), so a replay mints the same values and two replays of one path merge.
- `included`, in native builds: `receiver` (`submit.rs`). Once it is captured, a posted shown or native event answers `WrongSession`. Its refused list and composing text are included with the flag, and its epoch is the reply epoch.
- `boundary-invariant`: an empty `queue`.
- `excluded`: `turns`. `CoreEngine::record` appends one in call order for each dispatched input (`run`), each open, each delivered reply and each submit; `post`, `sync`, `resize`, `take_revision`, `acknowledge` and `refuse` append none. A projection that held them would keep two orders of independent calls apart, and LLP 1196 D1a excludes `Interim.turns` for that reason. `held` is a development counter of native builds.
- `clock` is a callback the host installs (`Deadlines::live_clock`), sampled inside a press, a text action and Back (`input.rs`, `routing.rs`). Under a schedule it answers the schedule's clock (S3), whose value the projection includes.
- Fixed for the walk and printed on the receipt: `plan`, `links`, `measure` and `column`; and `sites` (`publication.rs`), built from the plan at construction, whose flag for a submit handler makes a posted submit answer `WrongSession` in native builds. Its `roots` are slots and take their nodes' identities.
- `seed` and `check` exist in test builds only. A verify build has neither.

The plan session's known members are its clock, its mounted sites and its plan state: derives, the binding graph, the mounted region with its kept occurrences, the routes and the work book.

- *Identity.* A node is keyed by its rendered identity: its declaration and the chain of enclosing branch and occurrence keys, equal keys told apart by their input order (C7). It is never keyed by `SlotId`. Scene ids and ticket slots are renamed preserving order.
- *Counters.* A counter or stamp is reduced to a relation only when every reader of it reads that relation. The known relational readers are memo verification and the comparison of `changed_at` (C2), equality of a dedup stamp with the turn's (C2), the order of scene epochs and acknowledgements (C1, C4), and equality of a generation at lookup (C1, C6). The known readers of an absolute value are three limits: a slot at `u32::MAX` retires permanently (C1), a ticket generation at its maximum retires its slot (C6), and stamp space is reserved before admission and the session retired before wraparound (C2). A counter with such a reader is included raw. It is reduced instead only where its amendment proves a bound on its advance per step, under a guard the receipt prints: its value at the walk's root, plus the walk's depth times that bound, is below the limit. The session clock is included as an absolute value, under D1a's rule for it.
- *Protocol state.* A refused turn's spend, its typed cause and the pending-status marker (C5, step 2) are included: a later turn reads them.
- *Promotion.* C10's rule gains a condition. A plan moves to the core when, for each claim of its receipt on the current engine, the receipt walked on the core holds the same claim over a domain that contains the original's (its world, inputs, depth and reached states), under no assumption the original lacks, with evidence of a kind not later in LLP 1172.024 V13's list. A kind earlier in that list over a smaller domain does not meet it. An `Exhaustive` claim therefore needs the core's projection whether or not its walk merges: by LLP 1196 D1a item 4 a walk that reaches an owner with no projection is `Tested`, cut or uncut, merging or not. The core's projection is a condition of promoting any plan that holds an `Exhaustive` claim.

`1196/exact-state-merge` then names the state-owning crates of the engine the walk ran, in place of five fixed crates, and the walk's record names that engine (S5).

*A realm (conditional).* LLP 1189 §5.3 gains `Realm::canonical()`, distinct from `encode`: a traversal from the roots in the collector's fixed root order (§12.3) that writes each record once, with handles renamed in visit order where the rule below allows. It matches every record kind and every realm-table field without a wildcard arm. The classification is written beside the definition of image version 22. Its known members:

| Class | Known members |
|---|---|
| Content, `included` | For each object: its kind and internal slots, its prototype, its extensibility, and each own property in order with its key and its whole descriptor (a data property's value and its writable, enumerable and configurable flags, or an accessor's getter and setter and its two flags). For an array: its length, and each index as a value or a hole. `Map` and `Set` entries in insertion order, and each live iterator's position among them. Every row of the weak table: a `WeakMap` entry or `WeakSet` member whose key is reachable; a `WeakRef` with its target or its cleared state; a `FinalizationRegistry` registration with its target or the fact that the target is unreachable, its held value and its token; the queued cleanup batches in order. Strings by content, numbers by bits, symbols by identity. Closures with their captured cells, a shared cell shared. Suspended generator and async frames with their registers. The module environment with uninitialised bindings marked, namespace objects and cached evaluation errors. The queued host tasks in order. The pending host-call and export-call tables, their ids renamed preserving order. The session inputs: clock, locale, time zone with its rules, and the random stream's seed and position. |
| Meters, `included` raw | Everything `charged_bytes()` or a later turn's fuel reads that content does not fix: the arena words and bytes allocated and not reclaimed; the handle slots that hold a record; the live figure the collection threshold is computed from (§12.3); each record's capacity where it exceeds its contents (an array's or a dictionary's spare capacity, a `Map` or `Set` table's buckets, rows and deleted rows); each object's representation (shaped or dictionary, an array's element kind, a record view or an ordinary object, a host-shared buffer whose first write is due); the shape table by content, with its count toward the cap (§5.1); and the count of weak rows whose key is unreachable and not yet collected. |
| `derived` | Inline caches and feedback, the realm-wide property cache, UTF-16 offset indexes and interned names: each a function of included content, recomputed and compared at merge boundaries in verify builds. A cache whose charged size outlives its inputs is a meter. |
| `boundary-invariant` | No frame, an empty microtask queue, an empty per-turn name index, the turn's fuel at rest. |
| `excluded` | The cumulative `fuel_spent()` and the development counters, which no turn reads. The limits and the fuel schedule are fixed for the walk and printed on the receipt. |
| `opaque` | Each native handle a snapshot names. |

Meters are included because a later outcome reads them. Take two realms with equal content. One has unreclaimed words enough that its next allocation runs a collection, and the other has room. A call whose fuel pays for its own instructions and not for copying the live records answers in one and ends `limit: fuel` in the other, and the realm is retired (§5.6). A collection also decides when a `WeakRef` clears and a cleanup batch is queued. No guard stands in for including them: printing the walked realm's peak fuel and charge beside their limits says nothing of the realm merged away, whose failure is reachable and unvisited, and leaving meters out would need a bound on fuel and charge over every continuation of every merged realm, which nothing here gives. How many realm states merge with meters included is unmeasured. The meters are stated in the terms of stage H1's heap (§12.3), with which the projection lands (§3).

*The snapshot holders (conditional).* A realm, its snapshots and its forks share one holder budget, and `snapshot` and `fork` answer `SnapshotBudget` when the bytes that live holders reserve leave too little. Two realms of equal content and charge therefore differ in their next `fork` when one session still holds an earlier snapshot. The budget is an owner beside the realm: its limit is a field of the schedule's setup, taking and releasing a holder are steps (S3), and the bytes live holders reserve are `included`.

*Handle numbers (conditional).* Renaming is sound for a number nothing reads. LLP 1189 states that for symbol keys (§12.4, stage O1: never a handle number standing alone). The amendment states it for every record and every charge: no record holds a handle's number as data, and no answer, charge or fuel depends on one. One reader is known. `js/vm/src/collections.rs` hashes an object key of a `Map` or `Set` by its value word, which holds the handle number, and spends one unit for each extra probe, so the fuel of a lookup depends on the numbers its keys carry. While it stands, renaming is unsound for a realm whose bytecode can reach `Map` or `Set`, by the static witnesses §5.8 uses for a unit. Such a realm's projection writes its handle numbers raw, with the free numbers in reuse order, and it merges only with a realm that numbered its live records alike (Q2).

*LLP 1172.024 V14 (conditional)* gains the amendment that a module heap run by `exact-js` is inside the canonical state, and that one run by Hermes, the small C interpreter or a browser stays outside. LLP 1189 D9 lists it beside its amendments to LLP 1172.005.

*The actor door and a collection.* LLP 1192 D1 gains `canonical()` for the actor door (`data/actor-api/src/lib.rs`, `ActorDoor`). Its known members: the partition id, the partition epoch, the carrier generation and retirement; each stream in order of its id, with its grant, whether that grant is cancelled, the cancelled grants, owner lifetime, last sequence, remaining credits, and queued frames with their byte count; the ordering cursors and open handles; and each operation's strict-effect state. Its decode budget and cursor limit are fixed for the walk. For a collection over the in-memory store (`Collection`), the projection's known members are: confirmed rows by key; the outbox in order with its next sequence number; the durable alias map from a temporary id to its confirmed id, and the stable-id map; cursors; the resident bound, snapshot and overflow state; with indexes and the pending counts `derived`. The `store/collection-slice/` crate it named is retired (LLP 1207 D4; last commit holding it: `0338d41869ead72d036025a7b58f351528f6e558`), so this document does not assign that projection to `store/collection/` or to `sync/` (LLP 1203 D1). Each is a member of the joint tuple in its own right. What an engine holds of them, `Runner.data` on the runner path and the work book on the core, is projected by the engine's owner. No `snapshot()` or `restore()` is required of either.

*Physics.* `game/physics` supplies no projection and this document asks for none. A walk whose app steps a physics world reaches an `opaque` owner and stays `Tested`: two worlds that show one scene and differ in a body's velocity show different scenes after the next step.

*LLP 1196 D1a* gains the joint boundary, the two obligations and the four instruments, and its statics table covers every crate the walked owners link. Item 4 stands as written for both merge modes, and `session/verify` is brought to it: the walk records a reached `opaque` owner under `Merge::Path` as under `Merge::ExactState`, and `Evidence::of` reads that record in both.

**Check.** The four instruments, per owner, with these seeds (W1). Each sound pair is a required case of the continuation check: two states that a projection without the named member merges, and the suffix that tells them apart.

- *Core.*
  - Two sessions alike in `CoreSession` and unlike in the plan session's clock, then an action that reads the clock.
  - Two unopened engines, one of them resized from a width of 320 to 1024 before `open`, then `open` of a plan whose layout depends on width and a take.
  - Two fresh constructions with no capability outstanding, minted without a schedule's seed: their first revisions differ in the header's generation, and a completion admitted on the first answers `StaleGeneration` on the second. Under a schedule, the same file in a fresh process mints the same values.
  - Two engines alike but for the value the installed clock answers, then one press.
  - Two sessions alike but for one live slot's generation, `u32::MAX` in one and lower in the other, then its removal, the acknowledgement and an allocation: the slot's number is reused only in the other (`engine/core/src/slot.rs`). A slot one below the maximum does not show it: its removal still increments.
- *Realm (conditional).*
  - Content: a writable property against a non-writable one of equal value, then a strict assignment; two objects alike but for their prototypes, then a method call; a data property against an accessor that returns the same value, then `getOwnPropertyDescriptor`; an extensible object against a sealed one, then an added property; a hole against `undefined`, then `in`; one `WeakMap` and one key holding 1 against 2, then `get`.
  - Meters: the two realms of equal content above, one of them an allocation short of a collection, then the call that ends `limit: fuel` in that one.
  - Holders: two realms of equal content and charge, one session holding an earlier snapshot, then `fork`: `SnapshotBudget` in that one.
  - Handle numbers: two realms of equal content whose objects carry different handle numbers, chosen so that two keys of one `Map` collide in one realm and not in the other, then a lookup under a fuel the extra probe exceeds.
- *Actor door and collection.*
  - Two doors alike but for one stream's remaining credit, then a delta.
  - *Withdrawn (retired `store/collection-slice/`, LLP 1207 D4):* Two collections with equal confirmed rows and one outbox in two orders, then a confirm.
  - *Withdrawn (retired `store/collection-slice/`, LLP 1207 D4):* Two collections that each hold confirmed row `s`: in one a temporary `t` is inserted and confirmed into `s`, in the other a temporary `u` with the same fields. Rows, outbox, cursors and overflow state are equal. Then an insert of `t`, refused only in the first, whose alias survives.
- *Merging.* Two orders of two independent calls project equal in the core, whose turn records differ; in the actor door; in a collection (*withdrawn with retired `store/collection-slice/`, LLP 1207 D4*); and, conditionally, in a realm whose bytecode reaches neither `Map` nor `Set`, though the two image digests differ.
- *Other instruments.* Conditionally, at every merge of two realms `charged_bytes()` is compared and must be equal. An owner without a projection downgrades the walk and is named in `exact_degraded`: a physics world, `store/collection/`, and a module heap on every executor until Q1 is settled. An uncut `Merge::Path` walk that reaches such an owner reports `Tested`.
- *Jointly.* *Withdrawn for the retired `store/collection-slice/` outbox case (LLP 1207 D4; a walk reaching `store/collection/` has no projection and reports `Tested` per Other instruments above):* on a bounded world, with the current engine, the actor door and a collection over the in-memory store, "the rendered UI equals confirmed rows with the outbox applied" was to be explored to `Exhaustive`.
- *Cost (W10).* LLP 1196 §5.2's law for a `canonical()` module binds each new owner. `W` is the items the owner holds (records, table rows, queue entries) and `B` their payload bytes. A visit is one read of an item's header or row. At `W = 32` and `W = 256` a projection makes at most `2 * W + 64` visits and reads at most `2 * B + 256` bytes. The seed finds each record's renamed id by scanning the records already written, and the check refuses it. The law is unmeasured for every new owner.

### S3. One schedule grammar and one table of outcomes

**Interface.** A schedule file holds a setup, an ordered list of steps, a seed and a bound. Any subject replays it, and one shrinker reduces it. One rule governs what a file holds: every choice a subject's run makes that its own state does not determine is a field of the setup or an operand of a step. Nothing is drawn at replay: the seed selects steps during a search, and a file replays without consulting it for an outcome. An operand states a choice only where no subject of the file determines it. Where one does, the value is read from that subject and the file does not state it.

**Completeness.** The setup fields and step families below are those known at this commit. Two checks establish whether the grammar is complete, and neither is a list.

1. *Round trip.* Every counterexample an explorer or fault crate keeps is written in the grammar, read back to the same bytes, and replayed to the same finding: `explore`'s schedules, the schedules `explore-engine/findings.toml` and `explore-runner/known.toml` key, a finding line of `store/faults`, each scenario of `data/actor-api/tests/explorer.rs`, the core's door fixtures and its reply comparison. A counterexample that cannot be written names a missing row.
2. *Replay.* A file replayed twice, after an unrelated replay, and in a fresh process gives equal outcomes at every step. A difference names a choice outside the file. Replay finds a choice that varies between runs and no other; one that is stable on a host is found by S5's check of host doubles.

The known setup fields: the plan and module digests; the viewport's width and height; the measurer and its metric column; the random seed, the locale and the time zone with its rules; the seed of the reply-key hash (LLP 1190 C3); the seed a construction's scene generation and reply generation are minted from (S2); the seed of a data module's randomness on an executor that takes one (`js/api`, `agent_seed`); the limits (heap bytes, call fuel, task fuel, snapshot-holder bytes) and fuel schedule; the press mode; and whether the host retains or discards a refused completion.

A step names a subject and one row of the alphabet. The known families:

| Family | Steps and their operands | Subjects |
|---|---|---|
| Door | The commands of `model::protocol::Command`: a posted or synchronous call, a drain, a delivery of a completion on a ticket, a delivery from another session, delay, drop, retirement, an owner's lifecycle, creation, suspension, resumption, reload, refusal of the next commit, end, restore, and restore from a checkpoint. A step that samples an installed clock reads the schedule's clock | The model, the current engine, the core |
| Completion | Its value: an answer, a failure by kind or an HTTP status. Its order: a duplicate, or a reorder within the stated window | The engines, an actor door, a realm |
| Refusal site | Where a refused commit is raised on an engine: after the first write, after `into_view`, after the layout receipt, or before the swap. A failed reservation at admission, which opens no turn (LLP 1190 C5) | The engines |
| Clock | Advance by an amount; jump to a value | Every subject with a clock |
| Presentation | Take a revision, acknowledge it, refuse it; resize to a viewport; answer a measurement with a value | The engines |
| Realm (conditional) | Start an export call, deliver a completion on a request, run the next queued task, take a snapshot, fork from one, release a snapshot or a fork, restore from an encoded checkpoint | A realm |
| Stream | Open, or resume from a cursor; a delta with its sequence, which states a gap or a duplicate; a credit grant; a forged grant; a version byte; a sign-out, which advances the partition epoch; an actor restart; a handle that finishes opening after retirement | An actor door |
| Strict effect | For one durable operation id, each transition of `StrictState`: the store commit succeeds with an attempt id; it is definitely refused; it fails indeterminately; an unknown store commit reconciles to committed with an attempt id, or to reverted, the fate an operand only in a file that holds no store; the external attempt is authorized; it settles; its acknowledgement is lost; an unknown external attempt reconciles to a retry with an attempt id, to settled, or to reverted | An actor door |
| Store | A commit with its durability and edits; a commit whose named file call, a write or a flush, is refused; a takeover at an epoch; a commit on a stale handle; one flipped bit, with the commit it follows, the file, the offset, the bit and whether an open must refuse; one flipped bit after a flush, with the record that witnesses it | A store |
| Crash | A crash at a named file call of a named step, with the ordered list `store/faults` writes as `choices`: each unflushed operation applied, in the order applied, with a mode for each of its units (not persisted, whole, zeroed, or torn at a sector cut), an operation with no units (a resize, a lost name, a removal) appearing with none. Then, nested, a crash during repair and during the first commit after it, each with its own list | A store |

The store and crash rows are the steps, points and choices of `store/faults` (`Step`, and a finding's `point` and `choices`). A crash image is an operand, and the order of the list is part of it: two unflushed writes that overwrite the same bytes leave different images in the two orders, with every unit persisted in both. LLP 1192 D1.3 allows a failed strict commit to leave its batch wholly present or absent, and `StrictState` accepts either reconciliation from an unknown store commit. In a file that holds the store the operation commits to, the fate is therefore no operand: it is read from the reopened store by operation id, committed where the operation's outbox record is present and reverted where it is absent, and the reconciliation step is checked against it. In a file that holds the actor door alone the fate is an operand, and both are exercised.

Subjects interleave at whole steps. A race between two threads inside one step is outside the alphabet and stays with that subject's own checks. Wall time is outside it too: a wall-time backstop firing (`limit: wall_backstop`, and the watchdog of an engine that counts no fuel; LLP 1198 D3) is no step, and S5 keeps a limit outcome from crossing between executors. A subject whose run makes a choice that is neither a setup field nor an operand is no subject for that file. The known case is `js/runtime` with no seed configured, whose `crypto` reads the system's randomness (S4).

Every outcome a step can produce is a row of one closed table of outcome names. The table is a vocabulary and does not judge. Each subject names the oracle that prescribes the outcome of each step in each state: `model/` for the door (W7); the rules of `store/faults` for a store (`Strict`, `WholePrefix`, `Refusal`, `Fence`, `Input`); the in-memory reference for a collection (LLP 1192 D2); `StrictState`'s own transitions for a strict effect, with the reopened store for a reconciliation where the file holds one; and for the actor door and a realm's door a table from state and step to outcome, written with the adapter from LLP 1192 D1 and LLP 1189 §5.9. A step whose outcome differs from its oracle's fails `execution` (LLP 1194 D2), whether or not the name is in the table. `UnknownCapability` for a live ticket's first valid completion is such a failure: LLP 1190 C6 requires admission there. A subject without an oracle replays schedules, and its outcomes are observations of a `Tested` walk.

**Produces and consumes.** `model/` declares the door's commands and verdicts and stays the independent oracle of the door and the commit (W7). `store/faults` declares the store's. `explore/` owns the table that lists every family, the file grammar, replay and the shrinker. Nothing in `model/` or `store/faults` is generated from that table: a gate test holds its rows equal to the variants of each owner's step type and outcome type (P11). The subjects are the model, the current engine, the core, an actor door, a store and conditionally a realm. `session/verify` draws its world's events from the same table. Deterministic simulation is `session/verify` and `explore/` driving the real logic of the pure and deterministic tiers (S4). It is not a third driver (P11; LLP 1196 D4).

**Exists.**

- `model/src/protocol.rs`: `Command`, the door's alphabet, and `Verdict`, a closed list of 21 outcomes, each refusal with its repair. A schedule is a scenario, a seed and commands, written as text (`model/src/record.rs`).
- `explore/README.md`: posted calls and drains, delay, drop, failure 503, duplicate and reordered deliveries, retirement, hidden, paused and inactive owners, suspension, reload, commit refusal and end and restore. Subjects are rebuilt from schedules, not cloned. A failing schedule is shrunk until no single command can be deleted. Expected commit verdicts come from admission, app evaluation and the scheduled refusal, so a subject that refuses every commit fails. Request and store crash protocols are outside it.
- `store/faults`: six steps (`Commit`, `Refuse`, `Takeover`, `Stale`, `Corrupt`, `CorruptAfterFlush`), five rules, and a finding written as `seed`, `point`, `choices` and `rule`, which `replay` rebuilds by applying `choices` in order (`src/crash.rs`, `resolve`). Its checksum seed commits one value and flips bit 0 at offset 4131 of file 2 (`tests/explorer.rs`).
- LLP 1190 C10 asks for `explore-runner`'s `DoorSubject` catalogue on the core and on the copied comparator under two host policies, with four commit-boundary schedules. That catalogue is the kept schedules with their controls (`explore-runner/tests/support/catalogue.rs`, `catalogue_replays`). `engine/core/tests/door_schedules.rs` does not load it. It builds fixtures of its own (timer, subscription, durable) under both policies, on a subject that constructs a `CoreSession` and takes each expected result from the model's own step. `1190/completion-door` holds for those fixtures. The catalogue's run is owed on both subjects. The reply comparison declares its own inputs, answers and outcomes in test code.
- LLP 1189 §5.9: a turn is `start_call`, `deliver` or `step_task`. Two requests under one capability complete in either order. A completion for an unknown or ended request or another generation is refused and spends nothing. A fork accepts recorded completions in any order (§5.3).
- LLP 1192 D1.5 specifies eleven hostless schedules for a stateful actor. `data/actor-api/tests/explorer.rs` holds four test functions, three of scenarios and one of cost, each driving the door directly. Its first takes one `UnknownStoreCommit` to committed and to reverted.
- LLP 1196 D4: blocking exploration bounds the reorder window at two; deeper windows run hourly. D1a item 2: a refused admitted turn is not pruned.
- LLP 1194 D2: `execution` is `failed` on an unmodeled refusal on a checked trace.
- Outcome names differ by document: `Accepted`, `CommitRefused`, `QueueFull`, `UnknownCapability` (LLP 1190 C6); `StaleGeneration`, `OwnerGone`, `VersionDisagreement`, `Unknown(op_id)` (LLP 1192 D1); `limit: heap`, `limit: fuel`, `limit: wall_backstop` (LLP 1189 §5.4, §5.5); `protocol.violation` (LLP 1196 D4).

**Changes.**

- `explore/`: the table of families beside the door's; one file grammar; the gate test that holds the table equal to each owner's types; the round-trip and replay checks.
- `store/faults`: a finding is written and replayed as a schedule file. Its steps and rules do not change.
- `engine/api`: under a schedule a construction's scene generation and reply generation are a function of the setup's seed and the construction's ordinal in the file.
- LLP 1190 C10: the reply comparison is written in the shared alphabet, and the shared catalogue's run stays owed on the core and on the copied comparator.
- LLP 1192 D1.5: the eleven schedules become files, and the actor door gains its table from state and step to outcome.
- LLP 1196 D4: the reorder bound is a schedule parameter printed on the receipt.
- LLP 1194 D2: an unmodeled refusal is an outcome that differs from the subject's oracle, or a name absent from the table.
- LLP 1189 (conditional): an adapter makes a realm a subject, with its table from state and step to outcome. §5.9's refusals and §5.6's limit outcome (realm retired, late completion refused and spent) become rows.

**Check.**

- The round trip, over every kept counterexample named above. Among them: the checksum finding of `store/faults` replays to the rule `WholePrefix`.
- The replay check, over every file the round trip writes.
- Two crash files that persist every unit of two overlapping unflushed writes, in the two orders, replay to two different images.
- In a file that holds the actor door alone, one unknown store commit replays to committed in one file and to reverted in another, each naming the operation id and the fate. In a file that also holds the store, a crash image that reopens without the operation's outbox record, followed by a step that goes on as though it committed, is refused: the file may not state the fate, and the derived one is reverted.
- One file with steps for the engine door, an actor door and a store (two requests on one capability completing in reverse, a duplicate, a crash after a durable write with its list, a commit refused at a named site, a revision refused by the host, a press that samples the clock) replays to the same joint projection twice, in a fresh process, and on two targets.
- Exchanging two independent steps reaches the same projection (S2).
- A seeded fault in each subject fails within bound 3 and shrinks to one file from which no single step can be deleted.
- A subject seeded to answer `UnknownCapability` to a live ticket's first completion fails, though the name is in the table.
- A step type or outcome name that the table lacks fails the gate test.

### S4. A tier is derived from lifetime, state and reached grants

**Interface.** A source has one of three tiers, derived for that source alone. Grants do not decide it by themselves: a source that keeps state between calls answers by its history with no grant at all. Three facts decide it.

| Fact | Values | Read from |
|---|---|---|
| Lifetime | Per call, or the session | The source's declaration: a stateful actor opts in (LLP 1192 D1.1) |
| State | Cannot persist, or persists | The executor: a call that starts from one fixed image and whose instance is discarded, or one instance for the session |
| Reached grants | None; recorded inputs (the clock, timers and randomness of `js/admit`'s `GrantedCapabilities`, and the locale and time zone on `exact-js`); a store behind `store/api::Store`; external units (HTTP, a socket, a native module) | Static reach from that source: its body, what it calls transitively, and its module's initializer, within what the manifest admits |

A bundle links the units any of its sources reaches (LLP 1189 §5.8). That decides linking and no source's tier: `double(x)` beside a sibling export that draws randomness, under an initializer that reaches nothing, reaches no grant. Where a source's reach is not static, a call through a computed target, it takes its bundle's grants.

A grant is a recorded input only on an executor that replays its values. `exact-js` supplies time, randomness, locale and time zone as session inputs. `js/runtime` draws `crypto` from a seeded stream when its configuration carries a seed. With none, which is the default, it reads the system's randomness and records a count of draws, from which no replay recovers the bytes (`js/api/src/lib.rs`, `agent_seed`; `js/runtime/src/host.rs`). On that configuration the draw is an external read.

| Tier | Holds when | The realm's door (LLP 1189, conditional) | The engine's door (LLP 1190 C6) | What a walk does with it |
|---|---|---|---|---|
| Pure | The lifetime is per call, every call starts from one fixed image, and the source reaches no grant | A realm from the encoded launch image, or a fork of it, for each call. `post` and `call_sync` refuse every operation, and a session-input read refuses | One call released and one answer. No durable class | Memoizes its execution by its arguments where a check establishes each of the three facts, after the call's admission, and replays and fuzzes it alone. Where one rests on an assumption it runs every call. It is no member of the joint state |
| Deterministic | It is not pure, and every reached grant is a recorded input or a store | A realm for each call or one for the session. Recorded inputs come from the session, timers are queued tasks, and the store is behind `store/api::Store` | Calls and ordered subscriptions; a durable operation only through the store | Runs the real logic and never memoizes it. A session-lived instance is a joint-state member, explored exhaustively when projected (S2). Its recorded inputs are fields of the schedule's setup and steps of its clock (S3) |
| External | It reaches at least one external unit or read | Any admitted host unit | Every class; each completion arrives from a carrier | Runs the real logic as for the deterministic tier. Each external unit's completions are schedule steps whose values a world model gives (LLP 1196 D4), and a claim that reaches a unit without a model is `coverage: incomplete`. Its state and its store operations stay joint-state members |

One program separates this rule from a rule over grants alone: a source with no grant exports a counter that answers 1, then 2. Declared session-lived it is deterministic, and a walk that memoized it would answer 1 twice. Declared per call it starts each call from the launch image, answers 1 every time, and is pure.

A tier is derived, and a declaration that states one is checked against it: a source declared pure and derived otherwise fails the build, naming the reached grant or the lifetime.

A memoized answer stands for the call's execution, from its admitted start to its answer, and for nothing before that. Every admission the uncached call makes is still made on a hit, and the memo is read only after it. The known case is conditional, like the realm's door. A pure call that forks the launch image reserves against the holder budget that image's other holders share (S2), and answers `SnapshotBudget` when they leave too little; a memo read before that fork would return an earlier answer where the call refuses. A pure call that starts a realm from the encoded launch image under its own limits (`from_launch_snapshot`) reserves against no shared budget, and its admission is the same on every call of a run.

**Completeness.** The derivation reads stated facts, and it does not see everything a source can do. What it cannot see is printed on the receipt under `assumes`, and a source whose tier rests on such an assumption is never memoized. The known blind spots:

- A native crate's ambient reads: `std::time`, `std::fs`, `std::net`, the system's randomness. Nothing in the tree confines them. A per-call native source with no grant whose body reads `SystemTime::now()` meets the three facts as stated, and a memo would return its first timestamp twice (Q5).
- A dependency's statics, which the scan of the source's own crate does not read.
- A call through a computed target, which the reach analysis does not follow.

Two checks find a wrong derivation. A pure source is called twice with equal arguments, the second time after an unrelated call and in a fresh process, and must answer alike. And a schedule that calls a deterministic source passes S3's replay check, which names an input outside the file.

*Rust.* A pure native source's trait declares associated functions with no receiver, so no instance exists to hold a field, and a `Cell` behind `&self` has nowhere to live. LLP 1196 D1a's scan for interior-mutable statics and thread-locals runs over the source's crate and refuses one. Those two checks establish its state. Its reach is an assumption, so a native source is not memoized.

Three axes stay separate. A tier is a property of a source. An effect class (`ReadOnly`, `RelaxedWrite`, `StrictDurable`; LLP 1192 D1.3) is a property of an operation. A capability class is a property of an issued ticket (`owner_kind` and `class`; LLP 1190 C6; P14).

**Produces and consumes.** The build derives the tier from the declaration's lifetime, the manifest and each source's reach. `js/admit`, the realm's host, the generated Rust trait and `session/verify` consume it.

**Exists.**

- LLP 1192 D1.1: a stateless one-shot module runs in a fresh realm per call with no imports or effects, and a stateful actor opts in explicitly in its declaration. It gives that declaration no form, and `contract/syntax` has none. D1.3: the effect classes, in `data/actor-api`. D3: `js/admit` bridges granted deterministic globals under read-marking and refuses ungranted nondeterminism in app code at build. Its report is for a module, not for an export.
- LLP 1198 D3, Phase 1, in `js/runtime`: every stateless call runs in a fresh context from immutable bytecode and the context is discarded at the call's end. It states why nothing weaker serves: freezing intrinsics or banning mutable bindings does not stop state kept in a `const` object or a captured variable. Its `crypto` is seeded only where the configuration carries a seed, as above, and counts its draws. Stateful actors are Phase 2.
- LLP 1189: a realm has only the globals it is linked (§5.7); time, randomness, locale and time zone are session inputs (D7, §5.9); a host unit comes from a closed manifest set, each entry one operation that posts or runs synchronously, and the bundle's references select which are linked (§5.8). The build-time launch evaluation refuses every host operation and session-input read by an abort a `catch` cannot swallow (§5.3). That door is the pure tier's.
- LLP 1196 D3a: a component's `EffectFootprint` lists its `sources`, `mutations` and `capabilities`, with `reads_clock` and `arms_timer`.
- `1186/no-process-state` and LLP 1196 D1a's statics table are the instrument for process state in Rust. Neither sees a field of a value.

**Changes.**

- LLP 1192 D1.1 names the three tiers and their derivation, gives the stateful declaration its form, and states that its stateless module that reaches no grant is the pure tier. D3's report yields the grants each export reaches.
- LLP 1198 D3 states that a stateless call which draws from `crypto` is not pure, that it is deterministic only under a configured seed, and that the seed is a field of a schedule's setup (S3).
- LLP 1196 D3a: each entry of `EffectFootprint.sources` carries its tier.
- Rust: the generated trait (S1) has no receiver for a pure source, a session-lived source names a state type that implements S2, and the statics scan runs over data crates.
- LLP 1189 §5.8 (conditional): the refusing door of §5.3 is offered to hosts for pure calls, so a pure call that reaches a grant by a path the analysis did not follow aborts.

**Check.**

- The counter with no grant is derived deterministic when session-lived and pure when per call, and a seeded walk that memoizes the session-lived one is refused by its second answer.
- `double(x)` beside a sibling export that draws randomness is derived pure, and the sibling deterministic or external by its executor's configuration.
- A source declared pure that reads the clock or draws randomness fails the build by the reached grant.
- A pure source answers equal arguments alike on two calls, the second after an unrelated call and in a fresh process, on every executor that runs it. A native source that reads `SystemTime::now()` fails this, and no walk memoizes a native source.
- A schedule that calls a source drawing `crypto` on `js/runtime` with no seed fails S3's replay check, and passes with the seed in its setup.
- In Rust, a pure source that counts in a `Cell` field of its own type does not compile against the generated trait, which gives it no receiver, and one that counts in a `static` or a `thread_local!` is refused by the scan.
- A source with a store and an HTTP unit is external. Its store rows stay in the joint projection, a claim that reaches only its store path is unaffected, and a claim that reaches its HTTP unit without a model is `coverage: incomplete`.
- Conditionally, a pure call that posts a host operation under the refusing door aborts where a `catch` cannot swallow it.
- Conditionally, two equal pure calls that fork the launch image, with a snapshot taken between them that exhausts the shared holder budget: the second answers `SnapshotBudget`, memoized or not.

### S5. A receipt names its configuration

**Interface.** A claim is a property, a configuration, a domain of traces and a kind of evidence. Its configuration is everything an observation the claim reads depends on, and a receipt names it for each claim. The known elements:

- the artifacts, by digest;
- the plan engine: `engine/interim` or the core, with the plan's format;
- the data-module executor: native Rust; thin Hermes or the small C interpreter with its version; `exact-js` with its bytecode digest, image version and fuel schedule; or a browser's engine with its version;
- the layout solver for each formatting context a claim reads, as the plan's registry selects it (the copied kernel's, the core's own on the 1/64 px grid, or a `layout/` solver), and the measurer: the hostless monospace measurer, a host's shaper, or a browser;
- the GPU executor, where a claim reads a reply or a readback of the device. LLP 1187 D6 compares replies in kind, submission and generation, in their causal order, and readbacks by byte, so a claim about the order of `Committed` replies reads the executor though it reads no pixel (LLP 1196 D5b for painted occlusion);
- the target: arm64, x86-64 or wasm32, and the host system;
- each input an executor reads from its host that the run holds fixed, which are the fields of S3's setup. For a shaper that includes the font catalogue's revision: a font arriving raises it and a line may wrap differently under one shaper binary (LLP 1186 §5.4). For `Intl` it includes the data's identity (LLP 1189 §8).

An executor supports the claims its layer decides and no others. Input eligibility and focus structure are established by the hostless scene checks over `Snapshot::hit` (`session/verify/src/scene_checks.rs`; LLP 1196 D5b). The monospace measurer gives those scenes their widths and supports no claim about device typography or pixel coverage. A `layout/` solver supports fragment geometry for a product whose registry selects that solver for that formatting context. Passing a corpus says which inputs a solver agrees with the pinned browser on. It does not say which solver a product runs.

A claim holds for a second configuration in one of two ways.

1. *Identity.* The two configurations are equal in every element the claim's observations read: artifacts, executors and versions, target, and fixed host inputs. The claim holds as stated.
2. *An equivalence record.* A named record with its own evidence joins the two. It binds the artifacts, both executors with their versions, both targets, the traces it ran, the observations it compared and the normalisation it applied. Through it a verdict crosses on exactly the traces that meet both conditions: the claim was checked on that trace in the first configuration, and the record ran that trace on both and found equal every observation the verdict reads. A held verdict crosses as `Tested` (LLP 1172.024 V13: tested on listed traces). A falsified verdict crosses as falsified: the record's run on the second executor shows the same violating observations, so that leg's `execution` is `failed` and its obligation is covered (LLP 1194 D2). Agreement on a trace the claim was not checked on crosses nothing; two executors can agree on a value that violates the claim. `Proved`, `Checked` and `Exhaustive` do not cross a record of recorded runs: the claim keeps its kind for the configuration it ran on, and the receipt does not print that kind for the other. An observation the record's normalisation discards is not compared and does not cross. A limit outcome does not cross between an executor that counts fuel and one that reads wall time.

Otherwise the claim's leg for that configuration is `not-run` and coverage is `incomplete` (LLP 1194 D2). `not-run` reports that nothing was observed there. It is never the report of a violation that was observed.

**Completeness.** The elements above are those known at this commit. The comparison that decides identity destructures the configuration without `..`, so a new element is compared or exempted by name. S3's replay check finds a host input that varies from one process to the next. It does not find one that is stable on a host: with one set of fonts installed, every fresh process wraps a line alike. A stable input is found only where an executor reaches its host through a closed interface (`Platform` for measurement, LLP 1186's `Shaper`, the realm's `Host`). For each method of such an interface the file records the answers or the configuration holds an identity of their source. A check runs one claim under two host doubles that differ only in one method's answers: an adapter under which the two runs observe differently while their files and configurations are equal is refused. An input an executor reads outside such an interface is found by no check here, and the receipt prints, under `assumes`, the interfaces it takes to be the executor's only reads.

**Produces and consumes.** `session/verify` produces the receipt. Qualification (LLP 1194 D1) consumes it, as does a reader of a verdict.

**Exists.**

- The receipt in `session/verify/api` holds `app`, `scope`, `execution`, `coverage`, `verdict`, `world`, `claims` and `properties`. Its only scope is `Hostless`. A walk lists what it fixed and varied, and a claim lists what it assumes. LLP 1196 §2 prints artifact and recipe digests for lowering and each assumed protocol. LLP 1194 D1 checks the host system and architecture and aggregates by revision, artifact and capability scope. No field names an engine, and the constructor a host hands the walk returns `Interim`.
- Plan engine: LLP 1190 C10 compares the core with the current engine and the model each turn. `1190/turn-equivalence` holds beside the current engine, its only oracle there, over the 46 plans the core admits whole: two plans differ by two named differences, each held to a witness on every turn it excuses, and the verdict refuses every correspondence error named in LLP 1190 C10 (an authored node omitted under an eager list; a live node stated at two places; distinct unseen nodes returned by `Find` before publication; and a reader that shifts a windowed list, its holder and an omitted view). Full C10 qualification remains open besides: neither the model nor the Lean reference stands beside each drawn turn, and no native revision bytes are compared.
- Data module: LLP 1198 D5 keeps thin Hermes as the provisional default and a small C interpreter as the interim and CI backend. LLP 1189 D1 keeps Hermes on a host until that host's gates pass, and the web keeps the browser's engine (D6). §7 runs generated programs on `exact-js`, a baseline interpreter and Hermes, with outputs normalised by §5.11's table, and states that agreement with a baseline is evidence and never acceptance. §5.11 lists where an implementation may answer differently: sort, `Date.parse` outside its listed formats, `Math`, number printing. D7's `Intl` output may differ from the platform's. Limits differ in kind: fuel against wall time (D9).
- Targets: `1189/snapshot-digest` and `1189/fuel` are unmeasured; the replay record matches on x86-64 and wasm32. `1188/bit-parity` is unmeasured, with x86-64 and wasm32 matching and arm64 pending.
- Layout: LLP 1186 §7 judges layout against a corpus recorded from a pinned browser; `1186/parity-not-lower` holds on the copied kernel's 4,223 comparator runs; the column reader's and the generated worlds' differences are outside it. The plan chooses its solver at build through the generated registry. §9's macOS slice (step 4a) is not done, and a plan that needs flex stays on the copied kernel until step 7. Until the core asks the `layout/` solvers, its own solver lays out the shapes it admits (LLP 1190 C10). Shaping is each host's behind one boundary (E8). The web ships none of it. LLP 1196 D5b: the hostless measurer is monospace and establishes no device typography, and opaque occlusion needs an independent pixel or painted-id check, without which that coverage is `incomplete`.
- GPU: LLP 1187 D6 compares recorded frames between two executors, byte-equal on its exact class.

**Changes.**

- LLP 1194 D2 and LLP 1196 §2: the trust base gains the configuration of each claim and the two ways a claim crosses. `session/verify/api`'s walk record names the plan engine it forked.
- `session/verify`: its host constructor returns `Interim`. It gains the core's. A walk on the core is `Tested` until the core supplies its projection (S2).
- LLP 1190 C10: the turn-equivalence ledger is citable as a record, by plan and by the turns compared.
- LLP 1186 §9: the registry's choice of solver for each formatting context of a plan is readable from the build, so a receipt names it.
- LLP 1189 §7 (conditional): the differential record gets a digest, the traces it ran, the rows of §5.11 its normalisation applied, and a result per module, so a receipt can cite it.

**Check.** Seeded.

- A receipt made on the current engine for a plan the build selects the core for is `incomplete` until `1190/turn-equivalence` covers the plan. A held claim is then `Tested` on the ledger's turns on which it was checked.
- A focus claim falsified on a checked trace, with a record that observes the same violating focus state on the second executor, is falsified on that leg: `execution` is `failed`. A seeded receipt that prints the leg `not-run` is refused.
- A claim checked on input 0 and a record that ran input 1 alone cross nothing, though both executors agree on 1. A seeded receipt that prints the leg `Tested` is refused.
- A geometry claim made hostlessly through `layout/` for a plan whose registry selects the copied kernel is `not-run` for the product.
- Two configurations alike but for the font catalogue's revision are not identical for a claim that reads a wrapped line. An adapter that withholds the catalogue's identity is refused by the check of host doubles, under two shaper doubles whose catalogues wrap one line differently; replay in a fresh process passes on either.
- A claim about the order of `Committed` replies does not cross by identity between two GPU executors.
- A focus claim on a receipt whose scene checks did not run is `not-run`, whatever measurer it names.
- Conditionally: a receipt made on `exact-js` for an app whose host runs Hermes, with no differential record for its module, reports that leg `not-run` and `coverage: incomplete`. With a record, the leg is `Tested` on the traces that meet both conditions, its `assumes` names the record, and the `Exhaustive` claim stays with the `exact-js` configuration. A module that branches on `Date.parse` of a string in none of the listed formats, on an input the record lacks, passes the record on both engines and answers differently on that input, and a seeded receipt that prints `Exhaustive` for the Hermes leg is refused.
- The four combinations of `execution` and `coverage` stay seeded (LLP 1194 D2).

## 3. Timing

| Decision | Cheap while | Expensive after |
|---|---|---|
| S2 for the core | Slices are being written: a projection without `..` classifies each field as it is added. | A plan is promoted. LLP 1196.000 §3 counts what the five crates of the runner path held before their projections: 26 interior-mutable statics and 21 thread-local blocks. |
| S2 for the realm (conditional) | Stage H1 rewrites the heap, the collector and the image (LLP 1189 §12.4), and every field is in one change. | The classification is rebuilt from the code. |
| S1 shape digest | `1192/stateful-actor-wire-v2` is unmeasured and image version 22 is unwritten; the VM writes version 21. | Frames and images in use carry two shape identities. |
| S3 grammar | Before LLP 1190 Slice 6 integrates the explorer and before another subject is added. | Each new subject declares steps of its own, as `data/actor-api/tests/explorer.rs` and the core's reply comparison do. |
| S5 configuration | Any time. | The first host replaces Hermes, or the first plan ships on the core. |
| S4 tiers | After S1. | Not time-bound. |

**Must the JavaScript image be canonical before the heap stage?** The question arises only if Q1 gives the VM a verification role. Then: no. The restorable image stays as LLP 1189 §12.3 defines it, and three things land with stage H1: `Realm::canonical()`, its classification as code beside the definition of image version 22, and the rule that no record, answer, charge or fuel reads a handle's number.

1. LLP 1196 uses no image bytes (S2). It needs a projection, and a projection needs no format, decoder or version.
2. An image must restore, and a projection must only compare. The image carries what a restore needs and no outcome reads: arena order, the handle table's offsets, the bytecode. The projection drops or renames these. An image equal for equal projections would be restored from the comparison form: every snapshot would renumber handles and reorder the arena, and the restored realm would have to match the realm that wrote it in `charged_bytes()` and `fuel_spent()` (LLP 1189, Measures, E3), while fuel reads handle numbers through S2's known reader.
3. A format break costs nothing yet. No product links the VM and no image exists outside the tree (§12.3).
4. Stage H1 makes the projection cheaper. The copying collector's traversal from the roots is the traversal the projection needs.

*Cost of the recommendation.* One projection over the heap interface with its seeds. It is linked only into the verifier, so a product gains no bytes (P9). Its line ceiling (W2) is LLP 1189's to state with the amendment. S2's cost law bounds its work.

*Cost of a canonical image.* Every place where fuel or charge depends on representation is found and made independent of handle numbers and arena order, the object-key hash of `Map` and `Set` first. `1189/restore-equal` is established again. All of it lands inside the stage that cannot be split (§12.2).

## 4. What each rewrite contributes

**The JavaScript VM (LLP 1189): the most, if it keeps a role.** It would bring a data module's heap inside replay and fork, and with S2 inside the joint state. Limits counted in fuel and charged bytes bound a fuzz run, and a failing schedule replays to the same answers, charge and fuel on x86-64 Linux and wasm32, where the replay record matches; the arm64 reading covers an earlier record, and `1189/fuel` and `1189/snapshot-digest` are unmeasured. The refusing door refuses a pure call's host operations and session-input reads. A development error names its source range (§5.10, E10). Three limits. Its evidence reaches Hermes, the small C interpreter or a browser only through the differential record, as `Tested` on the traces S5 allows. Its fuel depends on handle numbers through one known reader, and until that is removed a realm that can reach `Map` or `Set` merges only with one numbered alike (S2, Q2). And §9 records that G1 failed and the engine stops as the replacement for Hermes, with `1189/linux-throughput`, `1189/linux-seam`, `1189/linux-launch` and `1189/linux-sdk-memory` failing; every use this document makes of it is conditional on a role §9 does not give (Q1).

**The core (LLP 1190): large, and it owes the most.** C5 decides refusal on the core: a refused commit restores the speculative image, then records its outcome in bytes reserved before admission. That is the core's own decision. LLP 1196 D1b governs the runner path and keeps `engine/interim` the M2 engine (Q4). C6 resolves one issuing record per completion and returns typed refusals. C10's comparison with the current engine and the model is the equivalence record S5 names for the plan engine, and it keeps the first divergent transition with a minimized schedule; `1190/turn-equivalence` fails beside the current engine, its only oracle there, over the 46 plans the core admits whole: two plans differ, by two named differences held to a witness, its verdict refuses the two errors of correspondence it passed before, and it owes the refusal of two the comparison still passes (two nodes `Find` returns before the host has seen either, read as one; a reader's own test that takes the reader's word for which nodes are a windowed list's holders); full C10 qualification is open besides: the model and the Lean reference beside each drawn turn, and native revision bytes. C9.2 makes work follow what a turn changed, which lowers the cost of every walked state; `1190/cost-laws` fails. It owes the projection (S2).

**Layout and text (LLP 1186): moderate.** Integer geometry makes incremental and fresh layout equal bit for bit (`1186/incremental-equals-fresh`), the crates hold no process state (`1186/no-process-state`), and an unsupported input is refused by name. A `layout/` solver can replace the monospace measurer as the hostless geometry executor for a claim about a product whose registry selects that solver (Q3). It is not yet the code a native host runs: §9's macOS slice is not done, and a flex plan stays on the copied kernel. It does not settle device typography, which stays behind the shaping boundary, or the web, where the browser lays out. The compiler says when a container leaves a fast path (E12).

**Physics (LLP 1188): little for app verification.** It is the worked case of S2 and S5 for games: one saved representation for checkpoint, fork, save and migration, fixed arithmetic and order (D3), and readings that match on x86-64 and wasm32, with arm64 pending (`1188/bit-parity`, unmeasured). Its typed migration (D7) is the pattern for a store migration check. It supplies no projection, so a walk that reaches a physics world is `Tested` (S2). A refused step can be retried (`1188/refusal-liveness`).

**GPU executors (LLP 1187): the least.** They hold no state in the joint state. They contribute one element to S5's configuration, read by any claim about a device reply or a readback, and a method: frames assigned to an exact, numeric or native class before they run (D6). The painted id pass LLP 1196 D5b cites is LLP 1183.008.002's.

## 5. Not proposed

- Merging the plans, gates or orders of work of any cited LLP.
- A canonical restorable image (§3).
- A cheap fork of the joint state. A walk forks at the cost of its most expensive member, and replay from launch stays (LLP 1196 §4, item 1).
- A second protocol driver, monitor or simulator beside `session/verify` and `explore/` (P11).
- Any change to `model/` as the independent door and commit oracle, or any generation of its types from a shared table (W7).
- A new Contract keyword for contracts on sources, or a `requires` clause on a source (S1; P17).
- A receipt that assumes no limit is reached in place of projecting a realm's meters (S2).
- A projection for a physics world (S2).
- Bounded model checking or deductive proof of Rust kernels, account-switch noninterference, and migration verification. Each is its own document. The second compares two worlds by S2's projection, and the third uses S3's crash steps.
- `exact-js` on the web for the sake of parity with the verifier (LLP 1189 §11 Q1 stays open).
- The choice of native JavaScript engine (LLP 1198 D5; LLP 1189 §9; LLP 1192 §4).
- Lowering from TypeScript's own annotations (LLP 1189 D4.2).

## 6. Open questions

1. **Does `exact-js` keep a role after §9's stop?** LLP 1189 §9 records that the engine stops and that the snapshot and deterministic fuel are given up, and it names no other use. Every amendment marked conditional above needs the VM as an executor for verification, linked into no product. Keeping it changes §9's disposition. *Recommendation:* LLP 1189 §9 states that the stop ends the replacement of Hermes on a host and that the VM stays as the verification executor, judged by its determinism properties and by the differential record against each shipping engine, not by throughput. Until §9 states it, a module heap is `opaque` on every executor and no conditional amendment is owed.
2. **What removes the reader of handle numbers?** While an object key hashes by its handle number and a probe costs fuel, a realm that can reach `Map` or `Set` merges only with one numbered alike (S2). *Recommendation:* if Q1 keeps the VM, LLP 1189 decides it with stage H1, by one of two changes. The hash reads an identity word the object is given when it is first used as a key, drawn from a realm counter; the projection then includes that word raw for keyed objects alone. Or the charge of a lookup stops reading the probe count. The cost of either is unmeasured.
3. **Should hostless verification lay out with `layout/`?** S5 states what a receipt made through a `layout/` solver supports. No amendment here makes `session/verify` use one. *Recommendation:* yes for a native claim about a product whose registry selects a `layout/` solver for the formatting context the claim reads, one context at a time as each passes LLP 1186 §7's oracles, with the solver and measurer named on the receipt. Web claims stay with the browser checks of LLP 1196 D5b.
4. **How does LLP 1190 stand to LLP 1196's premise?** LLP 1196 preserves "no premature engine rewrite before M2" (LLP 1177 §8, item 14) and stages a copy-on-write engine core as a later trial with entry gates (§4, item 1). LLP 1190 is a draft of a new core with hostless slices built, and it does not state its relation to that item. LLP 1190 C10 and LLP 1196 §7 question 3 record only the exact-state consequence. *Recommendation:* not this document's to decide; S2 holds either way. LLP 1190 states its relation to item 14.
5. **Can a native source's reach be checked?** Nothing confines a native data crate's ambient reads, so no native source is memoized (S4). *Recommendation:* where a data crate builds for wasm32, read its reached grants from the module's imports and run a pure call in a fresh instance, as LLP 1189 §2 records `toolchain/web-bake` evaluating admitted WebAssembly under a budget; a native target then holds the tier through S5, as any other difference of configuration. Unbuilt. Until then a native source's reach is an assumption the receipt prints.
