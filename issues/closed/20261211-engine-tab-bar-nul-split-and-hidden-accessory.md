# `tab_bar.rs` NUL-delimited `TabBarItem` spec splits titles with `\0` and `find_accessory` projects hidden accessories

**Status:** Closed
**Resolution:** Switched `TabBarItem` spec encoding in `engine/core-engine/src/tab_bar.rs` and decoding in `apple/tabs/TabBarHost.swift` to length-prefixed framing matching `encode_chrome_spec`, and suppressed sibling `TabBarAccessory` projection when the tablist's enclosing ancestor has `display: none`.
**Systems:** Core engine native tab bar projection (`engine/core-engine/src/tab_bar.rs`)
**Author:** audit
**Date:** 2026-12-11
**Severity:** P3
**Related:** LLP 1184 (Escaping, Visibility propagation)

Verification: verified by running at `72b1785593` (audited at `6de1dc0c0c`, both triggers reproduced under `--cfg exact_native --cfg exact_typography --cfg exact_canvas_images`).

`engine/core-engine/src/tab_bar.rs` has two native tab bar projection bugs:
1. Line 178 encodes `TabBarItem` specs as `"{title}\0{symbol}\0{badge}"`, unlike sibling `native.rs:400` (`encode_chrome_spec`), which uses length-prefixed encoding so `\0` round-trips cleanly. Swift's `split(separator: "\0", maxSplits: 2)` (`TabBarHost.swift:352`) splits on any `\0` in the authored tab title.
2. `find_accessory` (`tab_bar.rs:376-384`) inspects direct siblings of `tablist` via `is_accessory(sib)`, which checks only `sib`'s own `Display::None` and ignores whether `tablist`'s enclosing parent/ancestor has `display: none`.

### Reachable trigger
1. Author a tab item with title `"Home\0Tab"` and SF Symbol `"house"`.
2. Wrap both `navigationTabAccessory=true` and `role="tablist"` inside `<column display="none">`.

### Actual vs. expected
- **Actual:**
  1. Swift decodes `title="Home"`, `symbol="Tab"`, `badge="house\0"`, breaking the SF Symbol and fabricating a badge.
  2. `tab_bar.rs` emits `TabBar { hidden: 1, accessory: 3 }` and `TabBarAccessory { node: 3 }` even though the accessory is inside a `display: none` parent wrapper.
- **Expected:** Encode `TabBarItem` specs with length-prefixed framing matching `encode_chrome_spec`, and suppress `TabBarAccessory` projection when the enclosing tablist parent/ancestor has `display: none`.
