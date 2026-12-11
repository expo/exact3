# `android/session` `ExactJni_gestureTakeCommits` leaks 3 JNI local refs per commit and casts length unchecked

**Status:** Closed
**Resolution:** Updated `Java_dev_exact_core_ExactJni_gestureTakeCommits` in `android/session/src/jni.rs` to validate the flat 3-string-per-commit array length with `checked_mul` and `jint::try_from` via `gesture_commit_array_len` and delete every per-commit local string reference (`s0`, `s1`, `s2`) plus temporary `cls`/`empty` refs. Verified by `android/session/src/jni/tests.rs::gesture_session_shell_enforces_kind_and_close_isolation`.
**Systems:** android/session (`src/jni.rs`)
**Author:** audit
**Date:** 2026-12-11
**Severity:** P1
**Related:** LLP 1184 (cross-boundary lifetime and JNI handles; numeric narrowing)

Verification: verified by reading at `72b1785593` (audited at `6de1dc0c0c`).

In `android/session/src/jni.rs:572-591`, `ExactJni_gestureTakeCommits` iterates over `commits`, calls `env.new_string(...)` three times per iteration (`s0`, `s1`, `s2`), writes them into the output `JObjectArray`, and never deletes those local references or wraps iterations in `with_local_frame` (`jni::objects::JString` in `jni` 0.22.4 has no `Drop`). Line `580` also casts `(commits.len() * 3) as jint` without `jint::try_from` (unlike `control_buffer` at line `188`).

### Reachable trigger
1. Accumulate 6 or more commits in `session.take_commits()` under CheckJNI (16-ref guaranteed frame limit) or ~170 commits under ART (512-ref local table limit).
2. Invoke `ExactJni.gestureTakeCommits(handle)`.

### Actual vs. expected
- **Actual:** Leaks 3 JNI local references per commit until ART/JVM aborts with `JNI ERROR (app bug): local reference table overflow`, and risks silent truncation/wrapping on `(commits.len() * 3) as jint`.
- **Expected:** Delete `s0`, `s1`, and `s2` immediately after `arr.set_element` (or run each iteration inside `with_local_frame`) and validate the array length with `jint::try_from`.
