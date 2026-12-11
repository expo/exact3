# `web/src/motion.rs` `dynamic_style` interpolates dynamic strings into CSS `style` without sanitization

**Status:** Closed
**Resolution:** Routed dynamic motion CSS declarations in `web/src/motion.rs` (`dynamic_style`) through the opt-in `$mcss(p, v, u)` sanitizer (injected via `web/src/nodes.rs` only when `$mcss(` is emitted, keeping 0 B cost on non-motion builds) that rejects values > 256 chars or containing `\`, `;`, `{`, `}`, `<`, `>`, ASCII control chars, `url(`, `image-set(`, `@import`, `expression(`, `javascript:`, `data:`, or `/*`. Verified by `cargo test -p exact-static-web --test llp1184_web_p1 p1_motion_dynamic_style_sanitizes_css_injection`.
**Systems:** web (`web/src/motion.rs`, `web/src/binding-styles.rs`)
**Author:** audit
**Date:** 2026-12-11
**Severity:** P1
**Related:** LLP 1184 (trust boundaries, escaping and injection), LLP 1191 D2.4, LLP 1241 D4

Verification: verified by reading at `72b1785593` (audited at `6de1dc0c0c`).

`web/src/motion.rs:135-140` (invoked from `web/src/binding-styles.rs:77,139`) formats dynamic state strings directly into CSS `style` declarations for motion properties (`translate`, `rotate`, `scale`, `opacity`, `height`) without rejecting CSS declaration terminators, external URLs, block braces, escape sequences, or control characters.

### Reachable trigger
Bind a dynamic state string such as `"0px 0px; background: url(https://evil.example/leak)"` to `translate`, `rotate`, `scale`, `opacity`, or `height` on an element with motion enabled.

### Actual vs. expected
- **Actual:** The string is interpolated verbatim into the element's `style` attribute, injecting arbitrary CSS declarations (`background: url(...)`).
- **Expected:** Validate or sanitize dynamic motion style values before emitting into `style`, blocking `;`, `url(`, `{`, `}`, `\`, and control characters per LLP 1191 D2.4 and LLP 1241 D4.
