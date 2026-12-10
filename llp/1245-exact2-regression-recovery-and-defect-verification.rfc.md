# LLP 1245: Systematic exact2-to-exact3 Regression Recovery, Parity Verification, and Defect Lock-In

**Type:** RFC
**Status:** Active (Option B selected by owner, 2026-12-09)
**Systems:** `defects/`, `apple/`, `android/`, `web/`, `host/web/`, `host/web-js/`, `layout/`, `text/`, `engine/`, `scene/`, `contract/`, `plan/`, `route/`, `kernel/`, `loop/`
**Related:** LLP 0000, LLP 1115, LLP 1123, LLP 1172 (P1, P9, P11, P12, P13, P15, P16), LLP 1172.004, LLP 1172.015, LLP 1172.024, LLP 1172.025.000, LLP 1177, LLP 1177.010, LLP 1185, LLP 1186, LLP 1190, LLP 1194, LLP 1206, LLP 1207 (D1, D2, D5, D7, D8, Q3), LLP 1209.005, LLP 1209.007, LLP 1212.003, LLP 1230, LLP 1236.001, LLP 1237.000

## Properties

| Id | Statement | Check | Status |
|---|---|---|---|
| `1245/mechanism-standing-before-fixes` | Before regression remediation opens on a rewritten host seam, every consumed mechanism has an in-tree standing (`present`, `partial`, `absent-build-via-rfc`, or `absent-deferred`) tied to its consuming app (`rules/RULES.md`, `rules/DEFERRED.md`), and fix lanes accept only `present` mechanisms or explicitly approved sub-behaviors of `partial` mechanisms (D1). | — | unmeasured |
| `1245/verified-in-tree-obligations` | Every severe (`S >= 4`) regression obligation admitted into `exact3` is tracked in-tree (in `defects/defects.toml` for D7 class rows or an approved severe-obligation table/test manifest) and closed only by an executed behavioral witness with a W1 negative control — never by source-string grep alone — while unrun hardware obligations remain explicitly unresolved and nonzero on full qualification scope (`LLP 1194`, `P16`) (D4, D5). | — | unmeasured |
| `1245/watermark-and-ratchets` | Post-`4f3c6800c` `exact2` commits touching shipping copied crates are audited incrementally from a tracked watermark commit until cutover, every landed fix preserves `rules/DEFERRED.md`, `apps/hello` size/web ratchets (`P9`), `apple/ratchets.toml` (with explicit ceiling trades or non-shipping relocation where needed), 1,500-line file caps, and `pieces.toml` ceilings, and zero permanent mining scripts enter the tree (D2, D6). | — | unmeasured |

## Summary

Before `exact3` replaces `exact2`, `exact3` must not re-introduce hard-won behavioral fixes that `exact2` accumulated across months of device, browser, layout, and platform testing — safe areas, navigation bar and scroll insets, iPhone Duo / foldable posture, CSS property grammar and layout nuances, keyboard/IME/RTL, focus, modal/sheet lifecycles, and outside-process accessibility.

Scanning all ~21,500 historical `exact2` commits top-down as the primary spine is the wrong starting order for five repository-verified reasons:

1. **The shape of the program depends first on one owner scope decision (`rules/DEFERRED.md`):** Does "replacing `exact2`" mean **Option A — Beta apps & games** (`apps/shop`, `apps/notes`, `apps/vector-swarm`, `apps/plant-life`, per `rules/DEFERRED.md`) or **Option B — broader existing-user `exact2` parity** (including `apps/duo-lab`, `apps/caltrain`, `LLP 1123` local safe areas, and iPhone Duo posture)? Many motivating examples (e.g., `LLP 1123` local safe areas, `exact_session_set_fold_geometry` Swift wiring, `UISplitViewController` Tier-2 chrome) are **unbuilt mechanisms** in `exact3`, not regressions of existing code. Feeding absent mechanisms into a bug-fix swarm violates `rules/DEFERRED.md`, `rules/RULES.md` §Scope, and `apple/ratchets.toml` (currently **12,898 / 13,000** `swift_lines`, though `apple/swift/Tier2StressLab.swift` alone accounts for **1,122 lines** of non-shipping stress-lab UI).
2. **`exact3`'s shipping dependency graph must be derived mechanically from `cargo tree` / link maps, not hand-guessed:**
   - `LLP 1207 §5 Q3` already audited `2,411` `exact2` commits (`9d95ed765..4f3c6800c`, 2026-11-14 → 2026-11-26: 44 already present, 63 superseded/out of scope, 26 ported across Slices A–F). That audit is valid as a **Zone B (copied crate)** watermark — leaving **1,756** commits in `4f3c6800c..origin/main` (`283c86d23`, 2026-12-04) — but **not** as proof that rewritten Zone A hosts didn't regress.
   - Furthermore, **Q3's web fixes (Slices A & E) landed in `host/web/` and `host/web-js/` (`0` files in `web/`),** and under `LLP 1230 D5B`, `host/web-js/` production files (`modules.js`, `fetches.js`, `render.mjs`) and `host/web/` helpers (`serve.mjs`, `address-space.js`) are **retained** (only `host/web`'s Rust `reference-host` and `exact-runner` edges are retired). Meanwhile, `web/src/projection.rs` and `web/src/head.rs` still walk `exact_kernel::Kernel` under `exact-core-engine`'s `ssr` feature, and `exact-kernel-style` is a normal dependency of `contract/lower`, `engine/style`, `engine/core-link`, and `engine/core-products` (while native `#![no_std]` Apple core products link zero `exact-kernel` / `taffy` per `LLP 1237.000`).
3. **Cross-repo differential execution (`exact2` vs. `exact3`) is valuable where overlap exists, but does NOT cover Beta apps directly:** `exact2` has 61 apps and `exact3` has 33, with only **five** overlapping names (`caltrain`, `duo-lab`, `harness`, `hello`, `llp`); **`apps/shop` and `apps/notes` do not exist in `exact2`**. Moreover, `exact3`'s Contract syntax and compiler refusals have intentionally diverged since `9d95ed765` (`key=` → `keydown=`, `ActivityFact[]` → `ActivityFact[64]`, stricter a11y/vNext checks, `plan/tables/format.json` changes). Therefore, differential execution requires explicit Contract translation/admission filtering and a purely outside-process observer (since `apple/tests/swift/Comparison.swift` inspects `exact3`'s `SessionView` in-process and cannot observe `exact2`).
4. **Do not serialize cheap, high-yield work behind `LLP 1207 D7` closure:** `defects/defects.toml` currently has 84 rows (14 classes × 6 platforms), of which 8 are qualified, ~15+ are structurally N/A cross-platform matrix cells (such as `skipped-android-probes-web-chrome` or `multi-browser-divergence-iphone`), and several active units already fail on existing tests (`web-routes-emitted`, `apple-tool-accessibility-ignored`, `web-commit-windows-browser`). Closing D7 is an already-owned parallel workstream — hostless Zone B watermark audits, CSS/WPT checks, and `issues/closed/` triage can start immediately in parallel rather than blocking on physical devices.
5. **Preserve every historical behavioral obligation and enforce executed W1 witnesses:** Clustering fixes under a root-cause parent must keep every distinct trigger/assertion as an independently dischargeable child requirement (never "latest invariant wins"), CSS/layout replay must adjudicate against Chrome + recorded `LLP 1186` departures (never reverting `layout/` back to Taffy), and `S >= 4` closures (`already-covered` or fixed) must carry executed behavioral tests with W1 negative controls — disqualifying source-string greps (`apple/tests/source_contract.rs`).

This RFC lays out a **parallel, consumer-anchored, empirical-first recovery program** (**D1–D6**), explicitly contrasted under **Option A (Beta-app scope)** vs. **Option B (broader `exact2` user parity)** so the owner can choose scope before any work runs.

---

## 1. Verified Baseline in `exact3` and `exact2`

### 1.1 Mechanically Derived Shipping Dependency Map

Zone classification is derived from `cargo tree` / link maps of the shipping Beta products (`exact-apple-session`, `exact-android`, `exact-static-web` + retained `host/web*` runtime files, `contract/cli`), **never hand-classified**:

| Zone | Shipping `exact3` Crates / Paths (Verified at `8d79dcd68`) | Lineage & Drift Window | Regression Exposure |
|---|---|---|---|
| **Zone A — Fresh Rewrites on Shipping Path** | `apple/swift/` (12,898 / 13,000 lines vs. `exact2` ~219k non-test Swift lines), `apple/src/`, `android/hybrid/`, `android/shell/`, `layout/` + `text/`, `engine/core*`, `scene/`, **`web/src/` (`exact-static-web`)** | Written fresh in `exact3`. Zero automatic inheritance from `exact2` fixes; `LLP 1207 §5 Q3` patch-portability audit does **not** prove behavioral parity here. | **Highest risk.** Any external OS/browser/CSS quirk fixed anywhere in `exact2`'s lineage can recur for mechanisms `exact3` implements. |
| **Zone B — Copied Crates Still Shipped / Retained** | `contract/*`, `forma/`, `plan/`, `route/`, `kernel/style/` (`exact-kernel-style`), non-layout `kernel/` modules still linked by `web/` SSR and workspace crates until deleted, `num/`, `color/`, `motion/`, `textflow/`, `svg-filter/`, `markdown/`, `data/`, `grants/`, `filesystem/`, plus **retained production files in `host/web/` (`serve.mjs`, `address-space.js`, `static-publication.mjs`) and `host/web-js/` (`modules.js`, `fetches.js`, `render.mjs`, `admission.js`, `auth.js`)** per `LLP 1230 D5B` | Copied at `9d95ed765` (2026-11-14). Audited through `4f3c6800c` (2026-11-26, 2,411 commits) in `LLP 1207 §5 Q3` Slices A–F. **Unaudited delta to `origin/main` (`283c86d23`, 2026-12-04): 1,756 commits** (~274 touching core Zone B Rust crates + additional `host/web*` commits). Note: Q3 Slices A & E landed web fixes in `host/web*`, **0 files in `web/`** — any security/fetch/input invariant shared with `web/src/` must be checked explicitly. | **High precision, fast to close.** Re-audit `4f3c6800c..origin/main` + ongoing increments; empirically check Q3's non-ported Zone B verdicts and verify Slice A/E parity with `web/src/`. |
| **Zone R — Confirmed Retiring / Unlinked** | `runner/` (`LLP 1230`), `vendor/taffy` + `kernel/` layout (already zero-linked from native Apple `exact_core_product` per `LLP 1237.000`), `host/web` Rust `reference-host` | Confirmed via `cargo tree` / `dep_gate.rs` to be absent from shipping products. | **Not patch targets.** Their surviving test invariants feed Zone A replacements (`layout/`, `engine/core*`, `web/src/`), adjudicated against specs (never blindly mimicking Taffy/Runner). |
| **Zone C — Out of Beta Scope (`rules/DEFERRED.md`)** | macOS, Windows, Linux, watchOS, tvOS, D3D12, `js/vm`, `sync/`, non-Beta packages | Deferred past Beta unless traded/waived. | Tagged `absent-deferred`; never enters Beta fix lanes. |

### 1.2 Exact Local Repository Topology (Pinned Refs)

To prevent silent truncation against stale local branches, all out-of-tree audit scripts pin explicit refs across both local sibling repositories:
- **Pre-public repository:** sibling `exact2` checkout (`e4b411ab1a..2026-10-31`, 14,774 commits before the public fork; excludes the 207 post-Nov-1 overlap commits).
- **Public repository:** sibling `exact` checkout — pin **`origin/main` (`283c86d23`, 2026-12-04)**, NOT local `main` (which sits behind at `13dd4c430`, 2026-11-26). Fetch before each incremental watermark sweep.
  - `9d95ed765..4f3c6800c`: **2,411** commits (already passed through `LLP 1207 §5 Q3`, though per-commit dispositions were not saved in-tree — only summary counts and the 6 slice commit bodies).
  - `4f3c6800c..283c86d23`: **1,756** unaudited commits (`~200 commits/day` while `exact2` remains active).
  - `issues/closed/`: **1,608** structured P0–P3 issue records spanning `2026-09-01` → `2026-11-25` (strict superset of the pre-public repo's 430 closed issues), plus 7 open `issues/`.
  - `scripts/fixtures/`: **114** `.contract` files at `origin/main` (103 on local `main`).
  - `apps/`: **61** apps in `exact2` vs. **33** in `exact3`; overlapping names are **`caltrain`, `duo-lab`, `harness`, `hello`, `llp`** (`apps/shop`, `apps/notes`, `apps/vector-swarm`, `apps/plant-life` exist only in `exact3`).
  - `exact2`'s open backlog file (2,256 items mixing unfixed bugs, speculative "read, not run" notes, and deferred desktop/feature items) — **excluded from default regression recovery** (consulted only selectively for P0/P1 issues affecting shipping Beta apps).

### 1.3 Existing In-Tree Backlogs & Ratchet Constraints

- **`defects/defects.toml` (`LLP 1207 D7`):** 84 rows (14 classes × 6 platforms), enforced as a rigid Cartesian product by `loop/tests/defects_census/census.rs` (one row per `(class, platform)`). Currently **8** qualified in `defects/witnesses.jsonl` and **76** `awaited` — including **~15+ platform-mismatched N/A cells** (e.g., `skipped-android-probes` on Chrome/Safari/Firefox/iOS, `multi-browser-divergence` on iPhone/Android, `web-control-writer-and-publication-parity` on iOS/Android) and several rows whose existing units already exit nonzero (`web-routes-emitted`, `apple-tool-accessibility-ignored`, `web-commit-windows-browser`, `web-focus-controls-browser`, `web-routes-check-browser`).
- **`apple/awaited.toml`:** ~25 known iOS host gaps; **`defects/ignored-orphans.toml`:** 402 unscheduled Rust tests; **`engine/core-plan/tests/awaited.tsv`:** 121 admission/semantic rows (including 9 `layout.difference.*` decisions).
- **`apple/ratchets.toml`:** `applier_lines = 8000` (headroom exists) and `swift_lines = 13000` (currently **12,898** — only **102 lines** left). Crucially, `apple/tests/source_contract.rs` counts *every* `.swift` file in `apple/swift/` regardless of `Links.swift`, and **`apple/swift/Tier2StressLab.swift` alone is 1,122 lines** of non-shipping benchmark/stress-lab UI. Relocating `Tier2StressLab.swift` out of `apple/swift/` recovers 1,122 lines immediately without touching shipping code or raising the ratchet; `Links.swift` extraction alone does *not* reduce `swift_lines`.

---

## 2. Two Program Shapes Conditioned on Owner Scope (Option A vs. Option B)

Because `rules/DEFERRED.md` defers everything the Beta apps and games do not need, the size and spine of this campaign change dramatically based on the owner's cutover scope decision:

| Dimension | **Option A — Beta-App Scope** (matches `rules/DEFERRED.md`) | **Option B — Broader `exact2` User Parity** (requires recorded waiver) |
|---|---|---|
| **Consuming Apps** | `apps/shop`, `apps/notes`, `apps/vector-swarm`, `apps/plant-life` (+ `apps/hello`) | Option A **plus** `apps/caltrain`, `apps/duo-lab`, and selected `exact2` capabilities (`LLP 1123` local safe areas, iPhone Duo posture, rich bar/sheet/split features) |
| **Mechanism Standing** | Computed directly from the four Beta apps × Beta platforms (`Web`, `iOS`, `Android`) with **zero** upfront commit mining. Unconsumed `exact2` features (`LLP 1123`, Duo vertical bar, `UISplitViewController`) route immediately to `absent-deferred`. | Adds a **hostless compile-admission check** on `apps/caltrain`, `apps/duo-lab`, and selected `scripts/fixtures/*.contract` (after dialect normalization) to identify every `absent`/`partial` mechanism, then spawns **focused architectural RFCs** (each naming implementer, consuming app, date, and ratchet budget) with mined `exact2` invariants as acceptance lists. |
| **Primary Executable Oracle** | `exact3`'s own Beta apps + focused probe scenarios verified against **platform oracles** (Chrome/Safari/Firefox, UIKit/AX, Android/TalkBack, `layout/parity` + `layout/wpt` + `exact2` CSS tests) and `LLP 1207 D7`. No cross-repo Beta app diff exists because `exact2` has no `shop`/`notes`. | Option A oracles **plus** targeted outside-process differential runs (`exact2` vs. `exact3`) on overlapping/translated apps (`caltrain`, `duo-lab`, admitted `scripts/fixtures/`), adjudicating every diff against platform/LLP specs. |
| **History Mining Scope** | Narrow and high-yield: (1) Zone B watermark delta `4f3c6800c..HEAD` + Q3 Slice A/E → `web/src/` parity, (2) `issues/closed/` filtered strictly to mechanisms consumed by `shop`/`notes`/games, (3) selective Zone A commits only on high-quirk consumed seams (fields/IME, scroll/lists, modals, focus/history, Android hybrid). | Broader Zone A mining across `issues/closed/`, `exact2` tip test manifests (`ExactKitTests`, Android, Web), and selective pre-public/public Zone A commits for all Option B mechanisms, calibrated via a 40–60 held-out severe-defect recall benchmark. |
| **Dominant Cost** | Fixing already-known D7 / `awaited.toml` failures + targeted consumed-seam regressions. | Architectural RFCs & implementation of absent host mechanisms (`LLP 1123`, Duo posture, etc.), followed by regression verification. |

---

## 3. Design Decisions (D1–D6)

```mermaid
flowchart TD
    S0["Gate 0: Owner Scope (Option A vs. B) & Per-Mechanism Parity Sheet<br/>(Keyed to consuming apps; no upfront commit mining)"]
    T1["Stream 1 (Immediate, Hostless): Zone B Watermark Delta<br/>(4f3c6800c..HEAD + Q3 web/Zone B parity + exact2 CSS/style tests → layout/ + Chrome)"]
    T2["Stream 2 (Parallel, Owned by D7): Existing Harnesses & Probe Apps<br/>(Fix failing D7 rows, mark N/A matrix cells, add batched multi-scenario probes)"]
    T3["Stream 3 (Scoped to Present/Partial Mechanisms): Targeted Mining & Oracles<br/>(issues/closed + selective Zone A commits + optional translated exact2 diff;<br/>Root-Cause Parents + Child Requirements + held-out recall pilot)"]
    T4["Stream 4: Lane-Sharded Remediation & In-Tree Obligation Lock<br/>(Present mechanisms only, W1 negative controls, ratchets & watermark)"]

    S0 --> T1
    S0 --> T2
    S0 --> T3
    T1 --> T4
    T2 --> T4
    T3 --> T4
```

Unlike a waterfall that blocks everything behind closing all 76 `defects/defects.toml` rows, **Streams 1, 2, and 3 execute in parallel once Gate 0 settles scope.**

### D1. Gate 0 — Consumer-Keyed, Per-Mechanism Parity Sheet (No Upfront Mining, Clear `partial` Routing)

Classify **individual mechanisms** (not coarse 9-family buckets, since e.g. sheet detents are `present` in `Dialogs.swift:332` while popovers are `absent`, and `SplitHost.swift` exists while fold wiring is `absent`), keyed first to the consuming apps selected by the owner (Option A vs. B):

| Standing | Definition | Routing Rule |
|---|---|---|
| **`present` (consumed)** | Mechanism exists in `exact3` and is reached by an in-scope app. | Eligible for regression verification and Stream 4 fix lanes. |
| **`partial` (consumed)** | Mechanism exists in `exact3` for a subset of `exact2`'s contract (e.g., `Viewport.swift` window safe areas + scroll-inset policy exist, while `LLP 1123` per-container local safe areas do not). | Split explicitly: bugs inside the **implemented sub-behavior** enter Stream 4 fix lanes; missing sub-behaviors are treated as `absent` (routed to an architectural RFC or `absent-deferred` — never patched ad hoc by a fix swarm). |
| **`absent-build-via-rfc`** | Mechanism is unbuilt in `exact3` and required by the owner's cutover scope. | Routed to **one focused architectural RFC** naming implementer, consuming app, date, and ratchet budget (`rules/RULES.md` §Scope), with mined `exact2` requirements attached as its acceptance list. |
| **`absent-deferred`** | Mechanism is unbuilt, OR is built/unbuilt for an **unconsumed** feature or deferred platform (`rules/DEFERRED.md`). | Parked out of Beta scope (optionally keeping a compact in-tree reference in the parity sheet for post-Beta reopening). Never enters Beta fix lanes. |

*Breaking the ordering cycle:* Gate 0 is computed directly from `exact3`'s consuming apps, `engine/core-plan/tests/awaited.tsv`, and code inspection of the shipping crates — it does **not** wait on commit mining or differential runs. Under Option B, an optional hostless compile-admission pass over `exact2`'s overlapping/normalized Contract fixtures (`caltrain`, `duo-lab`, `scripts/fixtures/*.contract`, filtering out intentional Contract vNext syntax/a11y divergences) refines the `partial`/`absent` list before mining starts.

### D2. Stream 1 (Immediate, Hostless) — Zone B Watermark Catch-Up, Q3 Verification, and CSS/Layout Oracle Replay

This stream requires zero simulator or hardware drivers and starts immediately after Gate 0:

1. **Derive exact shipping Zone B crates via `cargo tree` / link maps:** Include `contract/*`, `forma/`, `plan/`, `route/`, `kernel/style/`, any still-linked `kernel/` modules (e.g., `web/src/{projection,head}.rs` SSR projector until deleted), `num/`, `color/`, `motion/`, `textflow/`, `svg-filter/`, `markdown/`, `data/`, `grants/`, `filesystem/`, and **retained production files in `host/web/` and `host/web-js/`** (`LLP 1230 D5B`).
2. **Advance the Zone B audit watermark (`4f3c6800c` → `origin/main` `283c86d23` → cutover):**
   - Record the Zone B watermark commit hash in-tree as a one-line update to **`llp/1207-refocusing-exact3-around-shipped-apps.rfc.md` §5 Q3** (where `4f3c6800c` is already recorded — zero new apparatus).
   - Audit all Zone B commits in `4f3c6800c..origin/main` (including `kernel/src/style/` and retained `host/web*`), and repeat incrementally as `exact2` advances until cutover.
3. **Close two specific `LLP 1207 Q3` gaps:**
   - **Q3 Web Slices A & E → `web/src/` parity:** Audit the security, SSRF/DNS-pinning, address-space, `openURL` redaction, relative-fetch, and input-filtering fixes that Q3 landed only in `host/web/` and `host/web-js/` (`0` files in `web/`) to verify whether each invariant is also enforced (or applicable) in `web/src/` (`exact-static-web`).
   - **Q3 Zone B recall spot-check:** Because `LLP 1207` recorded only summary totals (44 already present, 63 superseded/out of scope) without per-commit dispositions, run a targeted empirical check over the high-severity Zone B commits in `9d95ed765..4f3c6800c` (especially tests added in `exact2` in that window) against `exact3`.
4. **CSS Grammar & Layout Oracle Replay (with Explicit Departure Adjudication):**
   - Run `exact2`'s tip `kernel/src/style/*_tests.rs` against `exact-kernel-style` (Zone B) and feed `exact2`'s tip `kernel/src/layout/*_tests.rs` and CSS fixtures into `layout/parity` + `layout/wpt` (`LLP 1186.000`, `LLP 1236.001`).
   - **Mandatory adjudication rule:** Chrome + W3C CSS specs + recorded `LLP 1186` departures (`1/64 px` `LayoutUnit`, flex-share rounding, CSS-over-browser rulings, `engine/core-plan/tests/awaited.tsv` `layout.difference.*`) are the oracle — **never** Taffy. Any disagreement with an `exact2` layout test is adjudicated against Chrome and `LLP 1186`'s departure ledger before being classified `still-fails`, so Lane 1 never regresses `layout/` back toward Taffy.

### D3. Stream 2 (Parallel, Extending Existing Harnesses) — D7 Alignment & Batched Multi-Scenario Probe Apps

Do **not** build six redundant test harnesses from scratch (`AGENTS.md`: add no apparatus unless asked), and do **not** block Streams 1 or 3 on closing every `defects/defects.toml` row:

1. **Rationalize `defects/defects.toml` N/A cells and failing active units:**
   - First triage existing failing rows (`web-routes-emitted`, `apple-tool-accessibility-ignored`, `web-commit-windows-browser`, `web-focus-controls-browser`, `web-routes-check-browser`) and `apple/awaited.toml` (~25 known iOS host gaps) — these are already-discovered regressions requiring zero mining.
   - Distinguish applicable platform cells from structurally N/A Cartesian cells in `defects/defects.toml` (e.g., `skipped-android-probes` on Chrome/Safari/Firefox/iOS, `multi-browser-divergence` on native iPhone/Android, `web-control-writer-and-publication-parity` on native iOS/Android) via a small `defects_census` schema allowance (`not_applicable = "<reason>"`), so the remaining `awaited` count reflects honest host work.
2. **Extend existing harnesses with batched multi-scenario probe apps (zero redundant apparatus):**
   - Extend `apple/tool/tests/` (which already holds ~27 simulator suites), `web/tests/` (Chrome/Safari/Firefox), and `android/tool/` (`hybrid_verify`) to run **multi-scenario Contract probe apps** (20–50 scenarios per probe bundle in a single booted simulator/emulator/browser process, respecting `loop/tables/units.toml` `simulator_limit = 4` and `browser_limit = 4`).
   - For any cross-repo comparison (`exact2` vs. `exact3` under Option B), observe **purely outside the process** (accessibility tree via `XCTest`/AX/TalkBack/browser ARIA, rendered frames, focus, URL/history, screenshots) — never via `apple/tests/swift/Comparison.swift`, which inspects `exact3`'s `SessionView` in-process.
   - Keep hostless Rust tests for everything visible in `engine/core*`, `layout/`, `scene/`, and `route/`; use simulator/emulator/browser probes only for host-realized invariants.

### D4. Stream 3 — Targeted History Mining, Non-Destructive Invariant Trees, and Mechanical Scoring

Scoped strictly to **consumed `present` and `partial` mechanisms** (Option A or B), run an out-of-tree script + SQLite/JSONL mining ledger (zero tracked scripts in `exact3`):

1. **Corpus Order for Zone A Rewritten Hosts (Ordered by Seam, Not by the Zone B Watermark):**
   - **Source 1 — `issues/closed/` (1,608 records, `2026-09-01` → `2026-11-25`):** Spans both pre-public and public eras with `Severity`, `Systems`, and root causes. Filter first to consumed Beta mechanisms.
   - **Source 2 — Tip Host Test Catalog (`ExactKitTests`, Android, Web) & `exact2` Recent Host Commits (`4f3c6800c..origin/main`):** Extracts behavioral scenarios (not internal `@testable import ExactKit` / `NodeView` code) for consumed mechanisms.
   - **Source 3 — Selective Pre-`4f3c6800c` Zone A Git Commits (including pre-public `2026-08-27..2026-10-31`):** Mined selectively *per high-quirk consumed seam* (e.g., iOS fields/IME/scroll-insets/modals, Android IME/Predictive Back/HWUI clips, `web/src/` Safari/Firefox/focus/history) where Sources 1–2 leave gaps, OR invoked on-demand via `git log -L` / blame whenever a live failure or differential run flags a divergence.
   - **Optional Differential Accelerator (Option B or translated fixtures):** Run overlapping apps (`caltrain`, `duo-lab`) and a mechanically normalized subset of `exact2`'s 114 `scripts/fixtures/*.contract` through both `exact2` and `exact3` outside-process drivers (capturing `exact2` baseline snapshots once if simulator/SDK pins diverge), adjudicating diffs against platform/LLP specs.
   - **Deterministic pre-filter:** Drop merges, pure deferred-platform commits (macOS/Windows/Linux/watchOS/tvOS, keeping shared Apple files), lockfiles/formatting/clippy/docs/bench/experiments, and open-backlog file housekeeping churn.

2. **Non-Destructive Invariant Hierarchy (Never "Latest Invariant Wins"):**
   - Group related commits/issues under a **Root-Cause Parent (`RC-NNNN`)** for cohesive batch fixing, while preserving every distinct `(platform, trigger, precondition, expected_observation)` as an **independently dischargeable Child Requirement (`REQ-NNNN.M`)**.
   - Deleted/renamed `exact2` symbols never retire a Child Requirement; a requirement is withdrawn only by an explicit scope/contract decision. A Root-Cause Parent closes only when every retained Child Requirement has its own verified disposition.

3. **Mechanical Risk Scoring (No LLM-Guessed Likelihood):**
   - **Severity (`S`, 1–5):**
     - `5`: Crash, deadlock, data loss/corruption, stale-capability state corruption, security/origin bypass, unusable primary flow.
     - `4`: Unreachable/occluded control (safe area, bar, keyboard, hinge), broken scroll/IME/RTL/focus/Back/sheet, major overlap/clipping, broken outside-process a11y.
     - `3`: Noticeable CSS/layout/styling/animation fidelity bug on a Beta platform.
     - `2`: Narrow edge case / recoverable visual glitch.
     - `1`: Cosmetic / dev-only polish.
   - **Recurrence Likelihood (`L`, 1–5) — strictly mechanical:**
     - `5`: Failed in an executed oracle/differential run, OR post-watermark (`> 4f3c6800c`) Zone B commit, OR matches an open `defects.toml` / `apple/awaited.toml` row.
     - `4`: Consumed `present`/`partial` Zone A mechanism + external OS/browser/CSS quirk + `>= 3` historical fix commits in `exact2` (repeat-offender hotspot) + zero executed behavioral witness in `exact3`.
     - `3`: Consumed `present`/`partial` Zone A mechanism + 1–2 historical fix commits + zero executed behavioral witness in `exact3`.
     - `2`: Zone B pre-watermark with local `exact3` divergence, OR Zone A where an architectural invariant (`P2`, `P12`, `P14`, 1/64 px) plausibly eliminates the class (still requires verification if `S >= 4`).
     - `1`: Cited compile-time/type-system impossibility proof, OR covered by an executed behavioral test with a W1 negative control.

### D5. Verification Dispositions & Durable In-Tree Connection to Qualification

Every examined Child Requirement receives one of seven dispositions:

| Disposition | Required Evidence (Fail-Closed) | Durable In-Tree Record |
|---|---|---|
| **`still-fails`** | Minimized reproducer on a `present` (or implemented `partial`) mechanism **executed and observed failing** on `exact3` `HEAD` in the required observation scope (`P16`). | Admitted to the in-tree severe-obligation manifest (for `S >= 4`) and fixed in Stream 4; converts to a permanent regression test + W1 witness. |
| **`already-covered`** | Executed `exact3` behavioral test passing on `HEAD` **AND** (for `S >= 4`) a verified W1 negative control proving the test fails when the invariant breaks. **Source-string grep tests (`apple/tests/source_contract.rs` `src.contains(...)`) are disqualified.** | Cited test command in the in-tree obligation manifest (for `S >= 4`). |
| **`missing-test-but-passes`** | New behavioral reproducer written and executed on `exact3` `HEAD` **passes** (with W1 negative control). | Kept permanently in the batched regression suite (`S >= 3`). |
| **`architecturally-eliminated`** | Concrete type-system or compile-time impossibility proof (e.g., closed sync enum `P2`, `Capability` `P14`), spot-checked by review. | Recorded disposition + code citation for `S >= 4`. |
| **`absent-build-via-rfc`** | Mechanism (or missing sub-behavior of `partial`) is unbuilt and required for cutover (D1). | Attached to the named architectural RFC's acceptance checklist. |
| **`absent-deferred`** | Unconsumed or deferred under `rules/DEFERRED.md` (D1). | Recorded on the parity sheet; excluded from Beta fix lanes. |
| **`blocked-on-hardware`** | Requires a physical device or simulator runtime not attached to the runner (`LLP 1194`). | Recorded explicitly in the in-tree severe-obligation manifest; **blocks** full qualification scope (nonzero exit) until run on hardware. |

**Connecting discovered severe children to qualification:** Because `defects/defects.toml` enforces **one row per `(class, platform)`** (`census.rs:408`) and its runner selects active rows only (`loop/src/defects.rs:200`), newly discovered `S >= 4` child requirements cannot simply be appended as duplicate rows in `defects/defects.toml`. Instead, if the owner approves during §6 sign-off (respecting `AGENTS.md`'s no-apparatus rule), admitted `S >= 4` obligations from this campaign live in one minimal sanitized in-tree manifest (e.g., `defects/exact2-obligations.toml` — recording id, mechanism, platform, disposition, test/W1 command, or `blocked-on-hardware`, wired into qualification) while raw commit/LLM mining logs remain strictly disposable and out-of-tree. If the owner prefers zero new files, admitted severe obligations land directly as named batched regression tests plus `apple/awaited.toml` / `defects/defects.toml` witness expansions.

### D6. Recall-Calibrated Pilot & Bounded Lane-Sharded Remediation

#### Calibration Pilot (On `present` Consumed Mechanisms Before Full Zone A Mining)
Before scaling Stream 3 across broad pre-public/public Zone A history, run a bounded pilot on two `present` targets:
1. **Pilot Slice A (`present` Zone A — iOS Fields / Keyboard / Modals / Scroll Insets):** Mechanisms `exact3`'s `apple/swift/` (`Field.swift`, `FieldCompletion.swift`, `Dialogs.swift`, `ModalPresent.swift`, `Viewport.swift`, `Navigation.swift`) already implements today, executed via batched iOS simulator probes.
2. **Pilot Slice B (`present` Zone B + CSS/Layout — `4f3c6800c..origin/main` Zone B delta + Q3 Slice A/E → `web/src/` check + `exact2` `kernel/src/{style,layout}` tests against `kernel/style` and `layout/` + Chrome/WPT with `LLP 1186` departure adjudication).**

**Honest Recall & Throughput Calibration:**
- **Held-out severe-defect benchmark:** Independently hand-select **40–60 known historical `S >= 4` defects** spanning both repos (pre-public and public) and all Beta host families. Measure end-to-end funnel survival (target **>= 90%**; inspect every miss before scaling).
- **Stratified audit of excluded & low-`L` items:** Verify a stratified sample of (a) pre-filtered commits and (b) `S >= 4` / low-`L` cards, reporting explicit binomial confidence intervals rather than unsupported `< 2%` point claims.
- **Bottleneck measurement:** Report **wall time and cost per verified host requirement** on the batched simulator/browser drivers and incremental yield of raw commit mining over `issues/closed/` + tip tests.
- **Stop-rule boundary:** A rolling low-yield cutoff (`< 10%` `still-fails` over 30 cards with zero `S >= 4`) stops **optional tail exploration** only — it **never** discharges unresolved `S >= 4` obligations or `blocked-on-hardware` items.

#### Stream 4 — Lane-Sharded Remediation (File-Disjoint Ownership)
Dispatch verified `still-fails` Root-Cause Parents (only on `present` mechanisms or implemented `partial` sub-behaviors) across **six file-ownership-disjoint lanes**:

1. **Lane 1 — CSS Grammar, Style & Layout:** `kernel/style/`, `layout/`, `text/`, `engine/core-layout/`, `color/`.
2. **Lane 2 — Compiler, Plan & Routing:** `contract/`, `forma/`, `plan/`, `route/`.
3. **Lane 3 — Shipping & Retained Web Stack:** `web/` (`exact-static-web`), retained `host/web/` (`serve.mjs`, `address-space.js`, `static-publication.mjs`), retained `host/web-js/` production modules (`LLP 1230 D5B`), and `web/` SSR `exact_kernel` projection hooks.
4. **Lane 4 — Apple iOS Host:** `apple/swift/`, `apple/src/`, `scene/` — **serialized or partitioned strictly by coupled state machine** (`Viewport+Navigation+Scroll` vs. `Field+IME+Keyboard` vs. `Applier+Paint+List` vs. `A11y+Dialogs`), gated on settling the `apple/ratchets.toml` headroom plan first (102 lines left; relocating 1,122-line `Tier2StressLab.swift` out of `apple/swift/` immediately opens headroom).
5. **Lane 5 — Android Hybrid Host:** `android/hybrid/`, `android/shell/`, `android/tool/`.
6. **Lane 6 — Core Engine, Session, Async & Store:** `engine/core*`, `session/`, `store/`, `loader/`, and any still-linked non-layout `kernel/` modules.

**Per-Batch Definition of Done:**
- Every Child Requirement reproducer in the Root-Cause Parent fails before the fix and passes after.
- Every `S >= 4` fix adds a W1 negative control (in tests or `apple/tests/seed_patches.json`, never runtime `seeded(...)` in production Swift) and closes matching `defects/defects.toml` / `apple/awaited.toml` rows.
- `scripts/gate` passes, `P9` size/web ratchets (`apps/hello`) hold, `pieces.toml` ceilings and 1,500-line file caps hold, and all prose/tests pass the queue privacy check (`rules/RULES.md` §Privacy).
- Cross-host schema/API changes (`scene/tables/scene.json`, `engine/api`) escalate out of fix lanes to a focused design change before coding.
- Changes land sequentially per lane through `scripts/queue submit`.

---

## 4. Alternatives Considered

1. **Blind full-history LLM commit scan first (~21,500 commits → score → verify → unpartitioned swarm):**
   - *Rejected as primary spine:* Re-scans 2,411 Zone B commits already audited by `LLP 1207 §5 Q3`, mixes absent capabilities (`LLP 1123`, Duo) into bug queues, collides on hot hub files and `apple/ratchets.toml`, and burns effort reconstructing behavior better obtained from `issues/closed/`, tip tests, and platform oracles. Kept as **Stream 3 (targeted, consumer-scoped gap-filling)**.
2. **Cross-repo `exact2`-vs.-`exact3` differential testing as the sole primary spine:**
   - *Rejected as sole Beta spine:* `apps/shop` and `apps/notes` do not exist in `exact2`, Contract syntax has intentionally diverged since `9d95ed765`, and host architectures differ (`NodeView` vs. `SessionView` applier). Valuable as an **Option B / translated-fixture accelerator** using purely outside-process observers, not as a substitute for platform oracles on Beta apps and targeted mining of `issues/closed/`.
3. **Mechanical porting of `exact2`'s 752 `ExactKitTests`:**
   - *Infeasible directly:* Tests bind to `@testable import ExactKit`, `NodeView`, and `ExactSession`. Instead, translate their Contract fixtures and user-visible assertions into batched outside-process simulator probes.
4. **Blocking everything behind closing all 76 `defects/defects.toml` rows first:**
   - *Rejected:* Includes ~15+ N/A cross-platform matrix cells and 14 physical-iPhone rows; serializing Streams 1 and 3 behind it delays hostless Zone B, CSS/WPT, and `issues/closed/` wins unnecessarily.

---

## 5. Risks and Guardrails

| Risk | Failure Mode | Guardrail |
|---|---|---|
| **Scope ambiguity (Option A vs. Option B)** | Unclear whether Duo / `LLP 1123` / `caltrain` block cutover, causing either Beta bloat or surprise user regressions. | Owner chooses Option A vs. Option B explicitly in Gate 0; absent required features become dedicated RFCs, not swarm patches. |
| **Apple Swift ratchet ceiling (12,898 / 13,000)** | Only 102 `swift_lines` remain; legitimate iOS fixes bounce at `scripts/gate`. | Relocate non-shipping `apple/swift/Tier2StressLab.swift` (1,122 lines) out of `apple/swift/` (or approve an explicit ceiling adjustment) before opening Lane 4; note `Links.swift` alone does not reduce `swift_lines`. |
| **Weak proxy tests (`source_contract.rs` greps)** | Agents satisfy "tested" by checking `src.contains(...)` instead of UIKit/Android/browser behavior. | D5 disqualifies source-string checks for `S >= 4`; every behavioral witness needs an executed W1 negative control. |
| **Regressing `layout/` back to Taffy** | Replaying `exact2` `kernel/src/layout` tests blindly treats intentional `LLP 1186` Chrome-parity improvements as bugs. | D2 mandates adjudicating every layout diff against Chrome + W3C CSS + `LLP 1186` departure ledger before marking `still-fails`. |
| **Retiring vs. retained web confusion** | Skipping `host/web-js/` or assuming Q3 Slices A/E covered `web/src/` leaves real web security/fetch regressions behind. | Derive shipping crates mechanically via `cargo tree` + `LLP 1230 D5B`, explicitly audit Q3 Slice A/E parity in `web/src/`, and give Lane 3 ownership of both `web/` and retained `host/web*` runtime modules. |
| **Moving `exact2` target (~200 commits/day)** | One-off audit goes stale before cutover. | Pin `origin/main` (`283c86d23`), update the watermark in `llp/1207` §5 Q3, and re-run incremental sweeps until `exact2` freezes. |
| **Historical privacy leakage** | Pre-public `exact2` commits and `issues/closed/` contain author names, private paths, or framework comparisons (`rules/RULES.md` §Privacy). | Keep all mining ledgers out-of-tree; scrub every test, comment, obligation entry, and commit message entering `exact3` and verify via the queue privacy check. |

---

## 6. Owner Decisions Required Before Execution

Before writing any code, scripts, or fix waves, the following five decisions need owner alignment:

1. **Cutover Scope — Option A (Beta Apps) vs. Option B (Broader `exact2` Parity):**
   - **Option A (`rules/DEFERRED.md` default):** Scope recovery to mechanisms consumed by `apps/shop`, `apps/notes`, `apps/vector-swarm`, and `apps/plant-life` across Web/iOS/Android; park absent `exact2` capabilities (`LLP 1123` local safe areas, iPhone Duo fold wiring, `UISplitViewController`, `caltrain`/`duo-lab` extras) as `absent-deferred`.
   - **Option B (Waived Parity Expansion):** Select specific absent `exact2` capabilities (e.g., `LLP 1123` local safe areas, iPhone Duo posture / `apps/duo-lab`, `apps/caltrain`) to promote into dedicated architectural RFCs (with implementers, consuming apps, and ratchet budgets) alongside regression recovery.
2. **Immediate Parallel Start on Uncontested Work:** Approve starting **Stream 1** immediately (`4f3c6800c..origin/main` Zone B watermark audit, Q3 Slice A/E → `web/src/` parity check, and `exact2` CSS/style/layout oracle replay) in parallel with Gate 0's per-mechanism parity sheet — since `LLP 1207 §5 Q3` already authorizes Zone B carry-forward.
3. **`apple/ratchets.toml` Headroom Plan:** Approve relocating non-shipping `apple/swift/Tier2StressLab.swift` (1,122 lines) out of `apple/swift/` (recovering ~1,122 lines under the existing 13,000 cap with zero shipping impact) vs. raising `swift_lines` before Lane 4 opens.
4. **In-Tree Obligation Record (`AGENTS.md` No-Apparatus Check):** Confirm whether admitted `S >= 4` obligations from this campaign should be tracked in (a) a small sanitized in-tree manifest (`defects/exact2-obligations.toml`, plus allowing `not_applicable` rows in `defects/defects.toml` for platform-mismatched Cartesian cells), or (b) strictly inside existing files (`defects/defects.toml`, `apple/awaited.toml`, and batched test suites) with zero new manifest files.
5. **Hardware & Simulator Fleet Assignment (`LLP 1194 §5 Q1`):** Confirm which runners own physical iPhone, Android device, Safari/Firefox, and (if Option B includes Duo) foldable/Duo simulator qualification so `blocked-on-hardware` obligations can actually close.
