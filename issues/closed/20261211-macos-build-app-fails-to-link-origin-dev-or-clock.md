# macOS `build_app` fails to link Origin apps in dev mode (`release: false`) or with timers (`clock: true`)

**Status:** Closed
**Systems:** host/macos (`src/links.rs`, `src/build.rs`, `swift/ControlServer.swift`)
**Author:** audit
**Date:** 2026-12-11
**Resolution:** Declared and aliased `exact_origin_view_{live_clock,deadline,wake}` in `host/macos/src/links.rs` for Origin products with timers, routed `ControlServer.swift` through generated `queryAppSessionURL`, and omitted unexported `exact_session_fixtures` and `exact_session_url` on Origin dev builds.
**Severity:** P0
**Related:** LLP 1184 (feature-flag and link-unit seams; asymmetric pairs), LLP 1252 Slice 2

Verification: verified by running at `72b1785593` (audited at `6de1dc0c0c`).

When building an Origin app for macOS in default dev mode (`development: true`) or with timers/debounces (`clock: true`), `host/macos/src/links.rs:46-95, 375-427, 951-974`, `host/macos/src/build.rs:364-372, 598-600`, and `host/macos/swift/ControlServer.swift:147` emit calls to `exact_session_fixtures`, `exact_session_url`, and unprefixed `exact_session_live_clock` / `exact_session_deadline` / `exact_session_wake`. `exact-apple-origin` does not export `exact_session_fixtures`, `exact_session_url`, or unprefixed clock symbols (it exports `exact_origin_view_live_clock`, `exact_origin_view_deadline`, and `exact_origin_view_wake`).

### Reachable trigger
1. Run `exact build macos` (without `--release`) on `apps/notebook`, or build any macOS Origin app declaring a timer or debounce (also confirmed by running `exact_macos::links::emit_links` with `development: true, clock: true`).

### Actual vs. expected
- **Actual:** `Links.swift` emits unexported `exact_session_fixtures` and `exact_session_live_clock` symbols without `exact_origin_view_*` aliases, failing the link step with undefined symbols.
- **Expected:** Alias clock symbols to `exact_origin_view_{live_clock,deadline,wake}` for Origin products and omit/stub `exact_session_fixtures` and `exact_session_url` (or route them through Origin's exported symbols) in dev mode.
