# `exact feedback send` path traversal in `--staged` / `sessionId`, `curl` flag injection in `--endpoint`, and token exposure

**Status:** Closed
**Systems:** CLI feedback command (`cli/src/ops/feedback/mod.rs`)
**Author:** audit
**Date:** 2026-12-11
**Resolution:** Enforced `is_safe_session_id` on `--staged`, deserialized `sessionId` (and `write_staged_in`), and delete `--id`; validated collector endpoints as `https://` (or literal loopback `http://127.0.0.1` / `http://[::1]`) with no userinfo or control chars; passed `--` before URLs and headers via `curl -K -` stdin config; created temp request body files with `O_EXCL` and mode `0600`; added regression tests in `cli/tests/feedback_v2.rs`.
**Severity:** P1
**Related:** LLP 1184 (Trust boundary, Path traversal, Command flag injection), LLP 1193 D2, P13

Verification: verified by running at `72b1785593` (audited at `6de1dc0c0c`).

`cli/src/ops/feedback/mod.rs:680-687, 751-793, 841-852, 951-958, 1027-1037` has four security defects:
1. `--staged` never calls `is_safe_session_id`, allowing relative traversal (`../`) or absolute paths to read arbitrary `.json` files outside `.exact3/feedback/staged/`.
2. `write_staged_in` (`mod.rs:682-683`) constructs the output filename directly from the JSON payload's `sessionId`, allowing arbitrary `.json` writes outside the app directory.
3. `collector_endpoint` does not validate an `https://` scheme (allowing cleartext HTTP) and `curl_request` passes `cmd.arg(url)` at line 792 without a `--` separator, enabling `curl` option-flag injection via `--endpoint`.
4. `curl_request` passes `X-Feedback-Token` / `X-Delete-Token` headers on `curl` argv (`ps`-visible) and writes body temp files in `/tmp` with default umask (`0644`, without `O_EXCL`).

### Reachable trigger
1. Run `exact feedback send --staged ../../../../outside` (or `--staged /abs/path`).
2. Place `"sessionId": "../../../../escaped_write"` inside that staged JSON file and invoke `exact feedback send`.
3. Run `EXACT3_FEEDBACK_AUTO_SEND=1 EXACT3_FEEDBACK_TOKEN=tok exact feedback send --endpoint=-K/nonexistent_curl_cfg`.

### Actual vs. expected
- **Actual:**
  1. Reads arbitrary `.json` files outside `.exact3/feedback/staged/`.
  2. Writes `/tmp/.../escaped_write.json` outside the app directory.
  3. Passes `-K/nonexistent_curl_cfg/v2/diary` as a `curl` option flag (`curl: option -K/nonexistent_curl_cfg/v2/diary: error encountered when reading a file`).
  4. Exposes auth tokens in process arguments and writes world-readable temp files in `/tmp`.
- **Expected:** Enforce `is_safe_session_id` on both `--staged` and deserialized `sessionId`, require an `https://` endpoint (with explicit loopback-only opt-in if needed), pass `--` before the URL in `curl`, pass auth headers via `curl` stdin config (`-K -`) rather than argv, and create temp files with `0600` + `O_EXCL`.
