# LLP 1243: Scaling Contract compilation and static web builds for large multi-file apps

**Type:** Research
**Status:** Completed (RFCs `1243.000`–`1243.003` implemented and verified), 2026-12-09
**Systems:** `contract/syntax/`, `contract/types/`, `contract/analyze/`, `contract/lower/`, `contract/cli/`, `plan/`, `engine/core-plan/`, `engine/core-link/`, `engine/core-engine/`, `web/`, `semantics/`
**Related:** LLP 0000, LLP 1172 (P1, P9, P11, P12, P13, P15, P17, P18, P19), LLP 1172.010, LLP 1172.011, LLP 1172.013 (E1, E6, E9, E13, §2.4 C4, §4 step 16), LLP 1177, LLP 1177.010 (W1–W10), LLP 1191 (D1, D2), LLP 1206, LLP 1207 (D8), LLP 1223, LLP 1230, LLP 1234, LLP 1235

## Summary

Empirical benchmarks, prepare-vs-publish decompositions, and CPU sampling of `origin/main` (`42554ffa3c`) identify **six distinct, verified scaling bottlenecks** across Contract compilation, static web publication, and native Core product linking as apps grow in lines of code, component reuse, routes, and concrete prerendered documents (`pages=`).

Crucially, separating **local algorithmic defects** from **structural architecture gaps** changes the diagnosis sharply compared to naive extrapolation:

1. **85%–96% of slow `--static-web build` wall time today is synchronous quality-11 Brotli measurement (`web/src/output.rs:253`) compounded by whole-app inline `<script>` duplication (`1.03 MB` × 5 routes on `apps/shop`!) and style-branch derive explosion (`web/src/expr.rs:592, 958`):**
   - On `apps/shop` (`6` `.contract` files, `1,864` LoC; `contract build`: `42.3 ms`, `72.5 KB` plan), release `--static-web build` takes **`1,353–2,019 ms`** and emits **`5.21 MB`** across 5 HTML pages (`1,039 KB` raw / `40.4 KB` Brotli per page; `1,027 KB` inline `<script>`). **Only `202 ms` (14.9%) is `prepare`** (Contract compile + route SSR + JS emission); **`1,151 ms` (85.1%) is `output::publish_recorded`** running `brotlic::Quality::best()` (quality 11, window 22, ~1 MB/s) synchronously on every distinct HTML file to populate the build JSON receipt! In `--dev` mode (`exact dev` edit loop at `cli/src/ops/dev/server.rs:122`), `apps/shop` takes **`3,193 ms`** (`377 ms` prepare + **`2,816 ms`** Brotli-11 on `7.24 MB` of dev HTML!).
   - Inside `apps/shop`'s `1,027 KB` inline script, **`725 KB` (70.6%)** comes from **nine `80.5 KB` functions (`j236..j245`)** generated for style bindings on option buttons in `apps/shop/product.contract:102-113` (`let active = valueOf(selected, o.name) == v`). Because `web/src/expr.rs:592` (`expr::finite`) sets `scope.alternatives = true`, `web/src/expr.rs:958` disables `derive_cache` and recursively inlines the entire `detail`/`selected` derive DAG into every style expression (explaining why `apps/shop`'s `index.html` jumped from `569 KB` in `web/tests/omitted-release/apps%2Fshop.json` to `1,039 KB` after `LLP 1223` introduced `let active`!).
   - On realistic shop-density routed apps (`for` loops + 6 shared UI atoms per screen), `32` routes (`1,367` LoC, `contract build` = `109.5 ms`) take **`31.06 s`** (`1,492 ms` prepare + **`29.57 s`** Brotli-11!) and emit **`23.34 MB`** (`~729 KB` per page) — scaling quadratically ($O(R^2)$ total output and $O(R^2)$ publish time, ~1.0–1.2 µs/byte).
   - On interactive `pages=` prerendering (`LLP 1235`), `256` concrete documents of a single route take **`15.32 s`** (`1,065 ms` prepare + **`14.25 s`** Brotli-11 on `15.51 MB`). On pure static zero-JS `pages=`, `1,024` documents take **`3.41 s`** (`1,730 ms` prepare, jumping `13.7×` from 256 -> 1,024 docs due to $O(D^2)$ filename scans at `web/src/static_pages.rs:184` and uncached per-URL boots, plus `1,677 ms` Brotli-11).
2. **Inside `web/` `prepare`, per-route work compounds across five uncached paths (`engine/core-engine/src/style_snapshot/`, `web/src/`):**
   - `style_snapshot/builder.rs:65-82` (`Builder::collect_children`) scans all `plan.nodes`, `plan.regions`, and `plan.component_uses` per emitted node ($O(N_{\text{route}} \cdot N_{\text{plan}})$ per route, ~$O(N_{\text{plan}}^2)$ total); `EvalState::eval_in` (`style_snapshot/mod.rs:103-118`) re-lowers bytecode on every binding; `DevScope::derive` (`mod.rs:233-251`) ignores pre-lowered `state.derives` and clones `extra_derives`; `cached_derives` (`mod.rs:1051`) is never populated; and `project_static_snapshot_at` (`mod.rs:1096`) clones `Plan` per boot.
   - `web/src/lib.rs:1007-1014` (`native_route::prove`) calls `plan.boot(url)` a **second time per route** (`web/src/native_route.rs:341`).
   - `web/src/projection.rs:456` runs `resource::script` (lowering the entire app's view JS) from scratch **$R$ times** per build, even when every document receives the identical activation script or before `data_split` runs Oxc over all $R$ monolithic copies to diff shared declarations back out!
   - `web/src/lib.rs:537-549` re-lexes, re-parses, and re-scopes the in-memory Contract texts a second time via `contract::source_graph_base`.
   - `apps/shop` falls back to monolithic inline `<script>` across **all three** split admissions: `literal::admitted` (`literal_regions.rs:50-75`, rejects `tab`, mutations/resources, non-scalar/owned slots), `regions::eligible` (requires `RenderPolicy::Request`), and `data_eligible` (`regions/eligibility.rs:97-108`), which rejects `apps/shop` on **two** independent checks (`!route.tab` at line 104 AND `!commands::browser(plan)` at line 105 via `showModal("cart-alert")`), while `data_arms::route_test` (`data_arms.rs:80-89`) only matches `stack(nav)` and not tabbed `tab.stack` `each` loops.
3. **`contract build` is already near-linear at realistic app density, EXCEPT for a severe $O(U^2 \log U)$ local bug in `contract/lower/src/sharing.rs` and exponential $O(2^D)$ `slot` duplication:**
   - On unique multi-file screens (`0` repeated uses), `5,930` LoC across `161` files compiles in **`220 ms`** (~37 ms/kLoC). On shop-density multi-screen apps (`for` loops + 6 shared uses/screen), `128` screens / `5,111` LoC compiles in **`300.7 ms`** (`787 KB` plan).
   - When static component call density is high (e.g., `2,560` static uses of a composed `ItemCard` in `4,675` LoC), `contract build` blows up to **`9,945 ms`** (`3.90×` per doubling) and `contract check` to **`9,285 ms`** (`edits.rs:669` runs full lowering even though it discards the plan!). CPU sampling on the `1,280`-use fixture shows **~96% of CPU time** sits in `contract/lower/src/sharing.rs:306-354` (`Lowerer::shared_expression`), which buckets thunks only by `Span`, then clones and sorts an $O(U)$-length `Vec<usize>` on every expression read (and `Sharing::new` deduplicates in $O(U^2)$).
   - Binary-branching `slot` wrappers (as in `apps/caltrain`'s `Sky`/`Pane`/`ArtworkScheme`) still cause true **$O(2^D)$** AST/plan blowup (`depth=12`, `132` LoC -> `1.23 MB` plan).
4. **Compiled-once components (`LLP 1191` S4a) currently reach 0 shipping apps, have NO shipping native Core executor, and have real semantic preconditions:**
   - Across `apps/shop` (`7` components with $\ge 2$ uses; `15` total child components), `apps/caltrain` (`6`), `apps/notes` (`3`), and `apps/duo-lab` (`39` uses), **`0` components compile once**.
   - **Hard native precondition:** Every shipping native Core product path (`exact-core-link::emit*`, `CoreEngine::new`, `CoreEngine::product`, `#![no_std]` Apple/Android products) **rejects** any plan with non-empty `component_defs`/`component_uses` (`engine/core-plan/tables/admission.in` omits them; `apple/src/core_product.rs:64` passes `None` to `Plan::decode_linked`). Only `CoreEngine::new_origin` / development calls `uses::expand` (`engine/core-engine/src/uses.rs:41`), which flattens depth-1 uses back into a flat plan at runtime boot. Meanwhile, `runner/src/instance/component.rs` is scheduled for **deletion** under `LLP 1230` (Draft). Widening `components.rs` without native `CoreEngine` + `exact-core-link` support would immediately break shipping Core builds!
   - **Real mobile/native cost of inlining:** `engine/core-link/src/lib.rs:482-496` generates one Rust `match wire` arm per unique bytecode slice in `plan.code`. Inlining components assigns distinct slot/derive indices to every instance, multiplying unique bytecode slices $O(U)$ -> bloating generated `links.rs`, `rustc` compile time, and mobile `.text` bytes (`P9`).
   - **Real semantic constraints on stopping frontend expansion:** Today `contract/types` relies on use-site expansion for bare `action` props (`41` across `10` files in corpus/apps; `0` in `apps/shop`, `4` in `apps/notes`, `24` in `apps/caltrain`), untyped action params (`26`), and unannotated `state = none/[]` (`16`). Post-expansion passes like `a11y_merge.rs` (piercing `Price` inside `ProductCard`'s `button(a11y-merge=true)`) and `chrome.rs` (piercing route components) read across component boundaries. Any change to expansion or compiled-once execution must also stay aligned with `semantics/Contract/{Expand*.lean, CompSem.lean}` (`P11`).
5. **Fixed-cost regressions and secondary quadratic/redundant passes across `contract/`:**
   - `contract/cli/tests/compile_cost.rs` currently fails on `origin/main` for `apps/web-fixture/article.contract` (`65.6M` vs `52.7M`, +24.6%) and `apps/notes/app.contract` (`44.8M` vs `33.8M`, +32.6%) — apps with **zero** component reuse, proving fixed per-compile overhead regressed across the 99 commits since `d9e3a6a31d` (including unconditional wasted `Types`+`Expanded` clones in `contract/cli/src/lowered.rs:504-509`, `entry.rs:183-195`, 3× `File` clones in `sources.rs:1245-1361`, repeated Forma parsing/folding, and `expr.rs:802` ternary re-inference).
   - `contract/` still carries `21` `thread_local!` blocks (`11` in `contract/lower`, `6` in `contract/cli`, `2` in `contract/cli/tests`, `1` in `contract/types`, `1` in `contract/syntax`), and has no cross-invocation incremental cache outside `retained.rs`.

---

## 1. Baseline Measurements on `origin/main` (`42554ffa3c`)

All timings use `--release` binaries (`target/release/contract`, `target/release/exact --static-web build`) on Apple Silicon macOS. Web `prepare` time is isolated from `publish + Brotli-11` by timing against an existing `--out` directory, which runs the complete `prepare_for(...)` pipeline and exits at `web/src/output.rs:133` strictly before SHA-256 hashing, Brotli quality-11 compression (`output.rs:253`), and file writes.

### 1.1 In-Tree Shipping & Flagship Apps

| App | `.contract` Files / LoC | `contract build` (ms) | `.plan` (B) | Compiled `defs` / eligible ($\ge 2$ uses) | Web `prepare` (ms) | Web `publish+br11` (ms) | Web Total (ms) | Raw Out (B) | `index.html` Raw / Brotli (B) | Notes |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---|
| `apps/hello` | 1 / 6 | 14.2 | 442 | 0 / 0 | 8.6 | 5.4 | 14.0 | 572 | 286 / 118 | `P9` zero-JS baseline |
| `apps/notes` | 3 / 275 | 18.5 | 5,083 | 0 / 0 | 28.4 | 56.3 | 84.7 | 87,609 | 7,648 / 2,815 | `data_split` active (4 modules, `68.8 KB` JS) |
| `apps/notes` (`--dev`) | 3 / 275 | — | — | — | 24.6 | 199.6 | 224.2 | 239,676 | — | Dev edit-loop build |
| `apps/caltrain` | 3 / 785 | 42.0 | 61,888 | 0 / 2 | n/a | n/a | n/a | — | — | Rust bake; 4× slot duplication (`Sky`/`Pane`/`ArtworkScheme`) |
| `apps/duo-lab` | 3 / 652 | 39.3 | 94,698 | 0 / 3 | n/a | n/a | n/a | — | — | Rust bake; 39 authored uses |
| `apps/shop` | 6 / 1,864 | 42.3 | 72,548 | **0 / 7** (39 uses) | **202.1** (14.9%) | **1,150.6** (85.1%) | **1,352.7** | **5,207,334** | **1,039,074 / 40,402** | `1,027 KB` `<script>` × 5 pages (`725 KB` from 9 × `80.5 KB` `j236..j245` functions; 12 closures $\ge 4$ KiB) |
| `apps/shop` (`--dev`) | 6 / 1,864 | — | — | — | **376.8** (11.8%) | **2,816.4** (88.2%) | **3,193.3** | **7,237,727** | — | Dev edit-loop build (`exact dev`) |

**Instruction baseline (`cargo test --locked -p contract --test compile_cost`, debug workspace profile):**
- `apps/web-fixture/article.contract`: **65,632,785** instructions (ceiling `52,692,809`, **+24.6% FAIL**)
- `apps/notes/app.contract`: **44,786,018** instructions (ceiling `33,762,858`, **+32.6% FAIL**)
- `apps/caltrain/app.contract`: **690,645,419** instructions (ceiling `823,761,669`, PASS)
- `apps/duo-lab/app.contract`: **1,089,296,889** instructions (ceiling `1,117,463,847`, PASS)

*(Note on `apps/shop` vs `web/tests/omitted-release/apps%2Fshop.json`: the archive recorded `569 KB` per page on 2026-12-06 before commit `0180ad49a7` (`LLP 1223`) rewrote `apps/shop/product.contract:102` with `let active = valueOf(selected, o.name) == v`, which triggered `expr::finite`'s uncached derive expansion across 9 style bindings and inflated `index.html` from `569 KB` to `1,039 KB`. `web/tests/omitted.rs` currently fails early on `apps/notebook-auth` missing from `UNPUBLISHED` before reaching the byte comparison.)*

### 1.2 Scaling Curves Across Realistic & Stress Topologies

#### Curve A: Pure Multi-File LoC Scaling (Unique Screens, 0 Repeated Uses, Non-Routed)
Isolates raw multi-file lexing, parsing, scoping, typechecking, analysis, and lowering throughput with no component reuse:

| Files | Total LoC | `contract build` (ms) | `.plan` (B) | Ratio per 2× LoC |
|---:|---:|---:|---:|---:|
| 11 | 380 | 22.9 | 102,742 | — |
| 21 | 750 | 33.3 | 205,102 | 1.45× |
| 41 | 1,490 | 54.5 | 409,822 | 1.64× |
| 81 | 2,970 | 108.6 | 819,262 | 1.99× |
| 161 | 5,930 | 220.0 | 1,641,385 | 2.03× |

#### Curve B1: Realistic Shop-Density Multi-Screen App (`for` Loops + 6 Shared Component Uses/Screen, Routed)
Each screen file (`screen_0..N`) renders a `SectionHeader`, `ToneBadge`, `IconGlyph` (2×), `PriceRow`, and `for it in shown { ItemCard(...) }` (matching `apps/shop`'s realistic density where repetition happens inside `for`):

| Screens / Routes | Total LoC | `contract build` (ms) | `.plan` (B) | Web `prepare` (ms) | Web `publish+br11` (ms) | Web Total (ms) | Raw Out (B) |
|---:|---:|---:|---:|---:|---:|---:|---:|
| 8 | 431 | 33.8 | 52,355 | 248.0 | 1,633.9 (86.8%) | **1,881.9** | 1,728,657 |
| 16 | 743 | 56.7 | 101,382 | 438.9 | 6,408.4 (93.6%) | **6,847.3** | 6,185,023 |
| 32 | 1,367 | 109.5 | 199,424 | 1,492.0 | 29,568.0 (95.2%) | **31,060.0** | **23,339,608** |
| 64 | 2,615 | 157.9 | 395,188 | *(skipped)* | *(skipped)* | *(> 120 s est.)* | *(~90 MB est.)* |
| 128 | 5,111 | 300.7 | 787,492 | *(skipped)* | *(skipped)* | *(> 500 s est.)* | *(~350 MB est.)* |

**Key takeaway from Curve B1:** Even at completely realistic shop-like component density (no synthetic unrolled lists!), **`contract build` is fast (`300.7 ms` at 5,111 LoC / 128 screens), while `--static-web build` hits a catastrophic wall at 32 routes / 1,367 LoC (`31.06 seconds` and `23.34 MB` of HTML)!** And **`95.2%` of that 31 seconds (`29.57 s`) is Brotli-11 compressing `23.34 MB` of duplicated monolithic inline scripts** (while `prepare` itself also grows `3.40×` from 16 -> 32 routes: `439 ms -> 1,492 ms`).

#### Curve B2: High Static Component Reuse Density (Stress Test for `sharing.rs` & Inlining, Non-Routed)
Multi-file app instantiating $U$ static calls to stateful composed `ItemCard` (each composing `ToneBadge` × 3, `PriceRow` × 1, `IconGlyph` × 4):

| Screens × Cards | Static `ItemCard` Uses | Total LoC | `contract build` (ms) | `contract check` (ms) | `.plan` (B) | Ratio per 2× Uses |
|---:|---:|---:|---:|---:|---:|---:|
| 4 × 10 | 40 | 295 | 56.9 | — | 190,850 | — |
| 8 × 20 | 160 | 539 | 165.3 | — | 736,889 | 1.70× (2.91× for 4×) |
| 16 × 40 | 640 | 1,267 | 860.7 | — | 2,909,895 | 2.28× (5.21× for 4×) |
| 32 × 40 | 1,280 | 2,403 | 2,550.3 | — | 5,820,695 | **2.96×** |
| 64 × 40 | 2,560 | 4,675 | **9,945.2** | **9,284.5** | **11,670,071** | **3.90×** |

*(CPU sampling of `s=32, c=40` [1,280 uses] attributes ~96% of CPU time to `Lowerer::shared_expression` in `sharing.rs`. Fixing that local index is expected to drop `2,560` uses from `9.95 s` to `~400–600 ms` — leaving the `11.67 MB` `.plan` size and downstream JS/CoreLink size as the residual structural cost of inlining.)*

#### Curve C: Flat Routed Multi-File App (0 Component Reuse, Varying Route Count $R$)
Isolates web multi-route scaling completely from component reuse:

| Routes | LoC | `contract build` (ms) | `.plan` (B) | Web `prepare` (ms) | Web `publish+br11` (ms) | Web Total (ms) | Raw Out (B) | `index.html` Raw / Brotli (B) |
|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| 4 | 147 | 13.5 | 33,529 | 35.5 (7.3%) | 449.5 (92.7%) | **484.9** | 535,369 | 127,185 / 13,739 |
| 8 | 279 | 16.7 | 65,701 | 89.0 (5.4%) | 1,567.0 (94.6%) | **1,656.0** | 1,785,441 | 215,465 / 16,884 |
| 16 | 543 | 23.5 | 130,303 | 274.1 (3.7%) | 7,155.1 (96.3%) | **7,429.2** | 6,444,530 | 394,509 / 23,315 |
| 24 | 807 | 31.8 | 194,991 | — | — | **14,775.7** | 13,994,930 | ~575,000 / — |

Both `prepare` (`35.5 -> 89.0 -> 274.1 ms`, `3.08×` per 2×) and `publish+br11` (`449.5 -> 1,567 -> 7,155 ms`, `4.57×` per 2×) scale **quadratically $O(R^2)$** (not cubic), because each of $R$ documents emits an $O(R)$-byte whole-app inline script and then compresses all $O(R^2)$ bytes at Brotli quality 11 (~1.0–1.1 µs/byte).

#### Curve D: Exponential `slot` Nesting & Hierarchical Component Trees
- **Binary-branch `slot` wrappers** (pattern in `apps/caltrain` `Sky`/`Pane`/`ArtworkScheme`): `depth=2` (`32` LoC) = `15.2 ms` / `1,765 B`; `depth=6` = `16.9 ms` / `19,765 B`; `depth=10` = `40.8 ms` / `307,765 B`; `depth=12` (`132` LoC) = `130.1 ms` / **`1,229,365 B`** ($O(2^D)$).
- **3-way hierarchical composition** (`L0 -> 3×L1 -> ... -> L6`, `85` LoC, `729` leaves): `73.2 ms` / `503,807 B` ($O(3^D)$).

#### Curve E: Concrete Document Count Scaling (`pages=` Prerendering, `LLP 1235`)
Fixed 3-route app (`home`, `article "/articles/:slug" pages=...`, `notfound`) with fixed-size `HomePage` so only concrete document count $D$ scales:

| Workload | Docs ($D$) | Web `prepare` (ms) | Web `publish+br11` (ms) | Web Total (ms) | Raw Out (B) | Per-Article Raw / Brotli (B) |
|---|---:|---:|---:|---:|---:|---:|
| E1: Static zero-JS `pages=` | 64 | 117.6 (45.5%) | 140.8 (54.5%) | 258.4 | 50,757 | 773 / 284 |
| E1: Static zero-JS `pages=` | 256 | 126.3 (21.2%) | 468.3 (78.8%) | 594.6 | 200,565 | 773 / 284 |
| E1: Static zero-JS `pages=` | 1,024 | **1,729.6** (50.8%) | **1,677.3** (49.2%) | **3,407.0** | 800,469 | 773 / 284 |
| E2: Interactive `pages=` (`state` + `button`) | 32 | 101.7 (7.5%) | 1,251.1 (92.5%) | 1,352.8 | 1,374,940 | 41,584 / 11,469 |
| E2: Interactive `pages=` (`state` + `button`) | 128 | 413.7 (6.6%) | 5,814.8 (93.4%) | 6,228.5 | 6,382,712 | 49,404 / 11,919 |
| E2: Interactive `pages=` (`state` + `button`) | 256 | **1,064.6** (6.9%) | **14,254.6** (93.1%) | **15,319.2** | **15,512,184** | **60,284 / 12,544** |

**Key findings on Curve E:**
1. On interactive `pages=` (E2), `data` (`articles.json`) is inlined as a literal array inside the `40–60 KB` activation script embedded in **every single HTML page**, so `256` articles emit **`15.51 MB`** and take **`15.32 s`** (`93.1%` Brotli-11!). At `LLP 1235`'s `4,096`-page limit, this would emit **> 1 GB** and take **> 15 minutes**!
2. On static zero-JS `pages=` (E1), `prepare` jumps **`13.7×`** between `256` and `1,024` docs (`126 ms -> 1,730 ms`) due to $O(D^2)$ filename duplicate scanning (`web/src/static_pages.rs:184`), $O(D)$ linear `articles.find(...)` inside `DevStyleSnapshot` boot per document, and `native_route::prove` double-booting every document. (And if `HomePage` renders a list of all $D$ links and stays mounted as a parent route of `article`, every article page inherits all $D$ links -> $O(D^2)$ HTML bytes!)

---

## 2. Root-Cause Anatomy (Verified Against Source & Profiles)

### Root Cause 1: Web Publication Bottlenecks — Synchronous Brotli-11, Style-Branch Derive Explosion, Whole-App Inline Duplication, and Uncached Per-Document `prepare`

The `--static-web build` wall has **four distinct, compounding layers** (accounting for >95% of real-app build time on `apps/shop`, Curve B1, Curve C, and Curve E):

1. **Synchronous quality-11 Brotli measurement on every artifact (`web/src/output.rs:197, 253-276`):**
   - `publish_recorded` runs `brotlic::Quality::best()` (quality 11, window 22 — ~1 MB/s single-threaded) on **every distinct output file** solely to report `{"brotli": N}` in the build receipt JSON — even during `exact dev` (`--dev`, `cli/src/ops/dev/server.rs:122`) and on 1 MB HTML documents that share an identical 1 MB `<script>`!
   - This single call accounts for **85.1% of `apps/shop` release build time (`1,151 ms`), 88.2% of `apps/shop` dev edit-loop time (`2,816 ms`), 95.2% of 32-route Curve B1 (`29.57 s`), and 93.1% of 256-doc Curve E2 (`14.25 s`)**.
   - Splitting shared JS into content-addressed external modules reduces distinct compressed bytes dramatically (`compressed` map in `output.rs:176` already deduplicates by SHA-256), AND skipping/deferring quality-11 Brotli in `--dev` (or parallelizing / fast-pathing receipt measurement where ratchets aren't required) directly unlocks sub-second `exact dev` rebuilds.
2. **Exponential/unbounded derive inlining in `web/src/expr.rs:592, 958` (`apps/shop`'s `725 KB` explosion!):**
   - `web/src/expr.rs:592` (`expr::finite`, used for conditional CSS properties like `border-width=(active ? 2 : 1)`, `border-color=(active ? "#1C1B19" : "#E6E1D9")`, `font-weight=(active ? 600 : 500)`) sets `scope.alternatives = true`.
   - `web/src/expr.rs:957-965` checks `if plan.facts.derive_cache.get() && !scope.alternatives && !capture_thunk(...)` — so whenever `scope.alternatives` is true, **`Opcode::LoadDerive` bypasses `derive::call` (`dN(...)`) and recursively inlines the entire transitive derive AST into the emitted JS condition!**
   - In `apps/shop/product.contract:102-113`, `let active = valueOf(selected, o.name) == v` creates a shared derive reading `selected` -> `detail` -> `nav` -> `resources[3]`. Expanding `expr::finite` across the 9 conditional style rows (`border-top/right/bottom/left-width`, `border-top/right/bottom/left-color`, `font-weight`) emits **nine identical `80.5 KB` functions (`j236..j245` = `725 KB` of `apps/shop`'s `1,027 KB` `<script>`!)**, inflating `apps/shop` from `569 KB` to `1,039 KB` per HTML page and creating **12 functions $\ge 4,096$ B** (violating `LLP 1191` D1's closure ratchet!). Note that `expr::finite` only needs to symbolically unfold the **result alternatives** (the literal CSS values `"#1C1B19"` / `"#E6E1D9"`), **never** the boolean condition (`active`), which can safely remain a `dN(...)` derive call!
3. **Whole-app monolithic `<script>` emitted $R$ times + narrow/post-hoc module splitting (`web/src/lib.rs:919-1200`, `web/src/projection.rs:456`, `web/src/regions/`):**
   - Inside the per-document loop (`web/src/lib.rs:964`), `projection::project_plan` calls `resource::script` (`projection.rs:456`) from scratch for **every concrete document** — re-lowering the entire app's view JS $R$ (or $D$) times!
   - Three separate split admissions govern whether that inline script gets extracted (`web/src/lib.rs:919-943`):
     - `regions::literal::admitted` (`literal_regions.rs:50-75`): rejects `tab`, `pages=`, resources/mutations, owned slots (`s.owner.is_some()`), non-scalar slots, non-literal initializers.
     - `regions::eligible` (`regions/eligibility.rs:79-85`): requires at least one `RenderPolicy::Request` route and `supports_deferred_regions` (no resources/mutations/owned slots/non-scalar slots).
     - `regions::data_eligible` (`regions/eligibility.rs:97-108`): requires `(!plan.mutations.is_empty() || route_addressed(plan))`, **`!route.tab`**, **`!commands::browser(plan)`**, `!window_mode`, `!height_drag`, and `>= 2` authored routes (so `pages=` concrete docs of 1 route don't qualify!).
   - Consequently:
     - **`apps/shop`** fails `literal` and `eligible` (has resources/mutations/`tab`), AND fails `data_eligible` on **both** `!route.tab` (`eligibility.rs:104`) and `!commands::browser(plan)` (`eligibility.rs:105` via `showModal("cart-alert")`). Moreover, `data_arms::route_test` (`data_arms.rs:80-89`) only matches `stack(nav)` and not tabbed `tab.stack` `each` loops, so `data_arms` would extract 0 route views from `apps/shop` without tab-stack recognition!
     - **Curve B1 / Curve C** (local-state routed apps with `inject` + `state` + `button` + `for` / `ItemCard`) fail `literal` (owned child slots / list state / `for`), `eligible` (no `RenderPolicy::Request`), and `data_eligible` (no mutations or route-addressed resources) -> falling back to monolithic inline scripts duplicated $R$ times (`23.3 MB` at 32 routes!).
     - **Curve E2** (interactive `pages=`) fails `literal` (`!plan.str(r.pages).is_empty()`), `eligible`, and `data_eligible` (no mutations/resources; and `data_split` counts concrete pages of one route as 1 route) -> duplicating the entire script + `articles` JSON array into every single concrete page!
   - Even when `data_eligible` *does* succeed (`apps/notes`), `data_split.rs:164-215` emits $R$ complete copies first and then runs Oxc JS parsing & semantic analysis on all $R$ full-app modules (`data_library::share` + `data_arms::split`) to diff shared declarations back out post-hoc!
   - Note the real behavioral constraint on `commands::browser` (`showModal` in `apps/shop`): `LLP 1191` line 88 and `eligibility.rs:94-96` keep browser commands out of deferred click-replay because a held-and-replayed click loses browser transient user activation. Externalizing shared runtime/route code via `<script type="module" src="...">` (without click-replay, or keeping `<dialog>` opening synchronous/inline while sharing the 99% read-only runtime + view factories in a content-hashed external module) must preserve user-activation semantics and `LLP 1191` D2.3 strict CSP + SRI!
4. **Uncached per-document `prepare` bottlenecks (`engine/core-engine/src/style_snapshot/`, `web/src/`):**
   - `style_snapshot/builder.rs:65-82`: `Builder::collect_children` scans all `plan.nodes`, `plan.regions`, `plan.component_uses` per emitted node ($O(N_{\text{route}} \cdot N_{\text{plan}})$ per route).
   - `style_snapshot/mod.rs:103-118, 233-251, 1051, 1096`: `EvalState::eval_in` re-lowers bytecode on every binding; `DevScope::derive` ignores pre-lowered `state.derives` and clones `extra_derives`; `cached_derives` is allocated and never populated; `project_static_snapshot_at` clones `Plan` on every route boot.
   - `web/src/lib.rs:1007-1014` -> `web/src/native_route.rs:341`: `native_route::prove` calls `plan.boot(url)` a **second time per document** (and `NavigateProbe::derive` at `native_route.rs:279-288` re-lowers derives per probe).
   - `web/src/static_pages.rs:184`: `documents.iter().any(|(_, f)| *f == file)` is $O(D^2)$ (`8.39M` string comparisons at 4,096 pages).
   - `web/src/lib.rs:537-549`: calls `contract::source_graph_base(&entry)` with in-memory `compiled_text`, re-lexing, re-parsing, and re-scoping every `.contract` file a second time on every web build.
   - `web/src/plan.rs:266`: `let _ = self.copy_program();` clones the entire `Plan` and immediately discards it; `web/src/lib.rs:531` clones `compiled`; `web/src/lib.rs:737` re-encodes `Plan` to hash it; `web/src/lib.rs:1454-1458` copies all emitted HTML into one `Vec<u8>` in `witness::canonical_artifact_bytes`.
   - `web/src/resource.rs:163-200` (`navigation_shell`) and `web/src/routes.rs:769-778` (`lowered_inputs`) perform $O(N^2)$ / $O(N \cdot H)$ scans.

### Root Cause 2: `Lowerer::shared_expression` $O(U^2 \log U)$ Local Defect (`contract/lower/src/sharing.rs`)

CPU sampling of `contract build` on Curve B2 (`s=32, c=40`, 1,280 static uses) confirms ~96% of CPU time sits in `contract/lower/src/sharing.rs:306-354`:
- `Sharing::new` (`sharing.rs:33-45`) buckets thunks only by `thunk.expr.span()` and linearly scans existing bucket members with structural `Expr == Expr` ($O(U^2)$ upfront).
- `Lowerer::shared_expression` (`sharing.rs:314-334`) — called on every expression outside an action (`contract/lower/src/expr.rs:151`) — looks up `by_span.get(&e.span())`, **clones the entire $O(U)$-length `Vec<usize>`**, and **sorts all $U$ candidates** by calling `chain.iter().position(...)` ($O(U \log U \cdot \text{depth})$ per expression read -> $O(U^2 \log U)$ total).
- Indexing thunks by `(instance, span)` and probing only the short ancestor `chain` ($\le 32$ entries) eliminates the clone, the sort, and the $O(U^2)$ startup scan — reducing candidate visits per expression from $O(U)$ to $O(\text{depth} \times \text{same-instance-same-span})$ (typically $O(1)$–$O(\text{depth})$), while preserving exact ownership, `frame_cut`, and `same_reads` checks.

### Root Cause 3: Compiled-Once Components (`LLP 1191` S4a) Have 0% Shipping Adoption, No Native Core Executor, and Untracked Semantic Preconditions

Even after fixing `sharing.rs` and Web Brotli/derive-inlining, whole-program syntactic expansion remains the structural multiplier for:
- **`.plan` bytes** (`11.67 MB` on Curve B2; `1.23 MB` on depth-12 slots),
- **Web JS bundle size** (duplicating DOM/handler code per component call site instead of one shared JS factory `_cN`),
- **Native mobile `.text` size & `rustc` compile time** (`engine/core-link/src/lib.rs:482-496` emits one Rust `match wire` arm per unique bytecode slice; inlining gives each instance distinct slot/derive indices, multiplying unique arms $O(U)$!).

However, widening compiled-once components on `origin/main` faces **four real structural preconditions** that any RFC must address explicitly:

1. **Shipping Native Core Path Rejects `component_defs` (`engine/core-plan/`, `engine/core-link/`, `apple/src/core_product.rs`):**
   - `engine/core-plan/tables/admission.in:59-302` does not admit `table.component_defs` or `table.component_uses`, so `exact_core_plan::Links::admit` and `exact_core_link::emit*` (`engine/core-link/src/lib.rs:477-478`) **reject** any plan containing `component_defs`.
   - `apple/src/core_product.rs:64` calls `Plan::decode_linked(bytes, None)`, refusing component tables at decode (`plan/build.rs:1218`).
   - `CoreEngine::new`, `selected`, and `product` (`engine/core-engine/src/lib.rs:236-310`) never call `uses::expand`; only `CoreEngine::new_origin` (`origin_hooks.rs:33`) and `development/mod.rs:1008` call `uses::expand` (compiled out under `exact_core_no_std`), and `uses.rs` only flattens depth-1 uses.
   - `runner/src/instance/component.rs` is scheduled for **deletion** under `LLP 1230` (`llp/1230:86`, Draft) and cannot be relied on as a shipping executor (`DEFERRED.md:42-46`).
   - `plan/src/lib.rs:842` forbids nested `component_uses` inside a `component_def`, and `plan/src/collection.rs:565` decodes ordinary plans with `None` for components (`contract/lower/src/entry.rs:212` disables `components::prepare` whenever an app declares a `collection`, e.g. `apps/notes`).
2. **`web/` Has Zero `component_defs` Support:**
   - `contract/cli/src/map.rs:57` -> `lowered.rs:120` sets `inline = !port` (`inline = true` for Web) because `web/src/` has 0 references to `component_defs` or `component_uses` (while `style_snapshot/builder.rs:78-131` *already* traverses `component_uses` with `DevFrame::ComponentUse`!).
3. **Real Context-Sensitivity & Post-Expansion Passes (`apps/shop` & `LLP 1223`):**
   - `components.rs`'s restrictions are not arbitrary: `a11y_merge.rs` (`LLP 1223.001` D4) walks into `Price` inside `ProductCard`/`MiniCard`'s `button(a11y-merge=true)` (`apps/shop/parts.contract:98, 104, 111, 117`) to synthesize `aria-label` and mark inner `text` `aria-hidden="true"`. `chrome.rs` walks into route components to find primary `scroll`/`list`. `button_context`, `svg_depth`, and `row_depth` change tag lowering.
   - Note precision on `apps/shop`: `apps/shop` has **7 components used $\ge 2$ times** (`Icon`, `BackIcon`, `Skeleton`, `Spinner`, `Price`, `ProductCard`, `MiniCard`, plus `ErrorState` used 4× = 8 candidates; the other 7 are single-use route/screen components). `Skeleton` is disqualified solely by `outlet`'s `role="tabpanel"` (`components.rs:514, 532`); `Price` is disqualified by `use_contexts` (`button` in `BAD_TAGS` + `a11y-merge=true` + `role="tabpanel"` — NOT by `components.rs:331`, since `style_results` skips ternary conditions!); `Icon`/`BackIcon`/`Spinner` by `BODY_TAGS` (`svg`/`progress`); `ProductCard`/`MiniCard`/`ErrorState` by `action` props, `button`, `press=`, nested `Node::Use`, and `a11y-merge`.
4. **Use-Site Typing & Lean Verification (`P11`, `semantics/Contract/`):**
   - Contract's current type system allows open/use-site-inferred component interfaces: bare `action` props (`41` occurrences across `10` files in `apps/` + `contract/corpus/`: `0` in `apps/shop`, `4` in `apps/notes`, `24` in `apps/caltrain`, `8` in `apps/duo-lab`), untyped action params (`26`), and unannotated `state = none/[]` (`16`). Checking a component strictly once against a closed interface either requires (a) closed declared interfaces (a syntax/P17 change), (b) monomorphic/signature-keyed checking per unique call-site type tuple, or (c) keeping use-site typing for open components while checking closed-interface components once.
   - `semantics/Contract/Expand*.lean` (~4,000 lines) and `semantics/Contract/CompSem.lean` (877 lines, already modeling unexpanded components as frames with thunk props and path-indexed state!) plus `semantics/difftest/src/expansion.rs` provide the formal `P11` oracle that any compiled-once or non-inlining change must keep in lockstep.

### Root Cause 4: Fixed-Cost Compile Regressions (`compile_cost` Failure) & Secondary Clones/Scans

| # | Location | Defect | Impact |
|---|---|---|---|
| 1 | `contract/cli/src/lowered.rs:504-509` | Unconditionally clones `checked.types` and `checked.expanded` even when `eval_route_pages` is `None`, then discards the clone at line 510! | Wasted whole-program deep clone on **every** compile (direct contributor to `compile_cost` overrun on `article`/`notes`). |
| 2 | `contract/lower/src/entry.rs:183-195` | Clones entire `checked.types` and `checked.expanded` whenever `needs_chrome \|\| needs_a11y` (`apps/shop`), and re-runs `lower_chrome`/`lower_a11y_merge` on `selective` (`entry.rs:222-229`). | Wasted whole-program clone on `apps/shop` and any app using `chrome`/`a11y-merge`. |
| 3 | `contract/cli/src/sources.rs:1245-1361`, `sources/data.rs:29`, `sources/members.rs:273` | `unique_names()` clones every file's AST **3×** solely because `scope::walk` takes `&mut File` (called up to **2×** in `preflight.rs:499-519`). | 3–6× redundant AST clones & walks on every multi-file compile. |
| 4 | `contract/cli/src/sources/library.rs:66, 155` | Re-reads and re-parses package `.contract` files from disk inside the `u.names` loop with no per-path cache. | $O(\text{imported names} \times \text{file size})$ redundant disk reads/parses. |
| 5 | `sources.rs:332, 338`; `lower/src/{components.rs:581, theme.rs:446, warnings.rs:187,207, lint.rs:663, var_tokens.rs:183}` | Parses & folds Forma design (`app.forma`) **5–7× per compile** (and per `var(` attribute in `var_tokens.rs:183`). | Significant fixed & per-attribute overhead on themed apps (`article`, `notes`, `shop`, `caltrain`). |
| 6 | `contract/syntax/src/inline/use_node.rs:430` | Recomputes `resolved_derives(c)` from scratch on **every single use** of component `c`. | $O(U \cdot |V_c|^2)$ wasted work on reused components with derives. |
| 7 | `contract/syntax/src/inline/calls.rs:192, 343-358`; `types/src/lib.rs:1367`; `inline.rs:263, 372` | `calls::expand_file` runs **2–3×**; `apart()` calls `rest.remove(0)` + `subst_stmts(&rest)` per `Stmt::Let` -> $O(B^2)$. | Quadratic action expansion + redundant `File` clones. |
| 8 | `contract/lower/src/expr.rs:749, 802` | Calls `contract_types::infer` on **every `Expr::Ternary`** during lowering -> $O(k^2)$ chains / $O(2^k)$ trees. | Super-linear lowering on conditional expressions. |
| 9 | `contract/types/src/injects.rs:57-170`, `component.rs:234-288` | `check_inject_nodes` re-walks unexpanded call graph exponentially; `probe_writes` clones `ComponentTypes` + rebuilds `component_scope` up to `states.len() + 2` rounds twice. | Exponential on deep use trees; $O(S_{\text{exp}} \cdot A_{\text{exp}})$ on unannotated states. |
| 10 | `contract/lower/src/warnings.rs`, `warnings/*.rs`, `lint.rs:582-657` | ~25 separate full-tree walks over `expanded.root.view`; `performance_now` up to $5(S+V+1)$ rounds cloning `BTreeMap`; `screens.rs:166,246` $O(\text{siblings}^2)$ + linear component find; `lint_unused` $O(C^2)$. | Multiplies every node by ~25 passes. |
| 11 | `contract/cli/src/edits.rs:669, 675` | `contract check` runs full lowering + all warnings and discards the `Plan`; when `type-hole` exists, `collect_typed_holes` re-parses and re-typechecks a second time. | `contract check` pays full build time (`9.28 s` on Curve B2). |
| 12 | Linear `.iter().find()` scans & `Plan::intern` (`plan/src/lib.rs:794-806, 1309`), `normalize_vnext.rs:453`, `share.rs:21-49`, `assert_scenarios.rs:49` | 20+ unindexed linear scans across `components`, `styles`, `fns`, `actions`, `strings`; unmemoized recursive style inheritance; `format!("{e:?}")` AST hashing; full recompile per `assert` scenario. | Secondary quadratic traps at scale. |
| 13 | `21` `thread_local!` blocks (`11` `lower`, `6` `cli`, `2` `cli/tests`, `1` `types`, `1` `syntax`) | Process-wide mutable state (`P12` debt) blocking safe parallel/session-scoped incremental compilation. | Blocks `P12` compliance and clean session caching. |

---

## 3. Scope, `rules/DEFERRED.md`, and Relationship to Existing LLPs

Per `rules/RULES.md` (§Scope) and `rules/DEFERRED.md` (`LLP 1207` D8), every workstream must be classified honestly by its governance standing rather than bundled into one monolithic substrate rewrite:

1. **Tier 1 — Defect fixes & direct `P9` / `LLP 1172.013` C4 / `LLP 1235` obligations (ZERO `DEFERRED.md` waiver needed; directly serves Beta `apps/shop`, `apps/notes`, `exact dev`, and waived `LLP 1235`):**
   - Fix `contract/lower/src/sharing.rs` $O(U^2 \log U)$ thunk lookup (`LLP 1172.013` step 4 C4 linear-growth gate).
   - Fix `web/src/expr.rs:592, 958` `expr::finite` derive-inlining explosion (**immediately cuts `apps/shop` `index.html` by ~700 KB — ~68% smaller raw script and removes 9 of 12 $\ge 4$ KiB closures!**).
   - Fix `web/src/output.rs` synchronous quality-11 Brotli bottleneck in `--dev` / repeated-script publication, and remove redundant `web/` `prepare` work (`style_snapshot` child adjacency index + bytecode-step cache + `cached_derives` + eliminating `plan.clone()`, eliminating `native_route::prove` double-boot, deduplicating `resource::script` emission across identical routes, fixing $O(D^2)$ `static_pages.rs:184`, eliminating `source_graph_base` double-parse and `plan.rs:266` throwaway clone).
   - Fix `contract/` fixed-cost regressions (`lowered.rs:504-509` throwaway clone, `entry.rs:183-195` clone, `sources.rs` 3× read-only `File` clones, `library.rs` uncached reads, single Forma parse/fold per compile, `use_node.rs:430` cached `resolved_derives`, `expr.rs:802` ternary re-inference, `calls.rs:343` $O(B^2)$ `apart()`) and restore `cargo test --locked -p contract --test compile_cost` green on `article.contract` and `notes/app.contract`.
2. **Tier 2 — Completing committed `LLP 1191` D1 & D2.3 on `apps/shop` and multi-route/multi-page web apps (existing `LLP 1191` obligations, named shipping consumer: `apps/shop` + `apps/web-fixture/static-blog`):**
   - **Direct shared-module + per-route web emission** replacing post-hoc Oxc diffing of $R$ monolithic copies: emit one content-hashed shared runtime/data chunk + per-route modules for multi-route apps (including tabbed apps like `apps/shop`, respecting `LLP 1191` D2.3 browser-command transient activation for `showModal`, AND interactive `pages=` apps so `articles.json` and the shared runtime are never duplicated into $D$ HTML files!).
   - **Compiled-once Web JS component factories (`LLP 1191` D1)** + `chunk_api::check_chunk_ratchets` enforcement (`<= 4,096 B` nested closures, `<= 2.25×` body-span ratio, `emitted_js <= shared_decl + 96*uses + 512*tuples`) so reused components compile to one top-level ES factory instead of duplicating JS per call site.
3. **Tier 3 — Native `CoreEngine` compiled-once component execution, widened `ComponentDef` IR, and cross-invocation incremental caching (requires explicit scope sequencing under `RULES.md` §Scope / `LLP 1191` S0 -> S4a -> S4b / `LLP 1172.013` step 16 and `DEFERRED.md` trade/waiver if going beyond Beta `apps/shop` / `apps/notes`):**
   - Native `exact-core-plan` + `exact-core-link` + `#![no_std]` `CoreEngine` `ComponentHost` (`RootOnlyHost` ZST for `0 B` on `apps/hello`), retiring `uses.rs` boot-flattening and aligning with `LLP 1230` (`runner/` deletion) and `semantics/Contract/CompSem.lean` (`P11`).
   - Widening `component_defs` (nested uses, tags beyond `BODY_TAGS`, action props / handlers, component-local state/derives, `role="tabpanel"` / `a11y-merge` interaction, `slot` thunks defeating $O(2^D)$ blowup) — **only** after `CoreEngine` + `exact-core-link` + `web/` can execute `component_defs` cleanly!
   - Session-scoped / incremental compilation (`P12` retirement of `21` `thread_local!`s + per-file parsed AST / per-component lowered cache for `< 100 ms` edit-to-rebuild on 4,000+ line apps, building on `LLP 1172.013` step 16 / `LLP 1191` S5b).
   - *(Note on prior unmerged `origin/lane/llp-1230-on-1229`: that branch coupled Format-7 PIC + `FrameArena` + Web PIC factories to an unwaived syntax rewrite (`slate-1`) and accumulated 34 blockers. All scaling solutions here keep `origin/main`'s `LLP 1223` Contract syntax intact — noting that any closed-interface requirement for frontend de-inlining must be evaluated explicitly rather than assumed free.)*

---

## 4. Non-Negotiable Invariants & Tiered Target Bars

### Hard Invariants
1. **Semantic parity (`P11`, `LLP 1223`, `semantics/`):** 100% behavioral parity across `CoreEngine`, Web JS, and `semantics/Contract/{Vm, Expand, CompSem}.lean` (`difftest` green, 245 rejection fixtures green, `LLP 1234` `data` and `LLP 1235` `pages=` preserved, `apps/shop` `a11y-merge` and `showModal` user activation preserved).
2. **Pay for what you use (`P9`):** `apps/hello` stays `<= 442 B` `.plan`, `572 B` (`118 B` Brotli) web HTML (`0 B` JS), and `no_std` Core `hello` links `0` component-frame symbols.
3. **Rule hygiene (`P12`, `AGENTS.md`, `W1`–`W10`):** Zero new `thread_local!` statics (retire existing ones on touched paths); every file `<= 1,500` lines after `rustfmt`; `W1` seeded failure tests and `W10` scaling laws checked into the tree; `scripts/gate` green within 30 s.

### Measured Target Bars (By Tier)

| Target | Baseline (`origin/main` `42554ffa3c`) | Target Bar | Tier |
|---|---|---|---|
| `apps/shop` `--static-web build` (release) | `1,353–2,019 ms`, `5.21 MB` raw (`1,039 KB` / `40.4 KB` br per page, 12 closures $\ge 4$ KiB) | **`< 300 ms`**, `<= 350 KB` cold HTML+JS raw (`<= 30 KB` first-visit Brotli), `0` nested closures $\ge 4$ KiB, body-span `<= 2.25×` | Tier 1 + 2 |
| `apps/shop` `--static-web build --dev` (`exact dev`) | `3,193 ms` (`2,816 ms` Brotli-11), `7.24 MB` | **`< 250 ms`** end-to-end dev rebuild | Tier 1 |
| Curve B1 (32 screens, `for` loops, 1,367 LoC) web build | `31,060 ms` (`29.57 s` Brotli-11), `23.34 MB` raw | **`< 500 ms`**, `< 2 MB` raw total (shared runtime + per-route modules) | Tier 1 + 2 |
| Curve E1/E2 (`pages=` 1,024 static / 256 interactive docs) | `3,407 ms` (E1) / `15,319 ms`, `15.51 MB` (E2) | **`< 500 ms`** (E1 1,024 docs) / **`< 600 ms`**, `< 1.5 MB` (E2 256 docs) | Tier 1 + 2 |
| Curve B2 (`2,560` static uses, 4,675 LoC) `contract build` / `check` | `9,945 ms` / `9,285 ms`, `11.67 MB` plan (`3.90×` doubling) | **`< 400 ms`** (`contract build`), **`< 250 ms`** (`contract check`), **linear** (`<= 2.3×` per doubling), `.plan` reduced **>= 5×** with compiled-once defs | Tier 1 + 3 |
| `apps/shop` compiled-once defs & native `exact-core-link` arms | `0 / 7` defs on `apps/shop` | Real shared components (`Skeleton`, `Price`, `Icon`, `ProductCard`, etc.) compiled once across `Plan`, `CoreEngine`, `exact-core-link`, and `web/`, with `CoreEngine` native execution (no boot flattening) | Tier 2 + 3 |
| `compile_cost` (`article.contract` / `notes/app.contract`) | `65.6M` (+24.6% FAIL) / `44.8M` (+32.6% FAIL) | **PASS** cleanly under ceilings (`<= 52.7M` / `<= 33.8M`) | Tier 1 |
| Incremental 1-file edit on 4,000+ LoC multi-file app | Full whole-program rebuild (`300 ms–10 s`) | **`< 100 ms`** incremental re-check / rebuild, byte-identical to clean build | Tier 3 |

---

## 5. Open Design Questions for Panel Brainstorming

1. **Web publication & Brotli-11 + derive-inlining + direct module splitting (Tier 1 & 2):**
   - How should `web/src/output.rs` handle Brotli-11 measurement so `--dev` (`exact dev`) and multi-page/multi-route release builds don't spend 85%–96% of wall time re-compressing shared scripts at ~1 MB/s (while still keeping exact Brotli receipts/ratchets honest where tested)?
   - How should `web/src/expr.rs:592, 958` (`expr::finite`) stop inlining the condition derive DAG (`j236..j245` `80.5 KB` × 9 on `apps/shop`) while still checking finite CSS result literals soundly?
   - How should `web/` replace post-hoc Oxc diffing of $R$ monolithic scripts with **direct once-per-build shared runtime + per-route module emission** (handling tabbed apps like `apps/shop` with `showModal` user-activation intact, local-state routed apps like Curve B1/C, AND interactive `pages=` apps like Curve E2)?
2. **Compiled-once components across Format 6 vs. Format 7, `CoreEngine`, `exact-core-link`, and `web/` (Tier 2 & 3):**
   - Given that shipping `exact-core-plan`, `exact-core-link`, `apple/src/core_product.rs`, and `web/` currently cannot execute `component_defs` at all (and `runner/` is being deleted under `LLP 1230`), what is the cleanest minimal `ComponentDef` IR extension (extending Format 6's existing `component_extension` tables vs. a Format-7 def-local PIC ABI) that supports **nested uses, interactive tags (`button`/`svg`/`input`), action props/handlers, component-local state/derives, and slot thunks** while keeping `apps/hello == 442 B` (`0 B` unused), `no_std` Core `hello` at `0` frame symbols, and `CompSem.lean` parity?
   - How should `a11y-merge` (piercing `Price` inside `ProductCard`), `chrome` (piercing route screens), and `button_context`/`svg_depth` interact cleanly with compiled-once components without breaking `apps/shop`?
3. **Frontend open vs. closed component interfaces (`contract/types` & `contract/syntax`):**
   - Given the corpus census (`41` bare `action` props, `26` untyped action params, `16` unannotated `state = none/[]`, `0` bare actions in `apps/shop`), should we (a) keep full expansion only for open-interface components while checking/lowering closed-interface components once, (b) specialize per unique call-site type tuple, or (c) tighten interfaces via a migration? And how does `semantics/Contract/Expand*.lean` vs. `CompSem.lean` stay aligned?
4. **Compiler hot-path cleanup & `P12`-clean incremental compilation (`contract/`):**
   - Beyond fixing `sharing.rs` and the wasted clones in `lowered.rs`/`entry.rs`/`sources.rs` (Tier 1), what is the smallest, cleanest incremental caching architecture (e.g. content-addressed per-file parsed AST + per-component lowered `Plan` fragment cache with zero `thread_local!`s) that makes 1-line edits in 5,000+ line multi-file apps rebuild in `< 100 ms` with byte-identical output and zero stale-cache bugs?
5. **Sequencing into concrete sub-LLP RFCs:**
   - What is the cleanest decomposition into 3–4 focused, independently verifiable sub-LLP RFCs (`1243.000`, `1243.001`, ...) so each slice lands cleanly, proves its speedup/byte reduction on real apps + scaling benchmarks, and respects `RULES.md` / `DEFERRED.md`?

---

## 6. Post-Implementation Measured Results (`1243.000`–`1243.003`)

Measured with `--release` binaries (`target/release/contract`, `target/release/exact`) and verified test suites across Wave 1 (`LLP 1243.000`–`1243.003` core foundation) and Wave 2 (Slice B framed component lowering + native `#![no_std]` Core execution + Web ES factories, W5 deletion of `engine/core-engine/src/uses.rs` [`-997` lines], and full `P12` retirement of all 13 legacy non-test compiler `thread_local!` statics):

| Workload / Metric | Baseline (`origin/main` `42554ffa3c`) | After `LLP 1243.000`–`1243.003` (Waves 1 + 2) | Speedup / Delta |
|---|---|---|---|
| `apps/hello` `.plan` / `index.html` / Brotli / Core symbols | `442 B` / `286 B` (`572 B` raw) / `118 B` / `0` | **`442 B` / `286 B` (`572 B` raw) / `118 B` / `0`** | Bit-identical (`P9`) |
| `compile_cost`: `article.contract` (ceiling `52.7M`) | `65,632,785` (**+24.6% FAIL**) | **`40,879,437`** (**PASS**) | **-37.7%** instructions |
| `compile_cost`: `notes/app.contract` (ceiling `33.8M`) | `44,786,018` (**+32.6% FAIL**) | **`30,507,920`** (**PASS**) | **-31.9%** instructions |
| `compile_cost`: `caltrain/app.contract` (ceiling `823.8M`) | `690,645,419` (PASS) | **`479,146,083`** (**PASS**) | **-30.6%** instructions |
| `compile_cost`: `duo-lab/app.contract` (ceiling `1,117.5M`) | `1,089,296,889` (PASS) | **`792,218,348`** (**PASS**) | **-27.3%** instructions |
| Curve B2 (`2,560` static composed uses): `contract build` / `check` | `9,945.2 ms` / `9,284.5 ms` (`3.90×`/doubling) | **`237.3 ms` / `192.9 ms`** (**linear `1.73×`**, `7.65×` for 8× in `growth`) | **`41.9×` / `48.1×` faster** |
| Curve D (`depth=12` binary-branch `slot` wrappers, $2^{12} = 4,096$ virtual leaves) | `1,229,365 B` `.plan` ($O(2^D)$ blowup) | **`4,773 B` `.plan`** (`12` defs, `24` uses, `24` slots) / **`13,456 B` web JS** (`12/12` factories) | **`257.6×` smaller `.plan`**, linear in depth |
| `apps/shop` `.plan` & compiled-once components | `72,548 B`, `0 / 7` defs (`0` uses) | **`Defs`: `71,133 B`, `4` defs (`18` uses); `Frames` (Web/Core): `5` defs (`BackIcon`, `ErrorState`, `Icon`, `Price$a11y`, `Spinner`, `24` uses, `5` framed action-prop uses)** | Native Core + Web `_cN`; `uses.rs` deleted (`-997` lines) |
| `apps/shop` `--static-web build` (release, `ExactBrotli`) | `1,353–2,019 ms`, `5,207,334 B` raw (`1,039 KB` `index.html`) | **`833–862 ms`, `538,917 B` total raw (`22.4 KB` `index.html`, `177.6 KB` cold `/`, `38.1 KB` cold Brotli, 6 modules)** | **`1.6–2.3×` faster, `9.7×` smaller raw** |
| `apps/shop` `--static-web build --dev` (`RawOnly`, `exact dev`) | `3,193 ms`, `7,237,727 B` | **`286.5 ms`** | **`11.1×` faster** |
| Curve E1 (1,024 static `pages=` docs) release web build | `3,407 ms` (`1,730 ms` prepare) | **`1,202 ms`** (`750 ms` prepare) | **`2.8×` faster** |
| Curve E2 (256 interactive `pages=` docs) release web build | `15,319 ms`, `15,510,000 B` | **`171.6 ms`, `491,990 B`** (2 shared modules) | **`89.3×` faster, `31.5×` smaller** |
| Curve B1 (32 routes, shop-density live) release / `--dev` | `31,060 ms`, `23,339,608 B` | **`663.2 ms` release (`374.4 ms` dev), `4,242,328 B`** | **`46.8×` faster, `5.5×` smaller** |
| Web component factory scaling (50 vs. 400 uses, `W10`) | Inlined (`> 400 B/use`) | **`42.71 B/use`** (`<= 96 B/use`), `8%` body-span (`<= 225%`), `0` closures $\ge 4$ KiB | Passes `W10` ratchets |
| 128-screen 1-file warm edit (`CompileSession`, `1243.003`) | Re-parses all 129 files | **`file_misses == 1`, `file_hits == 128`**, byte-identical `.plan` | Exact Layer 1 reuse |
| Non-test `thread_local!` statics across `contract/*/src` (`P12`) | `13` (`9` in `contract/lower`, `4` in `contract/cli`) | **`0`** (enforced by `zero_non_test_compiler_thread_locals`) | **`P12` closed** |
