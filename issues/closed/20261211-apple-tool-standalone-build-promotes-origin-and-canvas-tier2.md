# `apple/tool` standalone `build_at` auto-promotes `origin` and `canvas` builds to `Own::Tier2`, clobbering origin registry and breaking links

**Status:** Closed
**Resolution:** Gated `own.promote_tier2()` in `apple/tool/src/build.rs` so origin and Canvas products never auto-promote to `Own::Tier2` and instead emit an explicit refusal rather than clobbering origin registry generation or breaking linker symbols.
**Systems:** apple/tool (`src/build.rs`, `src/build/core_product.rs`, `src/build/swift_link.rs`)
**Author:** audit
**Date:** 2026-12-11
**Severity:** P1
**Related:** LLP 1184 (feature-flag and link-unit seams), LLP 1186.003 D1, D4, RULES.md P13

Verification: verified by reading at `72b1785593` (audited at `6de1dc0c0c`).

In `apple/tool/src/build.rs:346-356, 735-743`, `own.promote_tier2()` runs unconditionally whenever a plan uses Tier-2 typography (`text-wrap="balance"` or `text-align="justify"`), without checking `origin.is_none() && !has_canvas`. For origin builds, `own.register` (`core_product.rs:326, 339`) clears `header` and overwrites `swift_origin_registry`; for both origin and standalone canvas builds, `swift_link.rs:413-463` links a non-Tier-2 archive while `own.mark` compiles `GlyphTextView.swift` referencing `_exact_session_font_ref`.

### Reachable trigger
1. Build an Origin product or standalone Canvas app whose plan uses `text-wrap="balance"` or `text-align="justify"` via `exact-apple-tool build`.

### Actual vs. expected
- **Actual:** Origin registry generation is clobbered and linking fails on undefined `_exact_session_font_ref`.
- **Expected:** Gate `own.promote_tier2()` on `origin.is_none() && !has_canvas` (or support and link Tier-2 archives consistently for those products, failing closed under P13 if unsupported).
