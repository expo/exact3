# `grants`: `AppGrantPolicy::resolve` ignores `limits` ceilings and `diff_resolved` omits `app_secret_presence`, new `allowImporters`, and removed `limits`

**Status:** Closed
**Resolution:** Enforced `CarrierBudgetSpec::is_within_ceiling` for package limits in `AppGrantPolicy::resolve` and for app and package limits in `validate_ota_ceiling` via `StoreCeiling::limits`, and extended `diff_resolved` in `grants/src/policy.rs` to report `app_secret_presence` changes, newly added or removed package `allowImporters`, and removed package `limits` with accurate `requires_human_approval()`, backed by regression tests in `grants/src/policy_tests.rs`.
**Systems:** grants (`grants/src/policy.rs`)
**Author:** audit
**Date:** 2026-12-11
**Severity:** P1
**Related:** LLP 1184 (dropped plumbing, trust boundaries, two sources of truth)

Verification: verified by reading at `72b1785593` (audited at `6de1dc0c0c`).

Two policy-enforcement omissions in `grants/src/policy.rs` let privilege or budget weakenings pass without refusal or human approval:

1. **Unchecked `limits` ceilings (`grants/src/policy.rs:58-74,170-177`):** `CarrierBudgetSpec::is_within_ceiling` is defined at line 58 but never called by `AppGrantPolicy::resolve` or `validate_ota_ceiling`.
2. **Incomplete `diff_resolved` (`grants/src/policy.rs:521-524,537-685,873-877`):** `diff_resolved(&before, &after)` never diffs `app_secret_presence` (even though `resolved_policy_digest` hashes it at `:873-877`), newly added package `allowImporters` (`:582-596`), or removed package `limits` (`:597-610`).

### Reachable trigger
1. Parse and resolve a policy where the app ceiling sets `limits.net.fetch.maxCalls = 10` and a package requests `limits.net.fetch.maxCalls = 1_000_000`.
2. Call `diff_resolved(&before, &after)` after removing `"presence": { "policy": "biometry-current-set" }` from `secret.keep` (or changing `"optional": false` to `true`), adding `allowImporters` on a new package, or removing `limits` on a package.

### Actual vs. expected
- **Actual:** Over-ceiling package `limits` resolve without error; weakening biometric/presence protection changes `resolved_policy_digest` while `diff_resolved` returns `is_empty() == true` and `requires_human_approval() == false`.
- **Expected:** Enforce `CarrierBudgetSpec::is_within_ceiling` in `resolve` and `validate_ota_ceiling`, and report every `app_secret_presence`, `allowImporters`, and `limits` change in `diff_resolved` with accurate `requires_human_approval()`.
