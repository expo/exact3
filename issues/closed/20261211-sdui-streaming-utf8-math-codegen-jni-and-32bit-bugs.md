# SDUI robustness gaps: unbounded `JsonlCompiler` / `lower_node`, `PRJ1` UTF-8 split, `math.rs` trailing drop, unescaped codegen, Android quarantine JNI, and 32-bit overflow

**Status:** Closed
**Systems:** SDUI server, host, wire, and Android bridge (`sdui/server/src/jsonl.rs`, `sdui/server/src/template.rs`, `sdui/server/src/math.rs`, `sdui/server/src/sdk.rs`, `sdui/host/src/scene_project.rs`, `sdui/host/src/jni.rs`, `sdui/android/ExactSduiBridge.kt`, `sdui/host/src/leaf_scene.rs`, `sdui/wire/src/math_layout.rs`)
**Author:** audit
**Date:** 2026-12-11
**Resolution:** Enforced streaming cell/table/row/calc/series/node ceilings in `JsonlCompiler::feed_line_checked` and recursion/node caps in `lower_node`/`push_wire`, truncated `push_prj1_str` on UTF-8 char boundaries, rejected trailing unparsed tokens in `parse_tex_to_math_ast`, escaped string literals and deduplicated colliding identifiers in Rust/TS codegen, exposed `set_quarantine_path` / `nativeSetQuarantinePath` across JNI, Kotlin, and Java bridges, and replaced unchecked decoder additions with `checked_add` / `usize::try_from` in `leaf_scene.rs` and `math_layout.rs`; added regression tests across all three SDUI crates.
**Severity:** P2
**Related:** LLP 1184 (Boundaries, Unicode slicing, Codegen escaping, Platform parity, Integer overflow), LLP 1210.000 D2.3, LLP 1222.002

Verification: verified by running at `72b1785593` (audited at `6de1dc0c0c`, `JsonlCompiler`, `push_prj1_str`, and `math.rs` verified by running; codegen escaping, Android quarantine JNI, and 32-bit overflow verified by reading).

Six confirmed defects across SDUI server, host, wire, and Android integration:
1. **`sdui/server/src/jsonl.rs:205-432` and `sdui/server/src/template.rs:548, 804` (`verified by running`):** `JsonlCompiler::feed_line_checked` admits more than 512 nodes (600/600 admitted in test) and unbounded cells/rows before `done`, emitting `AppendNode`/`AppendRow` with `u16` wraparound; `ScreenTemplate::compile` -> `lower_node` recurses without a depth limit.
2. **`sdui/host/src/scene_project.rs:437-442` (`verified by running`):** `push_prj1_str` slices raw UTF-8 bytes at 65,535, splitting multi-byte characters like `'é'` and failing round-trip decoding with `WireError::InvalidUtf8`.
3. **`sdui/server/src/math.rs:24-26` (`verified by running`):** `parse_tex_to_math_ast("x} + 999")` silently drops trailing `} + 999` and returns `Ok(Ident("x"))`.
4. **`sdui/server/src/template.rs:835-851` and `sdui/server/src/sdk.rs:180-271` (`verified by reading`):** Interpolates slot, action, and component names into generated Rust and TypeScript string literals without escaping `"`, `\`, or newlines, and collides `"foo-bar"` with `"foo_bar"` constant identifiers.
5. **`sdui/host/src/jni.rs` and `sdui/android/ExactSduiBridge.kt` (`verified by reading`):** Omits `set_quarantine_path` / `nativeSetQuarantinePath` (present on iOS FFI), leaving Android `X3WD` quarantine non-persistent across process restarts (`LLP 1210.000` D2.3, `LLP 1222.002`).
6. **`sdui/host/src/leaf_scene.rs:105, 116, 131, 157` and `sdui/wire/src/math_layout.rs:273, 782, 793, 820` (`verified by reading`):** Unchecked `at + vec_len + 2` arithmetic can overflow on 32-bit targets (WASM and ARMv7 Android).

### Reachable trigger
1. Stream >512 nodes into `JsonlCompiler::feed_line_checked`, or compile a deeply nested `ScreenTemplate`.
2. Project a string >65,535 bytes with a multi-byte UTF-8 char straddling byte offset 65,535 via `push_prj1_str`.
3. Call `parse_tex_to_math_ast("x} + 999")`.
4. Generate Rust/TS SDK code for slot/action names containing `"`, `\`, newlines, or both `"foo-bar"` and `"foo_bar"`.
5. Quarantine a bad `X3WD` document on Android and restart the process.
6. Decode crafted `SDV1` / `math_layout` lengths on a 32-bit target.

### Actual vs. expected
- **Actual:** `JsonlCompiler` admits unbounded nodes/rows and wraps `u16` IDs; `lower_node` has no recursion cap; `push_prj1_str` produces invalid UTF-8 failing round-trip; `parse_tex_to_math_ast` silently truncates trailing tokens; codegen emits malformed/colliding Rust/TS; Android quarantine resets on restart; 32-bit `usize` additions can overflow.
- **Expected:** Enforce streaming node/cell/row and recursion caps, truncate `PRJ1` strings on UTF-8 char boundaries, reject trailing unparsed TeX tokens, escape generated string literals and deduplicate identifiers, expose `set_quarantine_path` over Android JNI, and use checked arithmetic on all decoder offsets.
