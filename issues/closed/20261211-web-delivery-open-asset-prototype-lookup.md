# `web/src/delivery.js` `openAsset` uses prototype-chain lookup, returning `Object.prototype` properties

**Status:** Closed
**Resolution:** Gated both embedded and staged manifest asset lookups in `web/src/delivery.js` (`openAsset`) with `Object.hasOwn` so inherited `Object.prototype` names (`toString`, `constructor`, `valueOf`) fail closed as missing assets. Verified by `bun test web/tests/delivery.test.mjs` and `cargo test -p exact-static-web --test delivery`.
**Systems:** web (`web/src/delivery.js`)
**Author:** audit
**Date:** 2026-12-11
**Severity:** P1
**Related:** LLP 1184 (trust boundaries, prototype pollution/lookup)

Verification: verified by running at `72b1785593` (audited at `6de1dc0c0c`).

In `web/src/delivery.js:992,998`, `openAsset` checks embedded assets via `!(name in embeddedAssets)` and staged manifest assets via `manifestOf(st, launched)?.assets?.[name]` without `Object.hasOwn`. Because `checkAssetPath("toString")` succeeds, names inherited from `Object.prototype` (`"toString"`, `"constructor"`, `"valueOf"`) bypass missing-asset checks.

### Reachable trigger
Call `client.openAsset("toString", {})` (or `"constructor"` / `"valueOf"`) on a web delivery client backed by plain objects for `embeddedAssets` or staged `manifest.assets`.

### Actual vs. expected
- **Actual:** Embedded lookup returns `[Function: toString]` (`Object.prototype.toString`), and staged manifest lookup treats `manifest.assets["toString"]` as truthy instead of refusing the unknown asset.
- **Expected:** Gate both embedded and staged asset table lookups with `Object.hasOwn(embeddedAssets, name)` and `Object.hasOwn(assets, name)` (or null-prototype maps) so only declared assets are returned.
