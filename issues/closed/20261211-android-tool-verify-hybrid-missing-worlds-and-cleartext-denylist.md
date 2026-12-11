# `android/tool` `verify-hybrid` omits `vector-swarm` and `chronobounce` from isolation checks and uses a fail-open cleartext denylist

**Status:** Closed
**Resolution:** Consolidated all five in-tree embedded worlds (`plant-life`, `vector-swarm`, `chronobounce`, `drift`, `greybox`) into a single `BUILT_IN_WORLDS` table in `android/tool/src/hybrid_verify.rs` shared by both shader-bundle verification and `check_surface_world_isolation`, and updated `check_cleartext` to reuse `verify::attribute` with a fail-closed allowlist (`[] | ["false"]`) that refuses `@bool/...` references, raw `aapt2` boolean encodings (`(type 0x12)0xffffffff`), and duplicate `<application>` elements. Verified by `hybrid_verify_tests` in `exact-android-tool`.
**Systems:** android/tool (`src/hybrid_verify.rs`, `src/verify.rs`), android/hybrid (`build.sh`)
**Author:** audit
**Date:** 2026-12-11
**Severity:** P2
**Related:** LLP 1184 (closed vocabularies; fail-open defaults; copy-paste drift), RULES.md P13, P15

Verification: verified by reading at `72b1785593` (audited at `6de1dc0c0c`).

`android/tool/src/hybrid_verify.rs` has two verification gaps:

1. **Incomplete world-isolation vocabulary (`hybrid_verify.rs:280-300` vs `155-161`, `build.sh:382-408`):** `check_surface_world_isolation` checks only `plant-life`, `drift`, and `greybox`, omitting `exact_game_vector_swarm::` and `chronobounce::` even though all five embedded worlds are registered and shipped.
2. **Fail-open cleartext check (`hybrid_verify.rs:394-415` vs `verify.rs:23-56`):** `check_cleartext` inspects only the first `<application>` element and checks a denylist (`*v == "true"`) instead of reusing `verify::attribute` with an allowlist (`absent` or `["false"]`). It fails open if `android:usesCleartextTraffic` is a `@bool/...` resource reference or formatted as `(type 0x12)0xffffffff` by `aapt2`.

### Reachable trigger
1. Accidentally link `exact_game_vector_swarm` or `chronobounce` into a non-world or wrong-world hybrid APK, or set `android:usesCleartextTraffic="@bool/allow_cleartext"` (or trigger `(type 0x12)0xffffffff` output from `aapt2`) and run `exact-android-tool verify-hybrid`.

### Actual vs. expected
- **Actual:** `verify-hybrid` passes both unwanted `vector-swarm`/`chronobounce` linkage and non-literal cleartext-traffic manifest declarations.
- **Expected:** Derive the world-isolation table from the same complete 5-world list used at lines `155-161`, and reuse `verify::attribute`'s fail-closed allowlist in `check_cleartext`.
