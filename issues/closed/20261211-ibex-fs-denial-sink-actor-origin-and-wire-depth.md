# `js/ibex` gaps: `ExactFsCarrier` omits `DenialSink`, `check_origin_grant` fails on `:443`/case, and `wire.rs` depth-64 off-by-one

**Status:** Closed
**Systems:** Ibex capability carriers, actor runtime, and wire codec (`js/ibex/src/capsec_carriers.rs`, `js/ibex/src/actor.rs`, `js/ibex/src/wire.rs`)
**Author:** audit
**Date:** 2026-12-11
**Resolution:** Emitted `DenialRecord` through `self.session.emit_denial` on `realize_path` failures in `ExactFsCarrier::read_text` and `write_text`; delegated origin normalization in `IbexActorRuntime` (both `allowed_origins` and `check_origin_grant`) to `exact_grants::origin_of`; aligned initial depth to `1` across `validate_plan_list_bytes`, `validate_plan_args_bytes`, `decode_plan_bytes_args_to_vm`, and `encode_plan_args_to_vm` (matching `PlanValue::from_bytes`); and applied the `RESERVE = 1024` initial capacity cap in `plan_value_to_js`.
**Severity:** P2
**Related:** LLP 1184 (Dropped plumbing, Normalization mismatch, Off-by-one boundaries)

Verification: verified by running at `72b1785593` (audited at `6de1dc0c0c`, actor origin grant verified by running; FS denial sink and wire depth/reserve verified by reading).

Three correctness and containment defects in `js/ibex`:
1. **`js/ibex/src/capsec_carriers.rs:410-413, 462-465` (`verified by reading`):** `ExactFsCarrier` returns `CarrierError::Denied(...)` when `realize_path` fails without emitting the denial through `self.session.emit_denial(&denial)`.
2. **`js/ibex/src/actor.rs:83-101, 216-231` (`verified by running`):** Hand-rolled `extract_origin` does not normalize default ports or case, nor does it normalize `allowed_origins` (unlike `exact_grants::origin_of`).
3. **`js/ibex/src/wire.rs:109, 180, 218, 242, 278` (`verified by reading`):** `validate_plan_args_bytes` starts at `depth = 1` (matching `PlanValue::from_bytes`) while `validate_plan_list_bytes` and `decode_plan_bytes_args_to_vm` start at `depth = 0`, creating an off-by-one discrepancy at depth 64; additionally, `plan_value_to_js` lacks `decode_to_js`'s `RESERVE = 1024` pre-allocation cap.

### Reachable trigger
1. Trigger a `realize_path` failure in `ExactFsCarrier` and observe the session's `DenialSink`.
2. Grant `"https://api.notes.example"` in `IbexActorRuntime` and call `check_origin_grant` with `"https://api.notes.example:443/v1"` or `"HTTPS://API.NOTES.EXAMPLE/v1"`.
3. Pass depth-64 nested `PlanValue` bytes across `validate_plan_args_bytes`, `validate_plan_list_bytes`, and `decode_plan_bytes_args_to_vm`, or convert a large `PlanValue` via `plan_value_to_js`.

### Actual vs. expected
- **Actual:**
  1. `DenialSink` never receives the filesystem denial event.
  2. `check_origin_grant` rejects both `"https://api.notes.example:443/v1"` and `"HTTPS://API.NOTES.EXAMPLE/v1"` despite `"https://api.notes.example"` being granted.
  3. Wire validation and VM decoding disagree by 1 at depth 64, and `plan_value_to_js` pre-allocates without the `RESERVE = 1024` cap.
- **Expected:** Call `self.session.emit_denial(&denial)` on `realize_path` errors, delegate origin normalization to `exact_grants::origin_of` on both target URLs and `allowed_origins`, align initial depth across wire validators/decoders, and apply the `RESERVE = 1024` cap in `plan_value_to_js`.
