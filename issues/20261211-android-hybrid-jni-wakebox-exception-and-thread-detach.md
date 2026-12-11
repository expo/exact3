# `android/hybrid` `JniWakeBox::wake` misses JNI exception check/clear and `current_env` leaks attached threads

**Status:** Open
**Systems:** android/hybrid (`src/jni/window.rs`, `src/jni.rs`)
**Author:** audit
**Date:** 2026-12-11
**Severity:** P2
**Related:** LLP 1184 (cross-boundary JNI lifetime and exception safety)

Verification: verified by reading at `72b1785593` (audited at `6de1dc0c0c`).

In `android/hybrid/src/jni/window.rs:55-75`, `JniWakeBox::wake()` calls `call_void_method_a` to invoke `onAuthFenceWake()` without checking or clearing `exception_pending(env)`. Because cross-window `auth-fence` wakes run synchronously inside another window's JNI call (`press`, `text`, or `open`), any Java exception thrown by `onAuthFenceWake()` remains pending across subsequent JNI calls on that thread. In addition, `current_env` (`android/hybrid/src/jni.rs:208-221`) calls `AttachCurrentThread` with no corresponding `DetachCurrentThread`, and `JniWakeBox::drop` leaks `self.global_ref` if dropped on an unattached thread.

### Reachable trigger
1. Trigger a cross-window `auth-fence` wake while `onAuthFenceWake()` throws a Java exception, or run `current_env` / drop `JniWakeBox` on a Rust worker thread not already attached to the JVM.

### Actual vs. expected
- **Actual:** A pending Java exception aborts ART under CheckJNI on the next JNI call; threads attached by `current_env` are never detached; `self.global_ref` leaks when dropped on an unattached thread.
- **Expected:** Check and clear JNI exceptions after `call_void_method_a` in `JniWakeBox::wake()`, detach threads attached transiently (or attach via RAII guard), and attach transiently in `JniWakeBox::drop` to release `self.global_ref`.
