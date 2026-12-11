# macOS `postAppBack` (`Cmd-[`, Toolbar Back, `ControlServer` `back`) never runs a turn, stalling Back navigation

**Status:** Closed
**Systems:** host/macos (`src/links.rs`, `swift/Router.swift`), apple (`src/captured_session.rs`)
**Author:** audit
**Date:** 2026-12-11
**Resolution:** Updated `postAppBack` in `host/macos/src/links.rs` to invoke `exact_session_run(session)` after `exact_session_back(session)` so Back navigation produces a revision immediately.
**Severity:** P0
**Related:** LLP 1184 (lost wakeups and stalled pumps; asymmetric pairs), LLP 1252 Slice 1c, RULES.md P10

Verification: verified by running at `72b1785593` (audited at `6de1dc0c0c`).

`host/macos/src/links.rs:271-274` emits `postAppBack` calling only `exact_session_back(session)` without `exact_session_run(session)`. Because `exact_session_back` (`apple/src/captured_session.rs:58-60`) only calls `session.post(Event::Back)` without running a turn, `Router.swift:46-52` immediately invokes `take()` which returns `nil` (contrast iOS `apple/swift/Navigation.swift:820-824` calling `runPosted()`).

### Reachable trigger
1. Push a route in any routed macOS app and press `Cmd-[`, click the toolbar Back button, or send `back` through `ControlServer` (confirmed by running `exact_macos::links::emit_links`, verifying `exact_session_back(session)` is emitted without `exact_session_run(session)`).

### Actual vs. expected
- **Actual:** `take()` sees no revision and the user stays stranded on the pushed screen.
- **Expected:** Call `exact_session_run(session)` after `exact_session_back(session)` in `postAppBack` (matching iOS `Navigation.swift:820-824`).
