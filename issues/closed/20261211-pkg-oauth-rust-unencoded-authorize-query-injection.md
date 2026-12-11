# `@exact/oauth` Rust `OAuthClient::begin_authorize` omits query encoding, allowing OAuth parameter injection and `#fragment` corruption

**Status:** Closed
**Systems:** modules/packages (`modules/packages/oauth/src/lib.rs`, `modules/packages/oauth/android/ExactOAuth.kt`)
**Author:** audit
**Date:** 2026-12-11
**Resolution:** Percent-encoded all `OAuthClient::begin_authorize` query keys and values via `percent_encode_query_component`, refused reserved OAuth parameter overrides in `extra_params`, and inserted query parameters before `#fragment` in Rust `begin_authorize`/`build_logout_url` and Android `ExactOAuth.buildLogoutUrl`.
**Severity:** P1
**Related:** LLP 1184 (trust boundaries, escaping and injection), LLP 1172.008.000 §3.3

Verification: verified by reading at `72b1785593` (audited at `6de1dc0c0c`).

`OAuthClient::begin_authorize` (`modules/packages/oauth/src/lib.rs:311-340`, specifically `:325-340`) interpolates query parameters with raw `format!("{k}={v}")`, completely omitting `percent_encode_query_component` (which exists at line 209 and is used in `build_logout_url` at lines 450-470). Reserved OAuth parameters are also not protected from override via `extra_params`, and URLs containing `#fragment` have query parameters appended after the fragment (the same `#fragment` append bug occurs in `build_logout_url` at `src/lib.rs:469` and `ExactOAuth.kt:148`).

### Reachable trigger
Call `OAuthClient::begin_authorize` with a `redirect_uri` carrying query parameters (`https://app.example/cb?a=1&b=2`), or `extra_params` containing `("login_hint", "user@example.com&redirect_uri=https://evil.example/steal")` or `("scope", "openid profile")`, or an endpoint URL with `#fragment`.

### Actual vs. expected
- **Actual:** Unencoded `&` and `=` inject or override `redirect_uri`, `scope`, `state`, and `code_challenge` in the authorization URL, and `#fragment` turns appended parameters into fragment text (violating RFC 6749 §4.1.1).
- **Expected:** Percent-encode every query key and value with `percent_encode_query_component`, reject reserved OAuth parameter names in `extra_params`, and insert query parameters before any `#fragment` (or refuse endpoints containing `#`).
