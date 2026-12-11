# Any app using `textarea` fails to build for iOS with `UIKit cannot present overflow_wrap`

**Status:** Closed
**Systems:** Contract lowering (`contract/lower/src/tags.rs`), Apple scene admission & UIKit applier (`apple/tool/src/selection.rs`, `apple/stamp/src/classify.rs`, `apple/swift/TextInput.swift`)
**Author:** dogfood
**Date:** 2026-12-10
**Resolution:** Admitted fixed `StyleId::OverflowWrap` on `NodeType::TextInput` in `apple/tool/src/selection.rs::style_refusals_for_tier`, covered by `textarea_fixed_overflow_wrap_is_admitted_on_uikit`.
**Severity:** P1

### Summary
Building any app containing a `<textarea>` element for iOS Simulator via `exact-apple-tool build simulator --app ...` fails with exit 4 (internal error):
```
UIKit cannot present overflow_wrap on plan node N; remove those styles or add their scene and applier translation
```
Even though the user never authored `overflow-wrap` anywhere in their `.contract` file!

### Root cause
`contract/lower/src/tags.rs:168-176` unconditionally attaches `fixed_styles: &[(StyleId::WhiteSpace, "pre-wrap"), (StyleId::OverflowWrap, "break-word")]` to every `textarea` tag. Meanwhile, Apple's UIKit style admission table (`apple/tool/src/selection.rs` / `apple/tool/src/build/resident.rs`) refuses `StyleId::OverflowWrap` because UIKit's `UITextView` wraps words by default without a dedicated `overflow_wrap` applier translation. Consequently, **zero** apps with a `textarea` can build for iOS via `exact-apple-tool build simulator`.

### Suggested fix
Admit `StyleId::OverflowWrap` on `TextInput` (`textarea` / `UITextView`, where `break-word` is already the native line-wrapping behavior via `NSTextContainer.lineBreakMode = .byWordWrapping` / `.byCharWrapping`) or handle `OverflowWrap` in the Apple scene/applier translation so `textarea` builds cleanly on iOS. Add a test verifying an app with `textarea` passes Apple admission and builds for iOS Simulator.
