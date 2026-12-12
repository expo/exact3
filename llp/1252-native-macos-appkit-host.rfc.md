# LLP 1252: Native macOS AppKit host (`host/macos/`) — Performance-First Architecture and Staged Slices

**Type:** RFC
**Status:** Implemented (Slices 1a, 1b, 1c, 2, 3 hardware-verified on macOS), 2026-12-10
**Scope:** Bring native macOS AppKit `.app` builds (`aarch64-apple-darwin`) into Exact 3 under an explicit owner waiver of `rules/DEFERRED.md` §Platforms (lifting both the macOS app-host deferral and its "no check is added that only they read" clause for `host/macos/`), structured as a standalone workspace piece `host/macos/` (`exact-macos`) that reuses Exact 3's Darwin Rust runtime (`exact-apple-session`, `exact-apple-inputs`, `exact-apple-transport`, `exact-apple-shown`, `exact-core-engine`, `exact-scene`, `exact-text-coretext`, `LLP 1251.000` `Revision::replaces` row pairing) and UIKit-free Darwin Swift (`Scene.swift`, `ExglWire.swift`, `Clock.c`, `Carrier.swift`) via one shared Apple Core-product archive selector (`P11`), leaving iOS `apple/swift/` ratchets and `apps/hello` bytes at `+0 B` (`P9`). Fixes the live macOS `Table::GlyphLines` discriminant mismatch in `scene/tables/scene.json` + `scene/build.rs`, unifies colour-role emission behind an explicit product cfg (`exact_no_scene_colours`) + build-host `literal_colours` flag instead of `target_os == "ios"`, removes the `exact_core_product` `false` stub on `exact_session_scroll_quiet`, and enforces four structural AppKit performance invariants from day one across hardware-measured vertical slices (`1a` -> `1b` -> `1c` -> `2` -> `3`). Implementer: `apple` lane; shipping consumers: `apps/hello`, `apps/apple-appearance`, `apps/apple-text`, `apps/tier2-text`, `apps/notes`, `apps/shop`, and `apps/notebook` on macOS.
**Systems:** `host/macos/`, `scene/`, `engine/core-engine/`, `engine/core-link/`, `engine/core-plan/`, `apple/`, `cli/`, `toolchain/`
**Governs:** `host/macos/`, `scene/build.rs`, `engine/core-engine/build.rs`, `engine/core-engine/src/border.rs`, `engine/core-engine/src/publication.rs`, `engine/core-link/src/paint_values.rs`, `engine/core-link/src/style.rs`, `engine/core-plan/src/lib.rs`, `apple/inputs/entries.rs`, `apple/inputs/captured.rs`, `apple/tool/src/build/core_product.rs`, `cli/src/ops/release.rs`
**Related:** LLP 0000, LLP 1053.000, LLP 1059, LLP 1115, LLP 1115.002, LLP 1158.003, LLP 1172 (P1–P3, P9–P19), LLP 1172.002, LLP 1172.008.000, LLP 1172.017, LLP 1172.023.000, LLP 1177.010 (W1–W10), LLP 1185.003, LLP 1186.003, LLP 1190, LLP 1207 (D8, D9), LLP 1209.010 (D3), LLP 1212, LLP 1212.003, LLP 1236.000, LLP 1240.002, LLP 1240.003, LLP 1240.005, LLP 1242, LLP 1251.000

## Properties

| Id | Statement | Check | Status |
|---|---|---|---|
| `1252/ios-zero-cost-isolation` | `host/macos/` lives outside `apple/swift/` and outside `apple/`, leaving iOS `apple/ratchets.toml` (`applier_lines = 8500`, `swift_lines = 13500`), `apple/tests/source_contract.rs` preprocessor/seed ceilings (`568`/`53`/`240`), iOS `apps/hello` bytes (`apple/ledger.toml`), and Android `hello` at `+0 B`, with zero iOS resident cache-key invalidation on any subsequent edit under `host/macos/` (after the one-time key roll from joining root `Cargo.toml` and updating `scene/build.rs`) (D1). | `cargo test -p exact-apple-session --test source_contract` | holds |
| `1252/scene-abi-and-colour-alignment` | All non-`sparse_extension` tables (including `GlyphLines`) precede `sparse_extension` tables in `scene/tables/scene.json` (enforced by a `scene/build.rs` build assertion so Rust, Swift `Scene*.swift`, and Kotlin `SceneGenerated.kt` share identical `Table` and `Array` discriminants across every catalogue on `aarch64-apple-darwin` and Android), `Scene.swift` compiles cleanly under AppKit (`#if canImport(UIKit) ... #elseif canImport(AppKit) import AppKit ... #endif`), and literal-colour macOS products suppress `ColourRoles` consistently across both build-host emission (`literal_colours: bool` threaded through `exact_core_link::emit_for` and `tree_gaps`, failing closed on unlowered colour roles while leaving existing iOS `emit_native` output byte-identical) and target compilation (`--cfg exact_no_scene_colours`) (D2). | `cargo test -p exact-macos --test hostless scene_swift_table_and_array_ids_match_rust_and_compile_under_appkit_with_w1_seed` | holds |
| `1252/single-archive-shared-selector` | One shared Apple Core-product selector (reused by both `apple/tool` and `host/macos/`, `P11`) resolves `(target_triple, sdk, piece, catalogue, cfgs, scene_headers, links_bridge)` and links strictly **one** primary staticlib archive (`session`, `shown`, `inputs`, or `transport` — never two copies of `exact-apple-session`), wiring captured `exact_clock_shown_scroll_quiet` (`apple/inputs/captured.rs`) directly to `CoreEngine::scroll_quiet_interval` under `exact_core_product` (D1, D2). | `cargo test -p exact-macos --test hostless single_archive_recipe_selector_matches_plan_capabilities_and_no_std_hello` | holds |
| `1252/navigation-scroll` | A named primary scroll view keeps its first row and indicator clear of window chrome once. Its resting position reports zero (D3). | `cargo test -p exact-macos --test navigation_insets appkit_navigation_scroll_keeps_native_range_and_indicator_clearance` | holds |
| `1252/appkit-safe-area` | A cover window reports the content view’s safe area when the toolbar changes at fixed size (D3). | `cargo test -p exact-macos --test appkit_hardware appkit_reports_title_and_toolbar_bands_at_fixed_size` | holds |
| `1252/appkit-work-laws-and-input-safety` | The AppKit presenter enforces four structural performance and input invariants: (1) lazy `nextKeyView` rebuild hooked at AppKit's native traversal entry points (`NSWindow.selectKeyView(following:/preceding:)` / `selectNextKeyView` / `selectPreviousKeyView` with `autorecalculatesKeyViewLoop = false` and explicit `initialFirstResponder`, O(N) top-down inert propagation, zero rebuilds on non-Tab key turns); (2) zero per-node `NSTrackingArea`s and zero per-node `resetCursorRects()` overrides (one viewport-level tracking area with `.cursorUpdate` + published-snapshot hit-testing refreshed on mouse move, revision apply, and scroll rest); (3) synchronous owed-`focusout` flush at the single session input funnel before any subsequent key/pointer/IME/paste/shortcut input, plus AppKit field-editor (`currentEditor() as? NSTextView`) `hasMarkedText()` composition & selection fencing; and (4) layer-backed views (`wantsUpdateLayer = true`, zero `draw(_:)` bitmaps on uniform painted boxes) paired with `Revision::replaces` subtree recycling on both scroll and full-dataset swaps, verified by counted work laws at 8× size ratio (`W10`) and W1 seeded negative controls (D3). | `cargo test -p exact-macos --test hostless seeded_macos_swift_source_contract_enforces_perf_and_ownership_laws` | holds |
| `1252/slice1a-real-macos-bundle-and-floor` | `exact build macos` (preserving `--plan` side-effect-free classification and `operations.toml` output schema) produces an atomic, ad-hoc-signed `aarch64-apple-darwin` `.app` bundle for `apps/hello` (including `no_std` release link proof) and interactive Slice 1a apps (`apps/apple-appearance`, `apps/apple-text`), verified outside the process on macOS (`P16`), with packaged zip size, cold/warm launch (`exact_process_start` to first frame), and memory at rest recorded alongside a minimal AppKit floor binary (`host/macos/bench/floor.swift`, `LLP 1158.003`) before Slice 1b opens (D4, D5). | `cargo test -p exact-macos --test hostless seeded_manifest_and_plist_validation_refuses_bad_bounds_and_escapes_xml` | holds |
| `1252/mac-app-calls` | Each window owns one worker for TypeScript or a native store. Plans with neither require no application worker. | `cargo test -p exact-macos --test ibex` | holds |
| `1252/mac-worker-replies` | Only the window's engine owner can deliver a reply to Core. Bad bytecode signals launch failure. | `cargo test -p exact-apple-session --features ibex-carrier --test ibex_carrier mac_worker_wakes_the_owner_and_delivers_a_typed_reply` | holds |
| `1252/mac-list-worker` | Eligible release lists route input, publication and Ibex3 or native store replies through one engine worker by default (§8). | `cargo test -p exact-macos --test worker` | holds |
| `1252/mac-row-images` | Repeated list labels can share pixels while each view retains its own accessibility and selection state (§9). | `cargo test -p exact-macos --test appkit_hardware mail::ibex_mail_on_appkit -- --ignored` | holds |
| `1252/mac-list-refill` | A vertical worker list reports early to avoid repeated jumps, even inside a widened quiet interval, unless that interval covers the rest of the list in the direction of travel (§10). | `cargo test -p exact-macos --test appkit_hardware mail::ibex_mail_on_appkit -- --ignored` | holds |
| `1252/mac-scroll-order` | Only disjoint static rows can defer sorting during live worker scrolling. Settlement and accessibility queries restore document order (§11). | `cargo test -p exact-macos --test appkit_hardware mail::ibex_mail_on_appkit -- --ignored` | holds |

## Summary

Exact 3's Rust crates under `apple/` (all 16 root-workspace crates plus `apple/world` in `game/`), `text/coretext`, `scene/codegen_exgl.rs` (`ExglWire.swift`), `apple/swift/Clock.c`, and `apple/transport/Carrier.swift` already compile on `aarch64-apple-darwin`. `cli/tables/operations.toml:40,2169`, `cli/src/ops/release.rs:455`, and `toolchain/api/src/release_matrix.rs:144-150` already declare `"macos"` / `ReleasePlatform::Macos` (`HostBuildMode::LocalXcode`), and `apps/{hello,notes,notebook,apple-list,apple-text}/app.json` already define `host.macos.{minimumOS, window}`.

Bringing up a fast, native macOS AppKit host requires solving three concrete prerequisite seams before widening features:
1. **Fix two live Darwin ABI bugs in `scene/` and `engine/`:** On `target_os = "macos"`, `scene_colours()` (`scene/build.rs:754`) currently emits `ColourRoles` + 3 SDUI `sparse_extension` tables *before* `GlyphLines` in Rust (`scene/tables/scene.json:2836-2906`) while stripping them from `Scene.swift`, shifting `Table::GlyphLines` by `+4` between Rust and Swift and silently corrupting `exact_snapshot_row`/`exact_snapshot_side_text`; meanwhile `engine/core-engine/src/{border.rs,publication.rs}` and `engine/core-link/src/{style.rs,paint_values.rs}` emit `ColourRoles` whenever `not(target_os = "ios")`, which Swift has no reader for.
2. **Share one Apple Core-product archive selector (`P11`) and unmask `scroll_quiet`:** `exact-apple-session`, `exact-apple-shown`, `exact-apple-inputs`, and `exact-apple-transport` are mutually exclusive single-archive `staticlib` pieces (`apple/tool/src/build/swift_link.rs:370-397`), and `apple/inputs/{entries,captured}.rs` currently hardcode `scroll_quiet -> false` under `exact_core_product` even though `CoreEngine::scroll_quiet_interval` (`engine/core-engine/src/input.rs:984`) is implemented.
3. **Eliminate exact2's four measured AppKit host bottlenecks by construction (`D3`) and ship thin, hardware-measured vertical slices (`1a` -> `1b` -> `1c` -> `2` -> `3`, `W4`):** Slice 1a proves the builder, ABI lock, `no_std` `apps/hello`, interactive buttons/paint/layout, external `NSAccessibility`, and AppKit floor metrics on macOS hardware before Slice 1b adds virtualized list scrolling + `RowRecycle` + fields/IME + Tier-2 `EXGL` and Slice 1c adds HTTP transport + images + vectors (`apps/notes`, `apps/shop`).

## 1. Scope, Governance, and `rules/DEFERRED.md` Waiver

- **Waiver (`rules/DEFERRED.md` §Platforms, `LLP 1207` D8):** The project owner waived the macOS app-host deferral on 2026-12-10, explicitly lifting both (a) building the native macOS AppKit host and (b) the *"no check is added that only they read"* clause for `host/macos/` tests (`Windows`, `Linux` desktop, `watchOS`, and `tvOS` app hosts remain deferred). The waiver will be recorded in `rules/DEFERRED.md` and every `host/macos/` commit message.
- **Fresh-piece brief (`LLP 1177.010` W1–W4):**
  - **Workspace & owner:** Join `host/macos` (`exact-macos`) to root `Cargo.toml` `[workspace] members` (never `exclude`), add `[[owner]] path = "host/macos" owner = "apple"` to `owners.toml`, and add `[[piece]]` in `pieces.toml` in the same commit that introduces `host/macos/`:
    - `interface = "host/macos/src/lib.rs"` (`W3`, fixed first with host-neutral `MacosAppConfig`, `MacosBuildOptions`, `MacosProduct`, `build_app`),
    - `check = "cargo test -p exact-macos"`,
    - `seeded = "cargo test -p exact-macos seeded_"`,
    - Initial Slice 1a `ceiling = 3500` (tracked `.rs` + `.swift` non-test source lines under `host/macos/`, grown explicitly via `grow` pairs per slice `W2`).
  - **Gate vs. hardware units (`loop/tables/units/`):**
    - Blocking fast unit `loop/tables/units/macos-host.toml` (`gate = true`, runs on both macOS and Linux — gating `xcrun swift-format` checks under `#[cfg(target_os = "macos")]` just like `apple/tests/source_contract.rs:155`, and declaring every cross-package input path under `paths = [...]` per `loop/README.md:103-108`).
    - Hourly/manual hardware qualification unit `loop/tables/units/macos-host-appkit.toml` (`gate = false`, `platform = "macos"`) compiling, signing, launching, and verifying real `.app` bundles outside the process (`P16`).
  - **`Governs:` rule (`llp/AGENTS.md:15`):** `host/macos/` will be appended to `**Governs:**` in the same commit that adds tracked files under `host/macos/` (and this RFC gets its row in `llp/0000-exact3.explainer.md` immediately).
- **Distribution & `P18` note:** Slice 1 (`exact build macos`) uses `HostBuildMode::LocalXcode` (`toolchain/api/src/release_matrix.rs:144-150`) to compile per-plan `exact-apple-session` staticlibs via local Rust/Xcode for in-tree development and hardware measurement. Author-machine checkout-free distribution (`P18`, no `rustc` required on author machines) enters via prebuilt stampable macOS host packs (`macos-dev-host` on `exact_core_dynamic`, mirroring `LLP 1242` D2) in Slice 2 / `exact dev macos` and prebuilt macOS release catalogues in Slice 3 (`LLP 1209.010` D3).

## 2. Decisions (D1–D6)

### D1. Crate Boundary (`host/macos/`) & Shared Single-Archive Selector (`P9`, `P11`)

1. **Standalone `host/macos/` outside `apple/swift/`:**
   - Keeps `apple/swift/` completely untouched (`apple/ratchets.toml` `applier_lines = 8500` / `swift_lines = 13500`, `apple/tests/source_contract.rs` `<= 568` `#if`s, `<= 53` flags, `240` `seed_patches.json` anchors, and iOS `apps/hello` `apple/ledger.toml` all remain at `+0 B`).
   - Adding `"host/macos"` to root `Cargo.toml` and updating `scene/build.rs` triggers a one-time iOS resident cache-key roll (because `apple/tool/src/build/prebuilt.rs:465-468,639` hashes root `Cargo.toml`, `Cargo.lock`, and dependency roots); every subsequent edit inside `host/macos/` leaves the iOS resident and prebuilt catalogue keys completely untouched.
2. **One shared Core-product archive selector (`P11`):**
   - Expose the pure plan-to-archive selection logic from `apple/tool/src/build/{core_product,scene_headers,swift_hooks}.rs` (or a small shared crate/module `exact-apple-tool::core_recipe` used by both `apple/tool` and `host/macos/`, avoiding any second copy of catalogue/cfg/header/piece mapping):
     - Given `(plan, target_triple, development, options)`, returns:
       - **One** primary archive piece (`session`, `shown`, `inputs`, or `transport` — **strictly one `.a` per binary**, because `transport`, `shown`, and `inputs` each embed `exact-apple-session` and linking two causes duplicate `_exact_snapshot_*`/runtime symbols),
       - The exact `cargo rustc --release --lib --target <triple> --crate-type staticlib` flag tuple (`--cfg exact_core_product`, `EXACT_CORE_LINKS`, `--cfg exact_no_scene_colours`, plus plan-selected `exact_typography`, `exact_native`, `exact_scene_admission`, `exact_canvas_images`, `exact_vectors`, `exact_tier2_text` + `--features tier2-text`),
       - The matching generated `(Scene.h, Scene.swift)` pair (`scene_headers(...)`) and `ExglWire.swift` when `tier2_text`,
       - The matching C-ABI prefix (`exact_session_` for plain `session`/`transport`, `exact_clock_shown_` for `shown`/`inputs`) and generated `Links.swift` / `Bridge.h` shims so plain `press(session, target)` vs captured `press(session, target, authority, &queued)` never mismatch at link or call time.
   - **Minimal `hello` `no_std` proof:** When `!development && !images && !tier2 && !gestures && catalogue == "rust" && piece == "session"`, pass `--cfg exact_core_no_std` + `profile.release.panic="abort"` with deployment target `MACOSX_DEPLOYMENT_TARGET=14.0` (`arm64-apple-macos14.0` in `swiftc`) and link against `Links.swift`'s plain `exact_session_create` constructor (since `exact_core_no_std` omits `text.rs`/`window.rs`/`drive.rs`, `apple/src/lib.rs:27-50`).
   - **Style column:** Keep `Column::Web` (`apple/src/core_product.rs:37`) in Slice 1a for layout parity with existing Core link tests; evaluate `StyleColumn::Mac` explicitly in Slice 1b/2 when native Mac form controls enter.
3. **Unmask captured `scroll_quiet` under `exact_core_product`:**
   - Remove the `#[cfg(exact_core_product)] { false }` stub in `apple/inputs/captured.rs:525-529` (which exports `exact_clock_shown_scroll_quiet` on the `inputs` archive selected for scrolling/list apps, matching iOS `swift_link.rs:381-391`) and `apple/inputs/entries.rs:59-63`, forwarding directly to `e.engine.scroll_quiet_interval(node)` (`engine/core-engine/src/input.rs:984-999`). Quiet-band queries on macOS are strictly routed through captured `inputs` recipes (never expected on plain `session`/`transport` archives).
4. **Shared UIKit-free Darwin Swift:**
   - Reuse verbatim (declared in `loop/tables/units/macos-host.toml` `paths`): generated `Scene.h`, `Scene.swift`, `ExglWire.swift`, `apple/include/Session.h`, `apple/include/Clock.h`, `apple/swift/Clock.c`, and (in Slice 1c) `apple/transport/Carrier.h` + `apple/transport/Carrier.swift`.
   - Do **not** compile `SceneAccessibility.swift` (which hardcodes `import UIKit`, `scene/build.rs:406`) into `host/macos/`.
   - Do **not** string-slice `apple/image-pipeline/{ImageDecodeScheduler,ImageDiskCache}.swift`; in Slice 1c, extract their pure CoreGraphics/ImageIO core cleanly so both iOS and macOS share one tested implementation without breaking `apple/tests/source_contract.rs`.

### D2. `scene/` ABI Fix, Explicit `exact_scene_colours` Control, and Host Admission (`P11`, `P13`, `P15`)

1. **Make `Table` enum numbering catalogue-invariant across Rust, Swift, AND Kotlin (`scene/tables/scene.json` + `scene/build.rs`):**
   - Currently `scene/tables/scene.json:2836-2906` puts four `sparse_extension: true` tables (`ColourRoles`, `RowTemplate`, `RuntimeVector`, `VectorHitTarget`) **before** `GlyphLines` (non-sparse). On `target_os = "macos"`, `generate()` (`scene/build.rs:757-766`) writes `Scene*.swift` without sparse extensions (`SceneTable.glyphlines = 14` in base Tier-2) and overwrites `scene*.rs` with sparse extensions (`Table::GlyphLines = 18`), causing `exact_snapshot_row` and `exact_snapshot_side_text` to confuse `GlyphLines` with `ColourRoles`!
   - **Fix:** Move `GlyphLines` strictly before `ColourRoles` in `scene/tables/scene.json` so every non-`sparse_extension` table precedes every `sparse_extension` table in the single source of truth (`P15`), AND enforce an explicit assertion in `scene/build.rs` that no non-`sparse_extension` table ever follows a `sparse_extension` table. Because `codegen_kotlin::generate`, `generate_catalogue`, and `revision_arrays` all read the same ordered `table["tables"]`, Rust `Table`, Swift `SceneTable`, and Kotlin `SceneTable` (plus `ANDROID_CATALOGUE_FINGERPRINT`) stay 100% aligned across every catalogue and platform, while iOS discriminants remain completely unchanged!
   - Add a hostless ABI parity test verifying that every `SceneTable` and `SceneArray` constant in generated `Scene*.swift` (including Tier-2) matches `exact_scene::Table` and `exact_scene::Array`, plus a live `exact_snapshot_side_text` / `exact_snapshot_row` round-trip test for `GlyphLines` (with a W1 seeded discriminant shift that fails), and verify `scene/tests/kotlin_layout.rs` stays green.
2. **Unify `ColourRoles` suppression cleanly across build-host emission AND target compilation:**
   - **Target-compiled crates (`scene/`, `engine/core-engine/`, `engine/core-plan/`, `engine/core-link/` `dynamic()`):**
     - In `scene/build.rs:754-756`, let `scene_colours()` return `env::var("CARGO_CFG_TARGET_OS") != "ios" && env::var_os("CARGO_CFG_EXACT_NO_SCENE_COLOURS").is_none()`.
     - Migrate `engine/core-engine/src/border.rs` (`lines 87,120,128,148-178,358-368`) and `engine/core-engine/src/publication.rs` (`lines 1459-1489`) from `#[cfg(not(target_os = "ios"))]` to `#[cfg(not(any(target_os = "ios", exact_no_scene_colours)))]`.
     - Add `cfg(exact_no_scene_colours)` to `[lints.rust] unexpected_cfgs` (`check-cfg`) in `scene/build.rs`, `scene/Cargo.toml`, `scene/images/Cargo.toml`, `engine/core-engine/Cargo.toml`, `engine/core-plan/Cargo.toml`, and `engine/core-link/Cargo.toml`.
   - **Host-compiled per-app link emission (`exact_core_link::emit_native` / `emit_for`):**
     - Because `emit_native` runs on the macOS/Linux build host (not under the target's `build.rustflags`), thread an explicit `literal_colours: bool` parameter through `emit_native_with_colours` -> `emit_for` -> `Links::admit` (`tree_gaps` `role_paint = !literal_colours`), `style::parse`, and `paint_values::parse` (including vector `ColorValue::Role` at `paint_values.rs:63`).
     - Keep existing `emit_native(...)` passing `literal_colours = false` so existing iOS emitted `core-links.rs` output remains byte-identical (`P9`).
     - Pass `literal_colours = true` for literal-colour macOS Core products (and mirror via `#[cfg(not(any(target_os = "ios", exact_no_scene_colours)))]` in `exact_core_link::dynamic()` for Slice 1c's `exact_core_dynamic`): any unlowered platform colour role fails closed at build/admission time (`P13`), matching iOS literal-colour semantics with zero silent transparent drops. (Slice 1a apps `apps/hello`, `apps/apple-appearance`, and `apps/apple-text` author literal colours only.)
3. **AppKit `textDecoration` and `textAlignment` in `scene/build.rs:815,828,920`:**
   - Emit:
     ```swift
     #if canImport(UIKit)
     import UIKit
     #elseif canImport(AppKit)
     import AppKit
     #endif
     ```
     at the top of `Scene*.swift` (only when `textDecoration` / `textAlignment` are present, or unconditionally with `SceneRole.traits` staying `#if canImport(UIKit)`), and guard `textDecoration` and `textAlignment` with `#if canImport(UIKit) || canImport(AppKit)`.
4. **Decided host admission for Slice 1 (`Host::Uikit`, NOT `Host::Appkit` yet):**
   - **Decision:** Slice 1 keeps `Host::Uikit` for `presentable()`, `Scene.swift` tiers, and `scene/src/row_pairs.rs` (`Host::Uikit`). Adding `Host::Appkit` to `scene/tables/scene.json` requires authoring `"appkit"` tier/presentation/raise/role columns across 26 kinds, 80 roles, and 12 raising tables, and changing `apple/src/snapshot.rs` by `target_os` would break host-side UIKit refusal tests on macOS.
   - Instead, Slice 1 maps `Host::Uikit` tiers directly onto layer-backed AppKit `NSView`s with `wantsUpdateLayer = true` (zero `draw(_:)` backing bitmaps on uniform painted boxes, `D3.4`) and measures real view/layer counts and latency on macOS hardware first. If hardware measurement in Slice 1b shows AppKit `NSView` count in list rows is still a bottleneck after invariants 1–3 and `RowRecycle`, Slice 2 adds `"appkit"` properly to `scene/tables/scene.json` (with `Paint -> Layer`, generated AppKit tiers + `NSAccessibility` table + product-selected `Host::Appkit` in `row_pairs.rs` and `snapshot.rs`).

### D3. Performance-First AppKit Architecture & AppKit-Correct Mechanics

Every structural bottleneck observed in exact2's AppKit host is prevented by design while respecting AppKit's actual view, layer, responder, scrolling, and accessibility contracts:

1. **Lazy `nextKeyView` Tab-loop rebuild (hooked at AppKit's actual traversal entry points):**
   - Set `window.autorecalculatesKeyViewLoop = false` and set `window.initialFirstResponder = sessionView` at attach time so AppKit never builds an implicit loop on first key.
   - Mark `keyViewLoopDirty = true` **only** when a focusable node is added/removed/reordered or its `inert`/`disabled`/`focusable`/`modal` state changes (never on text, colour, or highlight edits).
   - Rebuild the closed `nextKeyView` cycle **only** when AppKit actually requests sequential focus traversal — overriding `NSWindow.selectKeyView(following:)`, `NSWindow.selectKeyView(preceding:)`, `selectNextKeyView(_:)`, and `selectPreviousKeyView(_:)` (covering `Tab`, `⇧Tab`, field-editor `insertTab:`, Full Keyboard Access, and VoiceOver traversal — not just `SessionView.keyDown`!).
   - Walk the snapshot's modal-aware reading order (`exact_snapshot_order`, `scene/src/read.rs:316` — which already handles open modal sheets escaping inert ancestors!) once top-down, carrying `inert`/`hidden` in O(N) with zero ancestor re-walks.
   - **Work law (`W10`):** Non-Tab key turns (`j`, `k`, `x`, `F13`, typing) execute **`0`** key-view-loop visits (`keyLoopRebuilds == 0`), verified by a counted test at 100 and 1,000 rows.

2. **Zero per-node `NSTrackingArea`s and zero per-node `resetCursorRects()` overrides:**
   - No child `NSView` in `host/macos/swift/` ever overrides `resetCursorRects()` or calls `addTrackingArea(_:)`.
   - `SessionView` installs **exactly one** viewport-level `NSTrackingArea` with `[.mouseMoved, .mouseEnteredAndExited, .cursorUpdate, .activeInKeyWindow, .inVisibleRect]`, and implements `cursorUpdate(with:)` so AppKit and native text fields never silently clobber cursors after menus/drags.
   - Pointer hover (`SceneNativeEvent.hoverenter`/`hoverleave`) and `NSCursor` (`.arrow`, `.pointingHand`, `.iBeam`) resolve from one hit-test against the published `Snapshot` (accumulating scroll offsets, ancestor clips, and paint order — exposing a clean FFI helper over `Snapshot::hit` / hover-target query in `apple/src/snapshot.rs` so geometry hit-testing stays single-source in Rust, `P11`!).
   - Re-evaluate the resting pointer target after (a) mouse move (throttled to display refresh), (b) revision apply under a stationary pointer, and (c) scroll end / 100 ms scroll rest.
   - **Work law (`W10`):** Total live `NSTrackingArea`s owned by `SessionView`'s subtree stays constant (`1`) as mounted rows grow 8× (`100 -> 800` / `1,000` rows), verified by a runtime counter + W1 seed.

3. **Single-owner session serialization, synchronous `focusout` enqueue, and field-editor IME fencing:**
   - **One owner thread (main thread in Slice 1, matching iOS `SessionView`):** All `exact_session_*`, `exact_carrier_*`, `exact_session_font_ref`, scroll reports, and input posts run strictly on the main actor / main `DispatchQueue` (with `URLCarrier`'s `wire` queue performing network I/O asynchronously and posting completions back onto the main queue — never concurrently touching the session handle, `P2`/`P12`).
   - **Synchronous owed-`focusout` flush at the input funnel:** Any pending `focusout` (distinct from `windowDidResignKey`, which updates key-window visual state without blurring the field's logical focus!) is flushed onto the session input queue synchronously at the single `deliverInput(...)` funnel before *any* key, mouse, `performKeyEquivalent`, IME `insertText`, or Edit-menu Paste input — without synchronously blocking on an engine round-trip (`P2`).
   - **AppKit field-editor IME fencing:** Because an active `NSTextField` delegates typing to `window.fieldEditor(true, for: field)` (`field.currentEditor() as? NSTextView`), Slice 1b's `SceneField` checks `editor.hasMarkedText()` on `currentEditor()`, holds programmatic `stringValue` writes in `pendingValue` while composing (and preserves `editor.selectedRange` across echoing revisions), and calls `editor.inputContext?.discardMarkedText()` before `editor.unmarkText()` when committing composition on chords or blur.
   - **Keyboard & shortcuts:** In Slice 1a/1b, standard `App` (`⌘Q`), `Edit` (`⌘A/X/C/V/Z`), and `Window` (`⌘W/M`) commands use AppKit's native responder-chain `NSMenuItemValidation` (automatically reflecting active text selection and key-window state without needing a revision). Authored Contract shortcuts + custom top-level menus enter in Slice 2 alongside a typed `scene.json` projection (no dead shortcut code in Slice 1, `P9`), answered in O(1) from a root `[KeyChord: [UInt32]]` map inside `SessionView.performKeyEquivalent(with:)` before AppKit walks the view tree.

4. **Layer-backed bitmap-free AppKit views + `Revision::replaces` recycling + responsive scrolling safety:**
   - **AppKit-safe layer model (Slice 1):** Every materialized node is a flipped (`isFlipped = true`), layer-backed `NSView` (`wantsLayer = true`, `layerContentsRedrawPolicy = .onSetNeedsDisplay`). Non-custom uniform boxes (`Paint` with uniform background/border/continuous corner radius/opacity) override `wantsUpdateLayer -> true` and configure `layer.backgroundColor`, `layer.borderWidth`, `layer.borderColor`, `layer.cornerRadius`, `layer.cornerCurve = .continuous`, and `layer.maskedCorners` inside `CATransaction.setDisableActions(true)` without implementing `draw(_:)` (avoiding `CGContext` backing bitmaps on ordinary boxes while keeping native `NSView` subviews, z-ordering, hit-testing, and `NSAccessibility` 100% AppKit-compliant!). Per-side borders / uneven radii use `CAShapeLayer` or a dedicated `draw(_:)` subclass.
   - **Dynamic macOS environment updates:** Handle `viewDidChangeBackingProperties()` (updating `contentsScale` on every view/shape/text layer across Retina/non-Retina displays) and `viewDidChangeEffectiveAppearance()` (re-resolving `CGColor` light/dark pairs and accent colours on Dark Mode switches without an engine turn!).
   - **`RowRecycle` (`Revision::replaces`, `LLP 1251.000`):** On incremental non-whole revisions with `replaces` under a retained list parent (excluding `Kind::Field` rows per `scene/tables/scene.json`), detach, reset (`control`, `image`, `scroll`, `text`, `hover`, `accessibility`), and adopt existing `NSView` subtrees directly so steady-state warmed row replacements create `0` new `NSView`s (`created == 0` for compatible warmed rows on both scroll and full-dataset swap).
   - **Responsive scrolling + `scroll_quiet` safety (Slice 1b):** `SceneScrollView: NSScrollView` sets `isCompatibleWithResponsiveScrolling = true` and **never** reads `exact_snapshot_*` FFI from any `draw(_:)` or `prepareContent(in:)` background tile call (every text/shape view snapshots immutable Swift/CoreText data on the main thread during `apply`). Wheel routing latches at gesture start (`event.phase == .began`) with a per-event fallback for phase-less mice; scroll reports coalesce once per `CFRunLoopActivity.beforeWaiting`, cache `(revision, bounds, lo, hi)` from `exact_session_scroll_quiet` (unmasked by D1.3!), clamp rubber-band overscroll offsets, and flush final settled offsets on `NSScrollView.didEndLiveScrollNotification` and scrollbar knob-drag end. A mounted list reports its first nonempty viewport and subsequent viewport size changes even at offset zero, so the initial item count cannot leave a tall window partly empty.
   - **AppKit defaults (`plist.rs` & `App.swift`):** Default `window.isRestorable = false` unless restoration is requested, and support `NSAutoFillRequiresTextContentTypeForOneTimeCodeOnMac` (setting explicit `NSTextContentType` when authored; treated as a hypothesis to verify on hardware during Slice 1b focus benchmarks).

#### Content under window chrome

For a session with `viewport-fit`, map cover to the window’s `.fullSizeContentView` style. Read the effective fit on startup and after a whole revision or a change to the viewport table, including removal. Suppress synchronous layout reports while AppKit changes the style.

The session view supplies all four edges from `NSView.safeAreaInsets`. Observe changes to schedule layout even when the bounds stay fixed. At startup and during layout, send size, font and edges together through the session’s `resize_with_insets` entry point. Skip a sample equal to the last accepted one. A refused sample remains eligible for retry. Open once the first report succeeds. Resample before leaving layout if opening first reveals cover. This lets content such as the shop header use `env(safe-area-inset-top)` without measuring a title bar or toolbar.

Plans without viewport support and the size-only local origin archive retain the size callback. They install no observer.

#### Navigation scrolling

Use the route’s published `navigationScroll` target as the primary scroll view. In a viewport session AppKit adjusts that view’s content insets automatically. Other scroll views keep their existing placement, including documents that pad a child explicitly. When the primary view itself pays part of an edge in document padding (LLP 1245.000 S3), use its current `safeAreaInsets` minus that part for content. Add the credited part to `scrollerInsets` so the scrollbar clears the entire band. Restore automatic adjustment when the credit disappears. Revoke the binding on reuse or a change of target.

The clip view owns the legal bounds. Its resting origin includes negative leading insets. Report and snap in distances from that origin. Translate back on scripted scrolls and snap settlement. Preserve native elastic scrolling and use the clip view’s own constraint when the document shrinks. When the same revision changes document size and inset credit, restore the previous distance from the resting origin within the final range. Keep a pinned end attached.

### D4. Staged Vertical Slices (`W4`, Hardware-Measured Between Every Slice)

#### Slice 1a (Immediate First Implementation & Hardware Measurement Gate)
- **Objective:** One thin, rock-solid end-to-end native macOS `.app` pipeline (`exact build macos`) + ABI lock + `no_std` `apps/hello` + interactive paint/button/text app + external `NSAccessibility` + `LLP 1158.003` floor benchmark.
- **Deliverables:**
  1. `scene/build.rs` `Table` sparse-extension partitioning + `#if canImport(UIKit) ... #elseif canImport(AppKit) import AppKit` for `textDecoration`/`textAlignment` + `exact_no_scene_colours` unified across `scene/`, `engine/core-engine/`, `engine/core-link/`, and `engine/core-plan/` + ABI parity test (including `GlyphLines`).
  2. Shared Core-product recipe selector (`apple/tool` + `host/macos`, single archive per binary) + unmask `exact_session_scroll_quiet` under `exact_core_product` in `apple/inputs/{entries,captured}.rs`.
  3. `host/macos/` workspace crate (`exact-macos`), `owners.toml`, `pieces.toml` (ceiling 3,500), `loop/tables/units/macos-host.toml` (fast blocking unit, Linux-safe), `loop/tables/units/macos-host-appkit.toml` (`gate = false`, macOS hardware suite), `rules/DEFERRED.md` waiver, and `llp/0000-exact3.explainer.md` row.
  4. Core AppKit presenter in `host/macos/swift/`: `App.swift` (`NSApplicationDelegate`, `NSWindow` from `app.json` with safe defaults when `host.macos` is omitted, minimal `App`/`Edit`/`Window` `NSMenu`, key-window tracking), `SessionView.swift` (flipped layer-backed root, single `NSTrackingArea` + `cursorUpdate`, session lifecycle + one-in-flight `take`/`acknowledge`/`refuse`), `Snapshot.swift`, `Applier.swift` (layer-backed `wantsUpdateLayer` box/paint/border/radius/opacity/clipping, basic flipped `NSScrollView` presentation + content extent + snap alignment for `Kind::Scroll` in `apps/apple-appearance` and `apps/apple-text`, `PixelGrid` 1/64-pt snapping, `viewDidChangeBackingProperties`/`viewDidChangeEffectiveAppearance`, write-diffed `NSAccessibility`), `Text.swift` (CoreText `CTLine` rendering + styled `ExactStyledMeasure` + `AsciiGlyphTable`), `Controls.swift` (`Pressable`/`Button` + SF Symbols), `Input.swift` (lazy `NSWindow` key-view-loop traversal hook, synchronous owed-`focusout` flush at input funnel, snapshot pointer hit-test + hover/cursor).
  5. `exact build macos` wired in `cli/src/ops/release.rs` (using current working directory like `build ios`, preserving `--plan` dry-run classification, `--out`, `--unsigned`, `--release`, and `operations.toml` output schema) + `exact setup` macOS SDK/arch probe.
  6. Minimal AppKit floor app (`host/macos/bench/floor.swift`) + outside-process macOS verification harness (`P16`: launch `.app`, verify window frame, screenshot pixels, scroll, and external `AXUIElement` accessibility tree).
  7. **Measured Slice 1a Apps:** `apps/hello` (release `no_std` + dev), `apps/apple-appearance` (interactive buttons, opacity, `pointer-events: none/auto`, disabled states, horizontal scroll container, zero network), and `apps/apple-text` (styled typography + horizontal scroll strip).

#### Slice 1b (Opens Only After Slice 1a Hardware Measurements Pass)
- **Deliverables:**
  1. Virtualized list scrolling & recycling (`Scroll.swift` + `RowRecycle.swift`): upgrade `SceneScrollView` with latched wheel routing (`overscroll-behavior`/chaining), `exact_clock_shown_scroll_quiet` quiet-band caching, live-scroll end / knob-drag flush, and `Revision::replaces` subtree adoption & resets for scroll + dataset swap.
  2. `Field.swift`: single-line `NSTextField` / `NSSecureTextField` and multiline `NSTextView` with field-editor `hasMarkedText()` / `pendingValue` / `discardMarkedText()` IME fencing, selection preservation, and undo/spellcheck policy.
  3. Tier-2 `EXGL` text (`ExglWire.swift` + AppKit `GlyphTextView` using `exact_session_font_ref` + `CTFontDrawGlyphs`, cluster hit-testing, BiDi selection, Copy/Select All).
  4. Dedicated local 100-row & 10,000-row virtualized list benchmark fixture with `j`/`k` cursor move, `F13` post-commit unhandled key, `Tab` full-dataset swap, field typing, and 120 Hz wheel stream — measuring median & p95 turn time, missed 8.33 ms (120 Hz) frames, created views/layers, `NSTrackingArea` count, and key-loop rebuild count at 8× size scaling (`W10`).
  5. **Measured Slice 1b Apps:** `apps/tier2-text` (with fallback default window config) and the 100 / 10,000-row list benchmark fixture.

#### Slice 1c (Opens Only After Slice 1b Hardware Measurements Pass)
- **Deliverables:**
  1. Async HTTP transport via reused `apple/transport/Carrier.swift` + `EXLS`/`EXKP` kept answers (single `transport`/`inputs` archive).
  2. Shared CoreGraphics/ImageIO `ImageDiskCache` / `ImageDecodeScheduler` core (cleanly factored out of `apple/image-pipeline/` without touching `apple/swift/`), `CGImage` image layers + `exact_session_image_sizes` intrinsic sizing, `SceneVectorLayer` (`exact_vector::bake`), and route `Entry` stack/tab switching.
  3. `exact dev macos` (`MacosRunner` backed by a fast-reloading dynamic-core macOS host so `.contract` edits do not trigger a fat-LTO Rust relink, updating `cli/tables/operations.toml`, `help_bytes`, and `cli/REFERENCE.md`).
  4. **Measured Slice 1c Apps:** `apps/apple-list` (against local fixture server), `apps/notes`, and `apps/shop`.

#### Slice 2 (Post-Slice-1) — `LLP 1115.002` Native Mac Structure & Local Origin
- Typed `NSMenu` bar projection (custom top-level menus, separators, ordering, tooltips, `NSMenuItemValidation`, checkmarks, O(1) `[KeyChord: [UInt32]]` root `performKeyEquivalent` map), context menus, `NSPopover`, `NSAlert`, `NSWindow.beginSheet` (`SheetTransitions`), multi-window `NSWindow` over `apple/src/window.rs` (`ExactApp`), `NSSplitViewController`, `window-controls-overlay`, `NSGlassEffectView`/`NSVisualEffectView` (`LLP 1053.000`), `apps/notebook` + `apps/notebook-auth` (`exact-apple-origin` + Keychain), `session/macos` CLI host (`exact open macos /`), and `Host::Appkit` (`Paint -> Layer`) if Slice 1b measurements show per-row `NSView` overhead warrants it.

#### Slice 3 (1.0 GA) — Desktop Packages, Drag-and-Drop, Worlds & Notarized Packaging
- Host-carrier AppKit drag-and-drop (`NSDraggingDestination`/`NSDraggingSource`), `@exact/desktop-{window,shell,update}` + `@exact/global-shortcuts`, embedded Metal worlds (`apple/world`), `AVPlayerLayer` `<video>`, `NSTableView` semantic tables, and hardened-runtime signed/notarized `.app`/`.dmg` + digest-keyed symbol archives (`LLP 1209.004`).

### D5. Verification, W1 Seeded Negative Controls, and Measurement Protocol

1. **Fast blocking gate unit (`cargo test -p exact-macos`, runs on macOS and Linux):**
   - **ABI parity test + W1 seed:** parses every `SceneTable` and `SceneArray` constant across generated `Scene*.swift` catalogues (including Tier-2) and asserts exact equality with Rust `exact_scene::Table` and `exact_scene::Array`, plus live `exact_snapshot_row` / `exact_snapshot_side_text` round-trip for `GlyphLines`; W1 seed shifting `GlyphLines` by `+1` fails.
   - **Source-contract tests + W1 seeds (`host/macos/swift/`):** `<= 1500` lines/file, `xcrun swift-format` clean (gated on `#[cfg(target_os = "macos")]`), zero `static var` (`P12`), zero `resetCursorRects` overrides, at most 1 `NSTrackingArea` construction site (only in `SessionView.swift`), and zero `syncKeyViewLoop` calls from `keyDown`; each backed by a W1 seeded mutation that fails.
   - **Manifest & plist tests + W1 seeds:** validates `app.json` `host.macos` parsing, default window synthesis when `host.macos` is absent, XML escaping, `NSAutoFillRequiresTextContentTypeForOneTimeCodeOnMac`, and refusal of non-positive window dimensions.
   - **Recipe selector tests:** verifies single-archive selection (never links two `staticlib` archives), `exact_no_scene_colours` propagation, `exact_core_no_std` selection for release `hello`, and matching `Links.swift` constructor/prefix pairing.
2. **macOS hardware qualification (`macos-host-appkit`, run manually per slice before opening the next slice):**
   - **Slice 1a:** Build, sign, launch, and inspect `apps/hello` (release `no_std` + dev), `apps/apple-appearance`, and `apps/apple-text` from outside the process (`AXUIElement` roles/labels + screenshot capture + click verification). Record in §3: stripped binary size, zipped `.app` size, cold & warm launch (`exact_process_start` to first presented frame), and `footprint` / RSS at 3 s and 30 s beside `host/macos/bench/floor.swift` (`LLP 1158.003`), plus `nm` verification that `apps/hello` links zero `URLCarrier`/`GlyphTextView`/`row_pairs` symbols.
   - **Slice 1b:** Measure 100-row vs 10,000-row virtualized list key latency (`F13` post-commit, `j`/`k`, `Tab` swap, field typing: median, p95, missed 8.33 ms frames) and 120 Hz wheel scrolling (live `NSTrackingArea` count = 1, key-loop rebuilds on non-Tab keys = 0, quiet-interval suppressed wake count, warmed `created == 0` recycled row views/layers).

### D6. App calls in a Mac window

For an ordinary plan, `exact check macos`, `exact dev macos` and
`exact build macos` use the shared TypeScript build in LLP 1207. The entry
point is `app.ts`. It can import local modules, types from `./app.contract`
and shared packages. Each package resolves from the nearest `node_modules`
directory containing it in the app or an ancestor. Strict type checking and named exports cover the TypeScript
sources in the plan. The builder compiles the bundle to Ibex3 bytecode,
puts `app.ibc` beside `plan.bin` and links the VM into the Core archive.
The compiler stays in the build tool. The delegate pins the plan and
bytecode together at launch so new windows use the same generation.
LLP 1258.002 covers signed updates.

The build reads the pinned tools in `EXACT_TS_TOOLS_DIR` or the shared
`exact/ts-tools/esbuild-0.28.2-tsc-7.0.2` cache. On Apple Silicon macOS,
these commands populate an empty cache from the platform packages.

```sh
root="${XDG_CACHE_HOME:-$HOME/.cache}/exact/ts-tools/esbuild-0.28.2-tsc-7.0.2"
npm install --prefix "$root" --ignore-scripts --no-audit --no-fund --save-exact \
  @esbuild/darwin-arm64@0.28.2 @typescript/typescript-darwin-arm64@7.0.2
cp -R "$root/node_modules/@esbuild/darwin-arm64/bin" "$root/bin"
cp -R "$root/node_modules/@typescript/typescript-darwin-arm64/lib" "$root/lib"
```

A trusted local app that sets `host.macos.store` to true compiles its
`store.rs` into the archive. Each window opens one `Store::open(PathBuf)`
under its bundle identifier in Application Support. It invokes
`Store::call(&str, &[u8]) -> Reply` with encoded plan values. With only a
store, all ordinary app calls go to the store. With both a store and
`app.ts`, `host.macos.storeSources` must name a nonempty, distinct, proper
subset of the app's sources. These names are fixed in the archive. All
remaining app sources must have exactly one TypeScript export. An error
never retries through the other provider. Origin collections use a separate
archive. A standalone `rust.module` does not provide a Mac call handler.

The window hands off one owned batch at a time. Typing and navigation may
invalidate a ticket before its reply arrives. Core decides whether the
ticket is current. The engine owner handles delivery, turn settlement and
clock rearming. Section 8 defines which windows use the engine worker.
A closed window discards pending wakes and releases the session after the
active turn returns. File I/O and JS execution never borrow an AppKit
object or a live session on the worker.

The Fieldbook editor is keyed by note id. Equal text in two notes must
still have distinct undo histories. The active row carries its pressed state
to the table described in LLP 1115.002. Fieldbook uses TypeScript for
writing statistics and six native calls for persistence and sync (LLP 1254).
A failed bytecode load reports a delivery refusal while the store remains
available. Marked text delays refresh until composition ends so a pending
edit keeps its original revision. A window with an active edit or save
cannot discard a draft until that work settles. After all dirty windows
confirm discard, each native `discardDraft` worker acknowledges deletion
asynchronously. A cancelled review leaves the drafts intact. The Mac `fieldbook` and `ibex` tests exercise
the routing, stale replies, imports and strict type checks.

## 3. Non-Goals (Slice 1a)

- Do **not** fork `CoreEngine`, `exact-scene`, or `exact-apple-session` for macOS (`P11`).
- Do **not** add `#if os(macOS)` branches inside `apple/swift/` or raise `apple/ratchets.toml` (`P9`).
- Do **not** add `Host::Appkit` to `scene/tables/scene.json` before Slice 1a/1b hardware measurements confirm whether `wantsUpdateLayer` `NSView`s need `CALayer`-only box promotion.
- Do **not** pull `apps/shop` HTTP/images/vectors, `exact dev macos`, or `NSMenu` authored-shortcut projection into Slice 1a (`W4`).

## 4. Slice 1a Hardware Measurements (2026-12-10, `aarch64-apple-darwin`)

Measured via `cargo test -p exact-macos --test appkit_hardware -- --ignored --nocapture --test-threads=1` on Apple Silicon macOS (release builds, `strip -x`, ad-hoc signed, `ditto -c -k` zipped `.app`, `exact_process_start()` to first presented frame):

| App | Piece / Catalogue | `no_std` | Stripped Exec | Zipped `.app` | Cold Launch | Warm Launch | RSS @ 3 s | Footprint @ 3 s | Live `NSTrackingArea`s | Key-Loop Rebuilds on Boot |
|---|---|---|---:|---:|---:|---:|---:|---:|---:|---:|
| **AppKit Floor (`floor.swift`)** | — | — | `77,472 B` | `15,534 B` | `169.0 ms` | `121.1 ms` | `78.9 MB` | `21.0 MB` | — | — |
| **`apps/hello`** | `session` / `rust` | `true` | `1,477,968 B` | `806,690 B` | `261.8 ms` | **`109.7 ms`** | `86.9 MB` | **`21.0 MB`** | **`1`** | **`0`** |
| **`apps/apple-appearance`** | `inputs` / `rust-native` | `false` | `3,262,176 B` | — | — | `192.6 ms` | — | — | **`1`** (19 views) | **`0`** |
| **`apps/apple-text`** | `inputs` / `rust-native` | `false` | `3,245,552 B` | — | — | `267.2 ms` | — | — | **`1`** (18 views) | **`0`** |

- **`P9` symbol audit on `apps/hello`:** `nm` confirmed zero `URLCarrier`, `GlyphTextView`, `row_pairs`, or `collect_from_revision` symbols linked.
- **`apps/hello` parity vs AppKit Floor:** identical physical memory footprint at rest (`21.0 MB` vs `21.0 MB`), faster warm launch (`109.7 ms` vs `121.1 ms`), `807 KB` zipped `.app` bundle, `1` live `NSTrackingArea` across all mounted views, and `0` eager key-view-loop rebuilds.

## 5. Slices 1b, 1c, 2 & 3 Hardware Measurements (2026-12-10, `aarch64-apple-darwin`)

Measured via `cargo test --locked -p exact-macos --test appkit_hardware -- --ignored --nocapture --test-threads=1` on Apple Silicon macOS:

| Slice | Target / Workload | Stripped Exec | Key Hardware Verification Metrics | `NSTrackingArea`s | Key-Loop Rebuilds |
|---|---|---:|---|---:|---:|
| **Slice 1b** | **`apps/tier2-text`** (9 scripts, EXGL v3 auto-promoted) | `3,472,528 B` | `35` `MacGlyphTextView`s mounted; warm launch `264.2 ms`; `1` Tab rebuild | **`1`** | `1` (after 1 Tab) |
| **Slice 1b** | **`apps/apple-fields`** (`SceneTextField`, placeholder hints, IME fencing) | `3,353,248 B` | `2` `SceneTextField`s mounted; 2 stage presses (`0.125 ms` median); warm `259.9 ms` | **`1`** | **`0`** |
| **Slice 1b** | **1,000-row virtualized list benchmark** (40 cursor moves + scroll + dataset swap) | `3,532,336 B` | **`0.075 ms`** median turn, **`2.577 ms`** p95 (`< 8.33 ms` 120 Hz budget), `4` quiet-band skips, **`148`** views recycled (`RowRecycle`), `121` created | **`1`** | **`0`** |
| **Slice 1c** | **`apps/apple-vectors`** (baked `vectors.bin` + `CAShapeLayer`) | `3,432,736 B` | `13` `SceneVectorView`s mounted, live stroke press updated, warm `195.0 ms` | **`1`** | **`0`** |
| **Slice 1c** | **Native images** (SF Symbol + bundled PNG + `contain`/`cover` + tint) | `3,037,072 B` | `3` `SceneImageView`s mounted, live tint toggle, warm `197.9 ms` | **`1`** | **`0`** |
| **Slice 1c** | **`apps/notes`** (live `URLCarrier` HTTP + router) | `6,608,288 B` (dev) | Fetched & rendered live loopback notes `["Alpha note", "Beta note"]` | **`1`** | **`0`** |
| **Slice 1c** | **Stampable dynamic-core `exact dev macos` host** | `10,253,072 B` (dev) | Warm re-stamp of `apps/apple-vectors` in **`23.0 ms`** (`28` views rendered) | **`1`** | **`0`** |
| **Slice 2** | **`apps/notebook`** (`exact-apple-origin` + `MacOriginStartup`) | `5,626,656 B` | Embedded `Resources/origin.plan`, initialized local Origin store, typed & added note (`7` views) | **`1`** | **`0`** |
| **Slice 2** | **Interactive `MacControlServer`** (`AF_UNIX` socket) | (dev host) | `ping` -> `show` (`19` views) -> `close` clean shutdown over domain socket | **`1`** | **`0`** |
| **Slice 3** | **`apps/plant-life`** (embedded 3D Metal `MacWorldView` + baked shaders/assets) | `19,097,216 B` | Verified `macos` baked shaders (`1.17 MB`) + dual-family assets (`6.00 MB`), zero `naga::` symbols, `52` HUD+world views mounted on `CAMetalLayer` | **`1`** | **`0`** |
| **Slice 3** | **Release `.dmg` & `.dSYM` packaging** (`hdiutil` + `dsymutil`) | — | `Hello.dmg` `1,282,985 B` (`UDZO` with `/Applications` link) + digest-keyed `.dSYM.zip` | — | — |

- All four structural AppKit work laws held across every slice: strictly `1` app-owned viewport `NSTrackingArea`, `0` eager key-view-loop rebuilds on non-Tab interactions, `0.075 ms` median / `2.577 ms` p95 1,000-row virtualized list turns with `148` recycled views and quiet-band skip hits, and `23.0 ms` hot-stamp `exact dev macos` turnaround.

## 6. Hardening & Pixel-Audit Measurements (2026-12-10, `aarch64-apple-darwin`)

Verified via real PNG window captures (`--exact-snapshot-png`) and live AppKit hardware runs across `apps/hello`, `apps/apple-text`, `apps/apple-alerts`, `apps/apple-navigation`, hover+keydown, and full `apps/shop`:

| Target / Audit | Key Hardening Verification Metrics | `NSTrackingArea`s | Key-Loop Rebuilds |
|---|---|---:|---:|
| **`apps/hello` (release `no_std`)** | `1,533,952 B` exec (`836,742 B` zip), `111.6 ms` warm launch, `23.0 MB` footprint; strict `nm` + `strings` audit confirms **zero** `SceneScrollView`, `MacDialogHost`, `MacMenuHost`, `MacToolbarHost`, `MacMaterialView`, `MacDragDropHost`, `SceneTextField`, `SceneSecureTextField`, `SceneTextAreaView`, `SceneImageView`, `SceneVectorView`, `MacGlyphTextView`, `URLCarrier`, `MacOriginStartup`, or `MacControlServer` symbols; crisp upright CoreText PNG (`460` ink px at `(1,3)..(75,15)`) | **`1`** | **`0`** |
| **`apps/apple-text`** | Visually verified CoreText tall-path framing, CSS half-leading vertical centering, full-width `line-clamp=2` + ellipsis truncation, `tabular-nums`, strikethrough, underline, italic, `pre-wrap`, opacity, and red disabled text (`10,474` ink px) | **`1`** | **`0`** |
| **`apps/apple-alerts`** | `dialogs_presented=4`, `dialogs_open=1`; real `ExactSceneInvocation` (`show-modal`/`close`/`request-close`) + `ExactSceneDialogPart` actions reached `remove|3` and `cancels:1` with `cancel=preventDefault()` genuinely blocking dismissal via `exact_session_native_decision` | **`1`** | **`0`** |
| **`apps/apple-navigation`** | Real internal `href="/detail"` link navigation (`SceneNativeEvent.navigate`) routed to `"Detail screen"` | **`1`** | **`0`** |
| **Hover + W3C `keydown`** | Installed `install_hover_receiver` / `install_key_receiver` / `install_field_policy` / `install_field_submit` before `open("/")`; verified root `hitTest` superview-space conversion and W3C payload delivery (`hover:1|key:Enter`) | **`1`** | **`0`** |
| **Full `apps/shop` (Alder & Spindle)** | Literal-colour Apple role fallback (`LinkText`) enabled full `apps/shop` Core product admission; rendered `133` views (`53` Tier-2 `MacGlyphTextView`, `23` rounded `SceneImageView`, `4` `SceneVectorView`, custom-painted pill `SceneTextField`), executed live GraphQL `Home` + debounced `Search` (`"jacket"`) returning `"Hearthline Jacket"` and `"Breakwater Jacket"` | **`1`** | **`0`** |

## 7. Bounded mail workload on AppKit

Run `cargo test --locked -p exact-macos --test appkit_hardware mail:: -- --include-ignored --nocapture --test-threads=1`
on an Apple silicon Mac. The default output is `target/macos-mail/offscreen.json`.
`EXACT_MAIL_OUT` selects another output directory. With a graphical login,
`EXACT_MAIL_VISIBLE=1` opens the window, calls `displayIfNeeded()` and writes
`desktop.json` with an additional five-second idle CPU sample.

`EXACT_MAIL_VISIBLE=live` keeps `NSApplication.run` and a visible,
non-deferred window. It sends 64 synthetic repeats through
`NSWindow.sendEvent`. `EXACT_MAIL_VISIBLE=physical` also activates the test
window and requests 12 seconds of two-finger scrolling with a flick.
The test times wheel dispatch in that window and observes the list's
clip changes, travel and live scroll notifications. AppKit can handle a
gesture after delivering only its first event to the window. The report
counts exposed momentum phases separately. The physical run requires a
precise drag, at least one viewport of travel in each direction, live
start and end, settled reports and mounted rows throughout the viewport
at display callbacks. Trial CPU includes pauses between gestures and
settling. Only an observed momentum phase can establish momentum. Both modes write
`live.json`. The after-commit run-loop boundary and subsequent display-link
target are timing proxies.
The display link stops before a five-second idle sample of process CPU,
main-loop wakes and publications.

`EXACT_MAIL_VISIBLE=stage` leaves the signed bundle at the printed path.
Run its executable from a fresh working directory on a graphical login,
pointing `HOME`, `CFFIXED_USER_HOME` and `TMPDIR` there. Pass `--trackpad`
for physical input or no arguments for repeat keys only. It writes
`report.json` there.

On a 60 Hz MacBook Air, 64 synthetic repeats moved the cursor correctly
with p95 of 1.38 ms in dispatch and 2.02 ms through the run-loop boundary.
Two physical scrolls moved 29,561 points across 461 clip changes. The
window received two precise starts. The list reported two starts and
two ends. No momentum phase reached the observer. The sample establishes
travel and settlement. It cannot separate momentum from dragging.

No display callback found an uncovered row. Of 793 display-link intervals,
22 exceeded 1.5 frame periods. The longest was 50.00 ms. Clip change to the
next run-loop wait measured 0.86 ms p50 and 27.30 ms p95, with 40 of 461
above 16.67 ms. These spans can include other work or more than one change.
They do not measure time on screen. The trial took 13.66 seconds at 15.09%
process CPU, with 52 scroll reports and 597 quiet hits. Idle CPU fell to
0.15% over 5.33 seconds with 37 main-loop wakes and no revision or report.

The concurrent inbox test (`mail::load::incoming_mail_during_key_repeat`) sends 120 repeated keys on a 60 Hz schedule to a deferred window. The baseline follows selection through 200 threads. Three more cases insert 24 new unread threads while dropping the tail. One keeps a worker touching 48 MiB and one changes the window size at every step. Each move must show the expected selected ID and unread count and mount the selected row. The report separates start lag, work before the key, dispatch, application through layout and total time through the follow scroll. The window is offscreen, so these samples exclude display presentation.

The app-owned worker creates 100,000 deterministic in-memory threads in two
splits and returns 200 summaries per call. The release app and exercise use
the same Core archive, plan, generated links and optimized Swift presenter.
The offscreen exercise drives a real AppKit window on the main thread. It
replaces the outer application loop and defers presentation. The 36-point rows
must fill the first viewport before input. End reaches the final thread,
99,999. The store test rejects truncated, reordered and stale pages.

Launch times start at process creation. The first j must advance the cursor
before the explicit 200 ms settling interval. Timed actions run from dispatch
of a constructed key-down event through layout. Tab includes the worker reply
and the new rows. The test verifies each visible subject through its native
accessibility label after the timer stops. The report retains all 50 switches
in order in `tab_rows_ms`. The palette uses a native key equivalent. Insertion
uses the native field editor or text view after explicit focus. Search filters
the loaded page. This workload has a small command set, a text conversation
preview and local triage state. It omits disk queries, mail sync, avatar
decoding and rich message rendering.

The 40 repeats at 30 ms intervals and 120 repeats at 60 Hz check every cursor
advance. The driver scrolls to keep the selected row visible and times that
work separately. The scroll traces move the native clip view by 12 points
at 120 Hz and by 54 points in bursts of eight. A posted report can include a
settle. Percent CPU includes the worker and main thread during each paced
phase, where one saturated core is 100%. Timings report nearest-rank p50 and
p95, maxima and counts over 8.33, 16 and 100 ms. Work counts include changed
turns, created and recycled views, key-loop rebuilds and the sum of placements
in the last apply of each changed turn. These samples measure dispatch and
layout. They cannot measure physical input loss, wheel momentum, compositor
presentation or display latency.

### Reusing text measurements in list windows

Replacing a keyed row retires its layout leaves. On a return to that split,
the new leaves have no previous text measurements. In a styled AppKit list
session, the window keeps up to 1,024 short CoreText answers across those
replacements. Only single runs of at most 256 UTF-8 bytes with the paragraph
style and an unconstrained height qualify. Inline boxes, additional edges,
exclusions, markup atoms and nonfinite answers bypass reuse. The lookup
compares the exact text, complete resolved paragraph, including font and
wrapping, and width offer. The hash only selects a bucket of eight candidates.
The callback measures in points with system fonts and fixed bundle fonts.
A new window or reopened plan starts empty. Even when dynamic links
support every feature, a plan without a list uses the original measurer.

Run `cargo test --locked -p exact-apple-session --lib mac_text::` to check
the callback count on identical, altered, colliding and evicted requests,
window isolation and bypass for large text. A changed split still makes
a worker call for 200 summaries with new logical IDs. No data reply or row
identity is cached by the measurer.

### Offscreen sample on Apple silicon, 2026-12-12

Before reuse, 50 switches measured 11.60 ms p50 and 16.26 ms p95. Sampling
located repeated CoreText measurement inside the main-thread application
of the worker reply. In three alternating instrumented runs per build, the
median of per-run p95 times for that step fell from 10.90 to 5.87 ms. The
corresponding full-switch p95 times were 17.21 and 11.77 ms. Switches over
16 ms fell from 35 to 3 per 150. The comparison included the shortcut
change and preceded the viewport retention change.

The table reports medians of per-run percentiles across three complete runs
of the optimized offscreen bundle, including viewport retention. The window
measured 1,250 × 800 points. Counts total all three runs.

| Action | p50 ms | p95 ms | Over 16 ms |
| --- | ---: | ---: | ---: |
| j | 0.46 | 0.75 | 0/72 |
| k | 0.42 | 0.70 | 0/72 |
| x | 0.47 | 0.80 | 0/288 |
| e | 1.50 | 2.10 | 0/72 |
| z | 1.55 | 1.82 | 0/72 |
| Tab through rows | 7.78 | 9.51 | 3/150 |
| Enter | 0.87 | 1.15 | 0/72 |
| Escape | 0.65 | 4.08 | 0/288 |
| ⌘K | 2.06 | 2.83 | 0/72 |
| Palette focus | 0.57 | 0.85 | 0/72 |
| Palette insertion | 0.81 | 1.12 | 0/72 |
| Search | 1.39 | 1.86 | 0/72 |
| Search insertion | 4.13 | 5.03 | 0/72 |
| Compose | 1.78 | 2.33 | 0/72 |
| Compose insertion | 0.63 | 0.76 | 0/72 |
| F13 | 0.01 | 0.02 | 0/72 |
| Held j at 30 ms | 1.05 | 1.35 | 0/120 |
| Held j at 60 Hz | 1.14 | 1.41 | 0/360 |
| Selection follow | 1.20 | 1.53 | 0/420 |
| Scroll at 120 Hz | 0.72 | 1.43 | 0/720 |
| 54-point bursts | 0.94 | 1.55 | 0/360 |

All 480 repeats advanced the cursor. None started a full period late.
Median process CPU was 7.0% for 30 ms repeat, 16.1% for 60 Hz repeat
and 10.8% for 120 Hz scrolling. Each run mounted 43 rows for 22 visible
slots, recycled 12,900 views across the 50 switches and created no views
on switches or Escape. Each had one app tracking area and zero key-loop
rebuilds.

Cold ⌘K dispatch took up to 11.44 ms and first field focus took up to
9.82 ms. The third Tab, the first switch after native text editing, took
52.86, 49.97 and 77.89 ms. These samples include deferred work on the main
loop. No timed action in these three runs exceeded 100 ms.

To attribute deferred work to the first edit, run a separate diagnostic
with `EXACT_MAIL_EDIT_TURN=1`. It records `first_palette_edit_turn` wall
and CPU time from the start of ⌘K through focus, insertion and the first
`beforeWaiting` boundary. The extra turn changes which event pays for
work still queued after focus (LLP 1258.001 D2.1). Leave the option unset
for comparable split timings.

On the M5 MacBook Air with a graphical login, the same three-run offscreen
exercise yielded a median split-switch p95 of 9.52 ms with 3 of 150 over
16 ms. All 480 repeats advanced without a full-period delay. Median time
to rows was 260 ms and through the first key was 261 ms. In separate cold
edit diagnostics the first command through insertion and a run-loop wait
took 35.49, 32.47 and 35.40 ms. The following switch took 6.41, 6.68 and
6.04 ms.

Median time to rows was 115 ms and through the first j was 116 ms.
An earlier run during concurrent builds took 874 ms to rows, missing the
500 ms goal. With no graphical login, AppKit logged service connection
failures. The requested 200 ms settling interval after the first two keys
took 0.21 to 4.15 seconds across these runs. The report records it separately
from launch and action timings.

## 8. Off-main Core for list windows

Release builds select the Apple engine worker by default for compatible
single-window plans with a virtualized list. Rows can be local or supplied
by Ibex3, a native store or both. Set `host.macos.workerEngine` to `false`
in `app.json` to keep Core on main. Setting it to `true` preserves the
capability checks in `host/macos/src/select.rs`. Development builds,
prebuilt hosts, signed update plans and plans requiring direct session
access keep Core on main. Examples include network transport, routing,
embedded web content, custom fonts, images, dialogs and scroll or reach
handlers.

The application worker owns the VM and store. It exchanges owned batches
through the window. Only the engine worker applies replies to Core and
settles the resulting turns. It also owns layout and text measurement.
AppKit handles the native scroll view, editing and applying the
published scene on main. The first list layout fills the measured viewport
before publication. The window reads the shown identity, scroll intervals
and test identifiers of the revision it takes. A later turn cannot change
them while that revision awaits acknowledgement. Closing detaches the wake
target and signals stop without waiting on the window thread.

The §7 tests run the same mailbox with two providers. Filter to
`mail::ibex_mail_on_appkit` for TypeScript or `mail::bounded_mail_on_appkit`
for the store. The store holds all 100,000 threads. TypeScript computes the
requested 200 rows. A separate test compares every field at both ends of
both mailboxes. Use `EXACT_APPLE_WORKER=0` for the main-thread baseline or
leave it unset to exercise default selection. Each test verifies the
selected engine, coverage of the first viewport and the visible rows over
400 scroll steps, and the final selection after two bursts of 16 keys.
Use `EXACT_MAIL_VISIBLE=replay` for two round trips in a foreground window.
The display link paces the clip movement and checks the preceding frame's
mounted rows. Dispatch measures time spent in the input handler. A run-loop
wait after a scroll can precede worker completion. Neither measurement
establishes when the display presented the pixels.

### Visible replay on the 60 Hz M5 MacBook Air, 2026-12-12

One native-store run per build used the same driver and 1,250 × 800 window.
Both covered every visible row, delivered 64 keys, reached 6,442 points
and returned to zero. Both sent 68 scroll reports, remained visible and
issued no scroll reports during five seconds idle.

| Measurement | Main | Worker |
| --- | ---: | ---: |
| Scroll dispatch p50 / p95 (ms) | 0.112 / 6.532 | 0.106 / 0.191 |
| Slowest scroll dispatch (ms) | 21.99 | 0.85 |
| Display intervals over 1.5 periods | 3 / 452 | 0 / 400 |
| Time for 400 movements (s) | 7.60 | 6.68 |
| Process CPU during movement (% of one core) | 18.0 | 20.1 |
| Key dispatch p95 (ms) | 3.91 | 0.09 |
| Key through matching selection and run-loop wait p95 / max (ms) | 4.31 / 8.59 | 3.59 / 21.30 |

The driver waits for a run-loop boundary before issuing the next movement,
so callback counts can differ. One worker key exceeded a display period.
These trials measure automatic clip movement. They do not establish a
change in trackpad latency or energy use.

### Ibex3 input checks on the same Air, 2026-12-12

In one physical run, the list traveled 32,012.5 points over 13.46 seconds.
All 453 clip movements reached the next run-loop wait within 2.20 ms
(p95 1.29 ms). The display link recorded 28 late intervals out of 778,
with a 42.65 ms maximum. A late interval exceeds 1.5 display periods.
Coverage held throughout. This run does not establish a reduction in late
intervals during physical scrolling. The 64 automatic key repeats before
scrolling reached the matching selection and run-loop wait in 3.97 ms
at p95 and 6.07 ms maximum.

Two automatic 400-movement runs compared the ordinary quiet interval with
one narrowed by 15% of a viewport at each edge. The narrower interval
reduced peak created or recycled views per callback from 54 to 36, raised
scroll reports from 68 to 109 and recorded two late intervals versus zero.
Keep the ordinary interval. Both runs settled with full coverage and zero
idle scroll reports. Neither run missed a key.

## 9. Text drawing in recycled rows

A text view keeps its normalized string and layout inputs. It builds styled
text only when drawing a new image. The accessibility label comes from the
string even before the first draw. Recycling clears the old string, layer
contents and accessibility identifier.

In §8 worker builds, a scroll view can reuse a short label's immutable
image. The key includes the text, font, alignment, decoration, spacing,
line height, clamp, ellipsis, resolved foreground color, exact point size
and backing scale. Labels with box paint draw separately because padding
affects glyph placement. Each scroll view keeps up to 32 images in
insertion order. Strings over 32 UTF-8 bytes and images over 64 KiB bypass
storage. This bounds retained pixel data to 2 MiB per scroll view. Recycling
the scroll view releases its cache.

The §7 mail test checks sharing for checkboxes and repeated senders, and
separation for weight, text, selection, appearance, fractional width and
letter spacing. It checks both ends of the cache after eviction, the
length and image size limits, and the removal of a recycled view's old
image and accessibility label. An offscreen comparison on M5 Ultra
matched the labels and bitmap bytes for 1,564 samples in each of light
and dark appearances.

### Offscreen Ibex3 scrolling on M5 MacBook Air, 2026-12-12

Three paired runs per step size alternated build order. Each run moved
the clip through two round trips with a 17 ms wait per step. For each
publication after startup, the timer covered applying the revision,
drawing dirty text layers including buffered rows, and counting distinct
label images. Both builds handled the same number of views at each speed.
Peak distinct images fell from 192 to 126.

| Step (pt) | Updates per build | Apply and draw p95 (ms), before → after | Updates over 16.67 ms, before → after | Maximum (ms), before → after |
| ---: | ---: | ---: | ---: | ---: |
| 64 | 201 | 10.61 → 8.95 | 0 → 1 | 15.03 → 19.40 |
| 128 | 90 | 16.87 → 14.70 | 7 → 0 | 22.17 → 15.54 |

A second trial used the Air's 60 Hz display link with the window hidden.
At each speed each build ran three 400-step sweeps. The table counts
intervals over 25 ms separately from row updates over one display period.
Every sampled viewport was covered.

| Step (pt) | Apply and draw p95 (ms), before → after | Updates over 16.67 ms, before → after | Late callbacks per 1,200, before → after |
| ---: | ---: | ---: | ---: |
| 64.42 | 9.90 → 7.79 | 0 → 0 of 198 | 0 → 1 |
| 128.84 | 17.46 → 13.59 | 17 → 3 of 171 | 2 → 2 |

At the faster speed two updates with sharing took 33.30 and 52.05 ms.
The slowest update without sharing took 24.50 ms. The lower p95 did
not produce fewer late callbacks. Both trials exclude compositing and
scanout. The effect on physical trackpad scrolling remains unmeasured.

## 10. Keeping fast list refills small

Core allows a measured list to skip scroll reports within a quiet interval.
It also expands the buffer ahead of a jump of at least 0.45 viewports
since the previous report. At some speeds the first movement outside the
interval crosses both thresholds. That turns steady scrolling into repeated
large batches of AppKit views.

For vertical lists using the §8 worker, project one more movement of
the same size and direction, clamped to the document. When moving away
from the last accepted report, queue the current clip offset if the
projection reaches the jump threshold. Do this even inside a widened
quiet interval. Waiting for its boundary can make small steps add up
to another jump. Skip the early report if the quiet interval reaches
the end of the document in that direction.

Later movement in the same turn replaces any queued offset, including
on reversal. Record the reported offset only when the engine accepts
the post. Recycling the scroll view clears both offsets. Core still
chooses all mounted rows and the size of the buffer.

The mail test holds the quiet interval fixed near the end of the list.
Small steps and a reversal stay quiet. Two successive movements of 0.17
viewports queue the second position. Reversing again before the flush
replaces it and produces one report. In a widened interval, the fourth
step of 0.10 viewports queues a report in either direction. Moving
toward a fully covered document end stays quiet until settlement.

### Ibex3 replay on the 60 Hz M5 MacBook Air, 2026-12-12

One instrumented foreground pass per build used the §8 replay with 50
steps per leg. Each pass moved the clip 128.84 points per display callback
for four round trips. Of 24 late intervals in the first pass, 23 included
new or recycled views. The slowest such update took 63.66 ms elapsed and
21.03 ms of main-thread CPU. The other long intervals also included
substantial CPU work. Row update time below includes the time inside
AppKit while applying revisions between callbacks with new or recycled views.

| Measurement | Before | Earlier refill |
| --- | ---: | ---: |
| Late display intervals over 25 ms | 24 / 400 | 0 / 400 |
| Longest display interval (ms) | 72.54 | 16.80 |
| Row update p95 / maximum (ms) | 27.43 / 63.66 | 11.76 / 18.56 |
| Peak views created or recycled per callback | 132 | 48 |
| Scroll reports | 59 | 164 |
| Elapsed time (s) | 7.13 | 6.68 |
| Process CPU time (s) | 2.08 | 2.48 |
| Process CPU (% of one core) | 29.2 | 37.2 |

Both passes covered every viewport, delivered all 64 repeat keys, settled
at zero and posted no scroll reports in five idle seconds. More frequent
refills cost CPU. In a separate hidden pass at 64.42 points per movement,
both builds applied 66 row updates and created or recycled 3,444 views.
Display intervals measure callback timing. A single automatic comparison
does not establish physical input latency.

## 11. Drawing and ordering during live scrolling

Keep the reporting cadence in §10. Sorting recycled views can rebuild
the AppKit layer tree. During live scrolling in a worker window, defer
that sort for vertically separated rows containing only static labels
inside the row bounds. Controls, interactive rows, overhanging labels,
overlap, shadows, material, visual effects and nonzero stacking ranks
use the ordinary ordering path. The same accessibility settings that
disable recycling also disable deferral.

Recheck the rows at the next revision, even on a text-only change.
Restore the current document order before returning accessibility
children or finishing the gesture. The mail test exercises overlap,
overflow, pressable rows, accessibility and settlement.

For a plain, single-line ASCII label in a worker scroll view, Core Text
still lays out the line at its full width. If the line starts at the
left edge, its bitmap can end two device pixels past the rightmost
glyph. The layer keeps its original position and bounds. Decorated,
truncated and box-painted text use the full bitmap. Offscreen comparisons
on the M5 Ultra and M5 MacBook Air restored transparent padding before
comparing pixels. All 4,758 label samples per machine matched across
light and dark appearances. The combined pixel area fell by about 58%
on each machine. This counts repeated uses of the same image.

### Offscreen CPU comparison on the M5 MacBook Air, 2026-12-12

Eight paired runs alternated build order. The display link drove each
hidden window through 400 movements of 128.84 points as in §10. Each
publication applied its revision, drew dirty text layers and flushed
the transaction. Process CPU covers the sweep. Main-thread CPU below
counts only that apply, draw and flush work. Timing ended at the last
movement, before any deferred sort at settlement.

| Measurement | Before | After |
| --- | ---: | ---: |
| Mean process CPU per sweep (ms) | 1,390 | 1,329 |
| Mean main-thread CPU for row updates per sweep (ms) | 704 | 639 |
| Row update elapsed time p95 (ms) | 8.44 | 7.83 |
| Parent sorts across all sweeps | 1,736 | 388 |
| Display intervals over 25 ms | 6 / 3,200 | 0 / 3,200 |
| Uncovered viewports | 0 | 0 |

Seven pairs used less process CPU. The mean reduction was 4.4%.
The hidden window excludes foreground compositing.

### Foreground CPU comparison on the M5 MacBook Air, 2026-12-12

Two pairs of visible Ibex3 runs repeated the §10 replay at 60 Hz,
reversing build order for the second pair. Both builds used the same
timing hooks and the §10 refill policy. Each sweep took 6.68 seconds,
posted 164 scroll reports and created or recycled 6,762 views. Row
update time counts revision work on callbacks with new or recycled
views, as in §10.

| Measurement | Before | After |
| --- | ---: | ---: |
| Mean process CPU per sweep (ms) | 2,405 | 2,326 |
| Mean process CPU (% of one core) | 36.0 | 34.8 |
| Mean main-thread CPU for row updates per sweep (ms) | 1,445 | 1,240 |
| Row update elapsed time p95 / maximum (ms) | 12.76 / 19.78 | 11.96 / 15.71 |
| Display intervals over 25 ms | 0 / 800 | 0 / 800 |
| Uncovered viewports | 0 | 0 |

Both pairs used less process CPU, with a mean reduction of 3.3%.
All four runs delivered all 64 repeat keys, returned to the top and
posted no scroll reports in five idle seconds. The replay measures
display callbacks and excludes physical trackpad input.

### Physical trackpad check on the same Air, 2026-12-12

Three live scroll gestures moved the Ibex3 list 22,984 points in
14.13 seconds. The display link recorded 3 late intervals out of 844
with a maximum of 33.79 ms. Two of the three included new or recycled
views. Across 510 clip movements, time to the next run-loop wait was
1.63 ms at p95 and 5.88 ms at most. Every sampled viewport was covered.
The list settled and posted no further scroll reports during five idle
seconds. Process CPU averaged 11.29% of one core during the trial and
0.12% at idle.

The gesture sequence covered less distance than the §8 physical run.
The two runs cannot isolate the effect of the changes. The test observed
no separate momentum events, so it cannot measure momentum independently.

### Accelerating through the quiet interval on the same Air, 2026-12-12

Acceleration can cross the jump threshold in a single movement.
Two hidden replays that waited for the quiet boundary moved from zero
to 250 points in 50-point steps. Only the sixth position differed,
at 340 or 350 points.
At a viewport height of 758 points the threshold was 341.1. Both
replays continued from 400 to 6,400 in 50-point steps and ended at
6,442. The smaller movement kept every batch at 54 views or fewer.
The larger one produced 120 views followed by seven batches of 108.

A foreground Ibex3 comparison used 254 identical clip movements per
build. After the first report at 50 points, the clip reached 250 in
50-point steps and then moved to 400. The resulting 350-point report
extended the quiet interval to 1,053.3. With 50-point steps restored,
waiting for the projected movement to leave the interval delayed the
next report until 1,050. The §10 rule reported at 700. Both clips
reached 6,442 points, then returned to zero in 50-point steps except
for 100-point steps from 6,192 and 5,342 and the last 42 points.

| Measurement | Wait for boundary | §10 |
| --- | ---: | ---: |
| Scroll reports | 27 | 38 |
| Revisions creating or recycling at least 100 views | 8 | 1 |
| Row revisions taking over one 60 Hz period to apply | 8 | 1 |
| Row revision apply p95 / maximum (ms) | 30.73 / 37.22 | 13.50 / 22.46 |
| Display intervals over 25 ms | 5 / 255 | 0 / 254 |
| Process CPU during movement (% of one core) | 18.57 | 18.28 |

Three late intervals included row work. The other two immediately
followed intervals with row work. Both runs covered every viewport,
settled at zero and sent no idle scroll reports. The §10 rule broke the
sequence of large batches but still applied 120 views on the first
jump. One pair cannot establish a CPU improvement. The physical run
recorded aggregate counts only, so its individual stalls cannot be
attributed to this mechanism.

Repeating the §10 replay produced one large update and no late
display-link timestamps in 254 intervals. The first jump created 120
views and recycled none. It took 19.37 ms to apply, with 29.49 ms
between actual callback entries. The display-link timestamps were
16.67 ms apart for that interval. Every later update created or
recycled at most 54 views.

A separate hidden control used four half-cosine sweeps over the list,
alternating direction over 144, 94, 68 and 114 movements. Each of two
runs per build sent 72 reports, peaked at 60 new or recycled views per
callback and covered every viewport.
