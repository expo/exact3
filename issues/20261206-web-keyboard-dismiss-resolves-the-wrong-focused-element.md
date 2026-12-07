# Web keyboard dismissal misses a shadow-root input and drops focus from ordinary buttons

**Status:** Open  
**Systems:** Web keyboard module and embedded sessions  
**Author:** audit  
**Date:** 2026-12-06  
**Severity:** P2  
**Related:** LLP 1184  
**Lenses:** UI modality disagreement · Wrong scope · Unsaid, inherited and explicit defaults  
**Reviewed revision:** `027b6d105` (LLP 1184 pass)  
**Verification:** Verified in Chrome with real focused DOM elements.

Mount a session root inside an open shadow tree, focus an input in the root and call `dismiss()` in the foreground. The promise resolved while the input remained the shadow root's active element. In a light-DOM session with focus on a button, the same call removed button focus. There was no editable control to dismiss in the latter case.

`dismiss` reads the owning document's `activeElement` at line 115. For focus inside a shadow tree this returns the outer host, which fails the session root containment check. In light DOM the filter at lines 116–122 admits any focusable descendant exposing `blur()`. The package describes this operation as blurring the focused editable inside the session root. [Web keyboard adapter](../modules/packages/keyboard/web/keyboard.mjs) · [Host-session tests](../modules/packages/keyboard/web/keyboard-host.test.mjs)

Resolve focus within the session's DOM tree, including nested shadow roots where accessible. Blur only the owned editable that represents the active input. Check the two cases above and retain the separate-session focus test.
