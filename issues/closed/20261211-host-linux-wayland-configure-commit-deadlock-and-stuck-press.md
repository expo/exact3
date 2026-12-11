# `host/linux` Wayland `xdg_surface::Configure` misses `wl_surface.commit()` and deadlocks remap while `waiting == true`; `wl_pointer::Leave` leaves `pressed` stuck

**Status:** Closed
**Systems:** host/linux (`src/wayland.rs`, `src/host/pointer.rs`)
**Author:** audit
**Date:** 2026-12-11
**Resolution:** Tracked `pending_configure` on `xdg_surface::Event::Configure` in `host/linux/src/wayland.rs` so acknowledged configures bypass `state.waiting` and commit either a fresh buffer or `wl_surface.commit()`, and added `Input::PointerLeave` / `Host::pointer_leave` wired to `wl_pointer::Event::Leave` and pointer capability loss to clear `Host.pressed`. Added regression coverage in `host/linux/tests/regressions.rs`.
**Severity:** P1
**Related:** LLP 1184 (lost wakeups and stalled pumps; incomplete reset)

Verification: verified by reading at `72b1785593` (audited at `6de1dc0c0c`).

`host/linux/src/wayland.rs` has two Wayland protocol and input-state defects:

1. **`xdg_surface::Configure` commit omission and remap deadlock (`wayland.rs:156-163, 411-415`):** `xdg_surface::Event::Configure` calls `shell.ack_configure(serial)` immediately, which is double-buffered and requires a subsequent `wl_surface.commit()`. When a same-size `Configure` arrives (for example focus or activation change) while `!host.stale()`, no `commit()` is issued. Worse, if the compositor withholds `wl_callback::Done` while the window is hidden or on another workspace (`state.waiting == true`) and later sends `Configure` on remap or resize expecting a buffer commit before resuming frame callbacks, `if state.configured && !state.waiting` (`wayland.rs:156`) never commits, deadlocking rendering permanently.
2. **Stale `Host.pressed` across pointer leave (`wayland.rs:479-486, 552-596`):** Neither `wl_pointer::Event::Leave` nor loss of seat pointer capability clears `Host.pressed` (unlike keyboard `Leave` and touch cancellation).

### Reachable trigger
1. Switch a Wayland window to an occluded workspace so `wl_callback::Done` is paused (`state.waiting == true`), then remap or resize it so the compositor sends `xdg_surface::Configure`.
2. Press mouse button down over button `A`, drag outside the window and release outside (no `PointerUp` delivered), then press outside, drag back onto `A`, and release.

### Actual vs. expected
- **Actual:** Remapped/resized windows stay frozen waiting for a frame callback that will not arrive until `ack_configure` is committed; releasing a pointer button over `A` after leaving and re-entering spuriously activates `A` from stale `self.pressed == Some(A)`.
- **Expected:** Commit after `ack_configure` (bypassing `state.waiting` when a new `Configure` requires a buffer/commit), and clear `Host.pressed` on `wl_pointer::Event::Leave` and pointer capability loss.
