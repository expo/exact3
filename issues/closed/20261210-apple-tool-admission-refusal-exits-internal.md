# `exact-apple-tool build` classifies user-authored plan/style admission refusals as internal error (exit 4) instead of `apple.check-failed` (exit 1)

**Status:** Closed
**Resolution:** UIKit style/kind admission refusals and iOS core-engine admission refusals in `apple/tool/src/build.rs` now return `Failure::finding(..., &fix)` (`apple.check-failed`, exit code 1) instead of `Failure::Internal` (exit code 4), verified by `apple/tool/src/lib_tests.rs::build_request_checks_the_plan_before_prebuilding`.
**Systems:** apple/tool (`build.rs`, `failure.rs`, `build/resident.rs`)
**Author:** audit
**Date:** 2026-12-10
**Severity:** P3
**Related:** diag (`REFERENCE.md`, `ids::CLI_INTERNAL`)

Verification: verified by running.

In `apple/tool/src/build.rs:367-373`, both UIKit style/kind admission refusals (`UIKit cannot present ...`) and core-engine plan admission refusals (`iOS core engine cannot admit plan: ...`) return `Err(format!(...).into())`, which converts `String` into `Failure::Internal` via `From<String> for Failure` (`apple/tool/src/failure.rs:116`).

### Reachable trigger
1. Run `exact-apple-tool build simulator --app <app>/app.contract` on any app that uses an unsupported UIKit style (for example `cursor="pointer"` or `overflow-wrap="anywhere"`) or an unadmitted core-plan construct (any construct rejected by `exact_core_link::admit`).
2. Inspect the JSON envelope's `verdict`, `exit_code`, and `findings[0].id`.

### Actual vs. expected
- **Actual:** Emits `"verdict": "internal"`, `"exit_code": 4`, `ids::CLI_INTERNAL`, `"lost": "The operation stopped on a defect in the tool or its sources."`, and suggests `"Report the defect with this command and its envelope"` — even though the tool functioned properly and refused an unsupported construct in the user's `.contract` file (contrast with `app-source` and `recorded_canvas` refusals immediately above at `build.rs:294, 326`, which return `Failure::finding` / `apple.check-failed` / exit 1).
- **Expected:** User-fixable UIKit style/kind admission refusals and core-plan admission refusals should return `Failure::finding(..., &fix)` (`verdict: "findings"`, `exit_code: 1`, `id: "apple.check-failed"`) with actionable remediation rather than `Failure::Internal` (exit 4), reserving exit 4 for genuine internal tool defects. (Note: update `apple/tool/src/failure_tests.rs::resident_plain_refusals_keep_their_failure_classes_and_text` if resident preflight is aligned at the same time.)
