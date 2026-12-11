# `game/native`: `Both<G>` `ApplicationHandler` omits `device_event`, breaking pointer-locked `PointerMotion` in default `exact_game_native::run`

**Status:** Closed
**Systems:** game (`game/native/src/window/both.rs`, `game/native/src/window.rs`)
**Author:** audit
**Date:** 2026-12-11
**Resolution:** Forwarded `ApplicationHandler::device_event` in `Both<G>` (`game/native/src/window/both.rs`) to the chosen native/wgpu `App` handler, with a parity test ensuring every `ApplicationHandler` method implemented by `App` is forwarded by `Both`.
**Severity:** P1
**Related:** LLP 1184 (dropped plumbing, copy-paste drift)

Verification: verified by reading at `72b1785593` (audited at `6de1dc0c0c`).

`Both<G>` (`game/native/src/window/both.rs:64-94`), the winit `ApplicationHandler<Note>` wrapper used by default `exact_game_native::run(options)` (via `chosen::run` -> `window::both::main`), forwards every `ApplicationHandler` method except `device_event`, inheriting winit's no-op default (contrast `game/native/src/window.rs:610-617`). Because `App::window_event` (`window.rs:669`) suppresses `CursorMoved` while pointer capture is active, pointer-locked games receive zero `PointerMotion` input under `exact_game_native::run`.

### Reachable trigger
Launch any macOS or Linux game via default `exact_game_native::run(options)`, capture/lock the pointer, and move the mouse.

### Actual vs. expected
- **Actual:** `device_event` is silently dropped by `Both<G>`, delivering zero `PointerMotion` events while pointer-locked.
- **Expected:** Forward `device_event` from `Both<G>` to the inner handler matching `game/native/src/window.rs:610-617`.
