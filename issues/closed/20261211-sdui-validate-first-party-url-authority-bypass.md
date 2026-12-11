# `validate_first_party_url` bypassed by `127.0.0.1.evil.example`, `localhost@evil.example`, and CRLF injection

**Status:** Closed
**Systems:** SDUI server SDK URL validation (`sdui/server/src/sdk.rs`)
**Author:** audit
**Date:** 2026-12-11
**Resolution:** Replaced prefix checks in `validate_first_party_url` with strict authority and port parsing, rejecting control/whitespace/backslash characters, userinfo (`@`), and non-exact loopback hosts; added bypass regression cases in `sdui/server/tests/first_party.rs`.
**Severity:** P1
**Related:** LLP 1184 (Trust boundary, URL authority parsing), LLP 1193 D2, LLP 1210.000 D1.1

Verification: verified by running at `72b1785593` (audited at `6de1dc0c0c`).

`validate_first_party_url` in `sdui/server/src/sdk.rs:310-329` relies on naive `starts_with` prefix checks for loopback hosts and fails to reject userinfo (`@`) or control/CRLF characters.

### Reachable trigger
Call `validate_first_party_url` with any of:
- `validate_first_party_url("http://127.0.0.1.evil.example/feed", true)`
- `validate_first_party_url("http://localhost@evil.example/feed", true)`
- `validate_first_party_url("https://good.example\r\nX-Inj: 1", false)`

### Actual vs. expected
- **Actual:** All three inputs return `Ok(())`.
- **Expected:** Parse the URL authority strictly, reject userinfo (`@`) and control/whitespace characters, and verify exact host boundaries for loopback allowances (matching `toolchain/src/http.rs:114-142`).
