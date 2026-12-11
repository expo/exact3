# `ExactHttpCarrier::fetch` SSRF fail-open on `0.0.0.0`/`[::]`/CGNAT, broken `//host` redirect, and `@` path rejection

**Status:** Closed
**Systems:** Ibex HTTP capability carrier (`js/ibex/src/capsec_carriers.rs`)
**Author:** audit
**Date:** 2026-12-11
**Resolution:** Restricted `is_resolved_ip_permitted` to globally routable RFC 6890 unicast addresses unless explicitly granted (blocking unspecified, loopback, private, link-local, CGNAT including cloud CGNAT metadata, multicast, broadcast, documentation/reserved, and IPv4-compatible IPv6); resolved redirects with `url::Url::parse(current_url)?.join(location)`; and rejected URL userinfo via parsed `Url::username()` / `Url::password()` instead of substring `@` matching.
**Severity:** P1
**Related:** LLP 1184 (Trust boundary, Fail-open default), Ibex design record `0013.000` §3.5, RFC 6890, RFC 9110 §10.2.2

Verification: verified by running at `72b1785593` (audited at `6de1dc0c0c`).

`ExactHttpCarrier::fetch` in `js/ibex/src/capsec_carriers.rs` has three URL and SSRF validation defects:
1. **`is_resolved_ip_permitted` (`capsec_carriers.rs:230-249`):** Treats `!is_cloud_metadata && !is_local_network` as globally routable, failing open on `0.0.0.0` (which connects to localhost on Linux/macOS), `[::]`, `100.64.0.0/10` (including `100.100.100.200`, cloud metadata), `[::127.0.0.1]`, multicast, broadcast, and documentation/reserved ranges.
2. **`resolve_redirect_url` (`capsec_carriers.rs:355-372`):** Treats any `location.starts_with('/')` as a same-origin path, turning a protocol-relative `Location: //evil.example/steal` into `https://api.example.com:443//evil.example/steal` so `prev_origin == current_origin` stays true and `Authorization: Bearer secret` is preserved. Uppercase schemes like `Location: HTTPS://...` also fail with `InvalidInput`.
3. **`parse_http_origin` (`capsec_carriers.rs:321-326`):** Checks `url.contains('@')` on the full URL string instead of checking parsed userinfo, falsely rejecting valid paths/queries containing `@`.

### Reachable trigger
1. Under a grant for `https://api.example.com` only, resolve the host to `0.0.0.0`, `100.100.100.200`, `[::]`, `100.64.0.1`, or `[::127.0.0.1]` via `ExactHttpCarrier::fetch`.
2. Return a redirect response with `Location: //evil.example/steal` on a request carrying `Authorization: Bearer secret` (or `Location: HTTPS://api.example.com/next`).
3. Fetch `https://api.example.com/users/@alice`.

### Actual vs. expected
- **Actual:**
  1. `0.0.0.0`, `100.100.100.200`, `[::]`, `100.64.0.0/10`, and `[::127.0.0.1]` return `Ok(200)` under a grant for `https://api.example.com` only.
  2. `Location: //evil.example/steal` resolves to `https://api.example.com:443//evil.example/steal` while preserving `Authorization: Bearer secret`, and uppercase `HTTPS://` fails with `InvalidInput`.
  3. `https://api.example.com/users/@alice` fails with `InvalidInput("URL must not contain userinfo")`.
- **Expected:** Allow only globally routable IPv4/IPv6 addresses unless explicitly granted (rejecting unspecified, loopback, private, link-local, CGNAT `100.64.0.0/10`, multicast, broadcast, reserved, and IPv4-compatible IPv6); resolve redirects with `url::Url::parse(current_url)?.join(location)`; and reject userinfo via parsed `Url::username()` / `Url::password()`.
