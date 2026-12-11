# iOS off-main `WorkerSession` causes FFI type-confusion UB with `<input>`, `app.ibc`, Tier-2 `GlyphTextView`, and `worlds`

**Status:** Closed
**Systems:** apple/tool (`src/build.rs`, `src/build/row_raster.rs`, `src/build/captured_inputs.rs`), apple (`inputs/captured.rs`, `src/ibex_carrier.rs`, `src/tier2_text.rs`)
**Author:** audit
**Date:** 2026-12-11
**Resolution:** Disqualified off-main `worker_engine_enabled` in `apple/tool/src/build/row_raster.rs` and `apple/tool/src/build.rs` whenever incompatible companion features (`field`, `ibex_carrier`, `tier2`, or `worlds`) are active, and refused bundled `app.ibc` on origin and account-origin products in `apple/tool/src/build.rs` and `apple/tool/src/build/account_origin.rs` so `*mut WorkerSession` and `*mut account_origin::view::View` are never cast to `*mut Session`.
**Severity:** P0
**Related:** LLP 1184 (feature-flag and link-unit seams; cross-boundary FFI), LLP 1250.001 D3, LLP 1208 S1, LLP 1186.003 D4, RULES.md P3, P13

Verification: verified by reading at `72b1785593` (audited at `6de1dc0c0c`).

When `worker_engine_enabled()` auto-enables `worker_engine = true` (`apple/tool/src/build.rs:346-356, 805-820, 929-931, 953-975, 1036-1044`, `apple/tool/src/build/row_raster.rs:23-49`), `SessionView.session` stores `*mut WorkerSession`. However, four generated FFI bindings still pass `SessionView.session` into Rust entry points that cast `raw` unconditionally to `*mut Session<CoreEngine>`:

1. **Field bindings (`captured_inputs.rs:581-654`, `apple/inputs/captured.rs:843-874`):** `emit_field_entries` binds `exact_clock_shown_field_edit_queued` (and `_submit`, `_text_with_capture`, `_field_completed*`), casting `raw` to `*mut Session<CoreEngine>` at `captured.rs:848`.
2. **`app.ibc` carrier (`apple/src/ibex_carrier.rs:162-173`):** `exact_ibex_carrier_pump_session` unconditionally casts `session` to `&mut crate::Session` (this also triggers UB if an `AccountOrigin` app bundles `app.ibc`, where `view.session` is `*mut account_origin::view::View`).
3. **Tier-2 text (`apple/src/tier2_text.rs:141-157, 177-218`):** `exact_session_font_ref` and `exact_session_tier2_invalidate_env` cast `raw` to `*mut Session<CoreEngine>`.
4. **Embedded worlds (`captured_inputs.rs:65-73`):** `captured.emit_worlds` binds `exact_clock_shown_set_surface_record` and `exact_clock_shown_take_surface_message`, casting `raw` to `*mut Session<CoreEngine>`.

### Reachable trigger
1. Build any release device core-product virtualized list app (`reports && own.is_core() && text_styles && !navigation && !native_hints`) that also uses any of `<input value=q input=onEdit>`, bundled `app.ibc`, Tier-2 auto-promoted text (`text-wrap="balance"` or `text-align="justify"`), or a `world`.
2. Exercise the corresponding feature at runtime.

### Actual vs. expected
- **Actual:** Rust dereferences `*mut WorkerSession` (or `*mut account_origin::view::View`) memory as `SessionState<CoreEngine>`, causing immediate undefined behavior / memory corruption / crash.
- **Expected:** Either disqualify `worker_engine` whenever any unsupported companion feature is present (fail-closed under P13) or route all four entry points through `WorkerSession`-typed FFI symbols (and guard `exact_ibex_carrier_pump_session` against `AccountOrigin` views).
