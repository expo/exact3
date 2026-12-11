# `@exact/webview` `NativeWebViewHost::navigate` never updates `current_origin`, and `artifact_jail.rs` / Android URL guards are bypassable

**Status:** Closed
**Systems:** modules/packages (`modules/packages/webview/src/native.rs`, `modules/packages/webview/src/lib.rs`, `modules/packages/webview/src/artifact_jail.rs`, `modules/packages/webview/android/ExactWebView.kt`)
**Author:** audit
**Date:** 2026-12-11
**Resolution:** Updated `WebViewSession::set_current_origin` from `NativeWebViewHost::navigate` so `post_isolated_message` checks the navigated origin, added canonical origin parsing, directive-level zero-egress CSP validation, case-insensitive `svg+xml` refusal, and CSS escape/`image-set(`/tag-break rejection in `artifact_jail.rs`, and hardened Android `ExactWebViewPolicy.allows` against empty-userinfo `@`, backslashes, whitespace, and control characters.
**Severity:** P1
**Related:** LLP 1184 (two sources of truth, trust boundaries, escaping), LLP 1020 §2, LLP 1172.008.000 §3.1, LLP 1210.000 D7.2

Verification: verified by reading at `72b1785593` (audited at `6de1dc0c0c`).

1. **Stale `current_origin` on navigation (`webview/src/native.rs:207-219` vs `webview/src/lib.rs:267-273,364-387`):** `NativeWebViewHost::navigate` updates `self.current_urls` but never updates `self.session.views[handle].current_origin`, leaving origin-checked `post_isolated_message` validated against the initial origin instead of the navigated origin.
2. **Bypassable iframe jail validation (`webview/src/artifact_jail.rs:79-108,371-387`):** `WebIframeJailConfig::validate` compares origins with raw `eq_ignore_ascii_case` (bypassed by `:443`, trailing `/`, path, or userinfo), checks `!csp.contains("svg+xml")` case-sensitively (bypassed by `SVG+XML`), and checks substring `connect-src 'none'` (admitting `default-src *; connect-src 'none'`). `inject_forma_css_var` does not block CSS escapes (`u\72 l(...)`), `image-set(...)`, or `</style>`.
3. **Android authority checks (`webview/android/ExactWebView.kt:23-32`):** `uri.userInfo.isNullOrEmpty()` accepts `https://@allowed.example/` and omits `!authority.contains('@')`, backslash, and control-character rejections present in `ExactAuthSession.kt:74-79` and `webview.mjs:39`.

### Reachable trigger
1. Navigate `NativeWebViewHost` from `https://a.example` to `https://b.example` and call `post_isolated_message` targeting `https://b.example` (or `https://a.example`).
2. Pass non-canonical origins, `SVG+XML` CSP tokens, or CSS escapes / `</style>` into `WebIframeJailConfig::validate` / `inject_forma_css_var`.
3. Pass `https://@allowed.example/` to `ExactWebView.kt`.

### Actual vs. expected
- **Actual:** `post_isolated_message` checks the stale initial origin; iframe jail validation and CSS variable injection can be bypassed; Android admits empty-userinfo `@` and backslash/control URLs.
- **Expected:** Update `WebViewSession`'s `current_origin` atomically in `NativeWebViewHost::navigate`; parse origins/CSP directives canonically and reject CSS escapes, `image-set(`, and `</style>` in `artifact_jail.rs`; align `ExactWebView.kt` URL validation with `ExactAuthSession.kt` and `webview.mjs`.
