# `data/seam` validation gaps: `body_from_refusal` allows `..`/`\0`, permissive `unbase64`, `auth` JSON duplicate-key differential, and `grants::admitting` drift

**Status:** Closed
**Systems:** Data seam request, encoding, auth, and grants (`data/seam/src/request.rs`, `data/seam/src/encoding.rs`, `data/seam/src/auth.rs`, `data/seam/src/grants.rs`)
**Author:** audit
**Date:** 2026-12-11
**Resolution:** Rejected `.`, `..`, and `\0` in `body_from_refusal` matching `body_to_refusal`, enforced strict RFC 4648 length/padding/canonical zero bits in `unbase64`, rejected duplicate top-level JSON keys in `after_key` and `auth::Session::from_json`, failed closed when `Url::parse(&session.callback)` returns `None` in `auth::check_grants`, and parsed the full grant set via `grants::parse` in `grants::admitting` matching `Store::new`; added regression tests in `data/seam/src/request_tests.rs` and `data/seam/src/lib.rs`.
**Severity:** P2
**Related:** LLP 1184 (Asymmetric pairs, Parser differential, Sibling drift)

Verification: verified by running at `72b1785593` (audited at `6de1dc0c0c`, first three verified by running; `grants::admitting` verified by reading).

Four parser and validation asymmetries exist in `data/seam`:
1. **`data/seam/src/request.rs:689-720`:** `body_from_refusal` does not reject `..` or `\0` segments (unlike sibling `body_to_refusal` at line 740).
2. **`data/seam/src/encoding.rs:30-53`:** `unbase64` accepts truncated 1-character inputs, over-padded inputs, and non-zero trailing pad bits.
3. **`data/seam/src/encoding.rs:177-217` and `data/seam/src/auth.rs:52-98, 437-442`:** `after_key` returns the first occurrence of a duplicate JSON key while `JSON.parse`/`serde_json` return the last occurrence; additionally, `auth.rs:437-442` fails open when `Url::parse` returns `None`.
4. **`data/seam/src/grants.rs:133-156`:** `admitting` parses grant lines independently rather than failing the whole set on a malformed line as `Store::new` does.

### Reachable trigger
1. Call `body_from_refusal("app:/tmp/../../etc/passwd")` or `body_from_refusal("app:/tmp/a\0b")`.
2. Call `unbase64("A")`, `unbase64("AQ=====")`, or `unbase64("AB==")`.
3. Pass duplicate-key JSON (first value `"https://good.example/auth"`, second value `"https://evil.example/steal"`) through `auth::Session::from_json` and a downstream `serde_json`/`JSON.parse` consumer.
4. Pass a grant list containing one malformed line to `grants::admitting`.

### Actual vs. expected
- **Actual:**
  1. `body_from_refusal` returns `None` (accepts both paths).
  2. `unbase64("A") == Some([])`, `unbase64("AQ=====") == Some([1])`, `unbase64("AB==") == Some([0])`.
  3. `after_key` validates `"https://good.example/auth"` while downstream JSON parsers use `"https://evil.example/steal"`, and `Url::parse` returning `None` fails open.
  4. `grants::admitting` ignores malformed lines instead of rejecting the grant set.
- **Expected:** Reject `..` and `\0` in `body_from_refusal` matching `body_to_refusal`, enforce strict RFC 4648 base64 length/padding/canonical zero bits in `unbase64`, reject duplicate JSON keys and unparseable URLs in `auth`, and fail the entire grant set on any malformed line in `grants::admitting` matching `Store::new`.
