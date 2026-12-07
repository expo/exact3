# The terminal drops the Super modifier from shortcuts

**Status:** Open  
**Systems:** Terminal keyboard decoding and shortcuts  
**Author:** audit  
**Date:** 2026-12-06  
**Severity:** P2  
**Related:** LLP 1184  
**Lenses:** Closed vocabularies, wildcards and match order · UI modality disagreement  
**Reviewed revision:** `027b6d105` (LLP 1184 pass)  
**Verification:** Verified by running the public terminal decoder.

With Kitty keyboard reporting enabled, `CSI 97;9u` represents Super+A. The decoder returned `Key::Chord("a")`, whose canonical chord is `a`. The same decoder preserved the Alt modifier in `CSI 97;3u`. A Super shortcut can therefore dispatch an application's unmodified `a` binding.

`format_modified` admits all six modifier bits at line 216, but only Control, Alt and Shift contribute names to the emitted chord at lines 220–242. Super alone reaches the chord builder with an empty modifier list. [Keyboard decoder](../host/terminal/src/keys.rs)

Map the supported modifiers to the host's canonical shortcut names and handle unsupported modifiers without dispatching an unmodified key. Cover Super alone and combined with an already-supported modifier.
