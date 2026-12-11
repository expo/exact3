# `grants`: `FetchMethods` with all 7 HTTP methods falsely subsumes unconstrained `Grant::Fetch`

**Status:** Closed
**Resolution:** Updated `grant_subsumes` and `set_subsumes_grant` in `grants/src/subsumes.rs` so method-restricted `Grant::FetchMethods` (even with all 7 HTTP methods) never subsumes unconstrained `Grant::Fetch*`, matching runtime fail-closed evaluation for methodless `Operation::Fetch`, and added regression tests in `grants/src/subsumes.rs` and `grants/src/policy_tests.rs`.
**Systems:** grants (`grants/src/subsumes.rs`, `grants/src/lib.rs`, `grants/src/policy.rs`)
**Author:** audit
**Date:** 2026-12-11
**Severity:** P1
**Related:** LLP 1184 (two sources of truth, trust boundaries)

Verification: verified by reading at `72b1785593` (audited at `6de1dc0c0c`).

`grants/src/lib.rs:344-348,511` explicitly fails closed for unconstrained `Operation::Fetch { origin }` when only `Grant::FetchMethods` is held, even if all 7 HTTP methods are listed. However, `grants/src/subsumes.rs:153,202-210` (`grant_subsumes` and `set_subsumes_grant`) treats `Grant::FetchMethods` with all 7 methods as subsuming unconstrained `Grant::Fetch(origin)`, breaking the soundness invariant at `grants/src/subsumes.rs:3-5`.

### Reachable trigger
Configure an app or store ceiling holding `Grant::FetchMethods { target: origin, methods: ALL_7 }` and run `AppGrantPolicy::resolve` (`grants/src/policy.rs:172`), `validate_ota_ceiling` (`policy.rs:427,436`), or `GrantSet::subsumes` against a package or OTA update requesting unconstrained `Grant::Fetch(origin)`.

### Actual vs. expected
- **Actual:** `grant_subsumes` and `set_subsumes_grant` return `true`, allowing a package or OTA payload to escalate from method-checked `FetchMethods` to unconstrained `Operation::Fetch`.
- **Expected:** `Grant::FetchMethods` must never subsume unconstrained `Grant::Fetch` so ceiling resolution and OTA checks remain sound with zero false positives.
