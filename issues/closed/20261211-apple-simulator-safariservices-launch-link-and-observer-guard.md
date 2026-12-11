# `exact-apple-tool` links `-needed_framework SafariServices` on iOS Simulator outside LLP 1177.013 hardware scope and `FrameObserver` lacks non-`--tree` invalidation guard

**Status:** Closed
**Resolution:** Gated -needed_framework SafariServices to device builds (!simulator) in apple/tool/src/build/swift_link.rs, updated apple/tool/tests/carrier/launch_link.rs, and invalidated FrameObserver's CADisplayLink after the initial mark tick when --tree is absent in apple/swift/Observation.swift.
**Systems:** apple/tool (`build/swift_link.rs`, `tests/carrier/launch_link.rs`), apple/swift (`Observation.swift`)
**Author:** audit
**Date:** 2026-12-11
**Severity:** P2
**Related:** LLP 1177.013, LLP 1172 (P9), LLP 1172.010

Verification: verified by running and profiling with `vmmap` and `sample` on iOS 27.0 Simulator at `7736324c1`.

1. **Simulator `-needed_framework SafariServices` penalty:** `apple/tool/src/build/swift_link.rs:520` unconditionally passes `-Xlinker -needed_framework -Xlinker SafariServices` whenever `ctx.launch_link` is true, including on iOS Simulator builds. `LLP 1177.013` measured this optimization strictly on physical iPhone hardware (`apple/README.md`: *"Other Apple platforms receive no change because the reading is an iPhone's"*). On iOS 27.0 Simulator, `sample` shows `dyld_sim` spends **~1.3–1.9 s of 100% CPU** walking load commands across SafariServices' transitive dependency closure at launch and maps ~100 MB of read-only `__DATA`/`__DATA_CONST` pages (inflating Simulator RSS to ~290 MB even though actual physical dirty footprint is 18.4 MB).
2. **`FrameObserver` teardown guard (`apple/swift/Observation.swift:69`):** If `FrameObserver` is started without `--tree` (e.g., `--launch-mark` when `reportLaunchMark()` does not exit), `guard ticks >= 3, let controller = controller, let name = argument("--tree") else { return }` leaves the `CADisplayLink` running forever instead of invalidating once no observation caller remains.

### Expected
1. Default `-needed_framework SafariServices` to physical iOS device builds (`!simulator && ctx.launch_link`, or explicit opt-in) while keeping device builds identical to LLP 1177.013; update `apple/tool/tests/carrier/launch_link.rs` to assert the device vs. simulator link contract explicitly.
2. In `apple/swift/Observation.swift::FrameObserver.frame`, invalidate `link` after the initial `reportLaunchMark()` tick whenever `argument("--tree") == nil` and no further observation is pending.
