# `markup.rs` bypasses `admit_url_scheme` for Markdown links, admitting scheme-relative backslash/double-slash URLs and control characters

**Status:** Open
**Systems:** web (`web/src/markup.rs`), contract (`contract/types/src/url.rs`)
**Author:** audit
**Date:** 2026-12-11
**Severity:** P1
**Related:** LLP 1184 (trust boundaries, two sources of truth), LLP 1191 D2.4

Verification: verified by reading at `72b1785593` (audited at `6de1dc0c0c`).

`web/src/markup.rs:214-233` validates Markdown link targets by calling `Url::parse("https://markup.invalid/").join(&href)` and checking `matches!(u.scheme(), "http" | "https" | ...)`, bypassing the shared `admit_url_scheme` rules in `contract/types/src/url.rs:110-141`. Because WHATWG URL parsing normalizes leading backslashes and double slashes as scheme-relative URLs and strips ASCII control characters, `/\evil.example`, `\/evil.example`, `\\evil.example`, `//evil.example`, and control-character-bearing hrefs resolve to `https://evil.example/` and pass admission. Furthermore, the backslash variants do not receive `rel="external noopener"`.

### Reachable trigger
Render static or row Markdown containing `[x](/\evil.example)` or `[x](//evil.example)` in a web build.

### Actual vs. expected
- **Actual:** Scheme-relative external links (including `/\`, `\/`, `\\`, and control-character forms) are emitted into rendered `<a href=...>` elements, and backslash forms omit `rel="external noopener"`.
- **Expected:** Validate Markdown link URLs through `admit_url_scheme` (or an equivalent shared policy) rejecting control characters and unintended scheme-relative / backslash authority overrides, and consistently apply `rel="external noopener"` to external links per LLP 1191 D2.4.
