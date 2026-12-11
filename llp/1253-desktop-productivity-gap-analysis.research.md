# LLP 1253: Closing the Desktop Productivity Gap on macOS (`host/macos/`) — Research & Gap Analysis

**Type:** Research
**Status:** Revised after Panel Pass 1, 2026-12-11
**Scope:** Audit the measured macOS desktop productivity workload (100,000-row offline-first mail client, 200-row virtualized list, keyboard-first navigation, command palette, custom menu bar, HTML message bodies) against `exact3`'s current native AppKit host (`LLP 1252`), separating bottlenecks already eliminated by construction from the remaining `O(N)` host-side walks, key-routing scans, menu/WebView admission gaps, and window/field parity gaps.
**Systems:** `host/macos/`, `apple/inputs/`, `engine/core-data/`, `modules/packages/webview/`, `scene/`, `contract/`
**Related:** LLP 0000, LLP 1020, LLP 1020.002, LLP 1021, LLP 1115.002, LLP 1133.025, LLP 1172 (P1–P3, P9–P19), LLP 1206, LLP 1208, LLP 1210.000, LLP 1250.001, LLP 1251.000, LLP 1252

## Summary

A full-scale desktop productivity benchmark (100,000-row virtualized list, 200-row window, keyboard-first navigation, command palette, HTML message bodies, custom macOS menu bar) on `exact2` failed its `16 ms` key-latency target and `120 Hz` wheel-scrolling bar because `84–95%` of busy main-thread time lived inside the Mac host and AppKit underneath it (`5–16%` in Contract + Rust data).

Auditing `exact3`'s current `main` (`7099142b8`, `LLP 1252`) against every finding in that benchmark reveals three classes of results:

1. **Already eliminated in `exact3` by construction:** lazy `nextKeyView` Tab-loop rebuilds (`autorecalculatesKeyViewLoop = false`), single viewport-level `NSTrackingArea` (zero per-node tracking areas / `resetCursorRects`), `Revision::replaces` subtree recycling (`RowRecycle.swift`), synchronous `flushPendingFocusOut()` at the event monitor, `PixelGrid` snapping, and `< 150 ms` `exact dev macos` host stamping.
2. **Real `O(N)` main-thread bottlenecks still present in `host/macos/` right now:**
   - **Whole-tree walks on every incremental revision (`Applier.swift`):** Even when a key press changes 1 node, `Applier.swift` copies and filters `snapshot.all`, re-places every mounted node (`placement` walking up the parent chain through FFI), calls `reorderSubviews` over `snapshot.all`, and runs toolbar/colour-scope syncs over every node.
   - **Linear key-listener scan on every unhandled/plain key (`Input.swift:143`):** `dispatchMacKeyEvent` scans `snapshot.all` linearly when no focused view listens to keys — the exact same `O(N)` failure mode that made unhandled keys slow on `exact2`.
   - **Hint parity gaps in `Field.swift` & `App.swift`:** `FieldHints.correction_off` and `FieldHints.spelling_off` are already published in `exact-scene` but never applied in `host/macos/swift/Field.swift`, and `exactPage().hasFocus` is hardcoded `true` in `engine/core-data/src/host_facts.rs:225`.
3. **Existing repo designs that need macOS host wiring (not new parallel designs):**
   - **Menus (`LLP 1021` §5.3, `LLP 1133.025`):** Contract already lowers `-exact-menu` (`menuPlacement`) and `aria-keyshortcuts`, and `Host::Uikit` currently refuses `menubar`/`menu` roles (`"uikit": null`). Extending `LLP 1021` on AppKit + per-window session ownership (`NSApp.mainMenu` switching on window activation) avoids a second menu model.
   - **WebView (`LLP 1020`, `LLP 1020.002`, `modules/packages/webview/`):** `iframe` already lowers to `NodeType::WebView` with `sandbox`, `partition`, and `@exact/webview` (`ExactWebView.swift` + `artifact_jail.rs`). Adding an AppKit slice to `@exact/webview` and a typed intrinsic-height feedback record avoids forking the security model.
   - **Off-main worker (`apple/inputs/worker.rs`):** Currently lacks `native` events, `native_decision`, `acknowledge_dialogs`, and blocks up to `24 ms` on scroll jumps. Fixing `host/macos/`'s `O(N)` incremental apply and `O(1)` key dispatch comes first; worker widening only opens if hardware measurements still show engine time dominating after `Applier.swift` is `O(changed)`.

## Sub-RFC Program

- **[LLP 1253.000](1253.000-macos-o-changed-apply-and-o1-key-dispatch.rfc.md):** `O(changed)` incremental AppKit apply, `O(1)` key-listener & shortcut dispatch, and `FieldHints` (`correction_off` / `spelling_off`) + `exactPage().hasFocus` wiring on `host/macos/`. *(Immediate implementation target.)*
- **[LLP 1253.001](1253.001-macos-appkit-admission-menus-and-multiwindow-ownership.rfc.md):** `Host::Appkit` admission prerequisite, `LLP 1021` `-exact-menu` / `aria-keyshortcuts` scene projection, and multi-window `NSApp.mainMenu` ownership on `host/macos/`. *(Design RFC, follows `1253.000`.)*
- **[LLP 1253.002](1253.002-macos-appkit-webview-package-slice-and-auto-height.rfc.md):** AppKit slice for `@exact/webview` (`LLP 1020`, `LLP 1210.000` artifact jail), async navigation-policy completion, and typed WebView intrinsic-height layout feedback. *(Design RFC, follows `1253.001`.)*
