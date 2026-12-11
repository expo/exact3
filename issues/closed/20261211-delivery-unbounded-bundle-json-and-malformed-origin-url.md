# `delivery`: `stage_and_activate_json` parses unbounded JSON before signature verification, and `validate_origin_url` admits malformed `https://` authorities

**Status:** Closed
**Resolution:** Enforced `BUNDLE_JSON_LIMIT` before deserializing `SignedUpdateBundle` in `HostSession::stage_and_activate_json` (`delivery/src/host.rs`), rejected non-lowercase hex and duplicate digest keys in `decode_hex` (`delivery/src/lib.rs`) and `stage_and_activate_json`, and hardened host/port (`1..=65535`)/literal loopback (`127.0.0.1` and `[::1]`) validation in both `delivery/src/lib.rs` and `toolchain/src/http.rs`, with regression tests in `delivery/tests/host.rs` and `toolchain/tests/confined_and_http.rs`.
**Systems:** delivery (`delivery/src/host.rs`, `delivery/src/lib.rs`), toolchain (`toolchain/src/http.rs`)
**Author:** audit
**Date:** 2026-12-11
**Severity:** P1
**Related:** LLP 1184 (trust boundaries, unbounded allocation before validation), LLP 1193 D2.1

Verification: verified by reading at `72b1785593` (audited at `6de1dc0c0c`).

1. **Unbounded pre-signature JSON deserialization (`delivery/src/host.rs:498-520`, `delivery/src/lib.rs:163`):** `HostSession::stage_and_activate_json` (reached from Apple FFI `exact_delivery_apply_update` and Android `Command::ApplyUpdate`) passes unbounded `bundle_json` straight into `serde_json::from_slice::<SignedUpdateBundle>` — allocating arbitrary unverified `blobs: BTreeMap<String, Vec<u8>>` before Ed25519 signature verification (unlike `stage_metadata_json` at line 425 which enforces `METADATA_JSON_LIMIT`). Furthermore, `decode_hex` at `delivery/src/lib.rs:163` accepts uppercase hex, enabling duplicate-digest key collisions in `bundle.blobs`.
2. **Fail-open `validate_origin_url` (`delivery/src/lib.rs:288-311`, sibling `toolchain/src/http.rs:114-142`):** `"https" => true` admits malformed authorities such as `https://:443`, `https://host.example:99999`, `https://[invalid`, and `https://evil.example"onclick=`; `"http"` admits `http://127.0.0.1:0` and arbitrary `127.x.y.z` addresses contrary to LLP 1193 D2.1's literal `127.0.0.1` / `[::1]` loopback rule.

### Reachable trigger
1. Pass a multi-hundred-megabyte unverified JSON payload (or mixed-case hex digest keys) to `HostSession::stage_and_activate_json`.
2. Pass `https://:443`, `https://host.example:99999`, `https://evil.example"onclick=`, or `http://127.0.0.1:0` to `validate_origin_url`.

### Actual vs. expected
- **Actual:** Unverified JSON allocates unbounded memory before signature verification, uppercase hex collides with lowercase digest keys, and malformed `https://` / non-canonical `http://` loopback URLs pass validation.
- **Expected:** Enforce a strict size cap before deserializing `SignedUpdateBundle`, reject non-lowercase hex in `decode_hex`, and validate host, port (`1..=65535`), and literal `127.0.0.1`/`[::1]` loopback rules in `validate_origin_url` and `toolchain/src/http.rs`.
