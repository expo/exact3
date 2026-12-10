# LLP 1246: Declarative Native-Widget Runtimes and Xcodeproj-less Bundlers — Architectural Audit and Transferable Primitives

**Type:** Research
**Status:** Recorded r4, 2026-12-09
**Systems:** `apple/tool/`, `apple/swift/`, `android/hybrid/`, `engine/core-engine/`, `cli/`, `layout/`, `trials/layout-protocol/`, `llp/`
**Related:** LLP 0000, LLP 1115, LLP 1172 (P1, P2, P3, P9, P11, P12, P13, P14, P15, P16, P17, P18), LLP 1172.001, LLP 1172.004, LLP 1172.010, LLP 1172.014, LLP 1172.015, LLP 1177, LLP 1177.010, LLP 1177.020, LLP 1177.021, LLP 1185.003, LLP 1186, LLP 1197, LLP 1199, LLP 1206, LLP 1207, LLP 1209, LLP 1209.002, LLP 1209.005, LLP 1209.010, LLP 1212.003, LLP 1246.000

## Summary

This research note audits two recurring cross-platform UI engineering patterns — **declarative native-widget runtimes** and **Xcodeproj-less cross-platform app bundlers** — against `exact3`'s rules (`rules/RULES.md`, `rules/DEFERRED.md`), values ([LLP 1206](1206-exact3-values.principle.md)), and current host/tooling code.

`exact3` already holds stronger architectural guarantees on its core UI runtime than a main-thread native-widget view graph: off-main-thread deterministic `CoreEngine` execution (`P2`), Lean-modeled core semantics checked by difftest (`P11`), binary `#[repr(C)]` / delta scene boundaries (`scene/`, `android/hybrid/`), 1/64 px resumable CSS LayoutNG layout (`layout/`, `LLP 1186`), `O(log N)` list virtualization (`engine/core-plan`), `P9` pay-for-what-you-use link units, outside-process accessibility verification (`LLP 1172.015` E4), and static-first Web delivery (`LLP 1172.011`). Main-thread view graphs, proposal-based 2D stack approximations, full JNI-per-widget Android trees, heavy XAML-runtime desktop hosts, and dylib-swapping hot reload are rejected.

Auditing `exact3`'s own Beta hosts and tooling against those operational checklists surfaces **one actionable Beta correctness/readiness RFC**, **one withdrawn tooling proposal**, and **four deferred 1.0 checklists**:

1. **Gap 1 — Android hybrid native `EditText` trait parity, dynamic `type=` password publication, E9 queued-edit safety, and captured `Event::Submit` (`android/hybrid/`, `engine/core-plan/`, `engine/core-engine/`):**
   - `android/hybrid/src/lib.rs` read `Table::FieldHints` (`#[cfg(exact_native)]`) **only for its placeholder string**, discarding all seven structured editor traits (`capitalization`, `keyboard`, `returnkey`, `content`, `correction_off`, `spelling_off`, `secure`) and placeholder colour even though `engine/core-engine/src/native.rs` and `engine/core-plan/src/native_tables.rs` already populate them.
   - Directly affects Beta `apps/shop`'s search input (`apps/shop/app.contract`: `type="search"`, `enterkeyhint="search"`, `autocapitalize="none"`, `autocomplete="off"`), Beta forms (`apps/notes`, `apps/notebook-auth`), and `submit=` consumers (`apps/navigation-forms`).
   - Upstream `CoreEngine` bug exposed during the audit: `engine/core-engine/src/publication.rs` passed `site.control(&self.plan)` (the **literal** `type=` attribute) into `crate::native::field(...)`, whereas `engine/core-engine/src/input.rs` (`is_secure_slot`) reads the **live** carried `PropId::Type` property. On plans that carry a dynamic `PropId::Type` binding, a field toggling `type=(revealed ? "text" : "password")` therefore published `FieldHints.secure = 0`.
   - `ExactActivity.kt` constructed a bare `EditText` with default `inputType`/`imeOptions`, no `setOnEditorActionListener`, no `try/finally` around `suppressFieldWatch`, no direct `InputConnection` composition-end observation, no queued-edit tracking (`LLP 1172.015` E9), and lossy Modified UTF-8 JNI decoding (`android/hybrid/src/jni.rs`). Furthermore, `android/hybrid` did not install `field_policy`/`field_submit` or route shown native/text/submit inputs through `ShownInputs::post_shown`.
   - **Disposition:** **Adopt now as [LLP 1246.000](1246.000-android-hybrid-field-hints-ime-and-submit.rfc.md)** (directly serves Beta Android `LLP 1209.005` D1, `0 B` in `android/session` `hello` APK).

2. **Gap 2 — Physical iOS device signing, provisioning, and `devicectl` installation (`apple/tool/`):**
   - A full general-purpose iOS signer, ambient profile scanner, and automatic Developer Portal mutator would duplicate release CI credential-path contracts (`LLP 1209.002` D2), conflict with `rules/DEFERRED.md` (`exact dev` defers physical iPhone provisioning, `LLP 1199`), and carry unnecessary entitlement/privacy risks ahead of `LLP 1209.002` D2 and `LLP 1242`.
   - A narrowed thin `exact-apple-tool install device <bundle.app>` wrapper around `codesign --verify --deep --strict` + `xcrun devicectl device install app` is low-value on its own without the explicit-credential signing pipeline and is **withdrawn** rather than adding CLI surface and `apple` piece lines.
   - **Disposition:** **Withdraw thin `install device` RFC; defer general iOS signing/provisioning to `LLP 1209.002` D2** (checklist recorded in §3).

3. **Gap 3 — iPadOS hardware Escape-to-dismiss on `DialogHost` sheets (`apple/swift/Dialogs.swift`):**
   - `Dialogs.swift` presents modal sheets with a bare `UIViewController()` whose `presentationControllerDelegate` handles swipe-down (`requestClose(id)`), without a custom Escape-key handler.
   - `apple/swift/` is near its 13,000-line ratchet (`apple/ratchets.toml`), and `apple/tests/seed_patches.json` anchors `Dialogs.swift`.
   - **Disposition:** **Defer** to 1.0 iPadOS keyboard navigation (`LLP 1209.005` D3) once hardware-keyboard behavior is verified on iPadOS.

---

## 1. Architectural Technique Evaluation Against Exact 3

| Technical Mechanism | Assessment in `exact3` | Disposition |
|---|---|---|
| **Main-thread declarative view graph & periodic main-loop polling** | Contradicts `P2` (main never waits on the engine) and `P1` (idle frames do zero work). `exact3` runs `CoreEngine` off main with event-driven wakes. | **Reject** |
| **Unconstrained 2D proposal-based stack layout with commit-time redistribution** | Linear-probing approximations introduce cross-axis overflow edge cases on unspecified axes. Corroborates `LLP 1177.021` §2's width-first `(minimum, ideal, maximum)` model and `LLP 1186`'s CSS LayoutNG solver. | **Reject / Confirm existing direction** |
| **Optional live-window visualizer flag for headless layout benchmarks** | Useful diagnostic aid for inspecting degenerate layout trees, but outside Beta scope (`rules/DEFERRED.md`). | **Defer** |
| **Runtime-cast optional backend capability protocols vs. generated link units** | `exact3` already enforces compile-time reachability via `Links.swift` (`P9`), zero-default-body fail-closed traits (`P13`), and single-source tables (`P15`). Dual menu presentation models (on-demand popup vs. pre-attached menu trigger) remain a useful taxonomy for 1.0 desktop/mobile menus. | **Keep exact3 `P9`/`P13`; bookmark menu taxonomy** |
| **Ambient iOS `.mobileprovision` signing & thin `devicectl` install wrapper** | Ambient profile scanning and portal-mutating dummy `.xcodeproj` generation belong to explicit-credential release pipelines (`LLP 1209.002` D2) and are deferred; a standalone thin `install device` CLI wrapper is low-value without signing and adds unneeded tool surface. | **Withdraw wrapper; defer signing to `LLP 1209.002` D2** |
| **Android `EditText` editor-trait projection, IME action normalization, & E9 edit fencing** | Directly fixes missing `FieldHints` traits on Beta `apps/shop` (`search-input`), upstream dynamic-`type=` password publication in `CoreEngine`, unsafe `TextWatcher` suppression, lossy JNI UTF-8, and `Event::Submit` delivery on `android/hybrid`. | **Adopt now → [LLP 1246.000](1246.000-android-hybrid-field-hints-ime-and-submit.rfc.md)** |
| **Full JNI-per-widget Android View tree & non-recycling lists** | Violates `exact3`'s frame/memory bars; `LLP 1207` Q2 / `LLP 1209.005` hybrid HWUI `RenderNode` + native OS interaction primitives is strictly stronger. | **Reject** |
| **Heavy XAML-runtime Windows UI host** | Already evaluated and rejected in `LLP 1197` §3 in favor of Direct Win32 + D3D11/DirectComposition. | **Reject** |
| **Dylib-swapping compiled-UI hot reload with reflection state matching** | Memory-unsafe under struct-layout changes and incompatible with mobile/web parity; `exact3` plan/data reload (`LLP 1199`) and signed OTA (`LLP 1172.014`) are safe by construction. | **Reject** |

---

## 2. Adopted Sub-RFC

1. **[LLP 1246.000](1246.000-android-hybrid-field-hints-ime-and-submit.rfc.md) — Live Field-Type Publication, Android Hybrid `FieldHints` Projection, E9 `EditText` Fencing, and Captured `Event::Submit`:**
   - Fixes the upstream `CoreEngine` dynamic-`type=` password bug in `engine/core-engine/src/publication.rs` + `native.rs` and admits dynamic `TextInput` `type=` bindings in `engine/core-plan` so live `PropId::Type` (e.g., `type=(revealed ? "text" : "password")`) updates `FieldHints.secure`, keyboard, and capitalization live across Apple and Android.
   - Projects all seven editor traits + placeholder color from `Table::FieldHints` across `android/hybrid` with self-framing wire encoding (`1` presence byte per `MASK_META_STR` record on non-fields / `not(exact_native)`, `0` extra bytes when `MASK_META_STR` is unset), reading `flag::FIELDSUBMIT` directly from `node.flags` (`P12`/`P15`).
   - Wires `install_field_policy()`, `install_field_submit()`, and `ShownIdentity` cleanly across both Android boot paths, migrating `Session::text` (with UI-thread-captured `secure_at_capture`), `Session::native_event`, and `Session::submit` onto `ShownInputs::post_shown` with lossless UTF-16 JNI string reads, `field_edit_queued` exposure, and `ExactFieldHost.kt` implementing E9 queued-edit/composition safety, `try/finally` suppression, safe hardware/soft IME action handling, `isEnabled`/`FIELDREADONLY`, focus/blur dispatch, and password `Typeface`/selection preservation (`0 B` in `android/session` `hello`).

---

## 3. Bookmarked Checklists for Deferred / 1.0 Tracks

Recorded without opening unwaived Beta scope (`rules/DEFERRED.md`):

- **1.0 macOS AppKit host (`LLP 1115.002`, `LLP 1209.010` D3):**
  1. Never call `window.makeFirstResponder(textField)` when `textField.currentEditor() === window.firstResponder` (avoids field-editor focus/selection glitches).
  2. Clamp persisted `NSWindow` frame sizes restored via `setFrameAutosaveName` to `window.screen?.visibleFrame` before applying (prevents crashes after disconnecting an external monitor).
  3. Build the baseline macOS menu bar with standard `App`, `File`, `Edit` (first-responder `undo:`, `redo:`, `cut:`, `copy:`, `paste:`, `delete:`, `selectAll:`), `View`, `Window`, and `Help` buckets, merging app-declared menus into matching standard buckets instead of duplicating top-level menus.
  4. When native popup menus land across AppKit and UIKit, separate on-demand popup presentation (`NSMenu.popUp`) from pre-attached trigger menus (`UIButton.menu` / `UIMenu`).
- **M3 / 1.0 Windows host (`LLP 1197` D1/D7):**
  1. For CLI-launched `/SUBSYSTEM:WINDOWS` processes, attach `stdin`/`stdout`/`stderr` to the parent console (`AttachConsole(ATTACH_PARENT_PROCESS)`) **per stream** only when `GetFileType` and `GetConsoleMode` confirm the caller did not redirect that stream to a file, pipe, or non-console character device (`NUL`).
- **1.0 iPadOS / Catalyst keyboard ergonomics (`LLP 1209.005` D3):**
  1. Handle hardware Escape (`press.key?.keyCode == .keyboardEscape`) on dismissible modal sheets (`closedby != 0`) by forwarding to `requestClose(id)`, verified on iPadOS hardware-keyboard input once `apple/swift/` ratchet headroom is budgeted.
- **1.0 Release iOS Signing (`LLP 1209.002` D2):**
  1. Use platform CMS decoding (`/usr/bin/security cms -D`) with typed plist parsing (external entity resolution disabled) rather than raw XML-delimiter scanning.
  2. Derive `application-identifier` from `ApplicationIdentifierPrefix[0]` (not `TeamIdentifier[0]`) and validate every requested entitlement (`keychain-access-groups`, `aps-environment`, `com.apple.developer.associated-domains`) against the profile's allowlist.
  3. Reuse `toolchain/src/payload.rs`'s validated 4-magic + `nfat_arch`-bounded Mach-O checker (avoiding Java `.class` `0xCAFEBABE` collisions) and symlink-safe confinement; never pass `--deep` when signing.
  4. Never mutate a recorded unsigned `product.json` directory in place; operate on a separate staged output bundle.
