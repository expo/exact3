# `game/session`: `Session::load` leaks stale `resume`/`probe_fork` across worlds, and `Session::adopt_staged` drops `self.capabilities`

**Status:** Closed
**Systems:** game (`game/session/src/lib.rs`, `game/session/src/reload.rs`)
**Author:** audit
**Date:** 2026-12-11
**Resolution:** Cleared `s.resume` and `s.probe_fork` in `Session::load` and forwarded `self.capabilities` into `Renderer::new` in `Session::adopt_staged`, with regression test `load_clears_stale_resume_and_probe_fork_and_adopt_staged_forwards_capabilities` in `game/session/tests/reload.rs`.
**Severity:** P2
**Related:** LLP 1184 (incomplete reset, dropped plumbing)

Verification: verified by running at `72b1785593` (audited at `6de1dc0c0c`).

Two state-continuity bugs exist in `game/session`:

1. **Stale `resume` / `probe_fork` across `Session::load` (`game/session/src/lib.rs:719-754`):** `Session::load` replaces `self.sim` without clearing `self.resume` or `self.probe_fork`. On the next `advance()`, `run_resume()` injects the previous world's stashed control-release events into the newly loaded world, and `take_fork_save()` returns the previous world's fork.
2. **Dropped `self.capabilities` in `Session::adopt_staged` (`game/session/src/reload.rs:96-110`, specifically `:105`):** Passes `Capabilities::default()` instead of `self.capabilities` to `Renderer::new` (unlike `Session::make` at `lib.rs:333-338`), silently disabling `ASTC`, `BC`, and `BASE_INSTANCE` after hot reload.

### Reachable trigger
1. Run `session.load(&save1)` -> `session.resume_live()` -> `session.load(&save2)` (with a held control in `save2`) -> `session.advance(1)`, or call `session.take_fork_save()`.
2. Call `session.set_capabilities(BASE_INSTANCE | ASTC)` followed by `session.adopt_staged(...)`.

### Actual vs. expected
- **Actual:** `save2`'s held controls drop from `1` to `0` due to `save1`'s leaked `resume`; `adopt_staged` creates a renderer with `Capabilities(0)` instead of `BASE_INSTANCE | ASTC`.
- **Expected:** Clear `self.resume` and `self.probe_fork` in `Session::load`, and forward `self.capabilities` into `Renderer::new` in `Session::adopt_staged`.
