# `game/2d`: `ScreenHud::forget_view` panics (`E0219`) on clipped HUD views and leaks GPU payloads on unclipped views

**Status:** Closed
**Systems:** game (`game/2d/src/hud.rs`, `game/render-core/src/renderer/sync.rs`)
**Author:** audit
**Date:** 2026-12-11
**Resolution:** Deferred `ScreenHud::forget_view` cleanup via `pending_views` so teardown `sync` removes all view records and frees their payloads before releasing clips, with clipped and 200-cycle unclipped regression test `screen_hud_forget_view_handles_clipped_views_without_panic_and_reuses_payloads` in `game/2d/tests/screen_hud.rs`.
**Severity:** P1
**Related:** LLP 1184 (out of order, incomplete teardown, resource leak)

Verification: verified by running at `72b1785593` (audited at `6de1dc0c0c`).

`Renderer::forget_view` (`game/render-core/src/renderer/sync.rs:533-575`) calls `slot.producer.forget_view(view)` at line 533 before running the teardown `draw_looks(..., gone = true)` `sync` at line 551. `ScreenHud::forget_view` (`game/2d/src/hud.rs:615-639,480-540`) immediately removes the view's `self.held` entries and pushes zero-refcount clip IDs onto `self.pending_free`. When teardown `sync` immediately runs:

- For clipped views, the first lines of `sync` (`hud.rs:637-639`) call `out.free_clip(id)` while the view's records in `slot.store` still reference that clip, causing `ClipTable::free` to panic with `E0219`.
- For unclipped views, clearing `self.held` causes `sync_single`/`sync_glyphs` to see `old = (0, None)` and skip `remove_parts`; fallback `slot.store.remove` at `sync.rs:566` drops the record without freeing its payload, leaking `Payloads` slots on every attach/forget cycle.

### Reachable trigger
Attach a view rendering a `HudRect`/`HudSprite`/`HudText`/`HudNumber` (with or without `.clip(...)`) to `Renderer::for_post` with `Sprites::screen_hud()`, sync the view, and call `renderer.forget(view)`.

### Actual vs. expected
- **Actual:** With `.clip(...)`, `renderer.forget(view)` panics (`screen_hud passed an invalid, stale, foreign, or still-referenced clip`); without `.clip(...)`, 200 attach+forget cycles grow `ScreenHud`'s payload `CreateBuffer` to `12288` bytes (256 x 48 B slots) for 1 live rect.
- **Expected:** Remove records and free their payloads before freeing clips (deferring `self.held` / `pending_free` teardown until the teardown `sync` removes parts, or freeing records cleanly inside `forget_view` / `sync`) with zero clip panics and zero payload leaks.
