# LLP 1236: Text, layout, and 2D GPU rendering — structural state, gaps, and deferred scope

**Type:** Research
**Status:** Active, 2026-12-09
**Systems:** `engine/core`, `engine/core-layout`, `engine/core-plan`, `engine/core-link`, `scene`, `apple`, `apple/tool`, `android/hybrid`, `text/android`, `layout/block`, `layout/grid`, `layout/wpt`, `gpu/metal`, `gpu/painter`, `canvas-painter`
**Related:** LLP 0000, LLP 1172, LLP 1177.010, LLP 1186, LLP 1186.000, LLP 1186.003, LLP 1186.004, LLP 1186.005, LLP 1187, LLP 1187.002, LLP 1207, LLP 1221.000, LLP 1232, LLP 1232.002
**Scope:** Source-verified empirical audit of Exact 3's Tier-2 text pipeline, cross-host `EXGL` wire contract, held-out WPT CSS layout coverage and solvers, Metal indexed indirect draws, `gpu/painter`, and hub-file cap pressure at `c1b04100e`, framing sub-RFCs `LLP 1236.000` and `LLP 1236.001` and recording explicitly deferred slices.

## Summary

At `c1b04100e`, recent landings (`5fd53c536`, `2c5c064d3`, `5289efe7e`) closed the first major milestones across text and GPU rendering:

- **Tier-2 text & EXGL v3 (`5289efe7e`):** `exact-text`, `exact-text-coretext`, `exact-text-android`, automatic Apple build promotion (`apple/tool/src/selection.rs:1033`), `EXGL` v3 rich runs (per-run color and underline/line-through decorations), `GlyphTextView.swift`, Android `GlyphTextRenderer.kt`, and incremental CSS Grid patching (`layout/grid/src/simple_inline/patch.rs`) are landed on `main`.
- **Cross-executor GPU compute (`2c5c064d3`, `LLP 1232.002`):** Compute passes (`31..=37`), read-write storage bindings, mip views (`39`), `ReadBuffer` (`38`), and baked compute shaders execute across `gpu/metal`, `gpu/vulkan`, `gpu/wgpu`, and generator-gated `gpu/ring`.

Auditing the live tree at `c1b04100e` against `rules/RULES.md` (`§Scope`, `P9`, `P11`, `P12`, `P13`, `P15`), `rules/DEFERRED.md`, `LLP 1187`, and the `1,500`-line file cap separates **six actionable defects/gaps (G1–G6)** from **five deferred items (O1–O5)** that require their own prerequisites, measurements, or waivers.

## 1. Empirical Baseline (`c1b04100e`)

### 1.1 Governed Ceilings and File-Cap Saturation

Measured via `cargo test -p exact-governs --test pieces` and `wc -l` at `c1b04100e`:

| Piece | Governed Lines / Ceiling | Headroom | Saturated Hub Files (`>= 1,430` / `1,500` cap) |
|---|---:|---:|---|
| `apple` | `56,466 / 56,466` | `0` | `apple/tool/src/build/swift_hooks.rs` (`1,500`), `apple/tool/src/selection.rs` (`1,495`) |
| `engine` | `79,878 / 79,925` | `47` | `engine/core-plan/src/lib.rs` (`1,496`), `engine/core-layout/src/lib.rs` (`1,493`) |
| `layout` | `83,496 / 83,496` | `0` | `layout/grid/src/lib.rs` (`1,478`), `layout/block/src/lib.rs` (`1,474`) |
| `text` | `21,168 / 21,168` | `0` | — |
| `scene` | `11,808 / 11,808` | `0` | — |
| `android/hybrid` | `4,563 / 4,563` | `0` | `android/hybrid/src/jni.rs` (`1,473`), `android/hybrid/src/lib.rs` (`1,437`) |
| `gpu` | `43,012 / 47,725` | `4,713` | `gpu/metal/src/lib.rs` (`1,219`), `gpu/painter/src/gpu.rs` (`860`) |
| `canvas-painter` | `2,727 / 2,800` | `73` | `canvas-painter/src/translate.rs` (`1,467`) |

Six of the eight pieces sit at `0` lines of ceiling headroom, and `apple/tool/src/build/swift_hooks.rs` sits at exactly `1,500` lines.

### 1.2 Held-Out WPT CSS Layout Census (`c1b04100e`)

Running `exact-layout-wpt` against the pinned WPT checkout (`53850783968cb6d4de0d0c83dd27c7875caf2f8c`) and pinned headless Chromium `156.0.8078.4` (`800×600` viewport, zero scrollbars):

- **Baseline ledger (`layout/wpt/ledger.tsv`):** `1,056` selected → **`38` matched (`3.6%`)**, `0` differs, `1,018` unsupported, `0` refused, `0` trapped (`824` elements, `2,730` expectations).
- **Direct Chrome 156 triage of the `1,018` unsupported files:**
  - `355` overflow `800×600` in Chrome (excluded by the viewport no-scrollbar invariant).
  - `68` fail or do not complete offline in Chrome.
  - `595` pass in Chrome inside `800×600`:
    - `240` vertical writing modes (`vertical-rl`, `vertical-lr`, `sideways-*`; refused by `layout/api/src/style/admission.rs`),
    - `87` replaced/table/form elements (`img`, `canvas`, `table`, `svg`, `fieldset`, `input`, `button`, `select`, `video`),
    - `13` `subgrid` (deferred under `LLP 1186.000` S6),
    - `4` quirks mode / non-UTF-8 encoding,
    - `~251` horizontal CSS layout candidates blocked by declarative converter gaps, imperative/multi-phase `style-change.js` scripts, non-flex intrinsic keywords (refused by `layout/api/src/job.rs:749`), and two genuine solver defects (`layout/grid` empty-item baseline synthesis and `layout/block` float-run `max-content` width).

## 2. Actionable Defects and Architectural Gaps (G1–G6)

### G1. Parallel Tier-2 `override_driver` boot path skips Grid templates, Typography, and dynamic CSS math, and bypasses per-plan P9 solver selection (BLOCKING)

In `engine/core-plan/src/state.rs:1380-1398`, `override_driver` (used by every Tier-2 Apple and Android session) bypasses the plan's boot configuration chain:
- `links.styles.grid` (`grid.configure`) and `links.styles.typography` are never run on `override_driver`, causing any Tier-2 plan with `grid-template-columns` to fail with `CoreFault::MalformedStyle` (`engine/core-layout/src/convert.rs:215`).
- Under `DYNAMIC` links (`android/hybrid` non-`--core` and hostless tests), `links.layout` is `style::math::driver_all`, which calls `with_math(..., resolve)` (`engine/core-link/src/math.rs:36`); bypassing `links.layout` drops dynamic CSS math (`min`/`max`/`clamp`, `vw`/`vh`, segment `env()`) for Tier-2 dynamic sessions. (Note: plain `calc(% ± px)` and `env(safe-area-inset-*)` lower to `StyleValue::Calc` / `Inset` without `Math`; generated-product `StyleValue::Math` serialization is a separate pre-existing gap recorded in O5.)
- Both hosts construct `driver_all_with_inline` unconditionally (`apple/src/tier2_text.rs:73`, `android/hybrid/src/tier2_text.rs:62`), registering flex, grid, and table solvers even for block-only or row-only Tier-2 plans (`P9`). Because `CoreLayoutDriver::new` moves `SolverRegistry` into `LayoutJob` (`layout/api/src/job.rs:531`, where `registry` is `pub(crate)`), the solver set must be chosen *before* `CoreLayoutDriver::new` — via per-plan `driver_*_with_inline` constructors selected at emit time (`P18`) with a late-bound shaper attached before first flush — while `GridLink::configure`, dynamic `math`, and `typography` compose cleanly onto the constructed driver.
- `driver_all_with_inline` registers `table::register_grid_and_table` (`register_measured_grid`, `inline.rs:111`) instead of inline-capable `exact_layout_grid::register_grid`.
- `keeps_line_lengths` (`engine/core-layout/src/leaf.rs:388`) and `set_leaf_reservation` (`leaf.rs:544`) do not guard against `self.is_tier2_text(kind)`, overwriting Tier-2 text slots with measured leaves.
- `engine/core-link/src/style.rs` and `engine/core-plan/src/style_selection.rs` omit `TextWrapStyle`, so bound/computed `text-wrap` is not lowered on dynamic or generated paths.

### G2. Apple Tier-2 promotion, header selection, `GlyphTextView` scroll/interaction, and Stress Lab P9 isolation (BLOCKING)

Auditing `apple/tool/` and `apple/swift/GlyphTextView.swift` on `c1b04100e` reveals five concrete Apple Tier-2 defects:
1. **Header matrix fallthrough (`apple/tool/src/build/swift_hooks.rs:1190-1209`, `scene/build.rs:757-774`):** `scene_headers` selects `exact_scene::TIER2_HEADERS[0..4]` only when `tier2_text && !vectors && !images`, silently falling back to non-Tier-2 headers (missing `ExactSceneGlyphLines` / `.glyphlines`) when `images` is true, and `core_product::admit` (`apple/tool/src/build/core_product.rs:339-358`) refuses `rust-vectors*` catalogues for `Own::Tier2` (`vectors == true`).
2. **Duplicate promotion predicate (`P11`/`P18`):** `tier2_text_promotions` lives only in `apple/tool/src/selection.rs:1033`; Android cannot share it.
3. **Unconditional scroll-view clamping (`apple/swift/GlyphTextView.swift:721-733`):** `syncGlyphTextFace` walks up to the nearest `UIScrollView`, turns off horizontal bounce/scrollbars, and overwrites `contentSize.width = bounds.width` — corrupting any horizontal scroller or carousel containing Tier-2 text.
4. **Dead `GlyphTextView` gestures (`swift_hooks.rs:469`, `ApplierApply.swift:503`):** `isNonInteractiveTextView` returns `true` for `GlyphTextView`, so `ApplierApply.swift:503` sets `view.isUserInteractionEnabled = false`, disabling the long-press/tap selection gestures installed in `GlyphTextView.init`.
5. **Unisolated Stress Lab / `exact-text-typeset` in auto-promoted Tier-2 builds (`apple/Cargo.toml:17`, `apple/src/tier2_text.rs:15-693`):** Even when `tier2_stress_lab == false` (auto-promoted shipping apps), `apple/Cargo.toml`'s `tier2-text` feature unconditionally links `exact-text-typeset`, `CoreTextTypesetter`, the 9-script `SAMPLES` corpus, and the benchmark/stress FFI symbols (`P9`).

### G3. Android Tier-2 build, P9 DEX/runtime isolation, ProGuard, multi-window, face-table, and variable-font defects (MATERIAL)

Auditing `5289efe7e`'s Android Tier-2 wiring at `c1b04100e` reveals eight concrete defects:
1. **Tier-1 Android P9 violations:** `android/hybrid/build.sh` compiles `GlyphTextRenderer.kt` (`395` lines) and `Tier2Shaper.kt` (`234` lines) into every Tier-1 APK, `SceneNode` (`Scene.kt:146-147`) and `SceneState` (`Scene.kt:226, 702`) carry Tier-2 fields/maps/tail decoding unconditionally, and `ExactActivity.onConfigurationChanged` (`ExactActivity.kt:602-614`) unconditionally clears glyph caches and dispatches a JNI `invalidateTier2Env` call on every Tier-1 configuration change.
2. **No Tier-2 build selection in `android/hybrid/build.sh`:** `build.sh` has no `--tier2` / auto-detection wiring to pass `--features tier2-text --cfg exact_tier2_text`.
3. **R8 strips `Tier2Shaper` in release APKs:** `android/hybrid/app/proguard-rules.pro` lacks a `-keep` rule for `exact.android.Tier2Shaper`, causing release JNI lookup failure.
4. **Multi-window `createInApp` skips Tier-2 (`android/hybrid/src/jni.rs:1290-1350`, `android/hybrid/src/window.rs:61-95`):** `Native.createInApp` calls `Session::new_in_app`, which calls `engine.open` before returning and never installs Tier-2 on the `boot_in_app` engine.
5. **Hardcoded API 31 (`android/hybrid/src/tier2_text.rs:75`):** `install_jni` passes literal `31` instead of querying `android.os.Build$VERSION.SDK_INT`.
6. **256-face sentinel loop, missing incremental-mount `MASK_ALL`, and full face-table resends (`android/hybrid/src/tier2_text.rs:36-46, 104-150`):** `face_entries()` probes `0..256` and breaks on `SYSTEM_REGULAR_FACE` instead of reading `AndroidFonts::faces()`, resends all faces on every delta, and omits `mask == MASK_ALL` newly created nodes during incremental deltas.
7. **Variable-font axes lost (`Tier2Shaper.kt:102`, `GlyphTextRenderer.kt:175`):** Recording only `"$path#$ttcIndex"` drops `font.axes` (`wght`), rendering bold variable fonts at default weight.
8. **Missing `fontScale|locale` manifest flag, `drainOwner()`, `whole` face clear, and decode fallback (`AndroidManifest.xml:19`, `ExactActivity.kt:607`, `Scene.kt:300`, `ExactCanvasView.kt:492`).**

### G4. Four hand-written `EXGL` wire codecs with divergent truncation behavior (`P11`, `P15`) (MATERIAL)

`EXGL` v1–v3 is hand-written in four separate places: `engine/core-layout/src/inline.rs` (v3 encoder), `apple/src/tier2_text.rs` (v1 raw encoder), `apple/swift/GlyphTextView.swift` (v1–v3 decoder), and `android/hybrid/app/src/main/java/exact/android/GlyphTextRenderer.kt` (v1–v3 decoder). Both Swift (`GlyphTextView.swift:575`) and Kotlin (`GlyphTextRenderer.kt:269`) silently `break` on truncated lines/runs/glyphs instead of failing closed (`P13`), and there is no single table generating the Rust, Swift, and Kotlin codecs (`P15`).

### G5. Two genuine CSS solver bugs in `layout/grid` and `layout/block`, plus declarative WPT converter gaps (MATERIAL)

- **`layout/grid/src/lib.rs:622, 829, 917`:** Empty grid items omit CSS Box Alignment 3 §9.1 margin-box baseline synthesis (`f.baselines.first.unwrap_or(size)`), disagreeing with Chrome and `layout/flex`.
- **`layout/block/src/lib.rs:1267-1275` & `layout/block/src/inline.rs:970`:** Block intrinsic `max-content` width takes a per-child maximum over floats (`Phase::Intrinsic` at `:1040`) and evaluates inline runs independently (`inline.rs:972`), failing to accumulate adjacent sibling floats, adjacent independent formatting contexts (`separate(s)`), and adjacent inline content (`floats-in-inline-content-intrinsic-size-001.html`: `50px` left float + `30px` right float + `40px` text = `120px`), with side-aware clearance (`ClearSide::Left`/`Right`/`Both` via `clears()`).
- **`layout/wpt/tests/`:** Leaves purely declarative horizontal CSS tests unsupported (`grid-template-areas` via `GridLineNames::from_areas`, named grid lines via `GridLineNames`, flex-item `flex_item_keywords` already supported in `layout/api`, flex `justify-content: left|right`, flex `align-items`/`align-self` `self-start`/`self-end` already lowered in `parity/tests/suite/style.rs:569-605`, safe atomic-inline strut dominance, viewport units against `800×600`, CSS color functions, `z-index`, `scrollbar-gutter: stable` + `scrollbar-width: none`, and inner `overflow: auto` validated post-layout via `ScrollGeometry`).

### G6. Hub-file cap saturation (`1,467–1,500` lines) (MINOR / HYGIENE)

`apple/tool/src/build/swift_hooks.rs` (`1,500`), `engine/core-plan/src/lib.rs` (`1,496`), `apple/tool/src/selection.rs` (`1,495`), `engine/core-layout/src/lib.rs` (`1,493`), `layout/grid/src/lib.rs` (`1,478`), `layout/block/src/lib.rs` (`1,474`), and `android/hybrid/src/jni.rs` (`1,473`) sit right at the `1,500`-line hard cap. Changes must extract submodules cleanly.

## 3. Explicitly Deferred Opportunities (Not Built in LLP 1236)

Per `rules/RULES.md` §Scope, `rules/DEFERRED.md`, and `LLP 1187`, the following items are **deferred** rather than opened as unwaived slices:

- **O1. Metal `Command::DrawIndexedIndirect` (`LLP 1187` D2 line 119 & §6 Q7 line 345):** Metal's `drawIndexedPrimitives:indexType:indexBuffer:indexBufferOffset:indirectBuffer:indirectBufferOffset:` takes no index-buffer slice length, and Naga vertex pulling bounds attribute fetches after index lookup — not the index-buffer read itself. `LLP 1187` D2 explicitly withholds this command on Metal until a real index-fetch bound (e.g., a compute clamp pass clamping `indexStart + indexCount` against the bound `SetIndexBuffer` slice, verified on a slice smaller than its allocation) is designed and an in-tree game on Apple asks for it (zero games currently emit `DrawIndexedIndirect`).
- **O2. `gpu/painter` EXGL glyph atlas, GPU blur, and GPU clip masks (`rules/RULES.md` §Scope, `LLP 1187` D5 & §5, `LLP 1221.000`):** No shipping app or in-tree game currently links `exact-gpu-painter` or `exact-canvas-painter` (`RULES.md:11` bars opening a second fresh `gpu/` substrate slice until an in-tree game links and measures Slice 1 on hardware, absent a recorded trade or waiver). Additionally, `LLP 1187` §5 lists *"A persistent clip texture"* under **Not taken**, `gpu/painter/src/blur.rs` follows the pinned browser's hybrid kernel (exact Gaussian `< 2`, three box blurs `>= 2`, max-with-original `<= 0.5`), and any future GPU effects slice must widen `Painter::pipelines` beyond `u32`, separate `SCRATCH_TEXTURE` usage, and prove bounded cross-tile working sets + `<= 12 MiB` real Metal memory with both submissions held. (`gpu/measurements/painter/manifest.rs` receives only its 2-line pre-existing `workgroup_size: [0; 3]` build-hygiene fix.)
- **O3. Promoting `apps/shop` to Tier-2:** `apps/shop` is a beta-defining app (`rules/DEFERRED.md:11`) using `svg` icons (`vectors == true`, currently refused by `core_product::admit`), `line-clamp=2` (unwired in `engine/core-layout/src/inline.rs`), horizontal carousels, and a pinned web release byte archive (`web/tests/omitted-release/apps%2Fshop.json`). Flipping `apps/shop` onto Tier-2 is deferred to its own measurement-backed product slice once `vectors`, `line-clamp`, and physical-device iOS/Android size, launch, and scroll readings exist (`P16`).
- **O4. Non-flex CSS intrinsic keywords (`width: min-content | max-content | fit-content`), imperative/multi-phase `style-change.js` WPT scripts, `<br style="clear">` (unmodeled in `layout/block/src/inline.rs`), unknown grid line fallbacks (refused by `GridLineNames::resolve_edge`), vertical writing modes (`240` WPT files), CSS `subgrid` (`13` WPT files), and Direct3D 12:** Deferred per `LLP 1186.000` S6, `P11`, `W6`, and `rules/DEFERRED.md`. `layout/wpt` admits only features natively modeled by the production solvers.
- **O5. Generated-product `StyleValue::Math` immutable expression tables:** `engine/core-link/src/math.rs:19` currently interns `Dimension` trees into a process-local `LazyLock<Mutex<Vec<Dimension>>>` (`Math(id)`) filled by the runtime parser, while `exact-core-link::emit` prints only the numeric ID without emitting a per-product expression table (so generated core products only carry `Calc`/`Inset` today, not `min`/`max`/`clamp` or `vw`/`vh`). Serializing an immutable expression table in `exact-core-link::emit` is deferred to its own dedicated slice.

## 4. Sub-RFC Plan

| Sub-RFC | Title | Gaps Closed | Consumer & Verification | P9 Impact on `apps/hello` |
|---|---|---|---|---|
| `LLP 1236.000` | Single-chain Tier-2 boot, generated `EXGL` codecs, Apple Tier-2 fixes, and Android Tier-2 hardening | G1, G2, G3, G4, G6 | `apps/tier2-text` + Tier-2 grid + `calc(% ± px)` + `env(safe-area-inset-*)` + images fixture (hostless + Apple + Android); `hello`, `notes`, and `shop` unchanged | `0 B` |
| `LLP 1236.001` | Block/grid solver fixes and honest declarative WPT CSS layout coverage expansion | G5, G6 | Shipping `layout/block` & `layout/grid` solvers (`exact-layout-parity` + unit seeds) and held-out `layout/wpt` against pinned Chromium `156.0.8078.4` (`0 differs`) | `0 B` (`layout/wpt` is test-only; solver fixes are `~+40` lines in linked layout crates) |
