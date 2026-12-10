# The terminal drops a source space when wrapping preformatted text

**Open · P2 · terminal host**

Reviewed at `c8fd61b7eb`. LLP 1184 covers asymmetric pairs and boundaries.

**Verification** Ran the terminal’s text wrapper on a four-column line.

Call `wrap_text("ab cd", Some(4), true)`. The two glyph rows were `ab` and `cd`. Combining them yields `abcd`, even though the pre-wrap mode promises to retain whitespace. With room for the original line the space survives.

At a soft break the wrap logic excludes the breaking space from the slice and advances the next line past it. The later whitespace-preservation check cannot recover it. Retain the breaking glyph, its byte span and its display columns in pre-wrap mode. Assert both painted cells and the glyph spans at the line boundary. [Soft break](../host/terminal/src/measure.rs#L132) · [Terminal paint caller](../host/terminal/src/paint.rs#L600)
