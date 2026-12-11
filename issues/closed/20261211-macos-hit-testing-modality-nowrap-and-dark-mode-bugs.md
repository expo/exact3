# macOS hit-testing, modality, `DragDrop` Y-flip, Tab loop, `white-space: nowrap`, custom fonts, and Dark Mode parity bugs

**Status:** Closed
**Systems:** host/macos (`swift/GlyphText.swift`, `swift/Controls.swift`, `swift/Applier.swift`, `swift/Input.swift`, `swift/DragDrop.swift`, `swift/Text.swift`, `swift/Fonts.swift`, `src/links.rs`)
**Author:** audit
**Date:** 2026-12-11
**Resolution:** Set `MacGlyphTextView.acceptsFirstResponder = false` and passed `hitTest` through inside pressable controls; updated `SceneBoxView.hitTest` to keep `opacity: 0` hittable, sort hit traversal by `zPosition`, and respect `clipMaskLayer.path`; tested `expandedHitBounds` in `SceneControlView.mouseUp`; added interactive `SceneLinkTextView` for pressable/`href` text nodes; converted `DragDrop.performDrop` hits to superview coordinates; checked `!view.isHiddenOrHasHiddenAncestor` in the Tab loop and propagated `inert`/`aria-hidden` via `Snapshot.isAccessibilityHidden` onto text, glyph text, boxes, images, vectors, and video; clamped `white-space: nowrap` to 1 line, trimmed collapsed whitespace and preserved `pre-line` breaks, wired `resolveMacCustomFont` into `measureStyledTextMac`, and resolved weighted/italic custom faces via PostScript names and font descriptor traits in `MacCustomFontRegistry`; and added `macViewIsDark` plus `SceneTextView.viewDidChangeEffectiveAppearance()` and full `refreshAllAppearances()` coverage for fields, textareas, images, and link text.
**Severity:** P1
**Related:** LLP 1184 (UI modality disagreement; units and coordinates; incomplete walks), LLP 1252 D3, D4, LLP 1019

Verification: verified by reading at `72b1785593` (audited at `6de1dc0c0c`).

Eight macOS AppKit hit-testing, keyboard, typography, and appearance parity defects relative to CSS and iOS:

1. **`MacGlyphTextView` swallows clicks (`GlyphText.swift:37, 191-215`):** `MacGlyphTextView` does not pass `hitTest` through inside pressable controls and sets `acceptsFirstResponder = !sourceText.isEmpty`, breaking clicks on `apps/shop` `ProductCard`/`MiniCard` titles (`text-wrap="balance"`) and polluting the Tab loop.
2. **`SceneBoxView.hitTest` mismatches painting (`Controls.swift:476-494`):** Rejects `opacity: 0` (`alphaValue > 0.001`), ignores `zPosition` stacking order (walks document order instead of paint order), and ignores `clipMaskLayer.path`.
3. **`SceneControlView.mouseUp` ignores `hitSlop` (`Controls.swift:525-528`):** Tests `bounds.contains(local)` rather than the `hitSlop`-expanded hit rect, dropping clicks accepted by `hitTest`.
4. **`text href="..."` links are unclickable (`Applier.swift:189-204`, `Text.swift:357`):** Creates `SceneTextView` whose `hitTest` always returns `nil`.
5. **`DragDrop` passes flipped bounds coordinates to `hitTest` (`DragDrop.swift:24, 35`):** Passes flipped bounds-space `pt` to `view.hitTest(pt)` instead of superview-space coordinates, inverting Y.
6. **Tab loop and VoiceOver enter hidden/inert subtrees (`Input.swift:16-20`, `Controls.swift:447-450`):** Checks `!view.isHidden` instead of `!view.isHiddenOrHasHiddenAncestor` (entering hidden tabs and closed dialogs), and `inert`/`aria-hidden` are not hidden from VoiceOver on text, images, and vectors.
7. **`white-space: nowrap`, whitespace collapse, and custom fonts (`Applier.swift:342`, `Text.swift:126-168, 184-200, 293-295`, `Fonts.swift:75-78`):** `Applier.swift:342` passes `clamp: Int(clampInfo.clamp)` (`0`) without clamping `nowrap` to 1 line; `collapseWhitespace` fails to trim leading/trailing spaces or preserve `pre-line` breaks; `measureStyledTextMac` skips `resolveMacCustomFont`; and `MacCustomFontRegistry.resolve` instantiates `NSFont(name: best.familyName, ...)` ignoring weight/italic faces.
8. **Dark Mode / `ColourScope` stale (`Applier.swift:458-485`, `links.rs:666, 690, 695, 837`, `Text.swift:320`):** `refreshAllAppearances` skips fields, images, and textareas; fields and images read `host.effectiveAppearance` instead of `view.effectiveAppearance`; `SceneTextView` omits `viewDidChangeEffectiveAppearance()`.

### Reachable trigger
1. Run `apps/shop` or `apps/apple-appearance` on macOS: click a balanced product card title or `text href` link; click in a button's `hitSlop` margin or on a `zPosition`-layered / `opacity: 0` control; drag-drop onto a target; press `Tab` with inactive tabs or closed dialogs; render `white-space="nowrap"` or weighted custom fonts; or switch Dark Mode / `ColourScope`.

### Actual vs. expected
- **Actual:** Clicks on balanced titles, links, `hitSlop` margins, and `opacity: 0` hit targets fail; drag-drop Y-hits invert; Tab enters hidden views; `nowrap` wraps; custom fonts lose weight/italic; fields/images/text go stale on appearance change.
- **Expected:** Align AppKit hit-testing, `hitSlop`, drag-drop coordinate spaces, Tab/VoiceOver visibility, `nowrap`/whitespace/custom font resolution, and per-view `effectiveAppearance` refresh with CSS and iOS semantics.
