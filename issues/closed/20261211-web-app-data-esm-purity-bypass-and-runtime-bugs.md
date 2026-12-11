# `app_data_esm.rs` purity sandbox bypasses, keyed-resource dead wiring, hash mismatch, sticky load rejection, and rollback `seq` reuse

**Status:** Closed
**Resolution:** Hardened `web/src/app_data_esm.rs` static purity admission (refusing computed member bypasses, `ObjectPattern`/assignment destructuring of forbidden properties or `Math.random`, aliasing/passing `Math`/`Object`/`Reflect`, top-level mutable collections/objects and executable statements while admitting primitives, pure functions, and `Object.freeze(...)` literals), wired `appEsmSync(false)` into keyed-resource `gates()`, aligned `assets/app.<hash12>.mjs` hashing with raw `Sha256::digest(&js_bytes)` matching `web/serve/serve.mjs`, cleared `$appModP` on `.catch(...)` rejection in `$appLoad()`, and deferred async ESM launches to post-commit `appEsmRelease()` (with `$appPending` cleared on `putBack(saved)` and a monotonic unrolled-back `$appSeq` counter). Verified by `cargo test -p exact-static-web --test llp1184_web_p1 p1_app_data_esm_purity_keyed_wiring_hash_retry_and_rollback_seq`.
**Systems:** web (`web/src/app_data_esm.rs`, `web/serve/serve.mjs`)
**Author:** audit
**Date:** 2026-12-11
**Severity:** P1
**Related:** LLP 1184 (trust boundaries, halfway failure, two sources of truth), LLP 1208 D1/D5, LLP 1240.006 D1, P13

Verification: verified by running at `72b1785593` (audited at `6de1dc0c0c`).

`web/src/app_data_esm.rs` has a purity-sandbox bypass and four runtime/caching defects:

1. **Purity sandbox bypass (`web/src/app_data_esm.rs:212-234`, verified by running):** Only `StaticMemberExpression` (`m.property`) is inspected. Bracket access (`ComputedMemberExpression`), `ObjectPattern` destructuring, and top-level mutable collections (`const log: string[] = []; log.push(...)`) all compile and emit browser ESM.
2. **Dead wiring with keyed HTTP resources (`web/src/app_data_esm.rs:487-525`, specifically `:492`, verified by running):** When an app combines an `app.ts` resource with a keyed (`for id in ids`) HTTP resource, the build exits 0, emits `function appEsmSync()`, and emits zero call sites for `appEsmSync()` in `index.html`.
3. **`Cache-Control: no-cache` hash mismatch (`web/src/app_data_esm.rs:94-98` vs `web/serve/serve.mjs:53-59`, verified by running):** `app_data_esm::prepare` prefixes `"exact-web-app-esm-v1\0"` before SHA-256 hashing `assets/app.<hash12>.mjs`, whereas `webCacheControl` in `serve.mjs` checks `/assets/*.<12hex>.mjs` against raw `sha256(body)`.
4. **Sticky `$appLoad()` rejection (`web/src/app_data_esm.rs:452`, verified by reading):** `$appModP ??= import(url).then(m => ($appMod = m))` never clears `$appModP` on `.catch(...)` (unlike `region_tx.rs:809` and `tx_wake.rs:223`).
5. **`CommitRefused` stale-`seq` overwrite (`web/src/app_data_esm.rs:462-479`, verified by reading):** `appEsmSync()` increments `row.seq` and launches `$appLoad().then(...)` before `prepared = view()` validates the turn. Rollback via `putBack(saved)` restores `row.seq` to `0`, so the next committed turn reuses `seq === 1` and lets the refused turn's in-flight promise overwrite `row.value` (violating P13).

### Reachable trigger
1. Export `score(pw: string)` using `({})["constructor"]["constructor"]("return Date.now()")()`, `Math["random"]()`, or `const { random } = Math;` in an `app.ts` resource and run `exact --static-web build`.
2. Pair an `app.ts` resource with a keyed `for id in ids` HTTP resource and build.
3. Serve the built `assets/app.<hash12>.mjs` through `web/serve/serve.mjs` (`webCacheControl`).
4. Trigger a transient offline error on first `$appLoad()`, or cause `CommitRefused` after `appEsmSync()` schedules a load.

### Actual vs. expected
- **Actual:** Impure code passes the purity gate; paired keyed-resource apps leave the `app.ts` resource permanently on `else empty()`; `serve.mjs` treats every `app.<hash12>.mjs` as hash-mismatched and serves `Cache-Control: no-cache`; transient load errors permanently poison `$appModP`; rolled-back turns can overwrite later committed `row.value`.
- **Expected:** Enforce purity across computed member access, destructuring, and top-level mutable bindings; invoke `appEsmSync()` in keyed-resource builds; align content hashing between `app_data_esm.rs` and `serve.mjs`; clear `$appModP` on rejection; launch async loads only after turn validation or use a monotonic unrolled-back sequence counter.
