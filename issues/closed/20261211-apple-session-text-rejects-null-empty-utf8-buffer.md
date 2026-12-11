# Apple `exact_session_text` and `read()` reject `(NULL, 0)` from Swift empty strings, breaking field clearing

**Status:** Closed
**Systems:** apple (`src/lib.rs`, `src/captured_session.rs`, `inputs/captured.rs`, `images/src/entries.rs`, `canvas/session.rs`, `swift/Field.swift`, `tool/src/build/swift_hooks.rs`), host/macos (`src/links.rs`)
**Author:** audit
**Date:** 2026-12-11
**Resolution:** Updated `apple/src/lib.rs` `read()` to return `Ok("")` whenever `len == 0` before checking `bytes.is_null()`, fixing `(NULL, 0)` handling across `exact_session_text`, `captured_session::read`, `apple/inputs`, `apple/images`, `apple/canvas`, and macOS field clearing, while continuing to refuse `(NULL, len > 0)`.
**Severity:** P0
**Related:** LLP 1184 (cross-boundary FFI; asymmetric pairs), LLP 1172.015, LLP 1245.000 S2, RULES.md P11

Verification: verified by running at `72b1785593` (audited at `6de1dc0c0c`).

`apple/src/lib.rs:547-552` (`read`) rejects `bytes.is_null()` with `Err("missing UTF-8 bytes; supply a string")` even when `len == 0` (unlike `apple/account-origin/src/view.rs:133-140`, `apple/src/window.rs:70-76`, `apple/inputs/worker.rs:1067-1074`, and `apple/src/native.rs:33-37`). The same `(NULL, 0)` rejection affects `exact_session_text` (`apple/src/lib.rs:583-599`), `apple/src/captured_session.rs:8-10`, `apple/inputs/captured.rs:422-430, 1039-1060`, `apple/images/src/entries.rs:223-247, 460-487`, `apple/canvas/session.rs:590-604, 711-724`, and macOS `host/macos/src/links.rs:148-151, 212-215`. In Swift (`apple/swift/Field.swift:699-702`, `apple/tool/src/build/swift_hooks.rs:721-722`), `Array("".utf8).withUnsafeBufferPointer` yields `(baseAddress: nil, count: 0)`.

### Reachable trigger
1. Type `"a"` into any iOS `UITextField` / `SceneTextArea` or macOS `SceneTextField` / `SceneTextAreaView`, then press Backspace so the field value becomes `""`.
2. Swift calls `exact_session_text(raw, &target, nil, 0)`.

### Actual vs. expected
- **Actual:** `exact_session_text(raw, &target, ptr::null(), 0)` returns `false` with `"missing UTF-8 bytes; supply a string"` (confirmed by running a direct FFI probe). On iOS, `deliverText` displays a refusal banner and `settleFields()` snaps the deleted character back into the field.
- **Expected:** Return `Ok("")` whenever `len == 0` regardless of whether `bytes` is null, across all Apple FFI UTF-8 readers.
