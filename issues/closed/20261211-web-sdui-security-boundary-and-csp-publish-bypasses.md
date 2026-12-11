# SDUI Web security boundary bypasses in `webview-bridge`, `chart`, `host-core`, and `publish.rs` CSP/CSS hoisting

**Status:** Closed
**Resolution:** Canonicalized `mountBridge` origins with `new URL` (rejecting non-HTTPS, userinfo `@`, and same-origin variants), bounded UTF-8 payload bytes with `new Blob([s]).size <= 4096` inside `try/catch`, and attached `f.destroy` teardown in `web/src/sdui/webview-bridge.mjs` (`<= 410 B Br`); hardened `createSafeSvg` in `web/src/sdui/chart.mjs` to trim, reject control chars/backslashes, and case-insensitively check `url(`/`image-set(` (`<= 2560 B Br`); gated `patchRemoteDom` island lookup with `Object.hasOwn(is, r.cid) && typeof is[r.cid] === "function"` in `web/src/sdui/host-core.mjs` (`<= 4608 B Br`); and updated `web/src/sdui/publish.rs` to parse quoted HTML tags, unescape HTML character entities when hoisting inline styles, and rewrite both plain and `coldPatch` (`fresh||`) dynamic style sinks across documents and externalized `regions/*.js` chunks (re-hashing and updating SRI references). Verified by `cargo test -p exact-static-web --lib sdui::` and `cargo test -p exact-static-web --test llp1184_web_p1 p1_sdui_security_boundaries_and_csp_publish_rewrites`.
**Systems:** web (`web/src/sdui/webview-bridge.mjs`, `web/src/sdui/chart.mjs`, `web/src/sdui/host-core.mjs`, `web/src/sdui/publish.rs`)
**Author:** audit
**Date:** 2026-12-11
**Severity:** P1
**Related:** LLP 1184 (trust boundaries, escaping and injection, copy-paste drift), LLP 1020, LLP 1210.000 S0.4/D5.2/D6.2/D7, LLP 1222.000, LLP 1222.002

Verification: verified by running at `72b1785593` (audited at `6de1dc0c0c`).

Four security and CSP-integrity boundary checks in the SDUI Web runtime and publisher can be bypassed:

1. **`mountBridge` origin & payload cap (`web/src/sdui/webview-bridge.mjs:3-26`, verified by running):** Origin check `s.slice(0, 8) !== "https://" || s === c.parent` is bypassed by `https://app.example:443`, `https://APP.EXAMPLE`, `https://app.example/`, and `https://app.example@evil.example`. The payload cap `JSON.stringify(m.p || {}).length <= 4096` measures UTF-16 code units (allowing up to 12 KiB UTF-8) and throws uncaught on non-JSON values (`BigInt` or cyclic objects). The `window` message listener also returns no teardown handle.
2. **`createSafeSvg` URL filter (`web/src/sdui/chart.mjs:27-29`, verified by running):** Only checks `s.startsWith("url(")` case-sensitively without trimming or blocking CSS escapes, admitting `" url(https://evil.example/leak)"`, `"URL(https://evil.example/leak)"`, and `"u\72 l(https://evil.example/leak)"`.
3. **`patchRemoteDom` prototype-chain island lookup (`web/src/sdui/host-core.mjs:285,296,301`, verified by running):** `is[r.cid]` does not check `Object.hasOwn`. An `X3RS` frame with `cid = "toString"` or `"constructor"` invokes `Object.prototype.toString` or `Object` and suppresses the fallback subtree.
4. **CSP CSSOM rewrite & inline style hoisting (`web/src/sdui/publish.rs:85,94,132,157-162`, verified by reading):** `rewrite_dynamic_styles_to_cssom` matches only `"if(node.getAttribute(name)!==String(value))node.setAttribute(name,value);"`, missing `coldPatch`'s `"if(fresh||node.getAttribute(name)!==String(value))..."` and externalized `regions/*.js` boots, leaving CSP-violating `setAttribute("style", ...)` under hash-only `style-src`. `hoist_inline_styles` copies HTML-entity-escaped `style="..."` text (such as `font-family:&quot;Inter&quot;`) verbatim into raw-text `<style>` without unescaping entities, and scans for `>` without tracking attribute quotes.

### Reachable trigger
1. Invoke `mountBridge` with `parent: "https://app.example"` and dispatch `MessageEvent` from `https://app.example:443` or `https://app.example@evil.example`, or pass multi-byte UTF-8 / cyclic payloads.
2. Pass `" url(https://evil.example/leak)"` or `"URL(https://evil.example/leak)"` as an SVG paint/attribute value to `createSafeSvg`.
3. Feed an `X3RS` frame with island `cid = "toString"` to `patchRemoteDom`.
4. Run `sdui::publish` on a `coldPatch` or region-split app or an HTML page containing quoted `font-family` inline styles.

### Actual vs. expected
- **Actual:** Non-canonical or spoofed origins pass `mountBridge`; external `url(...)` exfiltration attributes pass `createSafeSvg`; prototype properties execute as islands; strict CSP builds retain `setAttribute("style", ...)` calls and emit invalid hoisted CSS.
- **Expected:** Canonicalize origins via `new URL`, bound UTF-8 bytes safely, and return a cleanup handle; trim, case-fold, and decode/reject CSS escapes in `createSafeSvg`; gate island lookup with `Object.hasOwn`; rewrite all `coldPatch`/region style sinks to CSSOM and parse/unescape HTML attributes properly when hoisting styles.
