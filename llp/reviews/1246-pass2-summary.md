# LLP 1246 / 1246-ios-install (withdrawn) / 1246.000 — Panel Review (Pass 2 Summary)

- **Date:** 2026-12-09
- **Documents reviewed (Draft r2 -> Final r3):**
  - `llp/1246-declarative-native-widget-frameworks-and-bundlers.research.md`
  - `llp/1246-ios-install (withdrawn)-xcodeproj-less-ios-device-signing-and-provisioning.rfc.md`
  - `llp/1246.000-android-hybrid-field-hints-ime-and-submit.rfc.md`

## Pass 2 Findings Resolved in Final r3

1. **`1246-ios-install (withdrawn)` command dispatch vs. misplaced phone-command privacy (`apple/tool/src/launch.rs`, `tests/launch.rs:148`):**
   - Giving recognized build verbs (`prebuild`, `build`, `test`) precedence at `args[0]` prevents `build device --app install|stage|launch` hijacking while keeping misplaced phone commands (`[NAME, "launch", ...]`, `[NAME, "install", ...]`) privacy-templated.
   - Switched `verify_signature` and `Phone::install` to `Stdio::null()` stdout/stderr (simplifying bounded timeout handling and eliminating pipe-buffer stalls and output capture) and split the W1 privacy test into three separate cases (invalid phone, failing `codesign`, failing `devicectl`) so both subprocess paths are genuinely exercised.
   - Removed review history prose from `1246-ios-install (withdrawn)` (`llp/AGENTS.md:7`).
2. **`1246.000` D1 dynamic `TextInput` `PropId::Type` admission (`engine/core-plan`):**
   - Added explicit `core-plan` admission (`lib.rs:776`), mount (`state/mount.rs:628`), and region lowering (`regions.rs:70`) for dynamic `TextInput` `Lower::ControlType` bindings so live `PropId::Type` actually reaches `publication.rs` on non-contextual Android product links as well as contextual hosts.
3. **`1246.000` D2 wire readers & transparent placeholder colours (`android/hybrid`):**
   - Included `android/hybrid/tests/symbols.rs:138` alongside `Scene.kt` and `tests/wire/mod.rs` in the wire reader update; gated placeholder colour application on bit 18 (`placeholder_coloured`) so authored transparent black is preserved; enforced unknown-partial-node rejection in both `Scene.kt` and `tests/wire/mod.rs`.
4. **`1246.000` D3 capture-time password privacy, `ShownInput::from`, gated submit, & exact JNI slots:**
   - Captured `secure_at_capture` on the UI thread alongside `(rev, gen)` and passed it through `Native.text` (`Session::text_with_capture`) so a concurrent Reveal on `owner` never strips privacy from an edit captured while masked.
   - Replaced nonexistent `ShownInput::native`/`ShownInput::submit` with `ShownInput::from(Event::Native { .. })` / `ShownInput::from(Event::Submit { .. })`.
   - Gated `Native.submit` on preceding flush-edit success, routed `field_edit_queued` reads on `owner` back to UI with generation, and fixed the JNI slot reference to **`FN_GET_STRING_LENGTH = 164`**, **`FN_GET_STRING_REGION = 220`** (removing slot `172`, which is `NewObjectArray`).
5. **`1246.000` D4 `InputConnectionWrapper` composition observation, held-text superseding, `FIELDREADONLY`, change-only drafts, & `IME_ACTION_UNSPECIFIED`:**
   - Replaced `onSelectionChanged`-only composition tracking with direct `InputConnectionWrapper` observation (`finishComposingText`/`commitText`/`setComposingText`).
   - Added held-text cancellation/superseding when a newer authoritative value equals `lastAppliedEngineText`.
   - Added `FIELDREADONLY` handling, change-only draft deferral (`FIELD_CHANGE` without `FIELD_INPUT`), and `IME_ACTION_UNSPECIFIED` dispatch for explicit `enterkeyhint="enter"` with `acceptsSubmit`.
6. **`1246` research consistency:**
   - Aligned `1246` summary text with `--deep` verification, 1-byte non-native `MASK_META_STR` framing, and admission-scoped dynamic `type=` masking.
