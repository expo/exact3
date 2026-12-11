# `exact dev` loopback HTTP server lacks `Host`/`Origin` checks, bounds on `read_line`, symlink refusal, and connection concurrency

**Status:** Closed
**Systems:** CLI dev HTTP server (`cli/src/ops/dev/server.rs`)
**Author:** audit
**Date:** 2026-12-11
**Resolution:** Hardened `cli/src/ops/dev/server.rs` with strict loopback `Host`/`Origin`/`Sec-Fetch-Site` validation, bounded header-line reads under a per-connection deadline, symlink refusal (`symlink_metadata`, canonical root containment, and `O_NOFOLLOW`), bounded concurrent worker handling (`MAX_CONNECTIONS`), and control-character refusal on redirect `Location` headers; added regression tests in `cli/src/ops/dev.rs`.
**Severity:** P1
**Related:** LLP 1184 (Trust boundaries, Copy-paste drift), LLP 1193 D3.2, LLP 1199 D4

Verification: verified by reading at `72b1785593` (audited at `6de1dc0c0c`).

Unlike the hardened loopback server in `studio/server/src/main.rs`, `cli/src/ops/dev/server.rs:299-360, 461-481, 527-537, 608` omits five core HTTP server defenses:
1. No `Host` or `Origin` validation (vulnerable to DNS rebinding).
2. Unbounded `read_line` allocation when reading the request line/headers without `\n`.
3. `safe_join` checks lexical paths only; `fs::read` follows symlinks placed inside `gen-N`.
4. Single-threaded accept/handle loop lets a single idle TCP connection stall all browser polls and fetches for 2 seconds.
5. `Location: {loc}` response header formatting at line 608 does not strip `\r` or `\n`.

### Reachable trigger
Connect to the `exact dev` loopback port and send a request with `Host: evil.example:8765`, send a long line without `\n`, request a symlink inside `gen-N`, or open one idle TCP connection while another client fetches assets.

### Actual vs. expected
- **Actual:** DNS-rebinding `Host` headers are accepted, missing newlines grow memory without bound, symlinks inside `gen-N` are followed and served, one idle connection blocks all clients for 2 s, and `\r`/`\n` in redirect locations are not stripped.
- **Expected:** Enforce loopback `Host`/`Origin` validation, bound request line and header reads, refuse symlinks via `O_NOFOLLOW` / canonical root containment, handle concurrent connections with bounded worker/deadline limits, and reject `\r`/`\n` in `Location` headers (matching `studio/server/src/main.rs`).
