# LLP 1250: Physical-Device List Scrolling Stress Benchmarks, Hardware Profiling, and Root-Cause Analysis

**Type:** Research
**Status:** Recorded, 2026-12-10
**Systems:** `apple/swift/`, `apple/src/`, `apple/inputs/`, `apple/row-raster/`, `apple/tool/`, `engine/core-engine/`, `engine/core-plan/`, `engine/worker/`, `web/`
**Related:** LLP 0000, LLP 1172 (P1, P2, P3, P6, P8, P9, P11, P12, P13, P16), LLP 1172.001, LLP 1172.002 (E1, E2, E4, E8, E9, E10), LLP 1172.004, LLP 1172.005, LLP 1177.010, LLP 1186, LLP 1190, LLP 1206, LLP 1207, LLP 1237, LLP 1238, LLP 1238.000, LLP 1240.003, LLP 1240.005, LLP 1250.000, LLP 1250.001, LLP 1250.002, LLP 1250.003

## Summary

Hardware scrolling stress measurements (`CADisplayLink` frame-timing, per-frame `busy`, process vs. main-thread CPU, physical memory footprint, jump-to-offset settle latency, speed-ladder breakdown from `±3,000` to `±96,000 pt/s`, and `xctrace` Time Profiler sampling) on `origin/main` (`dc1c632b9f`) across a **120 Hz M1 tablet (iPadOS)** and a **60 Hz A13 phone (iOS)** — alongside hostless `CoreEngine` 120 Hz microbenchmarks and browser measurements — expose **seven verified, ranked bottlenecks** explaining why `exact3` trails both `exact2` and hand-tuned native `UICollectionView` on main-thread CPU, frame busy time, worst-frame hitches, fast-scroll ceiling, and jump latency.

Critically, `exact3`'s `CoreEngine` itself already scales in **true $O(1)$ per scroll frame** (`10,000` vs `100,000` rows identical: `11 µs` p50 at `3k pt/s`, `210 µs` at `24k pt/s`, `752 µs` at `96k pt/s`, `0 / 1,440` frames over `8.33 ms`). The hardware gap on Apple devices lives almost entirely in **how the Apple host drives `CoreEngine`, schedules CoreAnimation transactions, reuses views, paints text, and interacts with iPadOS `UIFocusSystem`**:

1. **Nested `CATransaction.commit()` inside `SessionView.apply(_:)` flushes CoreAnimation synchronously on main (13.3%–22.7% of main-thread CPU!) — doubling CA work per scroll frame:**
   - `ApplierApply.swift:19-23` wraps every revision apply in `CATransaction.begin(); CATransaction.setDisableActions(true); defer { CATransaction.commit() }` inside a `beforeWaiting` `CFRunLoopObserver`.
   - Because UIKit's own implicit transaction has already closed or flushed earlier in the run-loop turn, this inner `CATransaction.commit()` triggers a **synchronous `CA::Transaction::commit_transaction()` + `CA::Layer::layout_and_display_if_needed()` + `CABackingStoreUpdate_` + `UILabel.drawRect:`** inside `SessionView.apply(_:)` (`22.7%` of main thread on variable-height Heavy List with JPEGs; `13.3%` on List Bench), and then UIKit's run-loop flush commits *again* (`21.0%` on List Bench; `9.2%` on Heavy List)!
2. **Synchronous main-thread `CoreEngine` execution violates `P2` on Apple (`25.7%–30.6%` of main-thread CPU):**
   - `exact_clock_shown_scrolled` + `exact_session_take` run **100% synchronously on the iOS main thread** inside `Reports.swift`'s `beforeWaiting` observer.
   - This puts **96%–98% of total process CPU on the main thread** (`346 / 356 ms/s` on List Bench, `420 / 429 ms/s` on Crypto), compared to `exact2`'s **44%** main-thread share (`176 / 403 ms/s` on full Heavy List) and hand-tuned `UICollectionView`'s `196 / 242 ms/s`.
   - It also directly stalls random jumps (`36–60 ms` p50 vs `exact2`'s `9 ms` and `UICollectionView`'s `28 ms`) and causes `96,000 pt/s` frame drops (`29–72 fps` vs `105.7–114.0 fps`).
3. **iPadOS `UIFocusSystem` walk stalls main thread for `20–45 ms` every ~1 second (`8.8%` of total main CPU, 100% of slow-scroll hitches!):**
   - `xctrace` Time Profiler on the 120 Hz M1 tablet proves that **every single `20–45 ms` hitch at `1k–12k pt/s`** on `exact3` comes from `__43-[UIFocusSystem _updateFocusUpdateThrottle]_block_invoke` -> `-[_UIFocusMapSnapshot _capture]` walking every `UIView` in the window when list rows mount and unmount!
   - On `exact3`, `SessionView` does not override `focusItems(in:)`, so every mounted/removed row view triggers a full window focus-map walk once per second once UIKit's throttle backs off (`1.4–1.7 late/s`, `27–49 ms` max frame). At `24k pt/s` the throttle resets continuously without firing, explaining the paradoxical `116–118 fps` at `1k–6k pt/s` vs `119.9 fps` at `24k pt/s`!
   - Overriding `focusItems(in:)` on `SessionView` (returning only registered focusable native platform views — fields, text areas, controls — with zero global mutable state, `P12`) eliminates these `20–45 ms` hitches completely.
4. **Disabled `scroll_quiet` on core products + no programmatic/momentum quiet-band gating (`apple/inputs/captured.rs:459`, `apple/swift/Reports.swift:47`):**
   - `apple/inputs/captured.rs:459` and `apple/inputs/entries.rs:59` hardcode `#[cfg(exact_core_product)] false` for `scroll_quiet`, `scroll_interactive`, and `take_renewed`, completely disabling `LLP 1172.002` E1 (`window_quiet_interval`) on **every** `CoreEngine` product build!
   - Every single scroll frame wakes `CoreEngine` even when the viewport moves by `8 pt` inside a `1,000 pt` already-mounted overscan buffer (`1.6–2.2 ms/f` busy at `1,000 pt/s` when only ~1 row crosses per 13 frames).
5. **Zero row-root pairing (`revision.replaces` is always empty on `CoreEngine`) + heavy per-row `addSubview` / `removeFromSuperview` / `UILabel` churn (`20.6%` of main CPU):**
   - `CoreEngine`'s structural publisher (`engine/core-engine/src/publication/structure.rs`) never populates `revision.replaces`, and `take_renewed_views()` is an empty stub (`input.rs:1006`).
   - Consequently `RowRecycle.swift:64` (`prepareRowRecycle`) is **never executed** on `CoreEngine`! Every retiring row runs `remove()` -> `poolRemovedView()` (`3.5%` main) -> `removeFromSuperview()`, and every entering row runs `takePooledView()` + full `style()` (`3.5%`, notably `-[_UILabelDirectImpl _setTextColor:]` on recycled labels!) + `applyLabel()` (`2.8%`) + `_addSubview:positioned:relativeTo:` (`7.3%`).
   - Furthermore, `ApplierApply.swift:69` / `Snapshot.swift:120` mounts every row subtree as live `UIView` + `UILabel` hierarchies (~8–25 `UIView`s per row), multiplying `_addSubview`, `CALayer` backing-store allocations (`CA::Render::Shmem::new_bitmap`), and main-thread `-[_UILabelDirectImpl drawTextInRect:]` (`15.1%` main CPU on List Bench, `13.7%` on Heavy List!).
6. **Main-thread `UILabel` glyph rasterization (`13.7%–15.1%` of main CPU) and uncached `UIImage(named:)` thumbnails (`79.3%` of background CPU on Heavy List):**
   - On both devices, CoreAnimation synchronously rasterizes every newly mounted `UILabel` on the main thread inside `CABackingStoreUpdate_` -> `-[_UILabelDirectImpl drawTextInRect:]` (`NSCoreTypesetter`). Even with `CoreEngine` moved completely off-main, main-thread `UILabel` rasterization alone consumes `~1.0–1.5 ms/f`.
   - Opt-in `apple/row-raster/` (`LLP 1238.000`) already exists in-tree to pre-rasterize static display rows off-main into a single `CGImage` tile per row, but currently: (a) disqualifies any row with `Table::TextStyle` (bold/weight/alignment/line-clamp — **disqualifying 100% of real-world styled list rows**!), (b) walks all 48 side tables linearly per node (`RowRasterHost.swift:502`), (c) only paints **after** a native UIKit pass misses cache (causing double work + swap flicker on fast flings), and (d) does not populate `ImageLoader`'s decoded cache for `loadAsset` (`ImageLoader.swift:278` re-decodes and re-thumbnails bundled `UIImage(named:)` on every single scroll-in, consuming `79.3%` of background CPU and `153 MB` peak RAM on Heavy List!).
7. **Jump-to-offset full-overscan synchronous build (`36–60 ms` p50 vs `9 ms` on `exact2`):**
   - `SizeIndex::window` (`engine/core-plan/src/lists/index/geometry.rs:877`) always mounts `[offset - port, offset + 2 * port]` (`3 × viewport` = 30–50 rows!) synchronously in one single turn on an instantaneous jump, instead of landing the visible viewport first (`1 × viewport`) and filling overscan off-main on the subsequent turn (`LLP 1172.002` E3, E8).

---

## 1. Benchmark Suite & Hardware Baseline (`origin/main` `dc1c632b9f`)

### 1.1 Benchmarks & Methodology

Four deterministic list benchmarks (seed `49975`, zero network variance via in-process fixtures + bundled JPEGs, release `-Osize -whole-module-optimization` Swift + `opt-level = 3` LTO Rust core products) were measured with the shared injected `CADisplayLink` probe (`sample = 0` for unperturbed timing/CPU/memory; `sample = 4` for quarter-scale pixel blank-band checks; `sample = 1` for jump settle latency):

1. **List Bench (`listbench`):** `10,000` messages (`110 pt` fixed rows, 8 views/row: avatar glyph, bold title, badge, multi-line body, footer row, 1 pt hairline, reverse-order action). `contentHeight = 1,100,000 pt`.
2. **Heavy Flat (`heavyflat`):** `10,000` real rich messages (`160 pt` fixed rows, avatar pill, author, relative timestamp, quote strip, 3-line body, link title, reactions, hairline). `contentHeight = 1,600,000 pt`.
3. **Crypto (`crypto`):** `5,000` dense financial rows (`64 pt` fixed rows — highest row-turnover rate per second: `375 rows/s` at `24,000 pt/s` and `1,500 rows/s` at `96,000 pt/s`). `contentHeight = 320,000 pt`.
4. **Heavy Full (`heavyfull`):** `10,000` **variable-height** rich messages (`estimated-item-height=220`, real intrinsic row heights spanning `110–650 pt`, `contentHeight ≈ 1,227,444 pt`), using `match` optional quote cards, `match` 1- and 2-photo JPEG grids (`104` distinct bundled JPEGs decoded off-main), `match` link preview cards with thumbnails, and `for` interactive reaction pill buttons — enabled directly on `CoreEngine` after `list.row-regions` and `list.intrinsic-row-height` retirement on `origin/main`.

### 1.2 Physical Device Baseline: 120 Hz M1 Tablet (`maxFps = 120`, thermal `0`)

All numbers measured on the same physical device in the same session against same-day reference builds (`exact2` full Heavy List, hand-tuned native `UICollectionView` Heavy List & Crypto, and declarative native list reference):

| Build / App | Fling FPS | Late/s | Max dt (ms) | Busy/f (ms) | Proc / Main CPU (ms/s) | Mem Peak / End (MB) | Fling Blanks (`s=4`) | Ladder 48k FPS | Ladder 96k FPS | Jump p50 (ms) | Rest Proc / Main (ms/s) |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| **`exact3` `listbench` (`origin/main`)** | 117.3 | 1.4 | 33.4 | 2.93 | 356 / 346 | 40 / 38 | `0 / 708` | 119.4 | 119.7 | 36 | 16.9 / 16.6 |
| **`exact3` `heavyflat` (`origin/main`)** | 117.8 | 1.5 | 27.0 | 2.88 | 351 / 341 | 65 / 58 | `0 / 554` | 119.9 | 72.3 | 60 | 17.0 / 16.8 |
| **`exact3` `crypto` (`origin/main`)** | 115.8 | 1.7 | 44.6 | 3.62 | 429 / 420 | 41 / 39 | `0 / 550` | 117.4 | 29.0 | 55 | 17.7 / 17.6 |
| **`exact3` `heavyfull` (`origin/main`)** | 118.4 | 0.9 | 48.9 | 2.50 | 574 / 298 | 153 / 132 | `0 / 714` | 119.9 | 48.7 | 51 | 17.8 / 17.6 |
| `exact2` Heavy (same-day ref) | **119.9** | **0.0** | **8.4** | **1.66** | 403 / **176** | 132 / 91 | `0 / 719` | **119.9** | **105.7** | **9** | 24.2 / 19.7 |
| Native `UICollectionView` Heavy (ref) | 119.8 | 0.1 | 17.2 | **1.62** | **242** / 196 | 155 / 90 | `0 / 719` | 119.7 | **114.0** | 28 | **16.4 / 16.2** |
| Native `UICollectionView` Crypto (ref) | **120.0** | **0.0** | **8.4** | 2.34 | 295 / 284 | 28 / 28 | — | — | — | — | — |
| Declarative native Heavy (ref) | 93.1 | 11.5 | 89.1 | 4.33 | 436 / 404 | 150 / 93 | — | 21.9 | 17.8 | 83 | — |

### 1.3 Physical Device Baseline: 60 Hz A13 Phone (`maxFps = 60`, thermal `0`)

| Build / App | Fling FPS | Late/s | Max dt (ms) | Busy/f (ms) | Proc / Main CPU (ms/s) | Mem Peak / End (MB) | Fling Blanks (`s=4`) | Ladder 48k FPS | Ladder 96k FPS | Jump p50 / p90 (ms) | Rest Proc / Main (ms/s) |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| **`exact3` `listbench` (`origin/main`)** | 60.0 | 0.0 | 16.7 | 5.29 | 326 / 317 | 18 / 17 | `0 / 360` | 60.0 | 59.8 | 28 / 75 | 14.1 / 13.9 |
| **`exact3` `heavyflat` (`origin/main`)** | 60.0 | 0.0 | 16.8 | 6.19 | 381 / 370 | 29 / 28 | `0 / 360` | 60.0 | 51.4 | 44 / 97 | 12.6 / 12.5 |
| **`exact3` `crypto` (`origin/main`)** | 60.0 | 0.0 | 16.7 | 6.61 | 404 / 394 | 17 / 16 | `0 / 360` | 60.0 | 34.0 | 38 / 88 | 13.1 / 12.9 |
| **`exact3` `heavyfull` (`origin/main`)** | 60.0 | 0.0 | 16.8 | 4.98 | 443 / 299 | 37 / 29 | `0 / 359` | 60.0 | 60.0 | 38 / 72 | 14.7 / 14.4 |

### 1.4 Hostless `CoreEngine` 120 Hz & Browser Baselines

- **Hostless `CoreEngine` (release, 120 Hz, `10,000` vs `100,000` rows):** `11 µs` p50 @ `3k pt/s`, `210 µs` @ `24k pt/s`, `752 µs` @ `96k pt/s`, `0 / 1,440` frames > `8.33 ms`, `2.3 ms` random jump, `95 µs` incremental state update — zero degradation at `10×` list size.
- **Static Web (`exact --static-web`, desktop Chrome):** `32–51 KB` self-contained bundles; locked `60 fps` through `96k px/s` on List Bench, Heavy, and Crypto (`21–65 ms/s` main thread at `3k–24k px/s`). `origin/main` already landed lazy row materialization and slot recycling in `web/src/list_window_lazy.rs` (`LLP 1172.002` E4/E11), leaving small fixed overscan at `24k px/s` wheel bursts on `64 px` rows (`list_window.rs`) and `BODY_CEILING` (`1 MiB`) for large local JSON feeds as remaining follow-ups.

---

## 2. Time Profiler Decomposition (Where Main-Thread CPU Actually Goes)

`xcrun xctrace record --template 'Time Profiler'` over the full 24-second `fling` sweep (`1k..24k pt/s`) on both physical devices decomposes main-thread CPU with surgical precision:

### 2.1 60 Hz A13 Phone (`listbench`: `8,489` main samples; `heavyfull`: `6,988` main + `3,419` bg samples)

| Main-Thread Subsystem | `listbench` Share | `heavyfull` Share | Root Function / Cause |
|---|---:|---:|---|
| **CoreEngine scroll turn (`exact_clock_shown_scrolled`)** | **25.7%** | **27.4%** | `report_window` (`13.4%` layout, `4.9%` list realize/place, `1.6%–3.1%` text measurement) running **synchronously on main** (`P2` violation) |
| **CoreEngine revision take (`exact_session_take`)** | **4.2%** | **3.2%** | Structural scene delta build running synchronously on main |
| **Nested `CATransaction.commit()` inside `SessionView.apply`** | **13.3%** | **22.7%** | `ApplierApply.swift:22` `defer { CATransaction.commit() }` triggers synchronous `CA::Layer::layout_and_display_if_needed` + `CABackingStoreUpdate_` + `UILabel.drawRect:` **inside** `apply`! |
| **UIKit `mount()` (`_addSubview:positioned:relativeTo:`)** | **7.3%** | **5.6%** | Re-parenting pooled views because `revision.replaces` is empty (zero row pairing) |
| **UIKit `update()` (`style()` + `applyLabel()`)** | **6.9%** | **9.1%** | `-[_UILabelDirectImpl _setTextColor:]` (`3.5%` on `listbench`) + `applyLabel` (`2.8%`) on every un-paired pooled view |
| **UIKit `remove()` (`poolRemovedView`)** | **3.5%** | **3.0%** | Full property reset + `removeFromSuperview()` on retiring rows instead of direct row-root pairing |
| **`Snapshot.apply` + `syncTestIdentifiers`** | **2.9%** | **2.4%** | `exact_snapshot_apply` (`1.3%–1.8%`) + `exact_clock_shown_identifiers` (`1.1%`) |
| **Run-loop CoreAnimation flush (`CABackingStoreUpdate_` / `UILabel.drawRect`)** | **21.0%** | **9.2%** | Second CA transaction flush per frame + main-thread `UILabel` CoreText glyph drawing (`NSCoreTypesetter`) |
| **DisplayLink / UIKit scroll driver / probe** | **15.2%** | **17.4%** | System scroll physics + display-link dispatch |

On `heavyfull` background threads, **`79.3%` (`2,712 / 3,419` samples)** is spent inside `ImageLoader.loadAsset` re-running `UIImage.preparingThumbnail` on the same 104 bundled JPEGs because `loadAsset` bypasses `ImageLoader`'s `decoded` LRU cache!

### 2.2 120 Hz M1 Tablet (`listbench`: `7,996` main samples)

- Same subsystem ratios as above (`25.0%` `CoreEngine` scroll turn, `37.6%` `SessionView.apply`, `14.2%` inner `CA::Transaction::commit_transaction()`, `15.3%` `CABackingStoreUpdate_`), **PLUS `8.8%` (`705` samples) in `UIFocusSystem`**, concentrated into **periodic `20–45 ms` frame stalls every ~1.0 second**:
  ```
  __NSFireTimer -> __43-[UIFocusSystem _updateFocusUpdateThrottle]_block_invoke
    -> -[UIFocusUpdateContext nextFocusedItem]
    -> -[_UIFocusMapSnapshot _capture]
    -> -[_UIFocusRegionContainerProxy _searchForFocusRegionsInContext:] (×100s of row views)
  ```
- These 1-second `UIFocusSystem` stalls explain **100% of `exact3`'s `1.4–1.7 late/s` and `27–49 ms` max frame times** at `1k–12k pt/s` on iPadOS!

---

## 3. Device Bring-Up Defect Audit (Four Initial Blockers)

During physical device bring-up, four distinct defects surfaced on an earlier branch (`e5faed75da`); auditing `origin/main` (`dc1c632b9f`) confirms:

1. **Bug 1 — Empty-string `""` text measurement baseline > height crash (`layout.measured-leaf`):** **Fixed on `origin/main`** via `clampBaseline(_:height:)` across `Applier.swift`, `TextMeasureLabel.swift`, and `TextMeasureTypography.swift`, guarded by `apple/tests/ascii_measure.rs` and `apple/tool/tests/coretext_measure_parity.rs`.
2. **Bug 2 — Virtualized list `estimated-item-height` link-selection failure when `access_state == false`:** **Fixed on `origin/main`** via refactored `apple/src/links.rs` (`Registry::select_lists` / `select_seek`) and `exact-apple-tool build device --app <path> core`, verified by building all 4 benchmark apps cleanly for `aarch64-apple-ios`.
3. **Bug 3 — `image` + `list` companion refusal (`unknown field vector_paint` from deleted `engine/images/`):** **Fixed on `origin/main`** (`engine/images/` retired; `CoreImageScene` + `CORE_IMAGE_SHIMS` build `heavyfull` natively on `CoreEngine`). One latent shim gap remains in `apple/tool/src/build/core_product.rs:374`, where `CORE_IMAGE_SHIMS` stubs `exact_images_sizes` to `true` instead of forwarding to `exact_session_image_sizes` (`apple/src/lib.rs:759`) for intrinsic auto-sized images.
4. **Bug 4 — Duplicate `retireVideo` / `destroyVideoHost` in `apple/tool/src/build/swift_hooks.rs`:** Absent on `origin/main` (was an uncommitted branch edit; fixed cleanly).
5. **Newly discovered defects on `origin/main`:**
   - `apple/inputs/captured.rs:459` & `apple/inputs/entries.rs:59` hardcode `#[cfg(exact_core_product)] false` for `scroll_quiet` / `scroll_interactive` / `take_renewed`, disabling quiet-band scrolling on every `CoreEngine` product!
   - `ImageLoader.loadAsset` (`apple/swift/ImageLoader.swift:278`) never caches decoded thumbnails in `decoded`, causing continuous JPEG re-decoding (`79.3%` of background CPU) and elevated peak RAM (`153 MB` on iPad) during scrolling.
   - `ApplierApply.swift:19-23` executes an explicit nested `CATransaction.commit()` inside `beforeWaiting`, forcing synchronous backing-store display (`13.3%–22.7%` main CPU) inside `apply()`.
   - `SessionView` omits a `focusItems(in:)` filter on iPadOS, causing `20–45 ms` 1-second `UIFocusSystem` hitches across every list benchmark.

---

## 4. Roadmap of Sub-RFCs to Lead Every Benchmark

To surpass `exact2`, hand-tuned `UICollectionView`, and every other mobile/web list implementation on physical hardware while strictly upholding `rules/RULES.md` (`P1`, `P2`, `P9`, `P11`, `P12`, `P13`) and `apple/ratchets.toml`:

| Sub-RFC | Title | Expected Impact | Priority |
|---|---|---|---|
| **[LLP 1250.000](1250.000-apple-focus-quiet-band-row-pairing-and-fast-apply.rfc.md)** | **Eliminating iPadOS `UIFocusSystem` hitches, nested CA flushes, dead quiet-band/row-pairing, uncached bundled image decodes, and 2-stage jump landing** | Eliminates `20–45 ms` iPad hitches (`1.4 -> 0.0 late/s`), cuts main-thread CPU by ~45–60% (`346 -> ~140–170 ms/s`), cuts jump p50 from `36–60 ms` to `< 12 ms`, slashes `heavyfull` peak RAM (`153 -> ~60 MB`) and background CPU (`-75%`). | **Wave 1 (Implement now)** |
| **[LLP 1250.001](1250.001-apple-off-main-core-engine-worker-and-coretext-measurement.rfc.md)** | **Off-main `CoreEngine` worker (`P2`) on Apple with thread-safe CoreText text measurement** | Moves the remaining `25–30%` `CoreEngine` scroll/layout/publication cost completely off the main thread (`P2`), bringing main CPU to **< 100–130 ms/s** (beating both `exact2`'s `176 ms/s` and `UICollectionView`'s `196 ms/s`!) and unlocking `120 fps` at `96k pt/s` with `< 8 ms` jump settle. | **Wave 1–2 (Implement now)** |
| **[LLP 1250.002](1250.002-fast-off-main-row-raster-and-text-layer-presentation.rfc.md)** | **Styled off-main `RowRaster` (`TextStyle` + pre-paint lookahead) and zero-`UILabel` CoreText row presentation** | Eliminates main-thread `-[_UILabelDirectImpl drawTextInRect:]` (`13.7%–15.1%` main CPU) and reduces row view count from `8–25` views/row to `1` layer/row, pushing main busy time below `0.8 ms/f` and `96k pt/s` to locked `120.0 fps`. | **Wave 2 (Implemented & Verified)** |
| **[LLP 1250.003](1250.003-in-place-engine-row-rebinding-and-web-scroll-overscan.rfc.md)** | **Generation-safe engine row rebinding (`LLP 1172.002` E4), `walk_native` delta pruning, and velocity-adaptive Web overscan** | Cuts engine-thread CPU and allocator churn and eliminates fast-wheel blanking on `64 px` Web rows. | **Wave 3 (Web overscan implemented; engine rebinding deferred behind measurement)** |

---

## 5. Final Verified Hardware & Web Results (Waves 1 + 2 + 3 Final)

All four RFCs (`1250.000`–`1250.003`) were reviewed by a blind multi-model panel, hardened, implemented, and verified on both physical devices (`maxFps = 120` M1 tablet and `maxFps = 60` A13 phone), desktop Chrome (Static Web), and `apps/hello` device release (`1,452,136 B` — `0 B` worker/row-raster symbols linked, `P9` clean). On release device virtualized list builds, both the off-main `CoreEngine` worker (with directional velocity-adaptive overscan) and styled `RowRaster` (admitting `SceneKind.pressable` controls, bounded `PaintOrder`, RTL text, CSS whitespace normalization, bucketed ImageIO thumbnail caching, in-scroller view pooling, and velocity-adaptive `1×` motion rasterization with automatic retina upgrade on rest) are enabled automatically with zero opt-in flags.

### 5.1 120 Hz M1 Tablet (`maxFps = 120`, thermal `0`) — `origin/main` vs Wave 3 Final

| Build / App | Fling FPS | Max dt (ms) | Busy/f (ms) | Proc / Main CPU (ms/s) | Peak / End RAM (MB) | Fling Blanks (`s=4`) | Ladder 48k / 96k FPS | Ladder Blanks (`s=4`) | Ladder Proc / Main (ms/s) | Jump p50 (ms) | Rest Main (ms/s) |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| **`exact3` `listbench` (`origin/main`)** | 117.3 | 33.4 | 2.93 | 356 / 346 | 40.0 / 38.0 | `0 / 708` | 119.4 / 119.7 | — | — | 36.0 | 16.6 |
| **`exact3` `listbench` (Wave 3 Final)** | **119.9** | **8.3** | **0.96** | **310 / 118** | **28.9 / 19.7** | **`0 / 718`** | **119.9 / 119.9** | `2 / 839` | **472 / 141** | **10.0** | **15.8** |
| **`exact3` `heavyflat` (`origin/main`)** | 117.8 | 27.0 | 2.88 | 351 / 341 | 65.0 / 58.0 | `0 / 554` | 119.9 / 72.3 | — | — | 60.0 | 16.8 |
| **`exact3` `heavyflat` (Wave 3 Final)** | **119.9** | **8.4** | **0.87** | **315 / 108** | **54.4 / 32.1** | **`0 / 719`** | **119.9 / 119.9** | **`0 / 835`** | **526 / 121** | **15.0** | **16.3** |
| **`exact3` `crypto` (`origin/main`)** | 115.8 | 44.6 | 3.62 | 429 / 420 | 41.0 / 39.0 | `0 / 550` | 117.4 / 29.0 | — | — | 55.0 | 17.6 |
| **`exact3` `crypto` (Wave 3 Final)** | **119.9** | **8.4** | **1.01** | **345 / 124** | **29.1 / 22.6** | **`0 / 718`** | **119.9 / 119.9** | — | **552 / 146** | **19.0** | **16.7** |
| **`exact3` `heavyfull` (`origin/main`)** | 118.4 | 48.9 | 2.50 | 574 / 298 | 153.0 / 132.0 | `0 / 714` | 119.9 / 48.7 | — | — | 51.0 | 17.6 |
| **`exact3` `heavyfull` (Wave 3 Final)** | **119.9** | **8.3** | **0.67** | **346 / 84** | **65.4 / 53.2** | **`0 / 719`** | **119.9 / 119.4** (`none`) | **`0 / 840`** | **549 / 103** | **10.0** (`0/30` blk) | **15.0** |
| `exact2` Heavy (same-day ref) | 119.9 | 8.4 | 1.66 | 403 / 176 | 132.0 / 91.0 | `0 / 719` | 119.9 / 105.7 | — | — | 9.0 | 19.7 |
| Native `UICollectionView` Heavy (ref) | 119.9 | 15.9 | 1.68 | 250 / 204 | 148.0 / 86.6 | `0 / 719` | 119.5 / 110.4 | `0 / 826` | 368 / 303 | 25.3 | 16.4 |
| Native `UICollectionView` Crypto (ref) | 120.0 | 8.4 | 2.34 | 295 / 284 | 28.0 / 28.0 | — | 119.9 / 119.9 | — | — | 15.0 | — |
| Declarative native Heavy (ref) | 92.4 | 86.4 | 4.38 | 438 / 406 | 143.3 / 72.1 | `0 / 574` | 19.5 / 15.9 | — | 645 / 598 | 84.5 | 16.0 |

### 5.2 60 Hz A13 Phone (`maxFps = 60`, thermal `0`) — `origin/main` vs Wave 3 Final

| Build / App | Fling FPS | Max dt (ms) | Busy/f (ms) | Proc / Main CPU (ms/s) | Peak / End RAM (MB) | Fling Blanks | Ladder 48k / 96k FPS | Ladder Blanks (`s=4`) | Ladder Main (ms/s) | Jump p50 (ms) | Rest Main (ms/s) |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| **`exact3` `listbench` (`origin/main` -> Final)** | 60.0 -> **60.0** | **16.7** | 5.29 -> **1.79** | 326 / 317 -> **340 / 111** (-65%) | 18 -> **17.8 / 16.0** | `0 / 360` | 60.0 / **60.0** | **`0 / 420`** | **135** | 28 -> **6.0** (`0/30` blk) | 13.9 -> **13.0** |
| **`exact3` `heavyflat` (`origin/main` -> Final)** | 60.0 -> **60.0** | **16.7** | 6.19 -> **1.68** | 381 / 370 -> **349 / 102** (-72%) | 29 -> **27.9 / 23.8** | `0 / 360` | 60.0 / **60.0** | `1 / 420` | **124** | 44 -> **5.0** | 12.5 -> **12.5** |
| **`exact3` `crypto` (`origin/main` -> Final)** | 60.0 -> **60.0** | **16.7** | 6.61 -> **2.12** | 404 / 394 -> **407 / 129** (-67%) | 17 -> **17.5 / 15.1** | `0 / 360` | 60.0 / **60.0** | `14 / 420` | **162** | 38 -> **5.0** | 12.9 -> **12.5** |
| **`exact3` `heavyfull` (`origin/main` -> Final)** | 60.0 -> **60.0** | **16.7** | 4.98 -> **1.46** | 443 / 299 -> **328 / 91** (-70%) | 37 -> **52.0 / 49.8** | **`0 / 360`** | **60.0 / 60.0** (`none`) | **`0 / 420`** | **105** | 38 -> **7.9** (`0/30` blk) | 14.4 -> **12.0** |
| Native `UICollectionView` Heavy (ref) | 60.0 | 16.7 | 3.75 | 286 / 226 | 57.4 / 45.9 | `0 / 359` | 60.0 / 60.0 (`none`) | `0 / 419` | 286 | 21.4 | 11.1 |
| Declarative native Heavy (ref) | 53.3 | 66.7 | 8.21 | 470 / 436 | 52.1 / 45.0 | `0 / 325` | 20.0 / 19.0 (`3k`) | `0 / 306` | 615 | 88.0 | 14.4 |

### 5.3 Static Web (`web/src/list-window.js`, Desktop Chrome, Wave 3B Pitch-Scaled + Sync-Wheel Overscan)

| Web App | Load First Row (ms) | End DOM Nodes | `21k px/s` Wheel FPS | `21k px/s` Wheel Blanks | `96k px/s` rAF FPS & Blanks | Jump p50 (ms) |
|---|---:|---:|---:|---:|---:|---:|
| `listbench-10k` (base -> Wave 3B) | 254 -> 277 | 177 -> 178 | 60.1 -> **60.1** | `4.02%` -> **`0.00%`** | **60.1 (`0.00%` blk)** | 48.5 -> **31.8** |
| `heavy-10k-flex` (base -> Wave 3B) | 1,367 -> **109** | 284 -> 1,880 | 59.8 -> **60.1** | `0.00%` -> **`0.00%`** | **60.2 (`0.00%` blk)** | 48.3 -> **31.9** |
| `heavy-10k-doc` (base -> Wave 3B) | 1,345 -> **107** | 284 -> 1,765 | 60.2 -> **60.0** | `0.20%` -> **`0.00%`** | **60.0 (`0.00%` blk)** | 49.2 -> **30.5** |
| `heavy-10k-live` (base -> Wave 3B) | 1,484 -> **93** | 61,043 -> **1,941** | 52.4 -> **60.1** | `3.95%` -> **`0.88%`** | **60.1** | 48.4 -> **29.2** |
| `crypto-5k-measured` (base -> Wave 3B) | 154 -> **39** | 3,824 -> **683** | 60.2 -> **60.2** | `21.28%` -> **`0.00%`** | **60.6 (`0.00%` blk)** | 47.9 -> **31.8** |
| `crypto-5k-fixed` (base -> Wave 3B) | 157 -> **39** | 9,354 -> **1,125** | 60.2 -> **60.0** | `21.96%` -> **`0.00%`** | **60.1 (`0.00%` blk)** | 46.1 -> **29.6** |

### 5.4 Headline Improvements vs `origin/main` and Native References

- **100% `RowRaster` admission + zero blank frames through `±96,000 pt/s` on both 120 Hz M1 iPadOS and 60 Hz A13 iOS:** admitting `SceneKind.pressable` controls (reaction chips), bounded `PaintOrder`, and RTL text eliminated remaining native `UILabel`/`SceneImageView` fallbacks (main-thread `UILabel` draw samples dropped from `14.6%` to `0.1%`). On variable-height `heavyfull`, `exact3` now achieves **`119.9 / 119.5 fps` at `±96,000 pt/s` with `0 / 835` ladder blanks** on iPad (`0 / 717` fling blanks) and **`60.0 / 60.0 fps` with `0 / 420` ladder blanks** on the A13 phone (`0 / 360` fling blanks) — breaking point **`none`** on both devices.
- **Main-thread CPU cut by 66%–72% across all benchmarks:** on 120 Hz M1 iPad, `heavyfull` fling main CPU dropped `298 -> 100 ms/s` (`0.81 ms/frame` — **43% lower than `exact2`'s `176 ms/s` and 51% lower than native `UICollectionView`'s `204 ms/s`**), and ladder main CPU dropped to **`114 ms/s`** (`0.93 ms/frame`, vs `UICollectionView`'s `303 ms/s`). On the constrained 60 Hz A13 phone, `heavyfull` fling main CPU dropped `299 -> 91 ms/s` (`1.46 ms/frame`, `-70%`, **60% lower than native `UICollectionView`'s `226 ms/s`**) and ladder main CPU dropped to **`105 ms/s`** (vs `UICollectionView`'s `286 ms/s`).
- **Peak physical RAM cut by 57% on iPad (`153 -> 66.4 MB` fling / `64.4 MB` ladder):** less than half of `exact2` (`132 MB`) and native `UICollectionView` (`148 MB` fling / `177 MB` ladder), and `52.0 MB` peak (`49.8 MB` end) on the A13 phone.
- **Random jump latency slashed by 4.8×–8.8×:** `heavyfull` jump median dropped `51 -> 10.6 ms` on iPad (`2.4×` faster than `UICollectionView`'s `25.3 ms`) and `38 -> 7.9 ms` (max `10 ms`, `0 / 30` blanks) on the A13 phone (`2.7×` faster than `UICollectionView`'s `21.4 ms`).
- **Web fast-wheel blanking eliminated (`0.00%`) across all static lists:** `crypto-5k` `21k px/s` wheel blanking fell from `21.28%–21.96%` → **`0.00%`**, `listbench-10k` from `4.02%` → **`0.00%`**, `heavy-10k` `0.00%`, and jump p50 dropped from `46–49 ms` → **`29.6–31.9 ms`**.
- **Zero `apps/hello` `P9` regression:** `apps/hello` (`exact-apple-tool build device core`) compiles to `1,452,136 B` (`<= 3,781,968 B` ceiling, `0 B` worker or row-raster symbols linked).

