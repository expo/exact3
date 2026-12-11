# `secrets`: `SecretScope::canonical_target_name` allows `/` delimiter injection across app, drive, and group scopes

**Status:** Closed
**Resolution:** Replaced naive `/`-delimited concatenation in `SecretScope::canonical_target_name` (`secrets/src/desktop.rs`) with fixed-position, percent-encoded tuple segments (`exact/v2/app:.../group:.../drive:.../key:...`) and control-character validation across all scope fields so distinct `(app_id, app_group, drive_scope, key)` tuples cannot collide, with regression tests in `secrets/src/desktop_tests.rs`.
**Systems:** secrets (`secrets/src/desktop.rs`), modules/packages (`modules/packages/local-auth/src/lib.rs`)
**Author:** audit
**Date:** 2026-12-11
**Severity:** P1
**Related:** LLP 1184 (trust boundaries, escaping and injection), LLP 1172.008 E13

Verification: verified by reading at `72b1785593` (audited at `6de1dc0c0c`).

`SecretScope::canonical_target_name` (`secrets/src/desktop.rs:74-92`, called by `DesktopSecretStore::read_secret`/`write_secret` and `modules/packages/local-auth/src/lib.rs:94`) concatenates scope segments and the caller-supplied key with `/` delimiters without escaping or forbidding `/` (or reserved prefixes `drive:` / `group:`) in key names or scope identifiers. This breaks invariant 3 in `secrets/src/desktop.rs:12-13` requiring strict `(app_id, drive_scope, app_group)` isolation.

### Reachable trigger
Compute `SecretScope { app_id: "app1", app_group: None, drive_scope: None }.canonical_target_name("drive:d1/token")` and compare against `SecretScope { app_id: "app1", app_group: None, drive_scope: Some("d1") }.canonical_target_name("token")` (and identically for `"group:g1/secret"`).

### Actual vs. expected
- **Actual:** Both distinct scopes produce the identical target string `"exact/app1/drive:d1/token"`, permitting cross-drive, cross-group, or cross-app secret reads and overwrites.
- **Expected:** Encode or forbid `/` delimiters and unambiguously tag every scope tuple field so no two distinct `(app_id, app_group, drive_scope, key)` tuples can collide.
