# `android/hybrid` linker version script strips `DialogNative` JNI exports (`UnsatisfiedLinkError`)

**Status:** Closed
**Resolution:** Updated `android/hybrid/build.sh` to generate `target/android/jni-dialogs.map` exporting `Java_exact_android_DialogNative_*;` alongside `Java_exact_android_Native_*;` when `has_dialogs=1`, while keeping `target/android/jni.map` dialog-free when `has_dialogs=0` (P9). Verified with `cc`/`nm -D` and `android/hybrid/tests/dialogs.rs::android_dialog_source_contracts_p9_selection_and_line_caps_hold`.
**Systems:** android/hybrid (`build.sh`, `src/jni.rs`, `dialogs/ExactDialogHost.kt`)
**Author:** audit
**Date:** 2026-12-11
**Severity:** P0
**Related:** LLP 1184 (feature-flag and link-unit seams; asymmetric pairs), RULES.md P9

Verification: verified by running at `72b1785593` (audited at `6de1dc0c0c`).

`android/hybrid/build.sh:209-216` writes `jni.map` exporting only `Java_exact_android_Native_*;` and hiding `*` as `local:`, and passes `-Wl,--version-script=$root/target/android/jni.map` together with `-Wl,--gc-sections` (`build.sh:257`). However, native dialog JNI entry points in `android/hybrid/src/jni.rs:1088-1132` are named `Java_exact_android_DialogNative_activateDialogAction` and `Java_exact_android_DialogNative_dismissDialog`, and `android/hybrid` does not call `RegisterNatives`.

### Reachable trigger
1. Build any Android hybrid APK declaring `<dialog>`, `alertdialog`, or `showModal` (for example `apps/apple-alerts`, `apps/shop`, `apps/navigation-forms`, or `apps/product-tabs`) via `android/hybrid/build.sh`.
2. Open any native `AlertDialog` or `<dialog>` sheet and tap an action button, press Back, or tap outside the sheet backdrop, invoking `DialogNative.activateDialogAction` or `DialogNative.dismissDialog` (`android/hybrid/app/src/main/java/exact/android/dialogs/ExactDialogHost.kt:38-54, 214, 224`) on the `ExactOwner` thread.

### Actual vs. expected
- **Actual:** Both `Java_exact_android_DialogNative_*` symbols are forced local by `jni.map`, stripped from `.dynsym`, and garbage-collected by `--gc-sections` (confirmed by compiling a C shared object against the same version script and checking `nm -D --defined-only`). Every dialog button click, Back press, or outside tap throws an uncaught `UnsatisfiedLinkError` on `ExactOwner`, crashing the app.
- **Expected:** Export `Java_exact_android_DialogNative_*;` in `jni.map` when `has_dialogs=1` (preserving zero exports on dialog-free APKs under P9), matching all other JNI symbols in `android/hybrid/src/jni*.rs`.
