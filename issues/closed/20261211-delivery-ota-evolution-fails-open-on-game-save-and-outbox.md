# `delivery`: `check_beta_ota_evolution` and `check_ga_ota_evolution` fail open on removed/added `game_save` and `outbox_ops`

**Status:** Closed
**Resolution:** Added `check_optional_range` in `delivery/src/evolution.rs` and used it across `check_beta_ota_evolution` and `check_pair_readable` (`check_ga_ota_evolution`) so removing `game_save` or `outbox_ops` returns `RemovedPersistedSurface`, adding a new `game_save` or `outbox_ops` absent from recovery returns `RequiresStagedRecovery`, and non-sourced collections validate `outbox_ops` evolution in Beta, with regression tests in `delivery/tests/evolution.rs`.
**Systems:** delivery (`delivery/src/evolution.rs`), cli (`cli/src/ops/release.rs`)
**Author:** audit
**Date:** 2026-12-11
**Severity:** P1
**Related:** LLP 1184 (fail-open defaults, incomplete coverage), LLP 1209.000 D3, LLP 1209.004 D2, LLP 1172.014 E4

Verification: verified by reading at `72b1785593` (audited at `6de1dc0c0c`).

`check_beta_ota_evolution` and `check_ga_ota_evolution` (`delivery/src/evolution.rs:240-268,296-320`, called from `cli/src/ops/release.rs:599`) fail open on three persisted-state schema transitions:

1. Removing `game_save` (`recovery.game_save = Some(...)`, `candidate.game_save = None`) returns `Ok(RollbackSafe)` instead of `Err(RemovedPersistedSurface { surface: "game_save" })` (`evolution.rs:240-245,301-303`).
2. `check_pair_readable` skips `(None, Some(_))` for both `game_save` and `outbox_ops` (`evolution.rs:240-245,315-317`), admitting an OTA candidate that writes persisted state the recovery build cannot read on rollback.
3. Non-sourced collections in `check_beta_ota_evolution` (`evolution.rs:261-267`) completely skip `outbox_ops` evolution checks.

### Reachable trigger
Invoke `check_beta_ota_evolution` or `check_ga_ota_evolution` (or run `exact release`) with a candidate OTA that removes `game_save`, adds a new `game_save` or `outbox_ops` absent from recovery, or mutates `outbox_ops` on a non-sourced collection.

### Actual vs. expected
- **Actual:** Incompatible OTA releases pass evolution validation as `Ok(RollbackSafe)`.
- **Expected:** Reject removed `game_save` surfaces, disallow `(None, Some(_))` additions that recovery cannot read, and check `outbox_ops` on non-sourced collections per LLP 1209.000 D3, LLP 1209.004 D2, and LLP 1172.014 E4.
