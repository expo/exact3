# macOS host subsystems: `ControlServer` main-thread block/`SIGPIPE`, `Images` flight race, `Wake` stale cancel, `WorldView` silent audio, `VideoView` path traversal, `Scroll`/`Toolbar`/`Transport`/`OriginStartup` bugs

**Status:** Open
**Systems:** host/macos (`swift/ControlServer.swift`, `swift/Images.swift`, `swift/Wake.swift`, `swift/WorldView.swift`, `swift/VideoView.swift`, `swift/Scroll.swift`, `swift/TransportHost.swift`, `swift/SessionView.swift`, `swift/OriginStartup.swift`, `src/links.rs`, `src/links_optional.rs`, `src/build.rs`), apple/swift (`OriginStartup.swift`)
**Author:** audit
**Date:** 2026-12-11
**Severity:** P1
**Related:** LLP 1184 (thread affinity; trust boundaries; incomplete reset; numeric narrowing), LLP 1252, LLP 1240.002, LLP 1240.003, LLP 1227, LLP 1042, RULES.md P2, P12, P13

Verification: verified by reading at `72b1785593` (audited at `6de1dc0c0c`).

Audit of macOS host auxiliary subsystems identified the following concrete defects:

1. **`MacControlServer` (`ControlServer.swift:50-91`):** Executes blocking `read()` on `.main` (freezing the GUI), omits `SO_NOSIGPIPE` (killing the process with `SIGPIPE` if a client disconnects mid-write), and calls `close(listenFd)` synchronously instead of inside `acceptSource.setCancelHandler`.
2. **`MacImageLoader` (`Images.swift:155-159, 250-341`, `links.rs:821`):** `decodeAndFinish:315` calls `flights.removeValue(forKey: url)` without checking `=== flight` (deleting a newer replacement flight); multi-waiter requests decode only for an arbitrary `first` waiter's size; disk cache has no eviction cap and ignores `Cache-Control` freshness; `links.rs:821` leaves `--transport-origin` active in release builds.
3. **`MacWakeHost` (`Wake.swift:39-68`):** Timer handler does not check timer/token identity, so a late callback from a cancelled timer cancels a newly armed timer; skips `exact_armed_deadline_same`; unchecked `Int((delayMs * 1000.0).rounded(.up))` traps on huge/infinite deadlines.
4. **`MacWorldView` (`WorldView.swift:42-43, 58, 70-71, 94-99, 110-126, 171-188`):** `audio.attachIfReady` runs only once at mount (never in `drainOutputs()`), leaving sounding macOS worlds silent; `layer = CAMetalLayer()` after `wantsLayer = true` and fallback `?? CAMetalLayer()` risk a dangling unretained pointer; never calls `exact_world_set_visible`, `suspended`, `ended`, or handles `viewDidChangeBackingProperties`; leaks `MacWorldWake` if mount returns `nil`.
5. **`SceneVideoView` (`VideoView.swift:95-125, 144-169`):** `resolveURL()` allows `file://` URLs and `..` path traversal (unlike `apple/video/VideoView.swift:263-301`); `AVPlayerLooper` KVO observes the template `item` instead of `queuePlayer.currentItem`; `none`/`scale-down` erroneously divides `presentationSize` by `backingScaleFactor`.
6. **`Scroll.swift` (`Scroll.swift:93-157, 197-240`):** Zero-delta `.began` latches the wrong scroller; momentum events after scroll chaining leak back to the inner scroller (`!latchedToSelf && momentumPhase == []`); horizontal knob drags are mishandled.
7. **`MacToolbarHost` (`links_optional.rs:340-367`):** `if items.isEmpty && !showBack { return }` skips clearing stale toolbar items and the Back button on pop to root, and collects `ChromeItem` across all routes instead of only the active route.
8. **`TransportHost` and `dev` restamp (`TransportHost.swift:26-38`, `SessionView.swift:146-156`, `build.rs:770-984`):** Writes a single shared `Library/Caches/exact-macos-kept.bin` under the user caches directory (unscoped across apps) and never calls `openKept()`; `build_or_stamp_dev_host` (`exact dev macos`) hardcodes `tier2: false, video: false`, never updates `Info.plist` on restamp, and never cleans stale `assets/`.
9. **`OriginStartup` integer trap (`host/macos/swift/OriginStartup.swift:110`, sibling `apple/swift/OriginStartup.swift:149`):** Unchecked `Int(ns)` on a `UInt64` deadline traps on `u64::MAX` or any value `> Int.max`.

### Reachable trigger
1. Connect a slow or disconnecting client to `MacControlServer`; load/cancel images concurrently or run a release macOS build; arm overlapping or large timers; launch a sounding world or a `<video>` with `../` / looping; scroll nested scrollers; pop to root in a toolbar app; run two macOS transport apps or `exact dev macos` restamp; or supply a `UInt64` deadline `> Int.max` to `OriginStartup`.

### Actual vs. expected
- **Actual:** Each subsystem fails via GUI freeze/`SIGPIPE`, dropped flights, silent world audio, `file://`/`..` video traversal, stale toolbar items, cross-app cache clobber, or Swift integer trap.
- **Expected:** Move `ControlServer` socket I/O off `.main` with `SO_NOSIGPIPE` and cancel-handler close; match flight identity and enforce cache/release bounds; validate wake timer tokens and clamp conversions; attach world audio in `drainOutputs()` and manage `CAMetalLayer`/lifecycle cleanly; confine video URLs like iOS; fix scroll latching/chaining; clear and scope toolbar items to the active route; scope kept cache per app and call `openKept()`; fix `dev` restamp flags/assets; and clamp `UInt64` deadlines before converting to `Int`.
