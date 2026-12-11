# `exact test` rejects valid Contract apps with stale "implement missing format-6 constructs" error and cannot resolve app directory from test path

**Status:** Open
**Systems:** `engine/core/src/vm.rs`, `engine/core` admission, `cli/` `exact test`
**Author:** dogfood
**Date:** 2026-12-10
**Severity:** P1

### Summary
1. Running `exact test app.test.contract` on `dogfood/apps/01-habit-tracker` fails with:
   `implement missing format-6 constructs: {"layout.control-metrics": 1, "style-binding.control-inheritance": 5, "value.style.height": 1, "value.style.max_width": 1, "value.style.width": 1}`
   - The message still refers to `format-6` after the LLP 1248 Format-7 cutover (`engine/core/src/vm.rs:80`).
   - More critically, `exact check`'s own accessibility warning (`lower-text-px-width`) instructs authors to use `rem` lengths (`max-width="42rem"`, `width="2rem"`), yet `engine/core` rejects `rem` values on `width`/`height`/`max_width` as unsupported constructs in `exact test`!
2. CLI ergonomics for `exact test`:
   - `exact test <dir>` fails with raw OS error `Is a directory (os error 21)` instead of checking `<dir>/app.test.contract`.
   - `exact test path/to/app.test.contract` from outside `<dir>` fails with `no app.contract in the current directory` instead of resolving `app.contract` in the test file's parent directory.

### Suggested fix
- Update the stale `format-6` string in `engine/core/src/vm.rs:80` to `format-7`.
- Allow `exact test` to accept either a directory (resolving `app.test.contract`) or a `.test.contract` file path (resolving `app.contract` in the test file's directory when none is in CWD).
- Investigate and close the `engine/core` admission gaps (`rem` lengths on `width`/`height`/`max_width`, `layout.control-metrics`, `style-binding.control-inheritance`) or ensure `exact test` supports the same Contract subset as Web/iOS/Android.
