# LLP 1210: Skipping transitional middle grounds: going straight to Exact 3's end state before public beta

**Type:** RFC
**Status:** Draft, 2026-12-04
**Scope:** Cross-cutting cutover policy eliminating transitional dual-mode states before public beta across UI engine, authoring surface, routing/components, data layer, web runtime, native modules, game/GPU convergence, toolchain trust, and CI/defect verification; implementer: Exact 3 core, compiler, web, data, native, game, toolchain, and loop lanes; shipping app consumers: `apps/shop`, offline `apps/notes`, and in-tree games (`apps/plant-life`, `game/fixtures/drift`); target date: 2027-03-12
**Systems:** `engine/`, `layout/`, `text/`, `scene/`, `session/`, `apple/`, `android/`, `contract/`, `plan/`, `web/`, `host/`, `js/`, `store/`, `data/`, `sync/`, `modules/`, `game/`, `gpu/`, `toolchain/`, `trust/`, `loop/`, `defects/`
**Related:** LLP 0000, LLP 1172 (P1, P2, P3, P9, P10, P11, P12, P13, P14, P15, P16, P17, P18), LLP 1172.005, LLP 1172.007, LLP 1172.008, LLP 1172.011, LLP 1172.013, LLP 1172.014, LLP 1172.025, LLP 1172.026, LLP 1177, LLP 1183, LLP 1185, LLP 1186, LLP 1187, LLP 1188, LLP 1190, LLP 1191, LLP 1192, LLP 1193, LLP 1194, LLP 1206, LLP 1207, LLP 1208, LLP 1209; sub-RFCs LLP 1210.000 through LLP 1210.008

## Properties

| Id | Statement | Check | Status |
|---|---|---|---|
| `1210/no-dual-shipping-stack` | Before public beta opens, exactly one UI engine (`engine/core` + `layout/`/`text/`), one concrete session host (`session/host`), one native JS carrier (`ibex3`), one web control writer, one primary authoring surface, one routing lowering, one toolchain trust format (`trust/`), and one shipping game-to-UI host seam ship in-tree with legacy dual paths deleted (D1, D2). | `cargo test -p exact-loop --lib units::table_checks::real_table_policy_uses_one_discovery` | holds |
| `1210/no-author-dead-end` | No public beta app author is required to write against a provisional primary syntax, manual navigation boilerplate, root-hoisted screen resources, stateless-only TypeScript data modules, schema-only native package stubs, or legacy single-key update heads that Exact 3 replaces (D1, D3). | `cargo test -p exact-module-registry` | holds |
| `1210/additive-deferrals-preserved` | Skipping transitional middle grounds does not pull additive post-beta scope off `rules/DEFERRED.md` (desktop app hosts, Direct3D 12, secondary collection indexes, durable reload/restore carriers before M2, stateful JS-heap explorer checkpointing) without a recorded trade or waiver per LLP 1207 D8 (D1, D4). | `cargo test -p exact-governs --test pieces` | holds |

## Summary

[LLP 1207](1207-refocusing-exact3-around-shipped-apps.rfc.md) commits Exact 3 directly to `engine/core` + `layout/`/`text/` (D2), `ibex3` + unified `IBSL` v1 `TypedSlab` (D3, [LLP 1208](1208-ibex3-and-the-three-language-data-layer.rfc.md)), and Exact's own byte store (D4). Because public beta has not yet opened to external app authors, Exact 3 can retire transitional middle grounds directly rather than trapping early users in throwaway APIs or porting hosts twice.

Across the workspace's 248 root Cargo members, 92 consumer `Cargo.toml` files (98 total) importing legacy engine crates, 57+ `game/`/`gpu/` crates, and 705 CI unit files, **nine transitional middle grounds** impose dual-stack maintenance or threaten user-facing dead ends:

1. **Dual UI engine, legacy crate coupling, and inline host seeds** (`engine/interim`, `session/host/interim`, copied `runner/`, `kernel/`, `textflow/`, `vendor/taffy/`, `android/session` on `engine/interim`, and inline `seeded(...)`/`seed ==` branches in `apple/swift/`) — [LLP 1210.000](1210.000-direct-engine-core-cutover-and-shipped-ir.rfc.md).
2. **Unsettled primary authoring surface** (leaving bounded-TSX vs. Contract unresolved while locking templates, Studio, and public docs) — [LLP 1210.001](1210.001-authoring-surface-decision-before-beta.rfc.md).
3. **Half-way routing and component ownership** (manual `routes nav` + `navigationKey` boilerplate, screen-local `state` without screen-local `resource`, and `runner`-only pure-display `component_defs` while stateful components expand inline via `contract/syntax/src/inline.rs`) — [LLP 1210.002](1210.002-declarative-routing-and-component-owned-resources.rfc.md).
4. **Stateless-only `app.ts` and interim origin collections** (`app.ts` refused with declared origin collections at `session/src/carried.rs:449`, `engine/interim/origin` wired to the retiring engine, hand-duplicated `actor_v2` beside `call.toml`, stopped `js/vm` workspace debris, and `ibex3` ES2024 Test262 burn-down) — [LLP 1210.003](1210.003-single-data-layer-on-ibex3-and-stateful-actors.rfc.md).
5. **Fragmented web runtime** (remaining Slices 3–6 control-writer work, `web/`'s 66 `exact-runner` and 56 `exact-kernel` call sites, comment-macro `route-url.js`, `NavigationPrecommitController` / `precommitHandler` gating, static-host CSP delivery, and legacy `host/web-js/router.js`) — [LLP 1210.004](1210.004-single-web-runtime-control-writer-and-route-codec.rfc.md).
6. **62 schema-only package stubs** (`modules/packages/*` in root `Cargo.toml` with zero native `.swift`/`.kt`/`.java`/`.m` files and no Android module host seam) — [LLP 1210.005](1210.005-real-native-modules-and-stub-retirement.rfc.md).
7. **Parallel game UI and GPU host stacks** (`game/native-ui` pinning `exact-kernel`/`exact-runner`/`vendor/taffy` and `contract/cli`/`exact-js-ibex-compile`, duplicate `FrameExecutor` traits, `apple/world`'s `WorldSession` + `BridgeWorld`, and shipping `wgpu` defaults) — [LLP 1210.006](1210.006-game-ui-overlay-and-direct-gpu-convergence.rfc.md).
8. **Unnecessary legacy toolchain trust bridge** (dual-publication `head.json` backbone across `toolchain/src/`, `curl` in `toolchain/reading.py`, `cfg!(debug_assertions)` leaks, missing mobile prebuilt archives, and missing opt-in app OTA crate) — [LLP 1210.007](1210.007-tuf-only-toolchain-trust-and-clean-machine-delivery.rfc.md).
9. **Sprawling CI units and inactive defect corpus** (705 files in `loop/tables/units/`, unmeasured `1177/gate-30s` / `1177/hourly-3600s`, and 84/84 `awaited` rows across all 14 defect classes in `defects/defects.toml`) — [LLP 1210.008](1210.008-ci-unit-consolidation-and-live-defect-witnesses.rfc.md).

---

## 1. Decisions (D1–D4)

### D1. Distinguish dead-end middle grounds from additive deferred scope

1. **Additive deferred scope (`rules/DEFERRED.md`):** Features whose absence does not force beta apps to rewrite syntax, schemas, or mental models when added later — desktop app hosts (macOS, Windows, Linux, watchOS, tvOS), Direct3D 12, secondary collection indexes and counted prefixes, rekey on confirmation, resident overflow, durable reload/restore carriers before M2, and stateful JS-heap explorer checkpointing. These remain deferred per LLP 1207 D8.
2. **Transitional middle grounds (this RFC series):** Dual paths, interim compatibility shims, or partial programming models that either expose a throwaway surface to app authors or force hosts, compiler, and CI to maintain and port two stacks. These are retired directly.

### D2. Cut straight to single end-state substrates without interim compatibility shims

Where no external user holds a prior Exact 3 binary, plan, or toolchain install:

- Build **zero** dual-publication bridges (`head.json` beside `trust/`), **zero** dual authoring surfaces in beta, and **zero** new features on `engine/interim`, `session/host/interim`, `engine/interim/origin`, `runner/`, `kernel/`, `textflow/`, or `vendor/taffy/`.
- Sever every shared pure type cleanly into explicit crate homes (zero catch-all schema dump; `BuildAuthority` strictly outside `trust/` per P9 and LLP 1193 §4) before running the mechanical deletion commit.
- Separate **cutover-blocking product correctness and real-app cost laws** from **extreme adversarial micro-envelopes** (such as 1,048,576-character layout stress sites) so the legacy engine is not kept alive by non-blocking edge envelopes.

### D3. Freeze no public beta API, doc, or template until user-facing middle grounds close

Before public beta opens and before M3 locks documentation, Exact Studio syntax writers, and app templates:

1. Build the shared lowered Plan IR (`component_defs` + owner columns + declarative `routes` + unified data layer) first so the authoring-surface bake-off tests real, runnable end-state semantics ([LLP 1210.002](1210.002-declarative-routing-and-component-owned-resources.rfc.md) Phase 1, [LLP 1210.001](1210.001-authoring-surface-decision-before-beta.rfc.md)).
2. Settle the single primary authoring surface via `LLP 1210.001` and delete the losing trial surface before batch-migrating fixtures and locking docs/templates.
3. Ship `ibex3` + unified `IBSL` v1 `TypedSlab` + `store/collection` + stateful actors together on `engine/core` so `app.ts` and declared collections coexist in one session from day one ([LLP 1210.003](1210.003-single-data-layer-on-ibex3-and-stateful-actors.rfc.md)).
4. Ship only device-qualified native packages (≤ 20 crates) across Web, iOS, and Android, with non-beta stubs removed from root `Cargo.toml` ([LLP 1210.005](1210.005-real-native-modules-and-stub-retirement.rfc.md)).

### D4. Strictly acyclic execution DAG across the nine sub-RFCs

Every blocker precedes every dependent; no phase depends on a later-dated deliverable:

| Milestone | Target date | Deliverables | Unblocks |
|---|---|---|---|
| **M-A (Immediate trim & baselines)** | `2026-12-18` | `1210.003` Gate 0 (`test262-ibex` full ES2024 baseline + taxonomy); `1210.005` Phase 0a (remove 45 non-beta `modules/packages/*` stubs + `modules/desktop-secrets` [46 crates total] from `Cargo.toml` + `modules/registry` cleanup); `1210.008` Phase 1 (prune dead units + collapse `loop/tables/units/` toward ≤ 120 units) | Clean workspace graph; real Test262 burn-down ledger |
| **M-B (`engine/core` UI cutover readiness)** | `2027-01-15` | `1210.000` Phase 1–2 (extract pure types from `kernel`/`runner`/`textflow`, `BuildAuthority` in `engine/api`, `1190/shipped-ir` + `#![no_std]` `hello`, `1190/replay-identity`, `1190/turn-equivalence` `limits::*`, `1190/cost-laws`, `host.producer-tables`, Tier 2 UI/layout admission for `apps/shop` + `apps/notes` UI, `"android"` in `scene.json`, `session/host` on `engine/core`, `apple/` + `android/session` cutover) | Single-engine app hosts; all downstream decoupling |
| **M-C (Sever all legacy consumers, shared IR, & iOS M2 verdict)** | `2027-01-22` | `1210.002` Phase 1 (`component_defs` + owner columns + declarative `routes` IR in `plan/`, `engine/core`, `web/`, `semantics/`, `route_requests.rs`); `1210.003` Phase 1 (`engine/core-origin` + `app.ts` + collections + `actor_v2` codegen + `sync/door` migration + delete `js/vm` debris); same-day physical **iPhone M2 decision record** for `apps/shop` and offline `apps/notes`; `1210.004` (single web control writer Slices 3–6, all 66 `exact-runner` + 56 `exact-kernel` sites migrated, compiled route codec without `precommitHandler`, static + `serve.mjs` CSP); `1210.006` Phase 1 (`game/native-ui` + `apps/plant-life` + `apps/chronobounce` off `kernel`/`runner`/`taffy`, `dev-hot-reload` feature split) | Mechanical legacy deletion (`M-D`); apples-to-apples bake-off (`M-E`) |
| **M-D (Mechanical legacy deletion)** | `2027-01-29` | `1210.000` Phase 3 (delete `engine/interim/`, `engine/interim/origin/`, `session/host/interim/`, `runner/`, `kernel/`, `textflow/`, `vendor/taffy/`, and retire legacy `trials/*` pins; zero grep matches in any `Cargo.toml` or `Cargo.lock`) | Single shipping engine across entire repo |
| **M-E (Authoring surface settled)** | `2027-02-05` | `1210.001` (120-trial paired Contract vs. bounded-TSX bake-off on `M-C`'s real Plan IR + settled Q9 snapshot-read parity; recorded decision) | Locks primary syntax for `M-F`, Studio, docs, templates |
| **M-F (Surface cleanup, Android HWUI, Wave A modules, phone games, live defects)** | `2027-02-19` | `1210.001` cleanup (delete losing trial surface); `1210.002` Phase 2 (180-fixture migration on winning surface + delete `inline.rs`/`inline/` and `NavPlace`); `1210.000` Phase 4 (Android HWUI applier + mid-range **physical Android verdict** for `apps/shop` and offline `apps/notes` + burn `apple/swift/` `seeded(`/`seed ==` to 0); `1210.005` Phase 0b + Wave A (Android module host seam + 6 real Web/iOS/Android packages); `1210.006` Phase 2 (consolidate `apple/world` onto `game/mount`, deduplicate `FrameExecutor`, Metal M3/M4 + Vulkan V1–V5 + Web ring on physical devices, drop shipping `wgpu` defaults); `1210.008` Phase 2 (close `1177/gate-30s`/`1177/hourly-3600s` + activate all 14 `defects/defects.toml` classes across Web/iOS/Android) | End-to-end apps & games on physical hardware + active defect gates |
| **M-G (TUF-only trust & clean-machine dry run)** | `2027-02-26` | `1210.007` (delete `head.json` backbone across `toolchain/`, zero `curl`, zero `cfg!(debug_assertions)` leaks, prebuilt mobile archives + zero-`cargo` link paths in `apple/tool` & `android/tool`, opt-in `delivery/client/` OTA crate, Linux + macOS zero-`rustc` dry run on `apps/hello`) | Continuous clean-machine packaging & signed OTA verification |
| **M-H (Public Beta Exit)** | `2027-03-12` | `1210.003` Phase 2 (`ibex3` full pinned ES2024 Test262 `≥ 98%`, 15-bundle SDK matrix, physical-phone Pairs A–C + stateful retention + Format 2 S5 store matrix); `1210.005` Wave B (10 remaining beta packages with named app consumers, total 16 ≤ 20); `1210.007` full clean-machine dry run on `apps/notes` and `apps/shop` across Web, iOS, and Android with signed OTA update + rollback | Public beta release bar met (`rules/DEFERRED.md`) |

---

## 2. Synchronized amendments to existing LLPs

Landed alongside this RFC series (`llp/AGENTS.md`):

- **LLP 1207:** Aligns D2 (separating extreme adversarial `1186/bounded-runs` / `1190/bounded-turns` envelopes from the legacy-deletion gate while keeping all product cost laws and soundness checks blocking), D5 (16-package concrete roster), D6 (sequencing the authoring bake-off directly on `1210.002` Phase 1 IR), and D8 (`1210.008` CI/defect consolidation).
- **LLP 1209:** Amends D2 item 1 to co-land screen-local `resource`s with screen-local `state` (`1210.002`) rather than shipping a split state/resource model, and specifies the non-`precommitHandler` cold redirect/failure protocol (`1210.004`).
- **LLP 1193:** Amends D1 item 4 to drop the unneeded dual-publication `head.json` bridge release (`1210.007`), preserving §4's ban on placing `BuildAuthority` inside `trust/`.

---

## 3. Falsification gate

*(Per `llp/AGENTS.md`, `## Properties` `Check` columns stay `—` while `Status` is `unmeasured` and populate with each runnable command as its slice lands; every planned runnable check command and seeded failure lives in each sub-RFC's `§2 Falsification gate`.)*

- Every sub-RFC (`1210.000` through `1210.008`) passes its named falsification gate.
- `apps/shop` and offline `apps/notes` build on clean zero-`rustc` hosts (Linux for Web + Android, macOS for iOS), run on physical Web/iOS/Android devices on the single end-state stack, and pass signed OTA update + rollback.
- `apps/plant-life` and a second rendered in-tree game (`game/fixtures/drift` or `apps/chronobounce` with renderer) pass physical iOS, Android, and browser bars on direct GPU executors with bit-identical simulation digests.
- Zero retired legacy directories (`engine/interim/`, `session/host/interim/`, `runner/`, `kernel/`, `textflow/`, `vendor/taffy/`, stopped `js/vm` crates, non-beta package stubs, legacy `head.json` paths) remain in root `Cargo.toml` or shipping build recipes.
