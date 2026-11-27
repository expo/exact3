# LLP 1189: Exact's own JavaScript engine: a Rust register VM first, typed lowering onto the same bytecode later

**Type:** RFC
**Status:** Draft, 2026-11-27
**Systems:** a new engine under `js/` (`js/vm-api`, `js/syntax`, `js/compile`, `js/vm`, `js/builtins/`, `js/bridge`, `js/conformance`, `js/bench`); the value seam (`js/value`); the native engine and its host services today (`vendor/ibex/`); data modules (`data/`); the carrier (`engine/carrier`); the toolchain's bundler and bake (`toolchain/`)
**Governs:** `js/vm-api/`, `js/vm/`, `js/builtins/core/`, `js/builtins/typed-arrays/`, `js/builtins/regexp/`, `js/builtins/bigint/`, `js/syntax/`, `js/compile/`, `js/bridge/`, `js/conformance/`, `js/bench/`, `js/test262/`, `js/vm-fixtures/`
**Related:** LLP 1172.005 (E7, E11, E12, E14, E17, E19, E20, step 9, §5.1); LLP 1172.006 (E8, E12, step 13); LLP 1172.009 E12; LLP 1172.014 E7; LLP 1172.000 E19; LLP 1172.004; LLP 1172.024; LLP 1172.025 (A1, A2, A3); LLP 1177.010 (W1 to W10); LLP 1177.023 (D1, D5, §5.1, §5.2, §5.8); LLP 1185.002 (D4, Q3); LLP 1027.000; LLP 1027.002 D2; LLP 1027.008; LLP 1029; LLP 1115; P9, P11, P12, P13, P14, P15, P18, P19

## Properties

| Id | Statement | Check | Status |
|---|---|---|---|
| `1189/register-ic` | A warmed, eligible named-property access on an ordinary object at a site that has seen at most four shapes completes with at most four shape comparisons (and one validity check for a prototype hit) and no walk of the shape tree or the object's property table (E1). | `cargo test -p exact-js-vm --test ic seeded_register_ic` | holds |
| `1189/call-frames` | The dispatch loop drives forwarding calls, construction, accessors and resumptions at a native dispatch depth of one. Stack exhaustion throws at the call site, and a rejected resumption remains available (E1). | `cargo test -p exact-js-conformance --test frames` | holds |
| `1189/no-json-seam` | A typed record round trip preserves aliases and refuses mismatched answer fields with their paths (E2). | `cargo test -p exact-js-conformance --test smoke seeded_no_json_seam` | holds |
| `1189/snapshot-digest` | The same bytecode given the same session inputs and completions yields the same canonical snapshot encoding, byte for byte, on x86-64 Linux, arm64 macOS and wasm32 (E3). | — | unmeasured |
| `1189/restore-equal` | The checked ephemeron and cleanup replay preserves its answers, charge, fuel and weak observations across the original, fork and restored realms (E3, E9). | `cargo test -p exact-js-typed-arrays --test heap seeded_ephemeron_fixpoint_and_ordered_cleanup_replay` | holds |
| `1189/rooted-allocation` | Temporaries retained across allocation remain reachable while the development collector runs at every reservation (E3). | `EXACT_JS_GC_STRESS=1 cargo test -p exact-js-conformance --test rooting` | holds |
| `1189/byte-cap` | The bytes charged to a realm are the sum of its committed 16 KiB heap pages, its large records, its tables and its retained host buffers under one canonical size table that is the same on every host, and an allocation past the cap stops the call, retires the realm, and leaves other realms and the process running (E4, E5a). | `cargo test -p exact-js-conformance --test containment seeded_byte_cap` | unmeasured |
| `1189/overhead-bound` | The real memory a realm holds stays within 1.15 times its charge plus 256 KiB (E4). | — | unmeasured |
| `1189/fuel` | The fuel a call spends is the same on every host for the same bytecode and inputs, no built-in runs more than 4,096 units of work between fuel checks, and a call past its fuel stops the call and retires the realm (E5, E5a). | `cargo test -p exact-js-vm --lib work::tests` | unmeasured |
| `1189/refused-forms` | A module that uses `with`, sloppy-mode code or a computed dynamic `import()` is refused at build, naming the use, and `eval` and the `Function` constructors throw `EvalError` when called (E6). | `cargo test -p exact-js-syntax -p exact-js-compile refused_forms` | holds |
| `1189/builtins-by-use` | A module whose bytecode and manifest reach no `RegExp`, `Intl`, `Proxy` or typed array links none of their code or data, and an update reaching a unit the installed binary lacks is refused by name (E7). | — | unmeasured |
| `1189/verified-bytecode` | Bytecode that fails the loader's verification of operands, jumps, exception tables, registers, constant indices and WTF-8 strings is refused before any of it runs (D2). | `cargo test -p exact-js-vm seeded_verifier_rejects` | holds |
| `1189/no-parser-in-release` | A release binary links no JavaScript parser or compiler (D2). | `cargo test -p exact-js-conformance --test link_by_use seeded_no_parser_in_release` | holds |
| `1189/no-c` | The engine and its built-ins compile from Rust alone, with no C or C++ compiler on any target (E8). | `cargo test -p exact-js-conformance --test link_by_use seeded_no_c` | unmeasured |

## Verification scope

The Phase 2 checks ran on x86-64 Linux. The VM, core and typed built-ins, VM interface and bridge type-check for wasm32. The snapshot wire format uses page ABI 2 and reads versions 2 to 19. Version 19 adds module namespace records and the per-entry callbacks of pending keyed promises. Version 18 adds compactable Map and Set records with insertion indices and spare capacity for arrays and dictionary records. Version 17 adds buffer bounds and length-tracking views. A snapshot without those records writes version 16. Each version adds to the one before: 3 retained plan values and shared text by content; 4 functions' own properties and metadata; 5 intrinsic prototypes holding replaceable built-in function objects; 6 property descriptors, accessors and integrity flags; 7 for-in enumeration records; 8 class records with realm-local private names; 9 suspended generator frames and iterator records; 10 async frames and async generator request queues; 11 the promise state async iteration resolves through; 12 promise capability and rejection-element records; 13 proxy records and the revoker; 14 BigInt values as canonical little-endian limbs in the paged heap; 15 the clipped `Date` time value; 16 programs that need the `RegExp` unit, whose compiled patterns are paged heap records. A record or program a version does not admit is refused as an invalid record layout, so a newer image relabelled with an older version fails before the realm runs when it holds such a record; layouts admitted without a new version (array keys and entries, string iterators, two-word getters, any-object instance prototypes, bound functions, a boxed BigInt from version 14) restore under the version that admits them, so relabelling an image without the gated kinds is not detected. Restore follows class parents when it checks prototype chains, and refuses a cycle through them. An older checkpoint recovers the error constructors its global slots retain. The checkpoint check computed the digest on x86-64 Linux only. Its fixtures assert the current and the version 2 digests. No cross-target digest is established. Three-host digest, charge and fuel equality await execution on arm64 macOS and wasm32.

The local replay checks compare answers, fuel, charge, weak observations and host effects. The containment suite checks local heap and fuel exhaustion, handler bypass, retirement and catchable recursion depth. The maximum interval between fuel checks across all built-ins remains unmeasured. The dependency check sees no C compiler build dependency in the examined packages. The all-target build with no C compiler on the path remains unmeasured.

The typed-array, regular-expression and BigInt link tests exercise refusal without the provider and execution with it. `Proxy` with `Reflect` and `Date` are compiled into the VM and selected per realm, not linked by use, and the update envelope is unbuilt, so `1189/builtins-by-use` stays unmeasured.

## Summary

Native hosts run app data modules in Hermes, vendored through `vendor/ibex/`. It works, and it costs: a lean VM archive of about 5.9 MB before linking, whose linked share is unmeasured, 1.1 MB of heap on one ported app's first screen (LLP 1172.006), a C++ build with its own toolchain receipts, ICU tiers and per-platform bundles, a Linux build without `Intl.Collator` (LLP 1172.005 E14), limits stated in wall time (E17), and a heap that a checkpoint cannot hold (LLP 1172.009 E12). LLP 1172.006 step 13 asks whether a small C interpreter should replace it; LLP 1185.002 Q3 asks the same for real backend SDKs. This RFC proposes a third option and the experiment that decides it:

- **Direction (D1).** Build one engine, in Rust, for Exact's data modules: a register-bytecode VM with shapes and inline caches, compiled at build, with a deterministic heap that snapshots, restores and forks at turn boundaries, a hard memory cap over committed pages and large records, and deterministic fuel. It replaces Hermes on a host only when that host's gates pass (§9). The web keeps the browser's engine (LLP 1172.005 E14).
- **The typed-TypeScript compiler is not a second engine (D4).** Types lower onto the same bytecode and value representation, as an optimisation the VM can always do without. Shapes the plan declares are used from the first slice; TypeScript's own annotations are used only once a bounded prototype with full value guards shows they pay.
- **Phase 2 proves the risky claims first (§8).** It starts from hand-assembled bytecode: one closure, one mutable record, one backing store, one queued job and two pending host calls, forked, replayed, capped and out of fuel through the public interface. Only then the front end, the core built-ins, one pinned SDK operation and the measurements against the first baseline and Hermes. An exit gate after Phase 2 continues, redesigns once within a fixed window, or stops (§9).
- **What it must still earn.** JavaScript's long tail (§6) and the SDK matrix are most of the work, and §9 states the outcome for every result: replace, continue, or stop.

Nothing here adds a byte to an app without a data module (LLP 1172.005 E19, P9).

## 1. The question

A data module is for logic and SDKs (LLP 1172.005 E19): a protocol client, a parser, a sync engine, a schema library. Exact needs four things of the engine that runs it.

1. **Bounded failure (E17).** A module has a 64 MiB heap and a 100 ms turn, and reaching either stops that call and contains the failure to its realm. Wall time differs by device and load, so the same module passes on one phone and fails on another; and on the web TypeScript's enforcement profile is open (LLP 1177.023 §5.2).
2. **Reproducible state (LLP 1172.009 E12).** A checkpoint holds every store and the ordered events, and names a data module's heap as outside it. The hostless explorer (LLP 1172.000 E19) re-runs a module from its start for each schedule, and a reopened checkpoint cannot show the module's state at the failure.
3. **A cheap seam.** Values cross as JSON text through `serde_json` on native (`js/value`); encoding one 8.4M-unit argument took 4.6 ms on the page's main thread against a 2 ms budget (LLP 1177.023 step 2; LLP 1172.005 E7). Most of that cost is Exact's adapter, not the engine: Hermes's native interface can expose records as host objects without text. What only an engine of Exact's own can add is strings and buffers that share the plan's allocations and records whose shapes the engine's caches already know (E2). J2 measures both paths (§7).
4. **Pay for what you use.** An app with `app.ts` pays for the whole engine (LLP 1172.006 E8).

Of the four, the engine-only capabilities are the snapshot (2), deterministic limits (1), the Rust-only build, the size, and the seam's sharing (3). Hermes is a register-bytecode engine with bytecode compiled ahead of time; on throughput it is the stronger baseline, and this RFC sets a floor against it rather than claiming to outrun it. The first baseline interpreter is smaller and also C; it is a stack-bytecode interpreter. Both are runtime baselines (§7), and neither is ruled out until §9's gates are read.

## 2. What exists today

- **The engine.** `vendor/ibex/crates/hermes-lean-sys` links Hermes per target from receipt-verified bundles (base, English and full ICU tiers; an Android bundle at API 29). The engine is linked only with `app.ts`.
- **Host services are already engine-neutral.** `ibex2` is a Rust standard library reached through one host-call surface, `hostCall(op, args)` (`boundary_abi.rs`, `host_opcodes.rs`): primitives, strings and byte spans in, Rust-owned values out, nothing serialised. Console, text encoding, URL, crypto, timers, HTTP and WebSocket transport, key-value, SQLite and secrets sit behind it. The JSI adapter is the only Hermes-specific layer, so an engine in Rust calls the same operations as Rust functions.
- **The bundler.** The toolchain bundles TypeScript with Rolldown (`package.json`), which strips types, lowers TypeScript-only constructs and converts CommonJS packages to ES modules.
- **The value seam.** `exact-js-value` converts plan values by their declared shape (`js/value/src/lib.rs`). Its native adapters hold `serde_json` values.
- **The rules a module already obeys.** Release builds remove `eval` and the `Function` constructors and freeze shared prototypes (E17). A module reads no ambient clock or randomness (LLP 1027.000). A VM never moves between threads (LLP 1027.002 D2), and a module's engine has a thread of its own (LLP 1172.005 step 9).
- **A metered interpreter already ships in the toolchain.** `toolchain/web-bake` evaluates admitted WebAssembly with a finite instruction budget and a declared memory maximum (LLP 1177.023 §5.4).
- **Known gaps.** `effect`, zod 4 and `effect/rpc` are refused (E17). Pure-JS backend SDKs failed admission with 83 banned-global errors behind guarded feature checks (LLP 1185.002 D4).

## 3. The three bets

| | Bet A: a Rust JavaScript VM | Bet B: an ahead-of-time typed-TypeScript compiler | Two tiers |
|---|---|---|---|
| What it is | A compiler to register bytecode, run by an interpreter with shapes and inline caches | A checker for a typed TypeScript subset that emits specialised code with unboxed numbers and fixed record layouts | Bet B for Exact's own typed modules, a VM for package code |
| Runs `zod`, `effect` and SDKs | Yes, once the tail in §6 is built | No: packages ship JavaScript and declaration files, and their code is dynamic | Only in the VM tier |
| Throughput on typed code | Inline caches recover much of what types know, after warm-up; how much is measured (D4) | Best, where its subset holds | Best in tier B |
| Updates on iOS | Bytecode is data; an update ships it (LLP 1172.014 E7, LLP 1029) | Native code cannot ship in an update; bytecode output reduces to Bet A's compiler with types | Tier B's native output narrows update reach |
| Soundness | The language's own semantics | TypeScript's types are unsound by design (`any`, casts, bivariance), so every boundary still needs a guard | A second tier can preserve the semantics through guards, runtime helpers and deoptimisation, at the cost of a second code generator and runtime (P11) |
| What it costs | A compiler, a VM and the built-ins: the tail is most of it | A checker for a subset that moves with each TypeScript release, plus everything Bet A needs at the boundary | Both |
| The niche it fills | Every module an app writes or imports | Heavy pure computation, which Rust already serves (LLP 1172.005 E20), and small bounded logic, which Contract serves (LLP 1177.023 D4) | |

Bet B alone fails E17's own check (`effect`, zod 4 and `effect/rpc` build and run), and native output breaks updates without an interpreter (LLP 1172.005 §5.1 reaches the same conclusion for the plan). A separate second tier costs a second code generator and narrows update reach. Specialisation on the same bytecode is D4.

## 4. Decisions

- **D1. One engine, written in Rust, for data modules on native hosts.** `exact-js` runs every TypeScript and JavaScript data module, the app's and its packages', under one semantics. It replaces Hermes on a host only when that host's gates pass (§9). Until then Hermes stays the native engine and E14 is unchanged: the engine is a choice and not the contract.
- **D2. Bytecode is compiled and verified at build; release binaries link no parser.** The toolchain, prebuilt like the rest of it (LLP 1172.025 A1), bundles the module, checks it (E6) and compiles it to versioned bytecode (P18). Each bytecode artifact carries its format version, its fuel-table version and the built-in units, Unicode table tiers and `Intl` locales it requires. The loader verifies every operand, jump target, exception-handler range, register index, constant index and WTF-8 string constant before any of it runs, and refuses what fails by name; a verified program cannot make the VM index out of bounds. A release binary links the VM and the built-ins its bytecode reaches, and no parser or compiler. Development builds link the compiler for the dev loop's reload. An update ships bytecode, which iOS permits as it permits the plan (LLP 1172.014 E7).
- **D3. The language is a strict, module-only profile of ES2024 (ECMA-262 15th edition).** The profile is one table (P15): what is in, what is excluded (E6), E17's frozen shared intrinsics, and the answer Exact gives for each implementation-defined behaviour (§5.11). The compiler refuses what it excludes, the conformance filter reads the same table, and the differential harness scores implementation-defined results by it.
- **D4. Typed lowering is a pass on the same bytecode, decided by a bounded prototype.**
  1. *Shapes the plan declares.* A source's argument and answer shapes are in the plan's `sources` table. The bridge pre-builds one hidden class per declared record type, so record objects arriving from the plan share it and each site's cache hits from its second access. This is in the first slice.
  2. *Shapes TypeScript declares.* TypeScript's annotations are unsound, and two objects with the same hidden class can still hold different value types in the same slot (e.g. `{x: 1}` and `{x: "1"}`), or a callback can mutate a field between reads. A later pass may compile a specialised bytecode path with unboxed numbers in registers only if every load of a typed field or return from a call guards the value's tag and deoptimises to the generic path at the current bytecode offset (never re-running a side effect that already happened) when the tag is wrong, and invalidates across any call or mutation that could alias the field. The frame's register map tells the collector which registers hold raw numbers. If built, the toolchain reads annotations from TypeScript before Rolldown strips them.
  3. *How it is decided.* After Phase 2, a bounded prototype hand-specialises the bytecode of two workloads with identified opportunities (J1 and J7) with all value guards and deoptimisation points in place, and checks identical results under deliberately wrong annotations and under mutating callbacks. The pass is built only if both are more than 1.5 times faster; the reading and what reverses it are recorded under W9.
- **D5. Values cross by shape, never by text.** A call's arguments and answer move between plan `Value`s and the heap by the declared shape (E2). Across a carrier's message they use the plan's value encoding (LLP 1177.023 D5). JSON remains the format of `JSON.parse` and of the wire, not of the seam.
- **D6. Not chosen.**
  - *Adopting a small C interpreter with an allocation ceiling.* It is smaller than Hermes and well tested, and §7 measures it. It keeps a C toolchain on every target, its heap is not snapshotable through its interface, and its limits are a malloc ceiling and an interrupt callback rather than a deterministic page charge and fuel count. It is §9's fallback.
  - *Patching Hermes for snapshots, caps and fuel.* Each is a change deep in a C++ engine maintained elsewhere, carried in `EXACT-PATCHES.md` forever, and still leaves the C++ surface and the size.
  - *A just-in-time compiler.* iOS gives an app no writable executable memory, it would be a second code generator (P11), and every app with a module would pay its bytes (P9).
  - *A separate second execution tier* (§3).
  - *The engine on the web by default.* The browser's engine is faster than any interpreter compiled to WebAssembly and costs no bytes (E14). §11 Q1 asks whether a worker should run `exact-js` in WebAssembly for TypeScript's enforcement profile.
- **D7. `Intl` is deterministic: one pure-Rust implementation, its data sliced at build, the same on every host.** The locale and the time zone are session inputs, recorded in the causal record like the clock (LLP 1027.000). A module's formatted strings are therefore the same on every host, in the explorer and after a restore, which E3 requires; they may differ from the platform's own formatter. Formatting that the person sees as the platform's is Contract's and the platform's (LLP 1115; LLP 1172.004), not a data module's. The data covers the app's declared locales and carries a size bar (§7).
- **D8. The front end reuses a parser; the compiler is Exact's.** The parser the bundler is built on is pure Rust, handles TypeScript and JavaScript, and keeps source ranges. `js/syntax` checks Rolldown's post-bundle ES module output (E6) over its tree and lowers it to the compiler's input, with a check that Rolldown does not silence any E6 refusal; `js/compile` is written here. Parsing, lowering and compilation run on a thread with a 64 MiB stack, and a module nested deeper than 1,024 levels, a function boundary counting three, is refused with `e6.nesting` before the parser runs, so nesting cannot overflow the toolchain's stack. Since the parser runs only in the toolchain (D2), reusing it costs no shipped byte. *Reversed if* its tree loses information the profile check or P19 needs, or its releases break the lowering more than once a quarter; then `js/syntax` grows its own parser under a new ceiling.
- **D9. What this amends.** If adopted, LLP 1172.005 E17 changes in three ways: its 100 ms turn limit becomes a fuel budget calibrated per device class with a seconds-scale wall-time backstop (E5); its 64 MiB heap limit becomes the committed-page and large-record charge (E4); and a limit failure retires the realm, losing in-memory module state since its last start (E5a), matching LLP 1177.023 §5.1's stateful-actor retirement rule. E14's native engine changes per host as §9's gates pass. All amendments are made in LLP 1172.005 in the change that ships them, and not before.

## 5. The engine's end state

### 5.1 E1. Register bytecode, hidden classes and inline caches (P1)

- Instructions are three-address over a frame's registers, with 8-bit operands and a wide prefix. Locals live in registers; a variable a closure captures lives in an environment cell, decided by the compiler's scope analysis.
- An ordinary object holds a shape id, inline slots and an overflow array. Shapes form a transition tree per realm. An object becomes a dictionary after 64 named properties or a deletion other than its last property, and a realm's shape count is capped, past which new objects start as dictionaries; dictionaries, accessors, exotic objects and indexed elements have their own paths.
- Arrays keep an element kind: packed integers, packed doubles, packed values, holey, dictionary.
- Each named-property site has an inline cache in its function's feedback array: monomorphic, then up to four shapes, then a realm-wide cache keyed by shape and property. Every property cache hit checks the shape table's generation. A read through the prototype chain also checks a validity epoch advanced by a prototype change, including deletion. Epoch rollover discards inherited entries before reusing an epoch. Calls cache their target.
- JavaScript frames live in a VM-owned stack. The dispatch loop pushes bytecode calls, constructors, accessor calls and suspended frame resumptions. Forwarding calls use the original caller's destination. A depth past 10,000 frames throws a catchable `RangeError` at the call site. The regular exception handlers unwind those frames and run pending `finally` blocks. Fuel still bounds a loop that catches the error. The stack's bytes are charged (E4).
- A native built-in that must continue after calling JavaScript can re-enter the dispatch loop. The bound is 32 nested native callbacks. A refusal is a catchable `RangeError` in the invoking frame and propagates through regular exception handling. A refused resumption leaves its suspended frame available. A call of a proxy continues as a VM call of its target or of its `apply` trap, and counts against the frame limit, not this bound. Re-entry sites are property operations of native built-ins, the other proxy traps, array callbacks (including sort comparators), iterable acquisition, iteration and closing inside built-ins, promise executors and thenable assimilation, promise reaction and cleanup callbacks, object and set callbacks, JSON revivers and replacers, string replacement and regular-expression protocol callbacks, coercion hooks and locale conversion, and construction requested by an active native operation such as `Reflect.construct`. Promise and cleanup jobs that start from the turn dispatcher enter with an empty native dispatch stack.
- The engine is safe Rust (`#![forbid(unsafe_code)]`). A `match` dispatch loop is slower than a C interpreter's computed jumps, so the throughput bet rests on fewer instructions and on caches, and is read at G1 (§9). Lifting the rule for named dispatch functions, with Miri tests, is a W9 fork taken only on that reading.

### 5.2 E2. A seam without text (D5)

The dependency check covers direct normal edges from the bridge, VM and interface to the JSON codec. The value crate makes the codec reachable transitively.

- *Records in.* A plan record arriving as an argument becomes a record view: an object whose shape is its declared type's hidden class and whose slots read the plan's immutable `Items` in place. A nested record or list read twice from the same view returns the same object, cached in the view. Every mutating internal method (`[[Set]]`, `[[DefineOwnProperty]]`, `[[Delete]]`, `[[SetPrototypeOf]]`, `[[PreventExtensions]]` and private-field addition) first converts the view into an ordinary object in place, keeping its handle, so identity survives.
- *Ownership.* A view holds a counted reference to the plan value, charged at its canonical size when made (E4), so it may escape into a closure, a queued job or a snapshot; an encoded snapshot carries the plan value by content (E3).
- *Answers out.* An answer is read slot by slot into a `Value`. A matching shape gives the slot locations and nothing more: each field's value is checked against its declared type as it is read, recursively, and a mismatch fails the call by field path (LLP 1172.005 E20).
- *Strings.* Strings are WTF-8 with an all-ASCII flag and their UTF-16 length stored when made. ASCII and pass-through text share the plan's allocation, charged when made and encoded by content in a snapshot like a record view (E3). Concatenating a string ending in a lead surrogate with one starting with a trail surrogate joins them into one four-byte sequence; slicing between the halves of a supplementary character yields the two surrogates. A non-ASCII string builds its UTF-16 offset index eagerly at creation (one 32-bit offset per 64 code units, charging its bytes and its creation fuel then, and rebuilt deterministically at snapshot decode at zero runtime fuel), so reading a string never changes `charged_bytes()` or spends different fuel after a restore. A string holding a lone surrogate cannot become a plan string and is refused by name at the seam (P13).
- *Bytes.* An `ArrayBuffer` may start out sharing an immutable host buffer: a request body, a file read or a page of a windowed collection (LLP 1172.026). The host does not mutate bytes while a realm shares them. The language has no read-only buffer, so the first write through any view copies the bytes into a private backing store owned by that `ArrayBuffer`, transferring the existing charge rather than charging twice, and every view of it sees the copy. The first write meters the host backing in chunks of at most 4,096 bytes. When the host detaches the buffer, an indexed typed-array read yields `undefined`, an indexed write has no effect, and a `DataView` access throws `TypeError`.
- *Collections.* A cursor over a window is an iterator yielding a fresh record view per row, so a row the module keeps stays valid after the cursor advances, and no row's fields are copied.

### 5.3 E3. A deterministic heap that snapshots, restores and forks (P12, P16; closes LLP 1172.009 E12 for data modules)

- **Values.** A value is a 64-bit word. A number is an IEEE double; every NaN is canonicalised to quiet NaN `0x7ff8_0000_0000_0000` when it becomes a value, and `-0` is kept. Other values are tagged in the quiet-NaN space above `0x7ff8`: `undefined`, `null`, booleans, 32-bit integers, and a 32-bit heap handle with its kind. Handles are freed and reused in deterministic LIFO order. Allocation prefers the matching size class, then the lowest numbered class with a free handle. The handle table charges its reserved slots. Raw byte copies preserve the bytes in an `ArrayBuffer`. Float32 and Float64 numeric writes store canonical quiet NaNs, and numeric reads canonicalise NaNs as they become values.
- **Pages and large records.** Small allocations live in 16 KiB pages of size-classed slots (16, 32, 48, 64, 96, 128, 192, 256, 384, 512, 768, 1,024, 2,048 and 4,096 bytes); anything over 4 KiB (long strings, large element arrays, backing stores) is a large record, its own unit of copy-on-write. Pages hold only fixed-width little-endian fields and handles, never a native pointer, `usize` or Rust enum layout, so a page means the same on every target. Empty pages are returned to the allocator on sweep.
- **Collection.** Precise mark-sweep, non-moving, with both mark bitmaps and free-slot bitmaps stored outside the pages, so neither marking nor sweeping writes a page a snapshot shares. Every allocation site — in bytecode or in a built-in — may trigger collection before crossing the cap: Rust built-ins root live handles on an explicit VM root stack, and any built-in that re-enters JavaScript pushes a VM frame first, so no unrooted handle ever crosses a collection. Collection runs when live bytes pass the threshold (which starts at 256 KiB and doubles after each collection, halved when live bytes fall below a quarter of it), or when a new page or large record would pass the cap; it never runs on a timer or on process memory pressure. An optimized development build with `EXACT_JS_GC_STRESS` collects at every allocation reservation, in addition to the ordinary pressure checks. These extra collections leave the script fuel and collection threshold as they were before the check. `WeakMap` and `WeakSet` are ephemerons, resolved by fixpoint during marking. `WeakRef` targets are kept until the end of the current job (ECMA-262's `ClearKeptObjects`), and `FinalizationRegistry` callbacks run as a queued host task after the turn’s microtasks. The task visits them in registration order and currently loses the remaining batch if a callback throws.
- **Realm state.** Shapes, atoms, interned strings, the module environment, the job queue, the pending host-call table and pending export-call table (§5.9), the collector threshold and free-list state, the fuel counter and the session inputs all belong to the realm and live in its pages or tables. Pure data Web API objects (`URL`, `URLSearchParams`, `Headers`, `Request`, `Response`, `EventTarget`, `AbortController`, `DOMException`) are ordinary realm objects and snapshot with the heap. Nothing is process-wide and mutable (P12). The core built-ins' intrinsics are an immutable image in the binary, shared by every realm and copied into a realm's pages only when written, so an empty realm is cheap (§7).
- **Snapshots, legal only at a turn boundary.** A snapshot is taken only between turns: no frame is running and the microtask queue is empty; queued host tasks, pending host calls and pending export calls are part of the snapshot. It has two forms:
  - *In memory,* for forks: each snapshot or fork copies its mutable pages and large records at admission. It reserves one copy of each page and large record and the tables it holds against the separate **snapshot-holder budget** before allocating. If space is unavailable, admission returns `SnapshotBudget` before changing the realm. The reservation lasts until the snapshot or fork is dropped. Host-backed buffers stay shared and follow E2's first-write rule. A live turn does not consult the holder budget.
  - *Encoded,* for checkpoints and launch: a versioned canonical serialisation of every live page, large record, free-list and collector threshold, realm table, pending call table, queued host task and session input in a fixed order, with the format version, the VM's page ABI version and the bytecode's digest in its header. A restored or forked realm starts with a fresh shape generation and empty inline-cache feedback and realm-wide property cache. These caches rebuild on use and affect neither `charged_bytes()` nor `fuel_spent()`. Plan values that record views reference, shared plan strings, and host buffers that `ArrayBuffer`s still share are encoded by content; UTF-16 offset indexes of non-ASCII strings are rebuilt deterministically on decode at zero runtime fuel. `1189/snapshot-digest` is SHA-256 over this encoding. Decoding validates every handle, length and table before the realm runs, so a corrupt or mismatched snapshot fails by name and never panics.
- **Restore and fork.** Each realm instance has a monotonic **generation**.
  - *Forking* creates a new realm with a fresh generation, copying the snapshot's pending-host-call and pending-export-call tables. Every pending request in that table is deliverable once to that fork under the fork's generation; "ended" is per realm. The explorer can therefore fork at a snapshot and deliver recorded completions to the fork in any order, while a late completion stamped with a retired realm's generation is refused and spent.
  - *Restoring from a checkpoint* creates a fresh realm from the encoded snapshot (`from_checkpoint`), preserving its recorded session inputs (clock, PRNG state, locale, time zone) and pending-call tables, and replays the recorded completions against that realm's generation, never issuing an external effect a recorded completion already answers (LLP 1172.009 E12).
- **Launch.** The toolchain may evaluate a module's top level at build under the same fuel and heap caps, with every host operation and every session-input read refused by an uncatchable build-only abort (so user `try`/`catch` cannot swallow it and leave a half-initialised heap). Any refusal discards the evaluation whole, and the module is evaluated at launch as today. A clean evaluation ships its encoded launch snapshot; launch opens it with `from_launch_snapshot(snapshot, limits, session_inputs)`, which supplies the live session's clock, seed, locale and time zone. A snapshot whose versions do not match the installed VM is refused and the module is evaluated at launch.
- **Outside the snapshot.** Native handles (an open database, a socket, a platform grant) stay outside, as LLP 1172.009 E12 says: a snapshot names each one it holds, and a restore reopens or fails it by name.

### 5.4 E4. A hard cap over committed pages and large records (E17)

- **The charge.** A realm's `charged_bytes()` is the sum of:
  1. 16 KiB for every non-empty heap page currently committed to the realm;
  2. the canonical byte size of every large record (over 4 KiB) and every retained host buffer or plan allocation;
  3. the canonical byte size of the VM stack, the realm tables (shapes, atoms, pending calls, job and task queues) and the eager UTF-16 offset indexes.
  Because page size, size classes, handle reuse and GC thresholds are architecture-independent, `charged_bytes()` is identical on x86-64, arm64 and wasm32. Charging committed pages closes the fragmentation bypass: keeping one live object per 16 KiB page across size classes charges the full 16 KiB per page, so a module can never pin hundreds of megabytes under a 64 MiB cap. A small view that retains a large allocation is charged for the allocation.
- **Real memory bound.** Out-of-band mark and free bitmaps (2 bits per slot, at most 1/64 of page bytes), page-table headers, the collector's mark stack and transient reallocations are outside the charge and bounded: the bar for live backing memory is `1.15 * charged_bytes() + 256 KiB` (`1189/overhead-bound`), including under sparse-page fragmentation and repeated allocations. The sparse fixture records allocator readings. It does not read peak allocation and charged bytes together. Process RSS is measured separately from a stated baseline. The collector's mark stack is reserved at 1/64 of the cap; overflow falls back to a bounded-slice rescan. The collector switches to rescan at the declared reserve, independently of the native vector’s capacity.
- **Failing.** Before any allocation (a new page, a large record, a table growth or a shared buffer) would push `charged_bytes()` over the cap, the allocator collects; if still over, the allocation fails and the call terminates as `limit: heap`, naming the evaluation. Collection never overshoots the cap.
- The default cap is E17's 64 MiB; the build may declare less per module.

### 5.5 E5. Deterministic fuel (E17)

Dense arrays and dictionary objects append in place while their record has room. Small records use the page's size class and large records grow to the next power of two in bytes. Checkpoints store the occupied prefix and preserve its reserved capacity. An append debits the words added and, at growth, the prefix and backing words it copies or initializes. Dictionary key search still charges for its comparisons.

Map and Set double bucket and row capacity when full. Compaction rehashes live rows when deleted rows outnumber live rows, and `clear` replaces the table with its minimum capacity. Each row has an insertion index that survives compaction. Iteration resumes at the first row at or beyond its saved index, including across checkpoints. The heap charges the complete table. Rebuilding debits the words scanned and written, the keys hashed and any extra probes.

- An instruction costs one unit. A built-in charges inside its loops in proportion to its work, by a published table: a sort per comparison and per element moved, a string operation per UTF-16 code unit, a regular expression per backtracking step, `JSON` per byte, a typed-array copy per element, a `BigInt` operation per limb, a map's rehash per entry, and collection per 64 objects marked or rescanned (so an allocating garbage loop cannot pause a turn without paying fuel). A built-in checks its fuel at least every 4,096 units. The compiler places a check at every back-edge and call, and at least every 1,024 instructions of straight-line code. Time spent waiting on an asynchronous host call costs no fuel; a synchronous host call charges a fixed table cost plus its input byte length.
- The fuel table is versioned with the bytecode format. Version 3 charges string equality, property-name comparisons, decimal element-index parsing, dictionary deletion and key gathering before their work. The metered operations spend one fuel per four units of work, rounded up per batch. Byte comparisons and dictionary key gathering check every 4,096 bytes or entries. The decimal parser rejects a name longer than ten bytes before scanning any digits. Dictionary deletion pays for retained slots and descriptor rows before moving them. A named-property cache hit pays the cost recorded by its corresponding cold lookup. A checkpoint requires its embedded bytecode's fuel-table version and refuses an unsupported version during admission. Each device class's fuel budget is calibrated on that version, with twice the corpus's p99 as headroom, and recorded with every checkpoint so a replay uses the exact budget the original ran under.
- A call past its fuel fails as `limit: fuel`. E17's 100 ms becomes that budget (D9). A seconds-scale wall-time backstop remains in the host; hitting the wall-time backstop before fuel runs out is reported as a distinct failure (`limit: wall_backstop`) and treated as a fuel-table calibration bug, never conflated with `limit: fuel`.

### 5.6 E5a. What a limit failure leaves behind

- A `limit: heap` or `limit: fuel` failure unwinds every frame without running a `catch` or `finally` block, closing an iterator or calling a disposer; only engine-owned cleanup runs.
- The realm is then retired: its generation advances and no further call or completion is accepted on it. The host starts a fresh realm from the launch snapshot or by evaluation; in-memory module state accumulated since launch is lost, and state that must survive lives in a store (LLP 1172.009). This amends E17's "fails that call alone" to match LLP 1177.023 §5.1's stateful-actor rule (D9): the failure is contained to the realm, never the process or other realms, and in-memory module state is not rolled back across committed turns unless the host explicitly kept a turn-boundary snapshot and restores it.
- An external effect the failed call already posted stays issued: a sent request is not unsent. Its completion, arriving for the retired generation, is refused at the door and spent. A durable operation's outcome is recovered by its identity or reported `unknown` (LLP 1172.005 E12; LLP 1177.023 §5.1).

### 5.7 E6. A strict profile, checked at build (P13)

An artifact without `__init__` may not store to slots 2 through 4, which belong to the module initializer. When an older checkpoint contains those slots as scratch globals, restore maps the legacy reads and writes to separate slots and encodes them back in the original layout.

- **Refused at build, naming the use:** `with`; sloppy-mode scripts; a dynamic `import()` whose specifier is computed; a negative Test262-style early error. Module code is strict, and the bundler's output is one ES module per data module with its statically imported chunks.
- **Present and throwing:** `eval` and the `Function`, `AsyncFunction`, `GeneratorFunction` and `AsyncGeneratorFunction` constructors exist and throw `EvalError` when called, as a browser page does under a content security policy without `unsafe-eval`. A release binary has no compiler to run them (D2), and a package that tests for them in a `try` and falls back (zod 4 does) runs unmodified. The build reports each call site.
- **Excluded from the profile:** Annex B except the `__proto__` key in object literals; `Function.prototype.caller` and `arguments.callee`; `Atomics` and communication between agents. A `SharedArrayBuffer` can grow within one realm.
- **Guarded host globals (E17).** Admitted feature-detection forms: `typeof X !== "undefined"`, `typeof X === "undefined"`, `"X" in globalThis`, `globalThis.X != null` and `Boolean(globalThis.X)` guarding a branch, where `X` is a global outside E14's set (such as `window`, `document`, `process`). An unguarded read of an absent host global is refused at build.
- **Computed global access is allowed.** `globalThis[key]` reads and writes the global object like any other object (`effect` keeps its registry under a symbol key there).

### 5.8 E7. Built-ins linked by use, with data pruned at build (P9)

- **Units.** The core (objects, functions, arrays, strings, numbers, `Math`, `JSON`, errors including `AggregateError` and `cause`, `Symbol`, iterators, `Promise`, `Map`, `Set`, `WeakMap`, `WeakSet`, `queueMicrotask`) is one link unit. `RegExp`, typed arrays with `ArrayBuffer` and `DataView`, `Proxy` with `Reflect`, `Intl`, `BigInt`, `WeakRef` with `FinalizationRegistry`, `String.prototype.normalize`'s tables and `structuredClone` are each their own, reached only from the registry the build generates (LLP 1172.006 E8).
- **Sound static reachability.** Release reachability never depends on development test coverage: a path unseen in development cannot fail in release. A unit is linked if any static witness in the bundled bytecode reaches it:
  1. its global name or syntax (a regular-expression literal reaches `RegExp`; a `BigInt` literal reaches `BigInt`);
  2. any intrinsic property name that constructs it (`match`, `matchAll` or `search` reaches `RegExp`; `normalize` reaches the normalisation tables; `toLocaleString` or `localeCompare` reaches `Intl` only if the app declares locales);
  3. any host operation that returns it (a host call answering bytes reaches typed arrays);
  4. any computed property read `obj[expr]` where `expr` is not statically a symbol (so `globalThis[Symbol.for(...)]` does not trigger every unit) and is not provably an integer index: a computed string-keyed method call on a value that could be a string reaches `RegExp` and `normalize`, and a computed non-symbol lookup on `globalThis` reaches all units, unless the app's manifest explicitly declares a smaller closed set of units (and accepts that reaching an omitted unit throws `TypeError` by name).
- **Data.** `RegExp` links the Unicode property and case-folding tables only for the properties its literals name, in coarse tiers; a `RegExp` constructed by name from a computed pattern or flags links all of them, and the build reports the cost; a constructor reached some other way (a `.constructor` read) links none, and a property escape it compiles is refused when it runs. `Intl` data covers the declared locales (D7). Without `Intl`, `toLocaleString` and `localeCompare` behave as ECMA-262 allows without ECMA-402, by the profile's table.
- **Updates.** The units, table tiers and locales a binary links are part of its update envelope (LLP 1172.014 E7). The classifier compares each update's bytecode requirements (D2) with the installed binary and refuses an update that reaches something the binary lacks, naming it and saying that it needs a new binary. An author who wants update reach declares the units ahead in the manifest: size and reach are one choice.

### 5.9 E9. One turn with the door (P14)

An uncaught script value at the door carries stable text and a handle owned by that realm. The host can read a value or a named data property against a declared shape without running script. Getters are refused. The host releases the handle when finished and releases all handles before taking a snapshot. Retirement invalidates every handle.

- **Turns.** A turn is one of: starting an export call (`start_call`), delivering a host-call completion (`deliver`), or running one queued host task (`step_task`, such as a timer or a `FinalizationRegistry` batch). Each turn executes under its own fuel budget, then drains the microtask queue to empty within that budget; the VM drains it, never the host.
- **Synchronous and asynchronous export calls.** `start_call(export, args, arg_shapes, answer_shape)` returns either `Settled(Result<Value, Failure>)` if the export returned a non-promise value or a promise that settled during the turn's microtask drain, or `Pending(CallId)` if the export returned an unresolved promise. The realm stores `(CallId, promise_handle, answer_shape)` in its pending-export-call table (part of the snapshot). Whenever a later `deliver` or `step_task` turn settles that promise, it validates the resolved value against `answer_shape` (E2) and returns the settled `(CallId, Result<Value, Failure>)` in that turn's outcome list. Two overlapping export calls may be pending at once and settle in any order.
- **Host calls.** A host operation is posted with a `RequestId` that the realm mints: monotonic for the realm's life, never reused, stored in the pending-host-call table (part of the snapshot). Two requests made under one capability have two `RequestId`s and may complete in either order.
- **Completions.** `deliver(generation, request, completion)` verifies that `generation` equals the realm's generation and that `request` is pending in this realm's table, removes it, and resolves or rejects its promise in a turn. A completion for an unknown request, an already-ended request or another generation is refused and spends nothing.
- **Effects are counted.** The checks in §8 verify the resulting state, the settled export answers and the number of external effects, including two requests on one capability completing in reverse order, two overlapping export calls settling in reverse order, a limit failure after a request was posted, and a fork and a restore each replaying recorded completions.
- **Timers, time, randomness, locale and time zone** are session inputs (LLP 1027.000), recorded in the causal record. `queueMicrotask` enqueues directly on the realm's microtask queue, never as a host task.

### 5.10 E8 and E10

- **E8. Rust only.** No C or C++ is compiled for the engine on any target, so a new target needs only the Rust target. Host services stay those of `ibex2`, called directly.
- **Reserved bytecode globals.** An artifact declaring the `__init__` export reserves globals 2, 3 and 4 for the global object, the symbol registry and the well-known symbols. Only `__init__` stores them, each once, in order and with an object; a slot's value is the record of its publication, which a checkpoint keeps. Any other store is refused as `ReservedGlobal` and retires the realm. Verification places no constraint on how the initializer builds the objects, so every image an earlier version could write still restores.

- **E10. Errors carry their source (P19).** Bytecode maps to source ranges in a table only development builds link; a release error carries the function's index and offset, which the toolchain resolves.

### 5.11 The implementation-defined table

The profile (D3) gives one answer for each behaviour ECMA-262 leaves to the implementation, and the differential harness scores by it:

| Behaviour | Exact's answer |
|---|---|
| `Array.prototype.sort` | A stable merge sort with a fixed comparator call order |
| `Date.parse` | The ISO format and the format `Date.prototype.toString` and `toUTCString` produce; anything else is `NaN` |
| Local time | The session's time zone (D7) |
| `Math` functions | One pinned portable pure-Rust implementation; no floating-point contraction |
| `Math.random` and `crypto.getRandomValues` | One pinned deterministic PRNG (ChaCha20) seeded by the session's random seed |
| Number to string | `exact-num`'s shortest round trip |
| `Function.prototype.toString` | Source text in development; the native-function form in release (§11 Q2) |
| `Error.prototype.stack` | A stable text form of function names and source ranges (E10) |
| `toLocaleString` without `Intl` | ECMA-262's fallback, as the profile states |
| `WeakRef` and finalization timing | As §5.3 states |
| `RegExp` resource limits | Fuel (E5) and the cap (E4); no separate backtracking limit |

## 6. The compatibility tail

What third-party code needs is most of the work.

The build resolver supplies a canonical chunk identity and JavaScript source for a specifier and its referring chunk. The compiler resolves static references before emitting an artifact. It assigns aliased bindings the same realm-global slot, prepares declarations across the graph, and starts dependencies in request order. Each module remembers its evaluation and any suspended completion. Literal `import()` queues evaluation and answers a promise with the module's shared namespace. `import.meta` is a per-module ordinary object with a null prototype and an `exact:/` URL derived from the chunk identity. The bundle admits JavaScript without import attributes. The realm snapshots the binding slots, namespace objects and pending frames together.

| Feature | Needed by | Approach | Risk |
|---|---|---|---|
| `Promise`, jobs, `async`/`await` | Every SDK; the door | Promise jobs in the realm's queue (E9); an async function is a resumable frame; thenable assimilation by the specification's jobs | Medium: replay and host completions interact with job order |
| Generators, iterators, `for…of`, spread, destructuring | Schema and effect libraries | Frames that suspend by moving their registers to the heap; iterator fast paths for arrays, maps and sets | Medium: iterator-close rules |
| Async generators, `for await…of` | Streaming `fetch`, subscriptions in realtime and GraphQL clients, `effect` | Generators over the promise machinery | Medium |
| ES module semantics | Every bundle | The bundler hoists most modules into one; the VM implements module records for what remains: live bindings, cycles and their temporal dead zone, top-level `await`, `import.meta`, static `import()` of bundled chunks | Medium |
| CommonJS and TypeScript-only constructs | Many packages | The bundler converts CommonJS and lowers `enum`, parameter properties and decorators before the engine sees the code; one CommonJS package is in the matrix | Low for the engine, owned by the bundler |
| Classes, private fields and methods, `super`, accessors, `static` blocks | Most modern packages | Shapes; private names with brand checks, invisible to reflection over symbols | Medium |
| `Map`, `Set`, `WeakMap`, `WeakSet`, `WeakRef`, `FinalizationRegistry` | Caches in SDKs | Ordered hash tables with a deterministic hash; weakness by §5.3's rules | Medium: weakness is observable and must replay |
| Typed arrays, `DataView`, `ArrayBuffer` | Binary protocols, crypto, `fetch` bodies, `TextEncoder` | One element-kind table; host-shared buffers (E2); resizable and single-agent growable buffers, with fixed and length-tracking views | Medium: detach and out-of-bounds rules |
| `RegExp` with `u`, `v`, `d`, `s`, `y`, named groups, lookbehind, property escapes | Validators, URL and date parsers, schema libraries | A backtracking matcher compiled to its own bytecode, fallible and metered per step (E4, E5), with tables pruned (E7); a pure-Rust ECMAScript-syntax matcher may be vendored under `vendor/` if it passes Test262's `RegExp` directories and accepts the fuel and charge hooks, otherwise written | High: the largest single built-in |
| `Proxy`, `Reflect` | Some schema and effect libraries | Every object operation goes through internal methods from the first slice, with ordinary objects on a fast path | Medium: invariant checks |
| `Intl` | Formatting in SDKs | D7; pruned to declared locales | High: data size |
| `JSON` | Everywhere | Built-in parse and stringify, metered per byte, with `toJSON`, replacers, revivers, cycle detection and record views | Medium |
| `Date` | Everywhere | Arithmetic and the parse formats of §5.11; now from the session's clock | Medium: time zones as session input |
| `structuredClone` | Some SDKs | Its own unit, over the realm's object model | Medium to high: a large algorithm |
| `BigInt` | Some protocol and ID libraries | Its own unit | Low |
| Host globals | E14's named set | Owned by `ibex2` through its host calls (§2), with pure data objects living in the snapshotted heap (§5.3): `TextEncoder`, `TextDecoder`, `URL`, `URLSearchParams`, `atob`, `btoa`, `fetch` with `Headers`, `Request`, `Response` and `ReadableStream`, `WebSocket`, `AbortController` with `EventTarget` and `DOMException`, `console`, timers, `crypto.getRandomValues`, `crypto.randomUUID` and `crypto.subtle`, `performance.now`. `queueMicrotask` is in the core VM (§5.9). Randomness and time come from the session | Medium: wide, but already built in Rust |
| `Atomics`, communication between agents, Annex B, `with` | Little in the matrix | Excluded (E6) | The matrix proves the exclusion or reopens it |

**The pinned SDK matrix.** The matrix manifest (`js/conformance/matrix.toml`, committed in S2 before any engine feature is claimed against it) pins exact package versions, Rolldown configuration, host shims, recorded network/storage fixtures, and expected outputs, errors and host-call traces for:

1. `zod@4.x` (the S7 operation: nested record/number/string schema parse, plus refinements, unions and error trees in the tail);
2. `effect@3.x` and `@effect/rpc` (pipeline with typed errors, `GlobalValue` symbol registry, scoped cancellation);
3. `zod@3.x` (legacy schema corpus);
4. a `fetch` REST client over `ibex2` with retry, `AbortController` cancellation trace, and `ReadableStream` response;
5. two realtime backend client SDKs (`@supabase/supabase-js` and `convex/browser`, pinned to exact versions in `matrix.toml`, including the packages behind LLP 1185.002 D4's 83 banned-global errors);
6. a GraphQL client (`urql`) with subscriptions over async iteration;
7. `protobufjs` (exercising the `Function` fallback and `Uint8Array` codecs);
8. `date-fns` and `marked` (dates and regular-expression-heavy Markdown);
9. one CommonJS package (`qs`), verifying the bundler's conversion;
10. the app corpus's own data modules.

Each runs in `exact-js` and is compared with the same bundle in the first baseline interpreter and Hermes on recorded inputs. Where a baseline lacks a feature, the specification is the oracle. The matrix runs hourly and grows as apps import packages.

## 7. Oracles and bars

- **Test262.** `js/test262` runs a checked-in sample and the pinned public suite through the realm interface, with each test's harness includes and the asynchronous completion protocol. The VM runs strict code only (D3, E6): of the runs a file asks for, it makes the strict-script and module runs and never the sloppy one. A negative test passes only at its named phase and error type: an early error only when it is the test's own text's, parsed as what it is (a script as a script, a module as a module), and a runtime error only after the harness has finished loading. Each selected file ends in one state: `passed` (every run the suite asks for was made and passed), `passed-strict` (the file asks for a sloppy and a strict run, only the strict run was made, and it passed), `failed`, `refused`, `trapped`, `timed-out`, or `unsupported` (a sloppy-only file, or a feature the profile excludes). An engine that runs both modes must pass both to be `passed`. The percentage bars below are read as `passed` plus `passed-strict` over the selected files that are not `unsupported`, with the two passing states published apart. The ledger counts each file by state and directory, with a digest of each directory's `passed` and `passed-strict` names. Both ledger comparisons run hourly. The full Linux run requires a checkout named by `EXACT_TEST262_DIR` whose commit and every file's content match the pin. The separate frozen-intrinsic profile pass and the classification of deviations await coverage.
- **An in-tree strict-module suite** covers the cases each landing claims, with seeded failures (W1). Four smoke tests block, and the broader suite, `exact-js-regexp`'s included, runs hourly.
- **The SDK matrix** (§6), hourly.
- **Differential runs.** Generated programs within the profile, run on `exact-js`, the first baseline interpreter and Hermes, with outputs normalised by §5.11's table; a disagreement is settled by the specification and recorded as a test either way. Agreement with a baseline is evidence, never acceptance (W1).
- **Benchmarks**, release builds of all three engines linked into one benchmark binary that no product links, so none is timed across a process boundary. Each workload's timing starts at `start_call` and ends at the checked answer; cold (a fresh realm) and warm (the eleventh call) are reported separately; median of eleven runs, inputs pinned, results checked.

  | Id | Workload | What it stresses |
  |---|---|---|
  | J1 | Property-heavy object code: a ray tracer over class instances | Shapes, inline caches |
  | J2 | A data module's call with 1 MiB of records (4,096 records of 6 fields) in and out, where the callee reads every field of every record and returns a transformed list of the same shape, so lazy views and Hermes host objects do equal work | The seam (E2) |
  | J3 | `JSON.parse` and `JSON.stringify` of a 4 MiB reply | Strings, allocation |
  | J4 | `zod@4` parsing 10,000 records against a nested schema | Closures, megamorphic sites |
  | J5 | An `effect` pipeline of 10,000 steps | Generators, promises, jobs |
  | J6 | `marked` parsing 200 KB of Markdown | `RegExp` |
  | J7 | Typed-array checksum over 16 MiB | Element kinds, bounds checks |
  | J8 | A pinned clean-top-level module of ~200 KB of bytecode (plus a second fixture that catches a refused host call in JS, verifying whole-evaluation discard): realm creation through first checked answer, from evaluation and from a launch snapshot, snapshot decode and first touch included | Launch (E3) |

- **Bars, stated before measurement.** Each bar names its host and the gate (§9) that checks it:

  | Measure | Machine and method | Bar |
  |---|---|---|
  | Throughput | Target host; J1, J3 to J7, warm | Geomean at least 1.3 times the first baseline; each at least 0.9 times the first baseline; each at least 0.6 times Hermes |
  | Seam | Target host (and iPhone 12 at Apple G3); J2 seam time alone | Faster than both the current JSON path and Hermes with records as host objects on every host; at most 2 ms each way on the iPhone 12 (and at most 1 ms on the x86-64 Linux benchmark machine) |
  | Launch | Target host (and iPhone 12 at Apple G3); J8 | From snapshot faster than Hermes evaluating the same module from bytecode; from evaluation at most 1.5 times Hermes |
  | Snapshot size | J8's encoded launch snapshot, Brotli | At most the module's bytecode size plus 256 KiB, or it is not shipped |
  | Size | Stripped arm64 release, size profile, linked share in a TypeScript app | Core profile at most 1.2 MB; with `RegExp`, typed arrays and `Proxy` at most 2.0 MB; `Intl` code plus one locale (`en`) at most 450 KB and each added locale reported; the linked shares of Hermes and the first baseline interpreter measured the same way beside |
  | Memory | Peak resident memory from a stated process baseline on J4 and J5; an empty realm's charge | At most Hermes's on J4 and J5; an empty realm at most 128 KiB |
  | Containment | Per-realm counting allocator + process RSS on: objects, strings and `ArrayBuffer`s past the cap (including inside a built-in, under sparse-page fragmentation, and in a host-buffer CoW write), separate snapshot-holder budget exhaustion, unbounded recursion, infinite loop | Each realm limit fails by name and retires the realm with the process alive; real memory within `1189/overhead-bound`; snapshot-holder exhaustion reports `SnapshotBudget` at holder admission, before any live turn is affected; baselines reported beside |
  | Conformance | Test262's selected ids | Every failing selected test id classified: zero unexplained failures; every accepted deviation published in the profile. Progress thresholds: at least 98 % overall, and every selected directory at least 95 % (or failing only a subset of the better baseline's failing ids) |
  | Matrix | The pinned SDK matrix | Every operation equal to its expected output, error and host-call trace |

  The 0.6 floor against Hermes is chosen because a data module is off the frame path (LLP 1172.005 E8), so its throughput buys latency of answers and not frames, while the engine's size and memory wins apply to every app with a module.

## 8. Phase 2: the thin slice

The slice is written under LLP 1177.010, its rows in `pieces.toml`. It is bounded at eight calendar weeks from its first commit; missing G1 by then is a failed gate (§9).

- **W3, the interface first.** `js/vm-api` (`exact-js-vm-api`), by one author before any engine:
  - `Realm::new(Limits, SessionInputs)`, `Realm::from_launch_snapshot(&EncodedSnapshot, Limits, SessionInputs)` and `Realm::from_checkpoint(&EncodedSnapshot, Limits)`, where `Limits` holds `heap_bytes`, `call_fuel`, `task_fuel` and `snapshot_holder_bytes`, and `SessionInputs` holds the clock, the random seed, the locale and the time zone;
  - `verify(&[u8]) -> Result<VerifiedBytecode, Refusal>` and `load(VerifiedBytecode)`;
  - `start_call(export, &[Value], arg_shapes, answer_shape) -> CallOutcome` (`Settled(Result<Value, Failure>)` or `Pending(CallId)`);
  - the door: a `Host` trait with required `post(request, op, args)` and `call_sync(op, args) -> Result<HostValue, String>` operations; `deliver(generation, request, Completion) -> TurnOutcome` (returning any `CallId`s settled in that turn); and `step_task() -> TurnOutcome` for queued host tasks including finalisation;
  - `share_buffer(HostBuffer) -> handle` and `detach(handle)`;
  - `snapshot() -> Result<Snapshot, Refusal>`, `fork(&Snapshot) -> Result<Realm, Refusal>`, `encode(&Snapshot) -> EncodedSnapshot`;
  - `charged_bytes()`, `fuel_spent()`, `generation()`;
  - `Failure` is `Thrown(String)`, `Limit(Heap | Fuel | WallBackstop)` or `Refused(Diagnostic)`. A thrown object that inherits from the realm's `Error.prototype` reaches the door as its `name` and `message`, joined as `Error.prototype.toString` joins them (an undefined `name` is `Error`); both are read as stored, without calling a getter or a user conversion, and any other value reaches the door as its description, also without user code. `Error.prototype.stack` reads the receiver’s captured stack, which holds its creation-time header and up to 32 innermost bytecode function indices and instruction positions. An assigned string becomes an own property that shadows the captured stack.

  The conformance runner, the bridge and the benchmarks compile against it before the VM exists. The target comparison puts both baseline adapters behind the same interface in a benchmark-only binary. The Linux reading uses separate release-library runners (§9).
- **W1, checks first, each seen failing.** `cargo test -p exact-js-conformance` runs the in-tree suite, the profile's refusals and the property checks of this document's table as they land. Seeds stay as tests: a VM that skips the microtask drain; a shape transition that reuses a slot; a snapshot that shares a page after a write; a marking or sweeping pass that writes a shared page; a non-canonical NaN reaching a page; a sparse-page workload that bypasses the cap; an allocation that is not charged; a built-in loop that checks no fuel; a completion accepted from a retired generation; a fork completion rejected on its own generation; a second external effect issued on replay; a restored realm whose `charged_bytes()` or `fuel_spent()` diverges on a non-ASCII string; an answer with a wrong-typed field accepted; a compiler that admits `with`; a verifier that admits an out-of-range jump or bad exception table.
- **W2, ceilings before code.** Source lines, blanks and comments excluded: `js/vm-api` 700; `js/syntax` 2,500 (profile check and lowering over the reused parser, D8); `js/compile` 6,000; `js/vm` 9,500 (heap, collector, shapes, caches, snapshots, accounting, fuel, verifier); `js/builtins/` slice 7,000; `js/bridge` 1,200; `js/conformance` 1,200; `js/bench` 800; `js/test262` 1,400; `js/vm-fixtures` 50. Every file stays under 1,500 lines. A ceiling reached is a point to review scope, under W2.
- **W4, the risky claims first, then the front end, then breadth.**
  1. **S1, the heap and the door, from hand-assembled bytecode.** The interface, the value word (`0x7ff8_0000_0000_0000` canonical NaN), 16 KiB pages, large records, the committed-page charge, precise collection at every allocation site, the verifier and an interpreter for the instructions S1's programs use, written as bytecode by hand: one closure over a mutable cell, one mutable record, one non-ASCII string, one `ArrayBuffer` sharing a host buffer, one queued promise job, one queued host task, and two overlapping asynchronous exports posting two host calls on one capability. Through the public interface: fork the realm and write the buffer and record in both; deliver the two completions to the fork in reverse order and assert both export answers and effect counts; exhaust the heap cap inside a built-in, under sparse-page fragmentation, and in a host-buffer copy; exhaust the snapshot-holder budget without killing the live realm; run out of fuel after posting an effect, retire the realm, deliver the late completion and assert it is refused and spent. Assert `charged_bytes()`, `fuel_spent()`, answers and weak observations match across original, fork and decoded checkpoint on a tight budget on x86-64 Linux, arm64 macOS and wasm32.
  2. **S2, the front end and SDK admission audit.** The reused parser (D8), the profile check with its refusals (E6), and the compiler to register bytecode with scope analysis and closure cells. Commit `js/conformance/matrix.toml` and run the profile check over every bundled SDK in the matrix (including the packages behind the 83 banned-global errors) to list every refusal before writing built-ins. Run the first in-tree Test262-format cases. *Partial.* The front end and the pinned admission check ran on x86-64 Linux. The 15 bundles matched the recorded admission inventory. The in-tree harness passed 84 hand-written cases. The separate Test262 runner compares the sample and pinned checkout with their recorded ledgers.
  3. **S3, caches.** Shapes, monomorphic and polymorphic caches, prototype validity cells and element kinds. *Read on Linux.* All three J1 shapes miss both G1 floors (§9).
  4. **S4, the core unit.** `Object`, `Function`, `Array`, `String` (with eager UTF-16 offset index), `Number`, `Boolean`, `Math`, `JSON`, errors, `Symbol`, iterators, `Promise` with its job queue, `queueMicrotask`, `Map`, `Set`; the implementation-defined table's rows for these. *Partial.* Checked methods cover the core object, array, string, numeric, JSON, iterator, promise and collection paths. Coverage of the implementation-defined table remains partial, including source rendering, stack provenance, the time and locale rows, and cross-target math agreement.
  5. **S5, typed arrays,** `ArrayBuffer` and `DataView` as the first separate unit, with the registry the build generates. *Read on Linux.* The explicit provider passed the small cases and the 16 MiB checksum. That J7 fixture clears both throughput floors and uses one recognized fused `Uint8Array` reduction loop shape (§9). The generated product registry remains pending.
  6. **S6, the bridge.** Record views and answers by declared shape with recursive field checks, shared strings and shared buffers with copy on write (E2). *Read on Linux.* For 4,096 rows the bridge is above the 1 ms bar in both directions and far below the benchmark's JSON path (§9).
  7. **S7, one pinned SDK operation.** `zod@4` parsing a pinned nested record/number/string schema without string formats, compared with the first baseline interpreter and Hermes. *Pending.* The schema validation, effect registry and departure lookup checks run hand-written stand-ins. The pinned operation and baseline comparisons have not run.
  8. **S8, the readings.** J1, J2, J3, J7 and J8 (both clean launch snapshot and caught-refusal discard fixtures) against the first baseline and Hermes; the pinned Test262 run on the core-slice directories; the empty realm's charge; `1189/overhead-bound` under the counting allocator; the core profile's linked size. *Partial.* The Linux G1 reading fails after redesign: J1 misses both throughput floors and J2 misses the seam limit. The 1 MiB J3 and fused-loop J7 fixtures clear both throughput floors, and J8 from snapshot clears its Linux time bar. The empty realm charge and sparse allocator readings are from Linux. The real-memory bar is unmeasured. The x86-64 size probes are in §9; the arm64 size bar is unmeasured. Test262 compares its full and sampled ledgers hourly (§7).
The S1 wire interface is in `js/vm-api`. Operand widths are one byte or four little-endian bytes after a wide prefix. Branch and exception-table offsets address bytes within one function. The loader converts verified offsets to instruction indices. Capture spans copy registers into a closure. A mutable captured binding occupies a cell. The loader interns declared layouts in artifact order. Four property values fit inline, with subsequent slots in a separate heap record. Property names on a shaped object come from the transition tree. A dictionary carries ordered key/value pairs. The realm admits 16,384 shapes including the empty root. Prototypes in a chain share a validity cell. Feedback records the inherited receiver prototype, slot owner and cell epoch. A declared site reserves 1,024 logical bytes for its inline entries and a share of the global cache. The global cache holds at most eight entries per declared site. Fork and decode start with empty feedback at the same charge.

The Core unit supplies stable method identities, the numeric library and the ChaCha20 stream. The checkpoint stores the seed and the stream position in 64-bit draws. Fuel table 2 charges a stable bottom-up merge sort from left to right by comparison and element move. Array records carry their element kind. Sparse records store their logical length and occupied indices.

The typed-array unit registers through `Realm::with_builtins`. The provider declares constructor and prototype members. `ArrayBuffer.isView` checks the internal view slot, including detached, out-of-bounds and DataView receivers. A core-only realm refuses typed-array artifacts at load and restore with `builtin.unlinked`. An in-session restore inherits its provider. View records encode the buffer handle, element kind, byte offset and element count. All multibyte typed-array elements use little-endian order.

The S2 front end resolves bindings before erasing type syntax. The owned compiler input carries byte ranges. Export entries call `__init__` on first use. The realm retains either the initialized bindings or the exception from initialization. Compiled calls pass the receiver before the arguments. Rest parameters read the actual argument tail, and each named property instruction owns one feedback site. An abrupt transfer through a finally block runs its cleanup outside the protected range.

A host passes its door into each turn. Generations belong to that session, outside the canonical image. Forks draw from its counter. Restoring onto the same door uses `restore_in_session` to draw from the same counter, including after retirement. The standalone checkpoint and launch constructors open independent sessions. Snapshot format 3 with page ABI 2 encodes page frontiers, occupied slot prefixes and per-class free-list order. Cleanup batches have unsigned 64-bit identities. It omits free-slot contents. A checkpoint retains the call and task fuel budgets and requires the restoring host to admit both. A backing store records whether its first host-buffer write is due, so restoring it by content preserves that write's fuel cost.

- **W7, built twice.** Control flow (`try`/`finally`, labelled jumps, the iterator close in `for…of` and destructuring) has its second implementation in the differential runs against both baselines and in Test262's directories for it; generators join when they are built. No reference interpreter is written.
- **W10, a cost law from the first slice.** Counted at sizes eightfold apart: seam visits per row in J2; instructions per warmed monomorphic property read; pages copied per page written after a snapshot; collector visits per live object.
- **W9, forks recorded.** D4's pass, D8's parser, `unsafe` in dispatch, and §9's outcomes are each settled in this document with what would reverse them.

Phase 2 builds no `RegExp`, `Intl`, `Proxy`, generators or `async` functions beyond what S4 and S7 need. They follow in the order the matrix needs them: `async` and generators, then `RegExp`, then `Proxy`, then `Intl`.

**What the language covers now.** The compiler and VM run strict modules and strict scripts with: functions as objects with own properties, `new.target`, strict `arguments` and inferred names; descriptors, accessors and object integrity; ordinary primitive conversion in operators, equality, property keys and the default sort; for-in over ordered keys with live shadowing and deletion checks; classes with public and private fields, methods and accessors, `static` blocks, `super` in class bodies and derived construction; generators and async functions as resumable paged frames, async generators and `for await…of`; spread, rest, destructuring with defaults, optional chains and tagged templates; errors as realm objects that keep their identity through `catch`, rejection and the door. The core adds array iteration that observes live indexed properties, the by-copy array methods, `copyWithin` and `fill`, `String.raw` and `concat` in coercion order, the promise combinators including `any`, the ordered `Set` operations, `Object.fromEntries`, and the locale-free `toLocale…` and `localeCompare` fallbacks of §5.11. The bundled graph supports live imports and exports, namespace objects, literal dynamic imports and top-level await. Refused at compile, naming the form: `using` and `await using`, `super` outside a class body, decorators, `accessor` class elements and `debugger`; a computed `import()` specifier, `with` and sloppy code under E6. `Iterator.from` wraps a synchronous iterator whose prototype is outside the intrinsic chain. The consuming helpers on `Iterator.prototype` use the iterator record and close it on short-circuit or callback failure. `map`, `filter`, `take` and `drop` retain a lazy iterator record and resume it across snapshots. `flatMap` also retains its active inner iterator, closing it before the outer iterator on early return. The URI functions implement percent encoding and decoding with strict UTF-8 escape validation. Not present, so a reference throws `ReferenceError`: `WeakRef`, `FinalizationRegistry` as a global, `DisposableStack`, `ShadowRealm` and `Temporal`. The optional `Normalize` unit normalizes strings in all four forms using pinned Unicode 18 data. A module reaching `Intl` is refused as `MissingBuiltin` until its unit exists.

**The built-in units and how each is selected.** The compiler records each unit a module reaches in the bytecode's required units (E7); the loader refuses a module whose units the realm lacks, naming the unit, at load and at restore.

| Unit | Code | Selected by | Without it |
|---|---|---|---|
| Core | `js/vm`, `js/builtins/core` | always | — |
| Typed arrays, `ArrayBuffer`, `DataView` | `js/builtins/typed-arrays` | `Realm::with_builtins(…, &TypedArrays)` | `builtin.unlinked` `TypedArrays` |
| `RegExp`, matcher tier | `js/builtins/regexp` | `Realm::with_regexp(&RegExp)` | `builtin.unlinked` `RegExp` |
| `RegExp`, Unicode property tier | `js/builtins/regexp` | `Realm::with_regexp(&REGEXP_WITH_PROPERTIES)` | `builtin.unlinked` `RegExpProperties` |
| `BigInt` | `js/builtins/bigint` | `Realm::with_bigint_provider(&BigInts)`; `BigIntTypedArrays` in place of `TypedArrays` for the two 64-bit views | `builtin.unlinked` `BigInt` |
| String normalization | `js/builtins/normalize` | `Realm::with_normalizer(&Unicode18)` when the verified unit mask includes `Normalize` | `builtin.unlinked` `Normalize` |
| `Proxy` with `Reflect` | `js/vm` (`proxy.rs`, `internal_methods.rs`) | the `Proxy` unit bit installs both globals at realm initialization | — (always linked) |
| `Date` | `js/vm` (`date.rs`), `js/builtins/core` | a `Date` name among the verified bytecode's property operands installs the global | — (always linked) |

`Proxy`, `Reflect` and `Date` are compiled into the VM, so a binary carries their code whether or not its modules reach them (§9 gives the bytes); only their globals are selected. Every object operation goes through the internal methods, with ordinary objects on the fast path; a proxy's traps run under the turn's fuel and the target invariants are checked after each trap returns. A forwarded read costs one unit for the trap lookup and one for each handler prototype visited. `BigInt` arithmetic runs in the provider, which charges its meter per limb of work before it publishes a result (a square of `n` limbs costs `n² + 4n`); its values are paged heap records. The realm reserves the operand copies the provider makes before it runs and grants it only the limbs the realm has left, and a result larger than that throws `RangeError` before anything is allocated, so the realm stays live. A `BigInt` literal is compiled to its magnitude and reaches the intrinsic whatever the global `BigInt` holds; `++`, `--` and `~` apply ToNumeric and keep a `BigInt` in its type. `Date` arithmetic is the proleptic Gregorian calendar in UTC with ECMA-262's time clip. Its time comes from the session: `Date.now()` and `new Date()` read `SessionInputs.clock_ms`, the epoch milliseconds the host supplies for the session, so a checkpoint replays the recorded value and a launch restore takes the live session's. A local-time operation in a zone other than UTC refuses with `DateTimeZone` before it writes, on every path, including one whose date is invalid or composes NaN. The clock does not advance within a session, so replay is deterministic and elapsed time reads as zero (`js/vm/awaited.toml`, `date-clock`). `Date.parse` costs one unit per input byte. A date string naming a day its month does not have (`2021-02-29`, `2021-04-31`) is not a date of the format and reads as NaN: ECMA-262 states the field's range as 01 to 31 and calls illegal values invalid, engines differ, and the conformance suite is silent, so the realm takes the reading that never turns one calendar date into another; `new Date(2021, 1, 29)` keeps MakeDay's overflow and is 1 March. `Date.UTC` and the constructor apply the day offset before TimeClip decides the range. An overlapping array copy costs one unit per moved index plus its key bytes, and a `Set` operation one unit per row visited, membership call and argument.

**Regular expressions.** `js/builtins/regexp` (`exact-js-regexp`) is the `RegExp` unit, installed with `Realm::with_regexp` behind the VM's `RegExpProvider` seam (`js/vm/src/regexp.rs`). A literal lowers to its own instruction and reaches the intrinsic even where authored code shadows `RegExp`. The provider compiles a pattern to a little-endian matcher program kept as a traced heap record, and implements the constructor, the flag accessors, `source`, `flags`, `exec`, `test`, `toString` and the five symbol protocols that `match`, `matchAll`, `replace`, `search` and `split` dispatch through, with species construction and `lastIndex` as specified. The `u` flag matches code points with the pinned simple case folds; named groups, lookbehind, `d` indices, `s`, `y` and scoped modifiers are implemented. The `v` flag is refused as `regexp.unicode-sets`. Property escapes are a second tier, `REGEXP_WITH_PROPERTIES`, whose pinned Unicode table is linked only when a literal with `u` names a property, when a constructor's pattern or flags are not string literals, or when a computed global read reaches every unit; a plain pattern links the matcher alone. A constructor the profile cannot resolve as `RegExp` by name, such as one read from `/x/.constructor`, links no tier, and a property escape it compiles without the tier is refused mid-turn as `regexp.unicode-property`, a refusal that names the tier to link. A realm without the provider, or without the tier a module needs, refuses the module at load and at restore with `builtin.unlinked`. A match runs synchronously within the turn. Its work is charged as fuel (E5): each candidate start, matcher instruction, backtrack frame pop, copied or cleared capture word, back-reference comparison and property lookup step. Its backtrack stack is charged against the cap (E4) at 64 canonical bytes per reserved frame and 4 per saved capture word, checked before it grows; a greedy loop over one character without captures keeps one frame however many characters it consumes. Every buffer the unit grows is charged by its requested length rounded up to a power of two, never by the allocator's capacity. A pattern nests at most 128 groups; the 129th level throws a `SyntaxError` the script can catch, and the parser, the compiler and the pattern tree's drop recurse at most once a level. There is no separate backtracking limit (§5.11).

## 9. Gates

The recorded readings below distinguish the first workload run, the redesign, the integrated revision and the joined revision. [The awaited record](../js/vm/awaited.toml) gives the open bars and what qualifies each one.

- **G1, Phase 2's exit, after S8 (at most eight weeks from first commit).** Continue to the tail only if all hold on the Linux benchmark host (plus arm64 size build):
  - J1 at least 1.0 times the first baseline, J3 and J7 at least 0.8 times the first baseline, and J1, J3 and J7 each at least 0.5 times Hermes;
  - J2 faster than the current JSON path and within 1 ms each way on Linux, and J8 from snapshot faster than Hermes from bytecode on Linux;
  - the encoded snapshot digest equal on all three targets and every S1 check passing;
  - `1189/overhead-bound` holding under the counting allocator and an empty realm's charge at most 128 KiB;
  - the core profile's stripped arm64 linked size at most 1.2 MB;
  - S7's `zod@4` operation equal to both baselines and core-slice Test262 at least 95 % with zero unexplained failures in tested core features.
  If any fails, at most one redesign pass of at most three calendar weeks may follow, with its dated re-measure recorded here; if the re-measure fails, the engine stops.
- **G2, the tail's exit, after `async`, generators, `RegExp`, `Proxy` and `Intl`.** Every §7 bar applicable to Linux (plus the arm64 stripped size bars including `Intl`) is read on Linux. All met: G3 may start. Any missed: one dated re-measure within one milestone (at most four calendar weeks); still missed, the engine stops. A result between the first baseline's 1.0 and the 1.3 bar is a miss.
- **G3, a host's replacement.** `exact-js` replaces Hermes on a host when every §7 bar holds on that host (including the iPhone 12 J2 and J8 bars for Apple G3) and the smokes pass with the app corpus's data modules. Linux comes first (it lacks `Intl.Collator` today and has the cheapest device loop), then Android, then the Apple hosts. A host keeps Hermes until its gate passes, and the ledger shows both while it does.
- **When the engine stops.** A small C interpreter with an allocation ceiling is then evaluated as the native engine under LLP 1172.006 step 13. Before it may replace Hermes on a host, it must show on that host: the SDK matrix passing; Test262 at least Hermes's on the selected ids; a linked size below Hermes's; the containment probes failing by name with the process alive; and `Intl.Collator` on Linux. This document's seam (E2), cap (E4) and profile (E6) are carried to it as far as its interface allows; the snapshot (E3) and deterministic fuel (E5) are given up and recorded as given up.
- **What would reopen D4.** D4's guarded prototype showing both J1 and J7 more than 1.5 times faster with specialisation.

### First G1 Linux reading before the hot-path redesign

x86-64 Linux on a 48-core server with SMT, with timings pinned to one logical CPU. Exact uses Rust 1.97.0 and the workspace release profile. The first baseline interpreter, version 0.10.1, uses the GCC 13.3.0 release build. Hermes uses the offline release bundle `hermes-v260318099.0.4` (compiler 1.0.0, HBC 99). The release embeddings preserve the benchmark function bodies and inputs. The Hermes adapter binds the exports in a strict script. The fixture sizes below are the sizes in `js/bench`. The larger §7 J3 and J8 workloads still need readings. [Reproduction](../js/bench/README.md)

Warm times are milliseconds, median [minimum–maximum] of eleven fresh realms at call eleven. A speed ratio divides the baseline time by the Exact time. J2 times the callee over ordinary JS rows, with the seam timed separately.

| Workload | Exact | First baseline | Hermes | Exact / first baseline speed | Exact / Hermes speed | One-minute load |
|---|---:|---:|---:|---:|---:|---:|
| J1, one shape | 7.257 [7.179–11.478] | 0.659 [0.645–0.978] | 0.200 [0.200–0.278] | 0.0908 | 0.0275 | 15.53–15.53 |
| J1, two shapes | 7.152 [7.124–7.255] | 0.654 [0.644–0.714] | 0.342 [0.340–0.391] | 0.0915 | 0.0477 | 15.53–15.53 |
| J1, four shapes | 7.178 [7.142–7.242] | 0.655 [0.635–0.699] | 0.351 [0.346–0.365] | 0.0912 | 0.0489 | 15.53–15.57 |
| J2, 512 rows, callee | 1.017 [1.013–1.045] | 0.244 [0.241–0.249] | 0.063 [0.062–0.085] | 0.2397 | 0.0616 | 15.57–15.57 |
| J2, 4,096 rows, callee | 8.251 [8.234–8.564] | 1.978 [1.960–2.048] | 0.305 [0.299–0.337] | 0.2397 | 0.0370 | 15.57–15.60 |
| J3, 1 MiB | 37.014 [36.939–38.101] | 7.177 [7.162–7.255] | 4.719 [4.706–4.861] | 0.1938 | 0.1275 | 15.31–15.60 |
| J7, 16 MiB | 6,844.725 [6,789.982–7,066.889] | 617.359 [593.068–658.066] | 102.322 [100.662–104.193] | 0.0901 | 0.0149 | 14.81–25.10 |

The J1 shape geometric means are 0.0911 and 0.0400. The J1/J3/J7 geometric means are 0.1168 and 0.0424, respectively, giving J1 one vote.

| J2, 4,096 rows, ms | In | Out | Full transform |
|---|---:|---:|---:|
| Exact bridge | 1.685 [1.610–3.207] | 1.637 [1.608–2.812] | 16.622 [16.057–29.196] |
| Benchmark JSON path | 8.373 [8.137–11.977] | 5.485 [5.304–8.817] | 195.304 [190.652–288.640] |
| Hermes JSI HostObject adapter | 4.091 [2.895–7.247] | 2.634 [2.586–4.485] | 9.525 [6.457–11.512] |

Paired seam load 22.85–26.20.

| J8, 74,477-byte Exact module | First checked answer, ms | Peak RSS, KiB |
|---|---:|---:|
| Exact evaluation | 0.715 [0.702–0.987] | 5,360 |
| Exact snapshot | 0.545 [0.525–0.656] | 5,700 |
| First baseline source | 0.847 [0.825–1.112] | 5,104 |
| First baseline bytecode | 0.351 [0.338–0.356] | 4,944 |
| Hermes source | 2.391 [2.298–2.522] | 9,664 |
| Hermes HBC | 1.109 [1.078–1.195] | 7,648 |

Launch load 24.93–24.93. Linux produced the same snapshot SHA-256 on three builds. Both caught-refusal fixtures passed.

| G1 bar | First reading |
|---|---|
| J1 ≥1.0× first baseline and ≥0.5× Hermes | **Fail.** All three shapes miss both floors. |
| J3 ≥0.8× first baseline and ≥0.5× Hermes | **Fail on the 1 MiB fixture.** The 4 MiB workload is unmeasured. |
| J7 ≥0.8× first baseline and ≥0.5× Hermes | **Fail.** Both ratios miss their floors. |
| J2 faster than JSON and ≤1 ms each way | **Fail.** Full bridge 16.622 ms versus 195.304 ms for JSON. The bridge takes 1.685 ms in and 1.637 ms out. The Hermes HostObject transform takes 9.525 ms. |
| J8 snapshot faster than Hermes HBC | **Pass on this fixture.** Snapshot 0.545 ms versus 1.109 ms from HBC. The §7 evaluation limit of 1.5× Hermes and the snapshot-size bar also pass on this fixture. Snapshot is 151,721 bytes raw and 6,115 bytes Brotli at quality 11. |
| S1 and snapshot digest across three targets | **Linux checks pass.** Eleven S1 core tests and nine typed-array and heap tests pass. The cross-target digest is unmeasured. |
| Sparse-page allocation bound and empty realm ≤128 KiB | **Empty charge passes.** It measures 5 bytes. At scales 1 and 8, the process allocator peaks at 247,149 and 1,973,741 bytes. Using the charges after the calls gives limits of 503,635 and 2,194,007 bytes. The real-memory bar awaits larger fixtures and a charge read at peak allocation. |
| Core stripped arm64 linked size ≤1.2 MB | **Unmeasured.** The whole stripped x86-64 Linux core and core-plus-typed fixture binaries are 942,216 and 967,024 bytes. |
| S7 pinned operation and core-slice Test262 | **Unmeasured here.** The inline schema smoke does not run the pinned package. |

Peak resident memory is the maximum across samples of each process high-water mark, including runtime and adapter overhead. The process baseline and empty realm are separate readings. Exact charge is the reported charge after the final call. The §7 resident-memory comparison on J4 and J5 is unmeasured.

| Workload | Exact peak KiB | First baseline peak KiB | Hermes peak KiB | Exact charge in bytes |
|---|---:|---:|---:|---:|
| Process baseline | 2,808 | 4,000 | 4,568 | 0 |
| Empty realm | 3,036 | 4,600 | 7,456 | 5 |
| J1, one shape | 4,428 | 4,904 | 7,464 | 58,313 |
| J1, two shapes | 4,436 | 4,904 | 7,520 | 76,526 |
| J1, four shapes | 4,452 | 4,904 | 7,484 | 81,784 |
| J2, 512 rows, callee | 6,808 | 6,120 | 9,120 | 1,586,678 |
| J2, 4,096 rows, callee | 22,124 | 13,760 | 17,048 | 12,001,974 |
| J3, 1 MiB | 19,976 | 9,216 | 14,832 | 8,723,747 |
| J7, 16 MiB | 20,772 | 21,268 | 40,356 | 45,264 |

J4–J6 cannot run with the available fixtures and VM. A bare J4 package import first gives `s2.unsupported` for the import statement, and the pinned bundle is unavailable offline. The J5 generator and async probes give `s2.unsupported` for the body. The J6 literal gives `s2.verification` with `MissingBuiltin` for `RegExp`.

**First G1 reading.** J1 and J7 miss the throughput floors on the stated workload sizes. J2 misses the seam limit. The §7 throughput geomean and resident-memory requirement remain incomplete with J4–J6 unavailable. The measured J1 and J7 ratios also miss the individual §7 floors.

#### After the hot-path redesign (2026-11-27)

Medians in milliseconds, with ranges for the redesigned VM. Each new median is from five fresh realms timed at call eleven on one logical CPU. The speed ratios use freshly measured baselines on that CPU. The one-minute load was 17.56–20.15.

| Workload | Exact first reading | Exact redesign reading | First baseline | Hermes | Exact / first baseline speed | Exact / Hermes speed |
|---|---:|---:|---:|---:|---:|---:|
| J1, one shape | 7.257 | 2.016 [1.996–2.031] | 0.653 | 0.220 | 0.3239 | 0.1092 |
| J1, two shapes | 7.152 | 1.999 [1.987–2.011] | 0.654 | 0.343 | 0.3272 | 0.1715 |
| J1, four shapes | 7.178 | 2.032 [2.014–2.072] | 0.649 | 0.348 | 0.3195 | 0.1714 |
| J3, 1 MiB | 37.014 | 4.433 [4.401–4.434] | 7.171 | 4.552 | 1.6178 | 1.0268 |
| J7, 16 MiB | 6,844.725 | 164.734 [160.367–165.246] | 619.445 | 101.578 | 3.7602 | 0.6166 |

**Redesign reading.** J7 meets both throughput floors, as does the 1 MiB J3 fixture. Every J1 shape misses both. The one-shape J1 call costs 246.0 ns per loop iteration against allowances of 79.7 ns from the first baseline and 53.7 ns from Hermes. J7 costs 9.82 ns per element including allocation and fill, under the tighter 12.11 ns allowance. In 7,003 CPU-time samples from 40 J7 calls, 91.5% land in the typed-array fill or its encoder and 7.6% in the byte reduction. The ten largest sites are the call to the fill encoder (44.3%), integer conversion (29.3%), encoder return (7.6%), byte reduction (7.6%), byte store (2.9%), encoder entry (2.5%), width lookup (2.4%), the fill chunk iterator (2.4%), a result branch (0.4%), and buffer construction (0.4%).

#### Integrated revision

The integrated x86-64 Linux revision uses five samples per timing group on one pinned logical CPU. Both baselines run on the same core. Warm medians are at call eleven. The one-minute load ranged from 17.04 to 21.33 across the timed groups. [Reproduction](../js/bench/README.md)

| Workload | Exact median, ms | First baseline median, ms | Hermes median, ms | Exact / first baseline speed | Exact / Hermes speed |
|---|---:|---:|---:|---:|---:|
| J1, one shape | 1.950 | 0.653 | 0.222 | 0.3349 | 0.1136 |
| J1, two shapes | 1.928 | 0.652 | 0.347 | 0.3381 | 0.1798 |
| J1, four shapes | 3.019 | 0.954 | 0.541 | 0.3159 | 0.1792 |
| J3, 1 MiB | 4.410 | 7.188 | 4.584 | 1.6296 | 1.0393 |
| J7, 16 MiB | 164.813 | 605.857 | 101.589 | 3.6760 | 0.6163 |

The integrated reading misses both J1 floors and clears both floors on the measured J3 and J7 fixtures. The 4 MiB J3 workload is unmeasured. J7 uses the one fused reduction loop shape in the fixture. J2 at 4,096 rows takes 1.631 ms in and 1.632 ms out, with a full typed transform of 13.278 ms against 157.510 ms for JSON and 5.371 ms for the Hermes HostObject transform. J8 reaches its first checked answer in 0.650 ms from evaluation or 0.517 ms from snapshot, against 1.037 ms from Hermes HBC. Its snapshot measures 151,721 bytes raw and 6,115 bytes Brotli. The stripped Linux core and core-plus-typed probes measure 970,928 and 996,352 bytes. The arm64 bar remains open.

#### Joined revision (2026-11-27)

This revision carries the language of §6 that the matrix needs first, the `RegExp`, `BigInt` and typed-array units, `Proxy` with `Reflect`, and `Date`. Every timing ran by the reproduction's method on x86-64 Linux: eleven samples per group, each warm sample from call eleven of a fresh realm, with four binaries interleaved on one pinned logical CPU: this revision, the previous VM built from the integrated revision, the first baseline built from its public source as recorded, and Hermes. The one-minute load was 9.5–14.8. [Reproduction](../js/bench/README.md)

| Workload | This revision, ms | Integrated revision, ms | First baseline, ms | Hermes, ms | / integrated | / first baseline | / Hermes |
|---|---:|---:|---:|---:|---:|---:|---:|
| J1, one shape | 1.514 [1.479–2.602] | 2.003 | 0.662 | 0.209 | 1.3229 | 0.4375 | 0.1377 |
| J1, two shapes | 1.525 [1.500–1.650] | 1.955 | 0.657 | 0.351 | 1.2819 | 0.4311 | 0.2299 |
| J1, four shapes | 1.555 [1.525–1.671] | 2.021 | 0.674 | 0.354 | 1.2992 | 0.4330 | 0.2277 |
| J3, 1 MiB | 4.704 [4.558–4.796] | 4.489 | 7.293 | 4.640 | 0.9542 | 1.5503 | 0.9864 |
| J7, 16 MiB | 165.173 [151.482–174.902] | 164.668 | 607.763 | 101.123 | 0.9969 | 3.6795 | 0.6122 |

Ratios are speed (the other median over this revision's), rounded down. J1's shape geometric mean is 1.3012 times the integrated revision, 0.4339 times the first baseline and 0.1931 times Hermes: both J1 floors (1.0 and 0.5) are missed. J3 and J7 clear the first baseline's 0.8 and Hermes's 0.5. The G1 geometric mean of J1, J3 and J7 is 1.3527 against the first baseline and 0.4886 against Hermes.

At 4,096 rows the bridge takes 1.636 ms in and 1.691 ms out (integrated revision 1.667 and 1.654), against the 1 ms bar; the full typed transform takes 16.673 ms (13.199) against 169.784 ms for the JSON path and 8.767 ms for the Hermes HostObject adapter. At 512 rows it takes 0.275 ms in and 0.223 ms out. J8's first checked answer takes 2.025 ms from evaluation and 0.858 ms from snapshot (integrated revision 0.657 and 0.511), against 1.026 ms from Hermes HBC and 2.168 ms from Hermes source, and 0.816 ms and 0.322 ms for the first baseline from source and bytecode; the snapshot bar holds. Evaluation is slower because a realm now builds its intrinsic prototypes and their built-in function objects when first used, not from a shared image (§5.3): the J8 realm is charged 516,211 bytes against 202,895. Its 74,408-byte module's snapshot measures 204,853 bytes raw and 12,592 Brotli.

The stripped x86-64 Linux size probes each run the same two-instruction module:

| Probe | Bytes | Over the core |
|---|---:|---:|
| Core | 1,278,664 | — |
| Core and typed arrays | 1,305,464 | 26,800 |
| Core and `RegExp` | 1,420,792 | 142,128 |
| Core and `RegExp` with its property table | 1,649,144 | 370,480 |
| Core and `BigInt` | 1,298,592 | 19,928 |
| Core, `BigInt` and the 64-bit typed views | 1,339,624 | 60,960 |
| Every unit | 1,709,936 | 431,272 |

The integrated revision's core probe measures 972,200 bytes and its typed probe 997,688. `Proxy`, `Reflect` and `Date` are in the core probe: an unstripped build of it keeps the proxy trap and `Date` method symbols, so neither can be absent. The arm64 bars remain unmeasured.

J4–J6 still cannot run: their bundles are unavailable offline.

The pinned Test262 run ends 727 passed, 32,314 passed strict only, 9,591 failed, 5,827 refused, 471 trapped (457 fuel, 14 heap), none timed out and 3,384 unsupported: 67.5% of the 48,930 selected files. Of the 114 directories with selected files, 23 have no pass and 28 reach 95%. Neither conformance bar is met.

## 10. Not proposed

- **Running Contract on this engine.** The plan has its own interpreter and its own proofs (LLP 1172.005 §5.1).
- **Compiling app code to native code at build.** It needs a native code generator on the build, it narrows what an update can reach, and Rust already serves heavy computation.
- **A general-purpose JavaScript runtime.** The engine runs data modules under Exact's door, with E14's globals; it has no file system, process or package manager of its own.
- **Replacing the browser's engine on the web** (D6).

## 11. Open questions

1. **`exact-js` in a web worker.** Compiled to WebAssembly, it would give TypeScript the stateless profile's fuel and memory bounds (LLP 1177.023 §5.2), at a cost in bytes and speed against the browser's engine. *Settled by:* the engine's WebAssembly size, Brotli, against the worker's per-module allowance, and J4 in the worker against the browser's engine. *Recommendation:* not until the size is known. *Confidence:* 50.
2. **`Function.prototype.toString` in release.** ECMA-262 asks for source text; release bytecode carries none. *Recommendation:* the native-function form in release, declared in the profile, reopened if the matrix needs source. *Confidence:* 70.
3. **How much of the matrix can be snapshotted at build.** A top level that reads configuration through a host call cannot be. *Settled by:* the share of the matrix's modules whose top level is clean under §5.3's rule. *Confidence:* unknown.

## Measures

| Property | Measure |
|---|---|
| E1 | J1 and J4 against the first baseline and Hermes; instructions per warmed monomorphic property read, counted |
| E2 | J2 with zero JSON bytes and against both other paths; a wrong-typed answer field refused by path; a row kept after its cursor advances; two aliased views across a write and a detach |
| E3 | The encoded snapshot's digest equal on three targets; original, fork and decoded checkpoint matching in answers, `charged_bytes()`, `fuel_spent()`, weak observations and external effect count; a mismatched or corrupt snapshot refused by name; J8 clean-snapshot and caught-refusal discard fixtures |
| E4 | The committed-page charge equal on three targets; the counting allocator within `1189/overhead-bound` under sparse pages; the containment probes and snapshot-holder exhaustion |
| E5 | Fuel equal on three targets; an infinite loop, a quadratic sort, a garbage-allocating loop and a catastrophic regular expression each failing by name; wall-time backstop reported distinctly |
| E5a | Call A sets state, call B posts an effect and hits a limit: realm retires, late completion refused and spent, one effect issued, fresh realm starts clean |
| E6 | One fixture per refused form, each with its diagnostic; zod 4's `Function` probe falling back; S2 admission audit over the SDK matrix |
| E7 | A module without `RegExp` against one with it: the difference is `RegExp`'s unit alone, in the ledger; an unseen computed-method path in release; an update reaching an unlinked unit refused by name |
| E8 | A build of every target with no C compiler on the path |
| E9 | Two overlapping async exports and two requests on one capability completing in reverse order; the door's explorer schedules (LLP 1172.005 E11) |
| E10 | A thrown error in development naming its source range |
| D2 | Symbols of a release binary: no parser or compiler; fuzzed bytecode refused by the verifier without a panic |
| §6 | The pinned SDK matrix (`matrix.toml`), hourly |
| §7 | Test262 per directory against both baselines, with frozen-intrinsic pass |
