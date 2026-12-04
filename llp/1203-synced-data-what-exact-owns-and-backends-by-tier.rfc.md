# LLP 1203: Synced data: what Exact owns, backends by tier, and the seams for an external backend

**Type:** RFC
**Status:** Draft, 2026-11-29. D1 is decided; D2 to D5 are implemented with checks holding on `main`.
**Systems:** `store/collection-api`, `store/collection`, `sync/`, `contract/cli/`, `grants/`, `apple/`, `web/`, `explore/fault-api/`, `session/verify/api/`
**Related:** LLP 1172.009 (E10, E15), LLP 1172.026 (data at full speed), LLP 1172.026.004 (the byte store), LLP 1172.026.005 (§3, §4 and §13: the collection port), LLP 1172.026.006 (the first collection an app reaches), LLP 1177.010, LLP 1200 (one store on the device), LLP 1201 (a verification spine)

## Properties

| Id | Statement | Check | Status |
|---|---|---|---|
| `1203/action-is-one-batch` | A source commits in one batch the rows it installs, its sequence and token, records of its own and point edits to collections that have no source; after a stop or a commit whose result is unknown, all of them are present or all are absent, and a repeat of an applied sequence applies nothing given with it (D1). | `cargo test --release -p exact-collection --test acceptance -- local_points_reopen_with_source_rows_and_records_in_one_commit road_port_unknown_mixed_commit_fences_both_images road_port_number_freezes_turn source_records_reopen_with_the_row_and_resume_token` | holds |
| `1203/sole-copy-is-marked-and-strict` | A collection with no source is marked in the stored layout before a row of it can be written, a turn that edits it must be strict, and a declaration that disagrees with the store about whether a collection has a source is refused and writes nothing (D1). | `cargo test --release -p exact-collection --test acceptance -- road_port_relaxed_mixed_turn_is_refused road_port_populated_sourced_collection_cannot_be_adopted_as_local road_port_local_first_open_survives_a_stop_before_the_first_batch road_port_ownership_survives_reopen` | holds |
| `1203/a-grant-is-one-source` | A grant is bound to one source: a batch that names another is refused before the repeat check, and a source reads only its own records (D1). | `cargo test --release -p exact-collection --test acceptance -- road_port_rejects_other_source_before_repeat road_port_ordered_records_resume_inside_source_and_prefix` | holds |
| `1203/plain-open-stages-nothing` | An open that declares no collection without a source stages no write and makes no commit, through either constructor (P9, D1). | `cargo test --release -p exact-collection --test acceptance -- road_port_sourced_resident_open_stages_nothing road_port_local_capable_open_without_locals_stages_nothing` | holds |
| `1203/engine-names-no-protocol` | `store/` contains none of the words of a driver's protocol: the token and a source's records are opaque bytes, and the log of undecided writes is kept by a piece above the port (D1). | — | unmeasured |
| `1203/two-contracts-one-port` | A client for each of the two server contracts of §2 runs over the port with no change to `store/` (D1). | — | unmeasured |
| `1203/contract-has-a-judge` | A reference machine that depends on nothing of a client or a server judges both through stops, reopens and power cuts; every seeded wrong version of either is refused and every listed correct variant passes (D1). | — | unmeasured |
| `1203/pay-for-use` | An app that declares no synced collection links and ships none of `sync/` (P9, D1). | `cargo test -p exact-sync-conformance sync_packages_have_no_incoming_workspace_dependencies` | holds |
| `1203/named-native-library-seam` | External packages declare per-target prebuilt dynamic libraries with SHA-256 digests in `exact.json`, are keyed by package name (allowing multiple native storage packages per app), verify and stage dynamic libraries into platform link paths, receive host-admitted exclusive path reservations via `NativeStorage`, and close open handles synchronously on host suspension hooks (D2). | `cargo test -p exact-store-sqlite --test native_storage` | holds |
| `1203/package-web-assets` | External packages declare static web assets (including wasm binaries and JS loaders) in `exact.json`, served under `/assets/<package>/<path>` with `0 B` emitted on apps that do not depend on the package (P9, D3). | `cargo test -p exact-static-web --test package-assets` | holds |
| `1203/external-schema-import` | `contract/cli/` imports static machine-readable external schema descriptors (record/union shapes, read sources, mutation operations, and compatibility stamps) into `Plan::types` and `Plan::sources` as one schema authority (P15, D4). | `cargo test -p contract --test it -- external_schema` | holds |
| `1203/pluggable-sim-backend` | `explore/fault-api/` defines a zero-dependency `SimBackend` trait and stdio JSON-lines wire protocol plus `SimEvent::BackendFault`, allowing `exact verify` to drive and shrink multi-replica UI + external-backend schedules deterministically under one virtual clock while enforcing fail-closed `Provenance` in `session/verify/api/` (D5). | `cargo test -p exact-session-verify --test sim_backend` | holds |

## Verification scope

The port of D1 and the four seams of D2 to D5 are checked on `main`. The two clients, a reference server and the judge of D1 exist outside this tree and enter it with LLP 1203.000, which specifies them; until then their four properties remain unmeasured.

## Summary

A synced collection keeps a copy of a server's rows on the device, shows a person's edit at once, saves it before it is sent, and takes the server's decision when it arrives. This document says which parts of that are Exact's and which a backend supplies.

Its draft held `store/collection` to local data and left every synced row to an external package with a database of its own. That leaves two stores on a device: an action that touches both commits twice, the package's rows have no window, and `exact verify` cannot cut power between the package's writes (LLP 1200 §1). D1 is rewritten to close that seam from Exact's side. D2 to D5 are carried from the draft unchanged.

1. **D1.** Exact owns the store, the window and the rule that one user action is one durable batch, behind one port that a backend's client drives. Exact also owns the smallest synced backend: a client core, the contract of the server behind it and a conformance suite. A full sync system is a driver of its own over the same port, outside this repository. Backends are admitted by tier (§2).
2. **D2 (Named multi-slot dynamic library + `NativeStorage` + lifecycle fence).** A package brings a prebuilt native library and a database of its own, with host-enforced storage grants. After D1 this is the side door for a backend that has no driver.
3. **D3 (Package-declared web assets).** A package's wasm and JS are served under `/assets/<package>/<path>`.
4. **D4 (Static external schema import).** A backend's schema descriptor enters Contract's compiler tables, so bindings typecheck against it.
5. **D5 (Pluggable `SimBackend` seam for `exact verify`).** A backend's own deterministic simulator joins an exploration through a narrow trait and a process protocol.

## 1. Decisions

### D1. Exact owns the store, the window and the batch; a backend drives them through one port

**The device's mechanics are Exact's**, for local and synced data alike:

- the byte store and its backends (LLP 1172.026.004);
- the collection engine: one order a collection, the window an app reads, and coverage (LLP 1172.026.005);
- the rule that one user action is one durable batch. A driver is a collection's source. Through a grant bound to that source it commits, in one batch, the rows it installs, its sequence and token, records of its own, and edits to collections that have no source, such as a draft (LLP 1172.026.005 §3 and §4). An action that clears a draft and records a write to send is one commit. A response is one commit of its rows, the driver's state and the removal of the records those rows answer. Done as two commits, a stop between them leaves a pending row with nothing to send, or a Save whose draft survives and is sent twice.

**The engine learns nothing of a driver's protocol.** The token and the records are opaque bytes. What every driver needs beyond the port (the log of writes not yet decided, the fold of that log over the window, and what the app is told about a write) is one piece above the port that drivers share. LLP 1172.026 places the outbox and its merge in the collection engine; they are Exact's still, and they sit above it. Two clients written against the port duplicated about 230 lines of exactly this and needed no change to the engine, which is the evidence for the placement.

**The smallest synced backend is Exact's**, public and naming no backend:

- a client core for a collection with optimistic writes;
- the contract of the server behind it, in two forms a server chooses between (§2, tiers 2a and 2b);
- a conformance suite. A reference machine takes only what the world can see (each action, each packet, another writer's change, each stop, reopen and power cut, and what the app was shown and told) and derives what a client and a server owe. A walk through faults is judged by it. A server, or an adapter over an existing one, is correct when the suite passes against it. A reference server is the suite's first subject.

LLP 1203.000 specifies the three, and they enter the tree as `sync/` pieces with it. The runner still contains no sync protocol (LLP 1172.009 E10): the client core is a driver an app selects, and an app that selects none ships none of it.

**Exact does not build:**

- sync across many partitions that move together, visibility as data, an authorization rule engine, a schema evolution classifier, or the repair of a restored server or device. A backend that has these is a **full driver** over the same port, in its own repository on its own release cadence;
- a relational query engine with many indexes inside `store/collection`;
- any workspace dependency, source pin or version literal that names an external backend in `Cargo.toml`, `Cargo.lock`, `package.json`, `bun.lock` or a gate unit.

An alternative not taken is LLP 1200 D2's byte-store grant alone: a backend's device keeps its own layout under a key prefix of the host's store. It gives one store and one commit, and leaves the backend's rows outside the window, so lists need a second mechanism (LLP 1200 D4).

### D2. Named multi-slot prebuilt dynamic libraries, `NativeStorage`, and OS lifecycle fencing

To integrate external native data backends cleanly without runtime/SQLite link collisions or single-slot limits:

1. **Named per-package slots:** `exact.json` packages declare a `native` section keyed by package name (not a single app-wide slot), allowing multiple native storage or platform packages to coexist in one app:
   - `rust`: path to a thin package-owned Rust shim crate depending only on exact3's narrow shim interface crate and `std` (never on internal runner or host crates);
   - `class`: exported shim factory type;
   - `link`: dynamic library stem;
   - `prewarmSafe`: boolean (default `false`);
   - `library`: map from target triple (`aarch64-apple-ios`, `aarch64-apple-ios-sim`, `aarch64-apple-darwin`, `x86_64-unknown-linux-gnu`, `aarch64-unknown-linux-gnu`, `aarch64-linux-android`) to `{ url, sha256 }`.
2. **Dynamic libraries only, hash-verified:** The build fetches each target artifact into a SHA-256-keyed cache, refuses any digest mismatch, and refuses any uncovered target visibly rather than compiling external Rust from source. Dynamic linking (`<link>.framework` with `@rpath` embedded and signed on Apple; `lib<link>.so` with `$ORIGIN` rpath on Linux; `jniLibs` on Android) isolates the external library's Rust runtime and bundled SQLite symbols from exact3's own binary.
3. **Host-admitted `NativeStorage` with exclusive path reservation:** Exact3 enforces all `grants/` rules (`SqliteOpen`, `FsRead`, `FsWrite`) inside exact3 before handing a `NativeStorage` handle to the package shim. Opening a SQLite path returns a `SqliteReservation` guard holding directory authority and preventing exact3's own `store/sqlite` (or another package) from opening the same file concurrently until the package drops the guard after closing its connection.
4. **OS lifecycle fencing (`0xdead10cc` and `ActivePrewarm=1`):** Every registered native storage shim implements `on_suspend(&mut self)` and `on_resume(&mut self)`. On iOS, the host gates non-`prewarmSafe` initialization when `ActivePrewarm=1` is set at launch and invokes `on_suspend` synchronously inside `sceneDidEnterBackground` / `NSProcessInfo.performExpiringActivity`. External SQLite files default to the app's private data container; shared container files must release all file locks inside `on_suspend` before suspension completes.

### D3. Package-declared web assets

An `exact.json` package may declare `"web": { "assets": ["<relpath>", ...] }` for static browser assets such as compiled wasm modules and glue scripts. Exact3's web emitter (`web/src/assets.rs`) fingerprints and serves each declared asset at `/assets/<package>/<relpath>`. Apps that do not depend on the package emit `0 B` (`P9`), and `web/` contains no backend-specific build glue or special cases.

### D4. Static external schema import into Contract

`contract/cli/src/declaration.rs` and `contract/cli/src/sources.rs` accept a machine-readable JSON schema descriptor declared by an `exact.json` package or app manifest (`external_schemas`). The descriptor supplies:
- named record and discriminated-union shapes;
- named read sources and mutation operations with typed arguments, return shapes, and refusal codes;
- optional engine/protocol compatibility metadata.

The Contract compiler lowers these definitions directly into `Plan::types`, `Plan::fields`, `Plan::sources`, and `Plan::source_params` so:
- Contract statically checks every UI field access, union branch (such as loading, denied, partial, absent, pending), and mutation parameter at compile time;
- `contract/cli/src/rust.rs` (spine draft D1) and `contract/cli/src/typescript.rs` generate matching bindings from one schema authority (`P15`).

### D5. Pluggable `SimBackend` bridge on `explore/fault-api` (`exact verify`)

To verify full-stack apps (UI + local replica + virtual network + external backend) inside one deterministic exploration and shrinking loop without adding any external backend crate to exact3:

1. **Additive `SimEvent` extension:** Add `SimEvent::BackendFault { action: BackendFaultKind }` to `explore/fault-api/` with `BackendFaultKind::{ServerCrashRestart, RevokeSession { subject }, RevokeScope { scope, subject }, AdoptSchema { generation }, DiskFsyncFail, Custom { name, payload_json }}`. Existing `SimEvent::{UiInput, ClockStep, Deliver, Reorder, Duplicate, Cancel, StoreFault, Lifecycle, SandboxLimit}` variants remain unchanged and model client UI actions, virtual clock advancement, network partitions/drops/reordering across `N` simulated replicas (`EndpointId`), client device crashes, and account switches.
2. **Narrow `SimBackend` trait and JSON-lines wire protocol:** Define `SimBackend` in `explore/fault-api/` (or `explore/sim-backend-api/`, `0 B` in release builds) with six synchronous operations:
   - `provenance() -> ExternalSimProvenance` (simulator identity, version/capability stamp, `frozen_clock: bool`, `assumed_protocols`);
   - `reset(seed: u64, clock_ms: u64)`;
   - `set_clock(clock_ms: u64)` (strictly frozen virtual clock; zero wall time);
   - `handle_request(replica: EndpointId, request: SimHttpRequest) -> SimHttpResponse` (exact3's explorer owns the virtual network queue, delays, drops, duplicates, and partitions between `N` replicas and the backend);
   - `inject_fault(fault: BackendFaultKind)`;
   - optional `snapshot() -> Option<SnapshotId>` and `restore(id: SnapshotId)` for branching exploration and fast shrinking.
   A thin stdio JSON-lines client implements `SimBackend` over any external simulator executable declared by an app or package.
3. **Fail-closed provenance (spine draft D5):** `session/verify/api/` records `ExternalSimProvenance` inside `Provenance`. Any backend simulator whose `frozen_clock` is `false`, whose client transport bypasses the virtual network queue, or whose client replica is substituted by an uncertified stand-in caps the receipt at `Evidence::Tested` and `CoverageOutcome::Incomplete`.

D2 to D5 cite the verification spine by the decision letters of its draft on the same branch: D1 the generated bindings, D3 the memory double that honours durability, D5 provenance. On `main` LLP 1201 states the interfaces shared with the spine.

## 2. Backends by tier

A tier states what an app's collection can do offline and after a power cut, and what the server must do for that to be true. A backend is admitted at the highest tier its server can meet, and no higher.

| Tier | The device holds | The server must | Code |
|---|---|---|---|
| 0. Local | Rows that have no other copy. | Nothing. | Exact's (LLP 1172.026.006). |
| 1. Fetch | Nothing kept. | Answer a request. | Any backend, through a source as today. |
| 2a. Snapshot | A copy of the collection, and each write saved before it is sent. | Answer one request with the whole collection read at one moment and a verdict for each write id offered, deciding the writes in the order listed, and keep each write id's verdict. | Exact's client. The backend supplies an adapter; a server with transactions and an HTTP or query interface can meet it. |
| 2b. Numbered changes | The same. | Decide each installation's numbered writes in order, check the chain that binds them, and answer with what changed at one cut and the number decided through. | Exact's client. The backend supplies an adapter where the obligations of LLP 1203.000 hold. |
| 3. Full sync | Many partitions, filled in bounded steps. | Its own protocol. | The backend's driver over the port of D1. |
| Side door | The backend's own database beside Exact's. | Anything. | D2. Two stores, and an action that touches both commits twice. |

Tier 2a is the smallest server there is and is right while a collection fits one response: a refresh costs every live row, and write ids are kept for ever. Tier 2b costs what changed, lets the server forget what a client has acknowledged, and recognises a store copied from a backup. A collection that is only read uses either with no write.

## 3. Verification and slices (W1 to W9)

**D1.** The port is built (LLP 1172.026.005) and its checks are the first four properties. What remains is the move of LLP 1203.000's pieces into the tree in the order its §10 gives, each with a ceiling and a check seen to fail first (LLP 1177.010). The move ends when D1's unmeasured properties hold on `main`.

**D2 to D5.** All verification uses a minimal in-repo fixture package that is no backend (`packages/fixtures/external-store-fixture`), so the gate and the hourly lane stay self-contained:

| Slice | Scope | W1 Acceptance Check (seen to fail before implementation) |
|---|---|---|
| **S1 (Seam D2)** | Multi-slot `exact.json` `native.library` fetch/SHA-256 verification/dynamic-link/embed/sign, `NativeStorage` exclusive `SqliteReservation`, and iOS `ActivePrewarm=1` + `on_suspend` lifecycle hooks. | Fixture proves: hash mismatch refused; uncovered target refused; two native packages coexist in one app; concurrent `store/sqlite` open on a reserved path refused until guard drop; `on_suspend` closes handles before suspension; `0 B` on `hello`. |
| **S2 (Seams D3 & D4)** | `web.assets` serving under `/assets/<pkg>/*` and static JSON external schema import in `contract/cli/`. | Fixture proves: declared wasm/JS asset loads at `/assets/<pkg>/*` (`0 B` on `hello`); malformed or mismatched UI field/union access against imported JSON schema is refused at Contract compile time. |
| **S3 (Seam D5)** | `SimBackend` trait, stdio JSON-lines adapter, `SimEvent::BackendFault`, and `ExternalSimProvenance` fail-closed receipt checks. | In-repo mock backend fixture proves: multi-replica offline-write + `RevokeScope` + reconnect invariant violation is shrunk deterministically to a minimal witness by `ScheduleTrace::shrink`; `frozen_clock = false` forces `CoverageOutcome::Incomplete`. |

## 4. What changes in other documents

- **LLP 1172.026.** Its boundary stands: Exact owns the client's mechanics and the app owns the protocol. The outbox and its merge move from the collection engine to a piece above the port (D1). An app that writes no protocol selects Exact's client and one of the two contracts.
- **LLP 1200.** Its joined action (D1 there) is the port's one batch for a backend whose client is a driver. Its two grants (D2 there) remain for a backend that keeps a device of its own, which is the side door of §2.
- **LLP 1172.026.005.** §13 lists what the port leaves open.

## 5. Not proposed

- Adding any external backend repository, crate, binary, or version pin to exact3.
- A sync protocol in the runner, or a conflict rule, an authorization rule language or a relational multi-index query engine in `store/`.
- Promising a backend a tier its server cannot meet.
- Allowing a package shim to bypass exact3's `grants/` enforcement or open unreserved SQLite paths shared with `store/sqlite/`.
- Treating an external backend simulator with wall-clock drift (`frozen_clock = false`) as `Exhaustive` or `Complete` verification evidence.

## 6. Open

1. **How a driver outside this tree is built into an app.** D2 admits only prebuilt dynamic libraries, which see a shim interface. A driver calls the collection port, which no shim exposes. Either the port crosses the shim, or an app pins a driver's source.
2. **Whether an opened store's image is already durable.** A client must know before it tells an app that a write found at open is saved. Today its caller says so; the byte store's port should.
3. **Tier 2a is not yet the numbered wire's smaller server.** LLP 1203.000 §4 specifies a smaller server on tier 2b's wire with two rules changed, behind which one client runs unchanged; no server of that kind is in the tree. §2 states tier 2a as a contract of its own, with a verdict kept for each write id, until a second smaller server written apart equals the reference in every byte (LLP 1203.000 §11). `1203/two-contracts-one-port` then reads: one client behind both kinds of server, checked behind both.
4. **The spine's decision letters** cited by D2 to D5 belong to a draft that is not on `main`.
