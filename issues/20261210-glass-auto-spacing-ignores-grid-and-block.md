# Automatic glass spacing uses the flex gap on grids and blocks

**Open · P2 · scene materials**

Reviewed at `c8fd61b7eb`. LLP 1184 covers dropped plumbing and explicit defaults.

**Verification** Booted Contract grids and a block in the hostless Android session and read their shared Material rows.

Set `glassGroup="auto"` on a box with `display="grid"`, `row-gap=4`, and `column-gap=12`. Its group publishes 12 points. Swapping the two gaps produces 4 points. LLP 1053.000.000.000 D2 specifies 4 in both cases, the smaller grid gap. A `display="block"` box with `gap=14` publishes 14 points, although its expected automatic spacing is zero.

The publisher selects a gap using only `flex_direction`. Apple assigns that result to the native glass container, so shapes can merge across a larger separation than the layout calls for. Select spacing by display, retaining direction for flex layouts. Cover both orders of unequal grid gaps and a block with a declared gap. [Gap selection](../engine/core-engine/src/carried.rs#L168) · [Glass container](../apple/glass/GlassHost.swift#L290)
