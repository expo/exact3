# `game/dev`: Default web `game dev` never writes `/gen/<id>/schema.mjs` (404), runs unserialized builds on `snapshotDir`, and omits `keyMap`/`defaultArgs`

**Status:** Closed
**Systems:** game (`game/dev/loop.mjs`, `game/dev/tool.mjs`, `game/dev/web-worker.mjs`)
**Author:** audit
**Date:** 2026-12-11
**Resolution:** Added `generateSchemaSource` in `game/dev/build-cache.mjs` and serialized, coalescing `createWebBuildLoop` plus `loadPageShellOptions` in `game/dev/loop.mjs` so default web `game dev` writes `/gen/<id>/schema.mjs` alongside `fixture.wasm`, runs one snapshot/build at a time, and wires `page.mjs` `keyMap`/`defaultArgs` into `startWebReloadServer`.
**Severity:** P1
**Related:** LLP 1184 (dropped plumbing, check-then-act and out of order)

Verification: verified by running at `72b1785593` (audited at `6de1dc0c0c`).

In `game/dev/loop.mjs:795-836` (entered from default `game dev` without `--window` via `game/dev/tool.mjs:80-83`):

1. **Missing `/gen/<id>/schema.mjs`:** `buildAndBroadcast` copies only `fixture.wasm` into `genDir` while broadcasting `schemaUrl: '/gen/${id}/schema.mjs'`. `web-worker.mjs:157` imports that URL and gets HTTP `404 Not Found`, failing `warm` on every generation.
2. **Unserialized concurrent builds:** `fsWatch` (`loop.mjs:835`) triggers `buildAndBroadcast()` concurrently with no serialization queue, racing on the single shared `snapshotDir` and broadcasting generations out of order.
3. **Omitted `keyMap`/`defaultArgs`:** `startWebReloadServer` omits `keyMap` and `defaultArgs` when serving `page.mjs`, leaving keyboard controls unbound.

### Reachable trigger
Run default `game dev` (without `--window`) or invoke `startWebReloadServer` + `copyGenerationArtifacts` and request `/gen/1/fixture.wasm` and `/gen/1/schema.mjs`, or save two rapid edits under `fsWatch`.

### Actual vs. expected
- **Actual:** `/gen/1/fixture.wasm` returns `200`, `/gen/1/schema.mjs` returns `404`, concurrent watcher events race on `snapshotDir`, and keyboard controls are unbound.
- **Expected:** Emit `/gen/<id>/schema.mjs` alongside `fixture.wasm`, serialize `buildAndBroadcast()` runs with coalescing, and wire `keyMap`/`defaultArgs` into `page.mjs`.
