# `grants`: `GrantSet::parse` and `policy_parse` silently widen path-scoped URLs, admit non-HTTP `net.fetch` schemes, and accept empty-label hosts

**Status:** Closed
**Resolution:** Added strict origin-grant parsing (`origin_grant`) refusing non-empty paths, queries, and fragments in `GrantSet::parse` and `policy_parse`, restricted `net.fetch` origin and subdomain grants to `http`/`https`, and rejected hostnames with empty DNS labels in `origin`, `host_strictly_under`, `is_local_domain_suffix`, and `is_local_network`, with regression tests in `grants/src/lib.rs`, `grants/src/subsumes.rs`, and `grants/src/policy_tests.rs`.
**Systems:** grants (`grants/src/lib.rs`, `grants/src/policy_parse.rs`, `grants/src/subsumes.rs`, `grants/src/local.rs`)
**Author:** audit
**Date:** 2026-12-11
**Severity:** P1
**Related:** LLP 1184 (trust boundaries, fail-open parsing)

Verification: verified by reading at `72b1785593` (audited at `6de1dc0c0c`).

Three URL and host-matching admissions in `grants/` silently widen granted authority:

1. **Path-scoped URLs silently widened (`grants/src/lib.rs:806-826`, `grants/src/policy_parse.rs:381`):** `origin(raw, false)` strips URL paths instead of refusing them (unlike `wildcard == true` and `policy_tests.rs:106` refusing `"pathPrefix"`).
2. **Non-HTTP schemes accepted for `net.fetch` (`grants/src/lib.rs:668-691`):** Scheme restriction is applied to `net.websocket` at line 678, but `net.fetch` accepts arbitrary schemes such as `ftp://` and `ws://`.
3. **Empty-label hosts accepted (`grants/src/subsumes.rs:10-13`, `grants/src/local.rs:38-39`):** `host_strictly_under` and `is_local_network` accept leading empty labels (e.g., `"..site.example"` under `"site.example"`, and a dot-prefixed local TLD formed as `".."` + `"local"`), reachable via WHATWG `origin_of("https://..site.example")`.

### Reachable trigger
1. Parse `GrantSet::parse("net.fetch https://api.example/only-v1")` or `grants.json` containing `{"kind":"origin","origin":"https://api.example/only-v1"}`.
2. Parse `GrantSet::parse("net.fetch ftp://files.example")` or `GrantSet::parse("net.fetch ws://socket.example")`.
3. Call `host_strictly_under("..site.example", "site.example")` or `is_local_network` with `".."` concatenated with `"local"`.

### Actual vs. expected
- **Actual:** Path-restricted URLs silently grant the entire origin; `net.fetch` admits `ftp://` and `ws://`; `host_strictly_under` and `is_local_network` return `true` for malformed empty-label hostnames.
- **Expected:** Refuse non-empty paths/queries/fragments on origin grants, restrict `net.fetch` to `http`/`https`, and reject hostnames containing empty DNS labels.
