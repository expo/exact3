# Panel Review Summary: Sub-RFCs LLP 1219.000, 1219.001, and 1219.002

**Date:** 2026-12-06
**Outcome:** All three sub-RFCs approved after applying all required revisions below.

## LLP 1219.000 Revisions Applied
1. Added explicit `exact-plan` and `exact-kernel` dependency requirement for `EnvelopeManifest::from_plan(&Plan)`, mapping `plan.nodes` `node_type: u8` via `exact_kernel::NodeType::from_wire`, setting `slots: Vec::new()`, and preserving `server_actions: Vec<String>` alongside additive `server_action_params`.
2. Ordered `NON_TEXT_SINK` validation ahead of `UNKNOWN_FIELD` and froze the canonical per-op JSONL key allowlist so forbidden sinks always return `NON_TEXT_SINK` (`WireError::NonTextStringSink`).
3. Required copy-on-write staging and post-`done` admission for `"patch"` ops so failed patches never leave partial compiler state.
4. Clarified `style_rule <= count` validation occurs after `style_ir` decodes (matching `codec.rs` wire order), `Frame::AppendNode` carries no `style_ir`, and `.island` `fallback_opt` lowers as a single sibling (`parent = island_parent`).

## LLP 1219.001 Revisions Applied
1. Moved Web `StreamDecoder` from `host-core.mjs` into `surface-host.mjs` to preserve `CHUNK1_MAX_BROTLI` (`<= 4,608 B` Br) and keep single-frame `X3WD` widgets decoupled from streaming transport.
2. Clarified per-frame atomic commit on progressive streams plus truncation failure on missing `Done`/trailing bytes, while keeping standalone `Frame::Skeleton` valid on single-frame `+bin`.
3. Added `has_skeleton` and `rejected_stream_gen` guards, validated profile magic before stale `stream_gen` dropping, made `KeepSnapshot.canonical_url: Option<String>`, enforced `<= 64` patches in both `codec.rs` and `host-core.mjs`, and patched `Button` `slot_values` onto `label`.
4. Specified `onAction` concurrency refusal, `streamGen` fencing, `finally`-only `aria-busy` cleanup, and `{DeferredSlot, Text, Kpi, Button}` `SlotDelta` allowlist in `host-core.mjs`.

## LLP 1219.002 Revisions Applied
1. Expanded C-ABI / Rust FFI / Swift / Rust JNI / Kotlin / Java parity from 15 to 19 symbols by adding `exact_sdui_copy_arena_projected_scene_json`, `exact_sdui_deliver_x3rs_stream`, `exact_sdui_widget_set_bool_cell`, and `exact_sdui_widget_set_string_cell` so native `switch`, `input`, per-arena reads, and multi-frame `X3RS` streaming are all first-class.
2. Specified `private var record: VectorRecord` + `update(record:)` in `apple/vectors/swift/VectorView.swift` preserving Swift 6.4.2 `AXChart` conformance, and explicit `pieces.toml` `grow` entries for `sdui`, `apple`, and `web`.
