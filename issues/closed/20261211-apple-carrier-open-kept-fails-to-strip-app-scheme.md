# iOS `exact_carrier_open_kept` fails to strip `exact3-<slug>://` per-app URL schemes on launch with `exact-kept.bin`

**Status:** Closed
**Resolution:** Replaced manual `exact3://`/`exact://` prefix stripping in `apple/transport/carrier.rs` and `apple/inputs/captured.rs` `carrier_open_kept` with `exact_apple_session::strip_app_scheme`.
**Systems:** apple/transport (`carrier.rs`, `TransportHost.swift`), apple/inputs (`captured.rs`)
**Author:** audit
**Date:** 2026-12-11
**Severity:** P1
**Related:** LLP 1184 (copy-paste drift; asymmetric pairs), LLP 1240.002 D4, RULES.md P10, P11

Verification: verified by running at `72b1785593` (audited at `6de1dc0c0c`).

`apple/transport/carrier.rs:196-205` and `apple/inputs/captured.rs:683-692` pass the incoming launch URL directly to `open_kept` without calling `strip_app_scheme` (unlike the normal cold/warm open path in `TransportHost.swift:152-163`). Confirmed by running a probe: `strip_app_scheme("exact3-shop:///search")` yields `"/search"`, whereas `carrier.rs:196` and `captured.rs:683` preserve `"exact3-shop:///search"` verbatim.

### Reachable trigger
1. Cold-launch (or warm-launch) any transport iOS app that already has a saved `exact-kept.bin` via its registered per-app URL scheme, such as `exact3-shop:///search`.

### Actual vs. expected
- **Actual:** `open_kept` rejects the unstripped URL with `"unknown location ..."`, falls back to `"/"`, and displays a refusal error banner.
- **Expected:** Apply `strip_app_scheme` consistently in `exact_carrier_open_kept` (`carrier.rs:196-205`) and `captured.rs:683-692` so per-app deep links open the same route with or without `exact-kept.bin`.
