# LLP 1209: The substantive-app production program: from public beta to 1.0 GA

**Type:** RFC
**Status:** Accepted in direction, 2026-12-04
**Systems:** All Exact 3 product systems (`contract/`, `plan/`, `runner/`, `engine/`, `scene/`, `web/`, `apple/`, `painted/`, `store/`, `sync/`, `js/`, `modules/`, `toolchain/`, `trust/`, `session/`, `studio/`, `cli/`, `loop/`, `game/`, `gpu/`)
**Related:** LLP 0000 (exact3 map), LLP 1035.005.003 (editor support stub), LLP 1060 (localized strings stub), LLP 1115 (write the web, ship the platform, with LLP 1115.001, LLP 1115.001.001, LLP 1115.002), LLP 1172 (Exact at full speed, with LLP 1172.002, LLP 1172.004, LLP 1172.005, LLP 1172.006, LLP 1172.007, LLP 1172.008, LLP 1172.008.000, LLP 1172.009, LLP 1172.010, LLP 1172.011, LLP 1172.012, LLP 1172.013, LLP 1172.014, LLP 1172.015, LLP 1172.016, LLP 1172.017, LLP 1172.018, LLP 1172.020, LLP 1172.021, LLP 1172.023.006, LLP 1172.024, LLP 1172.025, LLP 1172.025.001, LLP 1172.026, LLP 1172.026.004), LLP 1177 (exact3 plan, with LLP 1177.002, LLP 1177.010), LLP 1183 (game engine, with LLP 1183.000, LLP 1183.008.007, LLP 1183.008.009, LLP 1183.008.012), LLP 1185 (direction review, with LLP 1185.003, LLP 1185.005), LLP 1191 (compiled-once components and web unification), LLP 1192 (stateful data actors and JS ecosystem), LLP 1193 (delivery and toolchain trust), LLP 1194 (fail-closed verification), LLP 1197 (Windows host), LLP 1198 (native JS carrier), LLP 1198.001 (TypeScript logic cost), LLP 1199 (interactive dev launcher), LLP 1200 (one store on the device), LLP 1203 (synced data, with LLP 1203.000, LLP 1203.001), LLP 1206 (What Exact 3 values), LLP 1207 (refocusing Exact 3 around shipped apps), LLP 1208 (`ibex3` and the three-language data layer)

## Properties

| Id | Statement | Check | Status |
|---|---|---|---|
| `1209/beta-release-bar` | A clean machine with no repository checkout and no user-managed Rust installation installs the versioned `exact` CLI, builds and verifies the two Beta apps (Shop and authenticated offline Notes) and two in-tree games on Web, iOS, and Android, and delivers a signed update and `LLP 1172.014` E4 persisted-state-safe rollback to physical devices (D1, D2). | — | unmeasured |
| `1209/beta-durability-and-faults` | Beta Notes acknowledged local and pending synced writes survive kills, account isolation, orderly suspension, and interrupted updates across Web, iOS, and Android; when the Beta fault-capture waiver is adopted, unhandled Contract, TypeScript, Rust, native, and game faults resolve offline via bundle-digest-keyed symbol maps without shipping provenance in release binaries (D2, D3). | — | unmeasured |
| `1209/beta-sdk-and-packages` | Beta Notes' representative TypeScript client SDKs bundle and pass behavioral equivalence on Web and `ibex3` (`LLP 1207` D3, `LLP 1208`) with bounded `LLP 1198.001` seam cost and fail-closed `LLP 1192` D3 refusals, and the locked 13-package Beta roster passes `LLP 1172.008` E7 receipts or schema-declared refusals on Web, iOS, and Android (D2, D3). | — | unmeasured |
| `1209/one-authority-per-decision` | Every capability names its single owning LLP and `rules/DEFERRED.md` standing; no `1209.*` sub-RFC duplicates or silently contradicts an existing owner, and no Phase B implementation opens before `LLP 1207`'s M2 physical-device record and Public Beta exit bar without a recorded trade or waiver (D1, D4). | — | unmeasured |
| `1209/ga-stability-and-evolution` | At 1.0 RC1, the generated P15 stability inventory freezes under SemVer and proves one additive RC1-to-RC2 upgrade; store/schema/game-save migrations and exact2-to-exact3 upgrades survive rollback; localization/RTL (`LLP 1060`) works end to end; and brownfield single-screen embedding passes `LLP 1172.017` E10 on iOS, Android, and Web (D1, D4). | — | unmeasured |
| `1209/ga-external-and-scale` | At 1.0 GA, at least two external teams ship through store release, two signed update cycles, and one additive RC1-to-RC2 toolchain/binary upgrade from published executable guides alone, and a 200-screen scale workload plus qualified desktop hosts pass outside-process accessibility, presentation-tell, and fail-closed verification checks (D1, D5). | — | unmeasured |

## Summary

`LLP 1206` sets Exact 3's ten values — with games as a first-class workload — and `LLP 1207` focuses Waves 1–4 on shipping Public Beta: two real apps (the shop benchmark and an authenticated offline Notes app) plus two in-tree games across Web, iOS, and Android, with all deferred work bound in `rules/DEFERRED.md`.

Crossing from Public Beta into a **1.0 General Availability (GA) framework that external teams can bet substantive, multi-year products on** requires closing two distinct sets of gaps:

1. **Beta integration seams** between existing subsystem RFCs: locking the consumer-derived Beta package cut (`1209.003`), aligning Beta Notes durability and the JS SDK runtime floor (`1209.000`, `1209.001`), shipping clean-machine distribution with game packaging (`1209.002`), closing Android hybrid fidelity, outside-process accessibility, RTL/IME, and fail-closed verification (`1209.005`, `1209.006`, `1209.007`), closing authoring pitfalls and running the `LLP 1207` D6 surface comparison (`1209.009`), and admitting minimal Beta release fault capture via an explicit owner waiver (`1209.004`).
2. **Post-Beta / 1.0 GA white space** with no finished design owner yet: the 1.0 stability inventory, RC1→RC2 upgrade contract, multi-year OS/SDK support policy, and exact2 migration (`1209.008`); data/store/outbox evolution and the 100k-history scale path (`1209.000`); decentralized third-party native package distribution (`1209.003`); opt-in production RUM telemetry (`1209.004`); expanded per-host semantic controls (`1209.005`); full localization catalogs (`LLP 1060`) and rich-text document editing layered over platform editors (`1209.006`); 200-screen scale verification (`1209.007`); compiler-backed IDE LSP (`1209.009`); and brownfield embedding, two-axis virtualization, bounded motion, and staged macOS/conditional-Windows desktop qualification (`1209.010`).

This umbrella RFC serves as the **single program ledger** bridging `LLP 1207` (Waves 1–4) to an amended `LLP 1177` M3–M4 (1.0 GA) under five binding rules (**D1–D5**).

---

## 1. Release bars, freezes, and amendment to `LLP 1177` M3

Exact 3 maintains **one release schedule** extending `LLP 1207` §3 into `LLP 1177` M3 and M4:

- **Two distinct freezes:**
  1. **Wave 3 scene freeze (`scene/tables/scene.json`):** Freezes the Beta scene schema once the thin Android slice (`1209.005`), scene accessibility/control deltas (`1209.005`), and directionality deltas (`1209.006`) land. Additive scene tables may still enter before 1.0 RC1 under `P9`.
  2. **1.0 RC1 stability freeze (`1209.008`):** Freezes the full public stability inventory — primary authoring surface (after `LLP 1207` D6), plan format, module schema, embedding API, JS/Rust data APIs, `LLP 1203` D1 driver port, fault sink, CLI JSON envelopes, and versioned store/wire envelopes — **only after** `LLP 1207` D2 (committed `engine/core` + `layout/`/`text/` cutover) and D6 (authoring surface) settle. Tagging `1.0.0` requires passing one additive `1.0.0-rc.1` → `1.0.0-rc.2` upgrade step across the frozen compatibility corpus and external teams.
- **Public Beta Exit (`LLP 1207` Wave 4):** A clean machine with no checkout and no user-managed Rust installation installs the versioned `exact` CLI via published executable guides, builds and verifies Beta Shop, authenticated offline Beta Notes, and two in-tree games on Web, iOS, and Android, runs Beta Notes' TypeScript SDKs on `ibex3` (`LLP 1207` D3, `LLP 1208`) + Web, qualifies the 13 consumer-derived Beta packages locked in `1209.003` (amending `LLP 1207` D5 and `rules/DEFERRED.md` from 15–20 to these 13 packages, with any additional package requiring a recorded trade or waiver), delivers signed OTA updates with `LLP 1172.014` E4 persisted-state-safe rollback to physical devices, and (under accepted Beta waiver) emits digest-keyed symbolicated fault records.
- **1.0 General Availability Exit (`LLP 1177` M3–M4, amending `LLP 1177` §5 and `LLP 1197` D7):**
  - **Platform set amendment to `LLP 1177` §5 M3:** Instead of blocking M3 on macOS, Android, Windows, Linux, watchOS, and tvOS in sequence, 1.0 GA requires **Web, iOS, Android, and macOS**; **Windows** (including Windows OTA and `@exact/desktop-update`, `LLP 1197` D6) enters 1.0 GA **conditionally** once `LLP 1197` W1/W2 trials pass (`1209.010` Stage 2) and never blocks the 1.0 tag if delayed; **Linux desktop**, **watchOS**, **tvOS**, home-screen widgets, and Live Activities (`LLP 1172.016`) remain post-1.0 independent consumer-gated tracks.
  - Passes the 1.0 RC1 → RC2 freeze/upgrade train, exact2-to-exact3 migration (`LLP 1177` M4), localization/RTL (`LLP 1060`), decentralized external package distribution (`1209.003`), brownfield single-screen embedding on iOS/Android/Web (`1209.010`), rich-text editing over platform editors (`1209.006`), two-axis virtualization (`1209.010`), opt-in RUM telemetry (`1209.004`), the 200-screen scale workload (`1209.007`), and two external teams shipping through store release, two signed OTA updates, and one additive RC1→RC2 toolchain/binary upgrade.
- **Explicitly post-1.0:** Linux desktop GA (unless separately qualified), secondary indexes/many-index query engines in `store/collection` (`LLP 1203` D1), an in-tree conflict resolver (`LLP 1203` D1), an authorable gesture algebra (`LLP 1172.012 §4`), a proprietary hosted package registry or billing platform, and unwaived `LLP 1172.016` secondary OS surfaces.

---

## 2. Decisions (D1–D5)

### D1. Single authority ledger and explicit `rules/RULES.md` §Scope alignment

Every capability has **one** owning LLP. `rules/RULES.md` §Scope states that a specification names its implementer, shipping consumer, and date, or it is not written. This RFC proposes a bounded amendment to `rules/RULES.md` §Scope (recorded on acceptance): **high-level Draft architectural RFCs (`Type: RFC`) may reserve cross-program seams and sequence GA milestones ahead of implementation**, while every **Beta slice** names its owning lane, shipping consumer, and Wave below, and every **implementation specification (`Type: Spec`) or code commit** strictly requires a named implementer, shipping consumer, and calendar date.

| Capability area | Primary owning LLP(s) | Role of `1209.*` | Beta lane / consumer / wave |
|---|---|---|---|
| Durable data, scale & schema/store evolution | `1192`, `1200`, `1203`, `1203.000`, `1203.001`, `1172.009` E9, `1172.014` E2/E4, `1172.026.004`, `1183.008.012`, `1208` | `1209.000` locks Beta Notes holding/sign-out/outbox, 100k scale choice (`1203.001` Holding 2 vs. Tier-3 driver), and E2/E4 evolution deltas | `data-lane` / Beta Notes / Waves 2–3 |
| WinterTC / third-party npm SDK compatibility | `1172.005` E14/E17, `1192` D3, `1198` D3, `1198.001`, `1207` D3, `1208` | `1209.001` splits stateless vs. actor JS profiles, defines `ibex3` + Web Worker confinement, retires global `process`, promotes `js/conformance/matrix.toml` | `js-lane` / Beta Notes / Waves 2–3 |
| Clean-machine CLI, onboarding, CI/store, game packs | `1172.010` E1/E4/E9/E14–E16, `1172.014` E6/E7/E10, `1172.025.001`, `1183` D13, `1183.008.007`, `1193`, `1199` | `1209.002` fixes host×target matrix, managed Rust pack for games/Rust crates, `root.1` bootstrap, CI/store recipes, clean-room onboarding | `delivery-lane` / Shop, Notes, Games / Wave 4 |
| Beta 13-package cut, lifecycle & external distribution | `1172.008`, `1172.008.000`, `1172.016`, `1203` D2 | `1209.003` locks the 13 consumer-derived Beta packages, reconciles non-foreground lifecycle with `1192` D4, specifies 1.0 decentralized package distribution | `modules-lane` / Shop, Notes / Wave 4 |
| Fault capture, symbolication, OTA rollback & telemetry | `1172.014` E4/E8, `1193` D1.5, `1172.021` E11, `1079.000`, `1183.008.009` | `1209.004` adds opt-in fault-capture link unit + sidecar symbolication (Beta waiver), preserves `1193` D1.5 & E4 staged rollback, adds 1.0 RUM (decoupled from Studio `1172.020`) | `delivery-lane` / Shop, Notes, Games / Wave 4 *(waiver)* |
| Android hybrid parity, AX & per-host control coverage | `1115` D6/D10, `1177` D6, `1172.015` E3–E5/E11/E15, `1159.000`, `1177.024`, `1194` D3, `1207` Q2/D5 | `1209.005` separates Wave 3 Android thin slice from Beta exit, enforces all 3 D6/D10 gates, maps 1.0 controls (incl. tables) against `schema.json` | `android-lane` / Shop, Notes / Waves 3–4 |
| Localization, RTL & rich-text editing | `1060`, `1172.004` E10–E13, `1172.007`, `1172.015` E8–E9, `1197` D2, `1198` D4 | `1209.006` owns Beta IME/RTL defects + Android shaping prerequisite, fills `1060` at 1.0, layers 1.0 rich text over platform/TSF editors | `text-lane` / Shop, Notes / Wave 3 (Beta), M3 (1.0) |
| Fast, truthful verification for apps, games & 200-screen scale | `1172.021` E9, `1172.024` V13, `1194` D2, `1177` §5, `1183.008.009`, `1207` D7–D9 | `1209.007` closes silent Android skips, maps warm ≤5 s `--changed` onto `1194` D2 receipts, separates app verify from Exact's 30 s/3,600 s lanes, owns 200-screen scale fixture | `verify-lane` / Shop, Notes, Games / Waves 3–4 |
| 1.0 stability contract, support policy, upgrades & exact2 migration | `1172.009` E5/E9, `1172.014` E1/E2/E4/E7, `1177` M4, `1193`, `1207` D2/D6/Q3 | `1209.008` freezes P15 stability inventory at RC1, defines per-cohort OTA toolchains, OS/SDK support policy, RC1→RC2 train, and exact2 migration (Windows OTA conditional) | Post-Beta (M3–M4; `1207` Q3 fix audit starts Wave 4) |
| Authoring ergonomics, pitfall closure & IDE tooling | `1035.005.003`, `1172.013` (step 13/16, Q5/Q6), `1191`, `1207` D6 | `1209.009` tracks `1191` cuts + demand-driven derives, defers verbatim to `1172.013` step 13, scopes Beta editor basics *(waiver)* and post-D6 compiler LSP | `compiler-lane` / Shop, Notes / Waves 3–4 |
| Brownfield adoption, large views, bounded motion & staged desktop | `1115.002`, `1172.002` E1/E3/E6, `1172.012`, `1172.017` E1/E2/E6/E8–E11, `1185.003` D1/E1, `1197` | `1209.010` owns 1.0 `<exact-app>`/`ExactView` brownfield proof, 2D windowing + `1172.012`/`1185.003` motion resolution, host-owned OS drag-and-drop, and staged macOS / conditional Windows desktop | Post-Beta (M3–M4; P12 Android two-session seam in Wave 3) |

### D2. Closed Beta boundary and explicit `rules/DEFERRED.md` accounting

- **Derived directly from `LLP 1207` D1, D3, D4, D5, D6, D7, D9 (no waiver needed):**
  - Clean-machine CLI, prebuilt host + game archives, managed Rust pack for game/Rust logic, executable starter guides, signed OTA, and `LLP 1172.014` E4 + `LLP 1193` D1.5 persisted-state-safe rollback (`1209.002`, `1209.004`).
  - Beta Notes durability, account-epoch fencing, `1192` D4 suspension shutdown, and per-collection outbox queues (`1209.000`).
  - Beta Notes' TypeScript SDK profile on `ibex3` + Web over unified `TypedSlab` (`1209.001`, `LLP 1207` D3, `LLP 1208`).
  - The locked 13 consumer-derived Beta packages covering Beta Notes and Beta Shop (`@exact/webview` checkout alone; games stay on `game/audio` and `game/input` per `LLP 1183.000`; amends `LLP 1207` D5 and `rules/DEFERRED.md` so Beta requires these 13 packages and additional packages require a recorded trade or waiver) (`1209.003`).
  - Thin Android hybrid slice gating Wave 3 `scene.json` freeze, full Beta Android zero-tell + outside-process AX + Beta IME/RTL defect checks, and Shop grid lanes (`LLP 1172.002`) (`1209.005`, `1209.006`).
  - `LLP 1191` pitfall cuts and `LLP 1172.013` step 13's authoring-surface comparison (`1209.009`).
  - Fail-closed Web/iOS/Android verification for both apps and both games with zero silent skips (`1209.007`), plus `LLP 1207` Q3's Wave 4 exact2 fix audit (`1209.008`).
- **Accepted Beta waivers (`rules/DEFERRED.md`, 2026-12-04):**
  1. **Minimal Beta fault capture & sidecar symbolication (`1209.004`, Beta slice):** Optional `P9` fault-capture link unit + build-time release symbol archive + `exact symbolicate` so Beta adopters can diagnose TestFlight, Play, and Web crashes.
  2. **Beta editor basics (`1209.009`, Beta slice):** Table-generated syntax grammar (`P11`/`P15`), `exact fmt`, and save-time `exact check --json` diagnostics so external Beta developers do not author blind.
- **Strictly post-Beta (1.0 GA or post-1.0, matching `rules/DEFERRED.md`):** Out-of-tree native view & decentralized package distribution (`1209.003`), `@exact/payments`/`@exact/purchases`/`@exact/passkeys`/`@exact/in-app-browser`, WebSocket, general streaming and CRDT SDK expansion (declared web SSE is in beta under LLP 1016.000) (`1209.001`), 100k-history scale path (`1209.000`), opt-in RUM telemetry (`1209.004`), expanded 1.0 semantic controls (`1209.005`), full `LLP 1060` localization catalogs and rich-text editing (`1209.006`), 200-screen scale fixture (`1209.007`), 1.0 stability freeze/upgrade/exact2 migration (`1209.008`), full compiler LSP (`1209.009`), brownfield embedding, two-axis data tables, and staged macOS/conditional-Windows desktop (`1209.010`).

### D3. Phase-local prioritization

**Phase A — Public Beta (aligned to `LLP 1207` Waves 2–4):**

| Beta Rank | Sub-RFC (Beta slice) | Dependency & purpose |
|---:|---|---|
| **B1** | `1209.000` (Beta Notes holding/durability) + `1209.001` (`ibex3` + Web v1/actor SDK floor) | Unblocks the M2 physical-device verdict (`LLP 1207` D1, D3, D4). |
| **B2** | `1209.007` (Android outside-process AX & verify instruments) + `1209.005` (Wave 3 Android thin slice & scene deltas) + `1209.006` (Beta IME/RTL & scene direction) + `1209.009` (`1191` cuts & `1172.013` step 13 bake-off) | `LLP 1207` Wave 3: instruments land *with* Android/RTL so `scene.json` freezes cleanly and D6 settles the authoring surface. |
| **B3** | `1209.002` (clean-machine CLI, onboarding, CI/store, game packs) + `1209.003` (13 locked Beta packages + Notes/Shop lifecycle) | `LLP 1207` Wave 4: external machine installs, builds, and ships Beta apps and games. |
| **B4** | `1209.004` (Beta rollback alignment + waived minimal fault capture/symbolication) + `1209.007` (warm ≤5 s `--changed` & 3-host game verify) + `1209.009` (waived editor basics) | Makes Beta operable, recoverable, and fast to iterate on. |

**Phase B — 1.0 GA (aligned to amended `LLP 1177` M3–M4):**

| GA Rank | Sub-RFC (1.0 slice) | Dependency & purpose |
|---:|---|---|
| **G1** | `1209.008` (P15 stability inventory, per-cohort OTA, RC1→RC2 train, exact2 migration on Web/iOS/Android/macOS) + `1209.000` (Holding 2 / Tier-3 100k scale & E4 evolution) | Locks the multi-year contract (after `1207` D2 and D6 settle) and opens M4 migration. |
| **G2** | `1209.003` (decentralized out-of-tree package distribution & native views) + `1209.010` (brownfield `<exact-app>`/`ExactView` proof on iOS/Android/Web) + `1209.004` (opt-in RUM & game field telemetry) | Primary adoption gates for established product teams. |
| **G3** | `1209.006` (`LLP 1060` localization catalogs + rich-text editing over platform/TSF editors) + `1209.005` (expanded per-host semantic controls incl. tables) + `1209.009` (compiler-backed `exact lsp`) | Completes global product craft and human authoring ergonomics. |
| **G4** | `1209.010` (two-axis grids/tables, bounded motion, staged macOS required + conditional Windows w/ `1197` D6 OTA) + `1209.007` (200-screen scale fixture & desktop verify) | Completes flagship desktop workflows and large-app scale without blocking GA on Windows trials. |

### D4. Non-negotiable architectural boundaries

1. **Zero unused cost (`P9`):** Every optional capability links by reachability; `apps/hello` ceilings never regress.
2. **One data ownership boundary (`LLP 1203` D1, `LLP 1208` D1):** `store/collection` keeps one order per collection and zero sync-protocol vocabulary; whole-device histories scale via `LLP 1203.001` §8 Holding 2 while partial replication and conflict resolution live in Tier-3 external drivers above `LLP 1203`'s port.
3. **Platform ownership of live editing and controls (`LLP 1115` D6/D10, `LLP 1172.015` E8–E9/E11/E15, `LLP 1177` D6, `LLP 1197` D2):** One live text buffer per host (platform editors where qualified, `LLP 1197` D2's window-thread store + TSF on Windows); expanded controls are `schema.json` / `LLP 1177` D6 measured rows, never a painted widget kit. The existing CSS `appearance: none` opt-in (`LLP 1206` Value 4) is unchanged; no new painted-mode control toggle is added.
4. **No authorable gesture algebra (`LLP 1172.012 §4`, `LLP 1185.003` D1):** Input never waits on the engine; snapshot interpolation applies only to explicit geometry/shared-element transitions, never pretending to do reflow-free CSS width transitions.
5. **Separated observability, Studio, and verification lanes (`LLP 1172.020`, `LLP 1194` D2, `LLP 1207` D8–D9):** Production crash/RUM sinks ship independently of Exact Studio; warm incremental `exact verify --changed` uses `LLP 1194` D2's fail-closed receipt schema; contributor gates stay ≤ 30 s p95 and sharded hourly/release lanes stay ≤ 3,600 s.

### D5. Workloads, game acceptance, and external-team gate

1. **Beta App 1 — Shop benchmark (`LLP 1160`, `apps/shop`):** Virtualized list and multi-lane grid (`LLP 1172.002`), filters, `@exact/webview` checkout, signed OTA + E4 rollback.
2. **Beta App 2 — Authenticated offline Notes (`LLP 1207` D1, `apps/notes`):** TypeScript logic with third-party HTTP/auth/validation SDKs, sign-in/refresh/sign-out fencing, cold deep link, durable collection + outbox, RTL/IME check, locked Beta packages.
3. **Beta & GA Games — Two in-tree games (`LLP 1207` D9, `game/`):** Ship through `1209.002`'s CLI + prebuilt game libraries (`LLP 1183.008.007`), `1172.014` E10 assets, `1183.008.012` save migrations, `1183.008.009` in-engine lateness checks in the **game verification lane** (`1209.007`), and opt-in 1.0 RUM field reporting (`1209.004`), keeping separate app and game gate/hourly budgets.
4. **1.0 Substantive & Migration Workloads (owned by the M3/M4 product lanes):**
   - **Migrated exact2 apps (`Fieldnotes`, `Caltrain`/`Shelf`, `Excord`):** Serve as the concrete M4 migration (`1209.008`), 100k-history messaging + rich-composer (`1209.000`, `1209.006`), and macOS desktop (`1209.010`) workloads.
   - **200-screen scale fixture (`verify-lane`, M3):** Composed from the exact2 corpus, gated on the release lane (`1209.007`).
   - **Brownfield single-screen proof (`modules-lane`, M3):** Embedded into and cleanly removed from existing iOS, Android, and Web host apps (`1209.010`).
   - **External-team GA gate (`delivery-lane`, RC1→RC2):** At least two external teams complete store release, two signed OTA cycles, and one additive RC1→RC2 toolchain/binary upgrade from published executable guides alone.

---

## 3. Map of the eleven sub-RFCs

| Sub-RFC | Title | Phase | Priority |
|---|---|---|---|
| `1209.000` | Durable application data, scale boundaries, and schema and store evolution | Beta → 1.0 | B1 / G1 |
| `1209.001` | JavaScript SDK compatibility profile and runtime confinement | Beta → 1.0 | B1 / G2 |
| `1209.002` | Clean-machine distribution, onboarding, CI and store pipelines, and game packaging | Beta | B3 |
| `1209.003` | The Beta package cut, lifecycle beyond the foreground, and external package distribution | Beta → 1.0 | B3 / G2 |
| `1209.004` | Production fault capture, symbolication, OTA health rollback, and telemetry | Beta *(waiver)* → 1.0 | B4 / G2 |
| `1209.005` | Mobile fidelity, outside-process accessibility, and per-host control coverage | Beta → 1.0 | B2 / G3 |
| `1209.006` | Localization, RTL, and rich-text document editing over platform editors | Beta → 1.0 | B2 / G3 |
| `1209.007` | Fast, truthful verification for apps, games, and 200-screen scale | Beta → 1.0 | B2, B4 / G4 |
| `1209.008` | The 1.0 stability contract, support policy, upgrades, and exact2 migration | 1.0 GA | G1 |
| `1209.009` | Authoring ergonomics, pitfall closure, and compiler-backed IDE tooling | Beta → 1.0 | B2, B4 / G3 |
| `1209.010` | Brownfield adoption, large-view virtualization, bounded motion, and staged desktop qualification | 1.0 GA | G2 / G4 |

---

## 4. Settled direction decisions (2026-12-04)

1. **Beta waivers (`rules/DEFERRED.md`):** Accepted for both (a) minimal Beta fault capture + sidecar symbolication (`1209.004`) and (b) Beta table-generated editor basics (`1209.009`), recorded in `rules/DEFERRED.md`.
2. **`rules/RULES.md` §Scope amendment:** Recorded in `rules/RULES.md`, distinguishing high-level program RFCs (`Type: RFC`) from implementation specifications (`Type: Spec`) and code commits, which continue to require a named implementer, shipping consumer, and calendar date.
3. **Desktop 1.0 platform set (`LLP 1177` M3 amendment):** Accepted — 1.0 GA requires Web, iOS, Android, and macOS, with Windows conditional on `LLP 1197` W1/W2 trials and Linux, watchOS, and tvOS post-1.0.
