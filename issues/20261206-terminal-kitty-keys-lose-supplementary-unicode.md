# Kitty keyboard input collapses distinct supplementary Unicode characters to U+FFFF

**Status:** Open  
**Systems:** Terminal keyboard decoding  
**Author:** audit  
**Date:** 2026-12-06  
**Severity:** P2  
**Related:** LLP 1184  
**Lenses:** Numeric narrowing, Unicode slicing and escaping · Boundaries  
**Reviewed revision:** `027b6d105` (LLP 1184 pass)  
**Verification:** Verified by running the public terminal decoder.

Feed the modified key reports `CSI 128512;3u` and `CSI 128513;3u` to `Decoder::feed`. Both produced the chord `Alt+U+FFFF`. The two inputs represent Alt with U+1F600 and U+1F601 respectively. A modified character from this range cannot reach its declared shortcut correctly.

The Unix host enables Kitty keyboard reporting on entry. The CSI handler collects parameters into 16-bit values at lines 291–304 and widens the already-narrowed key value at line 355. This affects the extended keyboard input path even though ordinary UTF-8 text can carry the same characters. [Terminal setup](../host/terminal/src/term/unix.rs) · [Keyboard decoder](../host/terminal/src/keys.rs)

Preserve a full Unicode scalar through extended-key parsing. Feed two neighboring supplementary scalars and a basic-plane character through the byte-stream decoder and check three distinct chords.
