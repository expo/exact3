# LLP 1246 / 1246-ios-install (withdrawn) / 1246.000 — Panel Review (Pass 1 Summary)

- **Date:** 2026-12-09
- **Documents reviewed (Draft r1):**
  - `llp/1246-declarative-native-widget-frameworks-and-bundlers.research.md`
  - `llp/1246-ios-install (withdrawn)-xcodeproj-less-ios-device-signing-and-provisioning.rfc.md`
  - `llp/1246.000-android-hybrid-field-hints-ime-and-submit.rfc.md`
- **Mode:** Independent, mutually blind, read-only panel seats checking claims directly against the tree (`exact3` `origin/main`). Three seats completed full reviews (Seat 1, Seat 2, Seat 4); Seat 3 timed out at 600 s before completing its file walk.

## Pass 1 Verdicts

| Seat | `1246` Research | `1246-ios-install (withdrawn)` iOS Signing/Install | `1246.000` Android Fields |
|---|---|---|---|
| Seat 1 | APPROVE WITH REVISIONS (98%) | DEFER (98%) | APPROVE WITH REVISIONS (99%) |
| Seat 2 | APPROVE WITH REVISIONS (75%) | APPROVE WITH REVISIONS w/ cuts (70%) | REJECT as written; revise (85%) |
| Seat 4 | APPROVE WITH REVISIONS (92%) | APPROVE WITH REVISIONS (94%) | APPROVE WITH REVISIONS (96%) |

## Convergent Blocking Findings Resolved in Draft r2

1. **Narrowed `1246-ios-install (withdrawn)` to thin, privacy-safe `install device <bundle.app>` and deferred general signing/provisioning:**
   - Seats 1, 2, and 4 converged that a general-purpose ambient `.mobileprovision` scanner and signer had major authorization, artifact-integrity, and privacy traps (`ApplicationIdentifierPrefix` vs. `TeamIdentifier`, CoreDevice UUID vs. hardware UDID, raw XML-delimiter CMS scanning, Java `.class` `0xCAFEBABE` collision, in-place mutation of recorded `product.json` bundles, and `crate::run` / `main.rs` receipt leaks).
   - Revised `1246-ios-install (withdrawn)` to implement only the thin, privacy-safe `install device <bundle.app>` qualification command on `launch::Command` (strict `args[0]` dispatch, `envelope_of` templated receipts, quiet bounded `codesign --verify --deep --strict` + `devicectl device install app` subprocess capture, zero echoed paths/names/output), explicitly deferring general signing/provisioning to `LLP 1209.002` D2.
2. **Fixed `CoreEngine` captured-input breakage & `flag::FIELDSUBMIT` in `1246.000`:**
   - All three seats independently caught that calling `ShownInputs::shown_identity()` sets `receiver.captured = true`, causing `CoreEngine::post(Event::Native { .. })` in `Session::native_event` to fail with `Verdict::WrongSession` (breaking Android gesture commits), and that `install_field_submit()` without `install_field_policy()` never emits `flag::FIELDSUBMIT`.
   - Revised `1246.000` D3 to install both `install_field_policy()` and `install_field_submit()` before `open()`, store `ShownIdentity` across both `boot` and `boot_in_app`, route `Session::text`, `Session::native_event`, and `Session::submit` uniformly through `ShownInputs::post_shown`, and drain the entire engine queue per turn (`drain_engine`).
3. **Adopted upstream live `PropId::Type` password fix in `engine/core-engine` (`1246.000` D1):**
   - Seat 1 discovered an upstream bug in `engine/core-engine/src/publication.rs:771-779` where `native::field` receives literal `site.control(&self.plan)` instead of live carried `PropId::Type` (breaking dynamic `type=(revealed ? "text" : "password")`). Added D1 to resolve live `PropId::Type` consistently with `is_secure_slot` (`input.rs:160-172`).
4. **Fixed `1246.000` wire framing, E9 focused-edit fencing, JNI UTF-16, and `EditText` IME/a11y bugs:**
   - Replaced implicit `isEditable`-dependent `u32` + duplicated `accepts_submit` bit with an explicit 1-byte presence tag + packed `u32` traits + placeholder color inside `MASK_META_STR`, reading `flag::FIELDSUBMIT` directly from `node.flags`, resetting new fields in `SceneNode.reset()`, and failing closed on unknown partial nodes in `tests/wire/mod.rs`.
   - Replaced the unsafe focused-overwrite rule and `onDraw` `hasBeenRendered` drop-gate with per-mount E9 `pendingTextPosts` + `field_edit_queued` + `BaseInputConnection.getComposingSpanStart` fencing (re-checked on selection/focus/submit to handle span-only `finishComposingText()`), `try/finally` suppression, lossless UTF-16 JNI (`GetStringLength`/`GetStringRegion`), single-fire hardware/soft Enter (`ACTION_DOWN` claim / `ACTION_UP` dispatch, preserving `IME_ACTION_NEXT` when `!accepts_submit`), `Typeface`/selection preservation across `inputType` changes, `isEnabled` binding, and skipping `KIND_FIELD` in `SceneState.descendantText` to prevent password accessibility leakage.
5. **Fixed governance, consumer accuracy, and privacy hygiene across all three documents:**
   - Removed external framework/package identifiers, commit-hash history prose, personal-name fixtures, and tilde home-path literals (home-directory provisioning-profile path literals).
   - Corrected `apps/shop` (`FieldHints` consumer; uses `input=typed` + debounce) vs. `apps/navigation-forms` (`submit=save` consumer).
   - Fixed `**Governs:**` headers to reference tracked paths only (so `cargo test -p exact-governs --test record` passes cleanly) and reconciled Rust (`pieces.toml`) vs. Kotlin line budgets.
