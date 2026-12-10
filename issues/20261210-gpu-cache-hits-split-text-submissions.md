# The GPU painter charges atlas uploads for glyphs already cached

**Open · P2 · GPU painter**

Reviewed at `c8fd61b7eb`. LLP 1184 covers two sources of truth and allocation.

**Verification** Counted actual render submissions and texture writes with the software Vulkan backend.

Render one undecorated run of 1,024 occurrences of the same 32 × 32 alpha glyph. The renderer emitted nine submissions containing render passes and exactly one texture write. All instances together require 36,864 instance bytes. The single padded atlas write and those instances fit in the encoder’s ordinary submission budget.

The encoder estimates the next upload before lookup and adds that cost for every `CacheOutcome::Hit`. This outcome also covers an already resident glyph, for which the atlas queues no write. Charge bytes from actual queued uploads and check the number of draw submissions on a repeated-glyph run. [Budget check](../gpu/painter/src/encode.rs#L163) · [Charge on every glyph](../gpu/painter/src/encode.rs#L204) · [Atlas hit](../gpu/painter/src/glyph.rs#L402)
