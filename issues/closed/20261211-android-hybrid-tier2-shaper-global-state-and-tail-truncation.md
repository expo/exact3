# `android/hybrid` Tier-2 text has process-wide `Tier2Shaper` singleton (`P12`), fail-open tail decoding (`ENTR`/`EXGL`), font-stack inversion, and stale empty-wire glyphs

**Status:** Closed
**Resolution:** Converted `Tier2Shaper` from a process-wide singleton into a per-session instance stored on `TextMeasurer.tier2Shaper` and invoked via `CallObjectMethodA` in `text/android/src/jni.rs` (P12), made `SceneState` (`ENTR`) and `Tier2Host` (`EXGL`) fail closed with exceptions on truncated or invalid tails, aligned `ExactFontRegistry.resolveApi31Font` stack resolution priority with `resolveStackTypeface`, and emitted `removed` entries in `android/hybrid/src/tier2_text.rs` when `rev.glyph_lines` carries an empty wire. Verified by `android/hybrid/tests/tier2_text.rs` and `AndroidHybridRegressionTest`.
**Systems:** android/hybrid (`Tier2Shaper.kt`, `tier2/Tier2Host.kt`, `Scene.kt`, `fonts/ExactFontRegistry.kt`, `src/tier2_text.rs`)
**Author:** audit
**Date:** 2026-12-11
**Severity:** P1
**Related:** LLP 1184 (wrong scope; halfway failure; asymmetric pairs), RULES.md P12, P13, LLP 1247.000 D2

Verification: verified by reading at `72b1785593` (audited at `6de1dc0c0c`).

Android hybrid Tier-2 text and font handling has four defects:

1. **Process-wide mutable singleton and Activity leak (`Tier2Shaper.kt:22-28`, `Tier2Host.kt:24-27`):** `object Tier2Shaper` stores a global `@Volatile private var fontRegistry: ExactFontRegistry?`. Launching a second `ExactActivity` overwrites the singleton, and `ExactActivity.onDestroy()` never clears it, violating P12 and leaking the destroyed Activity's `AssetManager` and font caches for the lifetime of the process (while `TextMeasurer`, `GlyphTextRenderer`, and `ExactFieldHost` are session-scoped).
2. **Fail-open tail decoding (`Tier2Host.kt:40-91`, `Scene.kt:793-795`):** Unlike `ExactVideoHost.applyTail` and `ExactDialogHost.decodeTail` (which throw so `ExactActivity` runs `resetOnDecodeFailure()` and `Native.refuseDelta()`), `Scene.kt`'s `ENTR` loop (`if (buf.remaining() < 36) break`) and `Tier2Host.applyTail` (`return` on negative counts, truncated buffer, or `readUtf8 == null`) silently stop after advancing `buf.position()` and mutating state. Downstream `EXVD`/`EXDG` tails then fail magic checks and silently drop updates while `ExactActivity` acknowledges the corrupt delta.
3. **Font stack priority inversion (`ExactFontRegistry.kt:208-218` vs `246-267`):** For a stack with a generic family before a bundled font (for example `sans-serif, "CustomFallback"`), `resolveStackTypeface` (used by `Tier2Shaper`) stops at `SANS_SERIF` and shapes glyph IDs for the system sans-serif face, whereas `resolveApi31Font` (used by `GlyphTextRenderer`) skips generic names and selects `"CustomFallback.ttf"`, rendering mismatched glyph IDs through the wrong font.
4. **Stale `EXGL` glyphs on empty wire (`src/tier2_text.rs:206-233`):** When a `rev.glyph_lines` update carries an empty wire rather than a removal, `if !wire.is_empty()` skips `updates` without adding `row.node` to `removed`, and `seen.insert` prevents line `229` from emitting a removal. Because `ExactCanvasView.kt:633` draws `scene.tier2.draw(...)` before checking `node.text.isNotEmpty()`, stale glyphs continue painting.

### Reachable trigger
1. Open and close multiple multi-window `ExactActivity` instances using Tier-2 text; declare a font stack with a generic family before a bundled font; update a Tier-2 text node to empty wire; or feed a truncated `ENTR`/`EXGL` tail.

### Actual vs. expected
- **Actual:** `Tier2Shaper` shares/leaks global font registries across Activities; truncated tails partially mutate scene state and are acknowledged; generic-first stacks render garbled glyph IDs; empty-wire Tier-2 updates leave stale glyphs painted.
- **Expected:** Hang `Tier2Shaper` font state off the session, fail closed with exceptions on truncated `ENTR`/`EXGL` tails so `refuseDelta()` recovers, align `resolveApi31Font` priority with `resolveStackTypeface`, and emit `removed` for empty `glyph_lines` wires.
