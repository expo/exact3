# `game/asset`: `AssetBundle::select` fails open and returns an unsupported `Astc4x4` family; `encode`/`decode` skip encoding consistency checks

**Status:** Closed
**Systems:** game (`game/asset/src/bundle.rs`)
**Author:** audit
**Date:** 2026-12-11
**Resolution:** Changed `AssetBundle::select` to fail closed (returning `None` when no family is supported by `Capabilities`, selecting by `Encoding::PRIORITY`) and enforced unique family encodings matching each catalogue's `ModelPicture` `keepers` in `encode` and `decode`, with regression test `asset_bundle_select_fails_closed_and_validates_family_encoding_consistency` in `game/asset/tests/bundle.rs`.
**Severity:** P1
**Related:** LLP 1184 (fail-open defaults, trust boundaries), LLP 1232.006 D2

Verification: verified by running at `72b1785593` (audited at `6de1dc0c0c`).

In `game/asset/src/bundle.rs:188-202`, `AssetBundle::select` falls back to `.or_else(|| self.families.first())` when no family matches the device `Capabilities`, returning an unsupported compressed texture family instead of `None`. In addition, `encode` and `decode` (`bundle.rs:94-105,140-151`) never verify that `fam.encoding` matches the `ModelPicture` rows' `keepers` encoding inside `fam.catalogue`, nor reject duplicate `fam.encoding` entries.

### Reachable trigger
Construct an `AssetBundle` containing only an `Encoding::Astc4x4` family and call `bundle.select(Capabilities::default())` (where `Capability::TextureCompressionAstc` is absent).

### Actual vs. expected
- **Actual:** `AssetBundle::select(Capabilities(0))` returns `Some(Astc4x4)` despite ASTC being unsupported, violating LLP 1232.006 D2 fail-closed encoding selection.
- **Expected:** Return `None` when no family in the bundle is supported by `Capabilities`, and validate unique `fam.encoding` entries matching their catalogue rows in `encode`/`decode`.
