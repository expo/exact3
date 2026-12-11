# `android/tool` `verify-hybrid` skips `font-stacks.json` validation on real APKs and fails open on compressed `app.plan`

**Status:** Closed
**Resolution:** Added `-0 .json` to `aapt2 link` in `android/hybrid/build.sh` and required uncompressed storage (`item.method == 0`) for both `assets/app.plan` and `assets/font-stacks.json` in `android/tool/src/hybrid_verify.rs` so JSON validation and `exls.plan-digest` SHA-256 verification always run fail-closed. Verified by `android/tool/src/hybrid_verify_tests.rs`.
**Systems:** android/tool (`src/hybrid_verify.rs`, `src/hybrid_verify_tests.rs`), android/hybrid (`build.sh`)
**Author:** audit
**Date:** 2026-12-11
**Severity:** P1
**Related:** LLP 1184 (asymmetric pairs; fail-open defaults; vacuous test gap), RULES.md P13

Verification: verified by reading at `72b1785593` (audited at `6de1dc0c0c`).

`android/hybrid/build.sh:594-611` runs `aapt2 link` with `-0` flags for `.plan`, `.ttf`, `.otf`, etc., but does not pass `-0 .json`, so `assets/font-stacks.json` is always DEFLATE-compressed (`item.method == 8`) in real APKs. In `android/tool/src/hybrid_verify.rs:589`, JSON validation is gated on `if item.method == 0`, making `font-stacks.json` validation dead code on real builds (masked by `hybrid_verify_tests.rs:1157-1185` constructing a fixture with `method = 0`). Symmetrically, `HYBRID_PLAN` (`hybrid_verify.rs:565-575`) sets `plan_bytes = (item.method == 0).then_some(item.data)` instead of requiring stored storage or inflating; when `plan_bytes` is `None`, `exact_loader::exls::decode(exls, None, ...)` (`hybrid_verify.rs:758-766`) silently skips `exls.plan-digest` SHA-256 verification.

### Reachable trigger
1. Build an Android hybrid APK with an invalid or corrupted `assets/font-stacks.json` via `android/hybrid/build.sh`, or package an APK with a DEFLATE-compressed `assets/app.plan` whose digest does not match `launch.exls`.
2. Run `exact-android-tool verify-hybrid <apk>`.

### Actual vs. expected
- **Actual:** `verify-hybrid` passes both malformed `assets/font-stacks.json` (on every real APK) and tampered compressed `assets/app.plan` without verifying `exls.plan-digest` (whereas every other asset entry in `hybrid_verify.rs` fails closed on `item.method != 0`).
- **Expected:** Either store `assets/font-stacks.json` uncompressed (`-0 .json`) and require `method == 0` for both `HYBRID_PLAN` and `HYBRID_FONT_STACKS`, or inflate compressed entries before validating JSON and `exls.plan-digest`, failing closed on invalid/unverifiable assets.
