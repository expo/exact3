# Panel Brainstorm Summary: LLP 1219 (SDUI Ergonomics, Streaming, and Native Projection)

**Date:** 2026-12-06
**Scope:** Independent 4-role review of `llp/1219-sdui-authoring-ergonomics-streaming-and-native-projection.research.md` against the shipped `03fb8cd28` codebase.

## Converged Decisions

1. **Packed `SPT1` `StylePresetTable` replacing raw `SIR1` in `X3WD`:**
   - Raw `StyleIr` (`SIR1`) permits positioning, overflow, opacity, and negative margins (visual escape / dialog spoofing risk) and would consume ~800–1,000 B Br on Web (`host-core.mjs` sits at 3,262 / 4,608 B Br).
   - Closed binary `SPT1` (`[magic "SPT1"][count: u8 <= 64][count * u32_le]`, six 4-bit Forma nibbles: `surface`, `tone`, `emphasis`, `padding`, `gap`, `align`, high byte strictly 0) eliminates CSS/positioning escape while adding ~200 B Br on Web.
2. **One nested declarative `X3RS` template AST (`ScreenNode`) + `EnvelopeManifest::from_plan(&Plan)`:**
   - Cut any flat `X3RS` DSL (`DEFERRED.md`, `P17`). Lower nested Rust scoped builders and `Deserialize` JSON templates once into `(CompiledScreen, NamedSlotMap)` with `ScreenSession::diff` emitting minimal `u16` `slot_idx` `SlotDelta` frames.
3. **Agent-first `X3WD` diagnostics, strict unknown-key refusal, compiler-only `"patch"`, schema card, and dry-run:**
   - Replace opaque `WireError::InvalidTag` sites with structured `JsonlDiagnostic { line, op, field, code, message, fix }` using 1-edit Damerau-Levenshtein matching; refuse unknown JSON keys per op/kind instead of silently dropping them.
   - Keep `"patch"` strictly compiler-only in `JsonlCompiler`, re-validating and re-sealing a fresh `Skeleton` (`version += 1`) so hosts migrate matching `(name, kind)` cells safely via `migrate_from`.
   - Generate a `<= 1,500 B` single-source `widget_schema_card()` (`P15`) and headless `dry_run_widget()` verifier.
4. **Length-prefixed binary streaming (`[u32_le len][frame]`) and hardening of `RemoteRegion` / Web hydrator:**
   - Cut SSE/base64, WebSocket brokers, optimistic server-slot data mutation (`P12`), and Web `keep` disk persistence.
   - Fix six concrete bugs in shipped code: per-stream cumulative `DecodeBudget`, `Init.envelope_digest` enforcement, monotonic `version` + atomic `slot_values`/`last_seq` reset on new `skeleton_id`, `slot_idx < nodes.len()` bounds check, monotonic `stream_gen` replacing unbounded `cancelled_streams`, single-turn atomic `restore_keep_snapshot`, Web `SlotDelta` patch cap + `envelope_digest` check on `ServerAction`, and `CSS_BAD` check in `web/src/sdui/publish.rs`.
5. **Profile-split, keyed, 120 Hz native `ExactSduiTreeView`:**
   - Fix `scene_project.rs` swallowed `arenas.register` error, key `CoreSession` slot reuse by `node_idx`, add `profile`/`skeletonId`/`revision`/`style`/`numberValue`/`boolValue`/`chartIndex` to `ProjectedScene`, key projected JSON per `arena_id` in FFI/JNI, add `VectorView.update(record:)` on iOS and cached `LinearGradient` on Android, and delete hardcoded demo controls from `apps/sdui-demo`.

## Cut / Deferred
- Raw `StyleIr` (`SIR1`) in `X3WD` (security + Web byte budget).
- Wire-level in-place `"patch"` frames for `X3WD` (containment).
- Flat `X3RS` DSL (avoids second authoring surface).
- SSE/base64 framing, WebSocket brokers, Web `keep` disk cache, optimistic server-slot rollback.
- Direct `exact-scene` `Revision` rows for SDUI and binary `ProjectedScene` FFI (deferred to protect `SessionView`/`hello` `P9` ratchets).
