# `loop/src`: `ps` 80-column truncation skips killing leaked process groups, privacy check misses `file://` home paths and `//` email comments, and non-UTF-8 diffs abort all checks

**Status:** Closed
**Systems:** loop (`loop/src/process.rs`, `loop/src/checks.rs`, `loop/src/checks/format.rs`)
**Author:** audit
**Date:** 2026-12-11
**Resolution:** Passed `-ww` to `ps` in `leader_matches` (`loop/src/process.rs`), preserved `file://` home-path scanning and restricted schemeless URL authority stripping so `//` comments cannot mask email addresses (`loop/src/checks.rs`), and added lossy UTF-8 capture (`work.capture_lossy`) for `git diff-tree -p` in `loop/src/checks/format.rs`.
**Severity:** P1
**Related:** LLP 1184 (OS and environment cliffs, regex escaping and match order, error propagation)

Verification: verified by running at `72b1785593` (audited at `6de1dc0c0c`).

Three operational and check-pipeline defects exist in `loop/src/`:

1. **`ps` 80-column truncation skips `SIGKILL` (`loop/src/process.rs:217-227,289-294`):** `leader_matches` invokes `ps -o lstart=,args= -p <pgid>` without `-ww`. Because the `lstart` and `sh -c "..."` prefix uses 70 columns, `exact-watch-<pid>-<seq>` starts at column 71 and truncates to `exact-watc` whenever `COLUMNS=80` on Linux or stdout is piped on macOS BSD `ps`. `leader_matches` returns `Some(false)`, treating the live supervised process group as a reused PID, unlinking its record, and returning `Ok(())` without sending `SIGKILL` before releasing exclusive hourly reservations.
2. **Privacy check bypasses (`loop/src/checks.rs:584-588,635-636,681-692`):** (a) `file://` URIs carrying macOS or Linux home-directory prefixes are stripped by `url_tokens` before the `home-path` pattern runs (unlike `gate.rs:249`); (b) `urls` makes the scheme optional without requiring a path or `:pw@`, so C/Rust/JS/Swift `//` or `///` line comments immediately followed by a non-reserved email address are erased as `"URL"` and bypass the `email` check.
3. **Non-UTF-8 diff aborts all revision checks (`loop/src/checks/format.rs:132-135`, `loop/src/checks.rs:280-286`):** `work.capture` (`merged: false`) errors with `"helper output is not UTF-8"` whenever `git diff-tree -p` outputs a non-UTF-8 text fixture (`b"caf\xe9\n"`) or a small NUL-free binary file, causing `checks::for_gate` to discard the entire `CheckReport` (`checks: None`, single opaque `revision:discovery` failure) and suppress all privacy, format, and conflict diagnostics.

### Reachable trigger
1. Run `COLUMNS=80 ps -o lstart=,args= -p <pid>` on a live supervised `exact-watch-...` process group (or pipe BSD `ps` on macOS).
2. Run `exact-loop check` on a file containing a `file://` URI with a user home directory prefix or a `//`-prefixed line comment containing a non-reserved email address.
3. Commit a fixture containing `b"caf\xe9\n"` or a small NUL-free PNG and run `exact-loop gate --base main`.

### Actual vs. expected
- **Actual:** `leader_matches` sees `... exact-watc` (`token_ok = false`) and leaks the live process group; `exact-loop check` returns `passed: true, findings: []` on both privacy bypass shapes; `exact-loop gate --base main` aborts with `revision:discovery: check-failed: helper output is not UTF-8`.
- **Expected:** Pass `-ww` to `ps` in `leader_matches`; preserve `file://` home-path scanning and avoid stripping `//` comments as URLs in `Patterns::scan`; handle non-UTF-8 `git diff-tree -p` output lossily or per-path without aborting the full `CheckReport`.
