# `exact-apple-tool` attaches `IbexCarrier.swift` when `app.ibc` exists but links a non-`ibex-carrier` Rust archive

**Status:** Open
**Systems:** apple/tool (build/swift_link, build/row_raster), apple/swift (ScreenController, IbexCarrier)
**Author:** audit
**Date:** 2026-12-10
**Severity:** P1
**Related:** LLP 1208 (D4, D5)

Verification: verified by running.

At `7d3744c2`, placing a compiled `app.ibc` beside `app.contract` causes `apple/tool/src/build/row_raster.rs:54` (`attach_optional_bridges`) to detect `ibex_carrier = true`, emit `IBEX_CARRIER_C_HEADER`, and compile `apple/swift/IbexCarrier.swift`. However, `apple/tool/src/build/swift_link.rs` still links the standard prebuilt `libexact_apple_session.a` (built without `--features ibex-carrier`), causing `swiftc` linking to fail with undefined arm64 symbols:

- `_exact_ibex_carrier_create`
- `_exact_ibex_carrier_call`
- `_exact_ibex_carrier_error`
- `_exact_ibex_carrier_free`

Additionally, `ScreenController.prepareIbexCarrier()` generated in `apple/tool/src/build/swift_hooks.rs:1017` is not yet invoked by `ScreenController` during session startup to wire `app.ts` sources to `IbexCarrierHost`.

### Reachable trigger
1. Create an app directory containing `app.contract`, `app.json`, and an `app.ibc` file.
2. Run `exact-apple-tool build simulator --app <dir>/app.contract`.

### Actual vs. expected
- **Actual:** Link fails (`exit status: 1`) with undefined `_exact_ibex_carrier_*` symbols because `exact-apple-session` was not built/selected with `--features ibex-carrier`.
- **Expected:** When `ibex_carrier` is active (and only then, preserving `0 B` cost for non-TS apps under `P9`), `exact-apple-tool` should build and link the `--features ibex-carrier` staticlib archive (matching the opt-in pattern used by `gesture_session_archive` in `apple/tool/src/build/swift_hooks.rs`) and wire `prepareIbexCarrier()` into `ScreenController` so `app.ts` / `app.ibc` apps build and execute end-to-end on iOS.
