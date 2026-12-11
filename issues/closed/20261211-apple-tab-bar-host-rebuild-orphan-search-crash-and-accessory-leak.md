# iOS `TabBarHost` orphans `adoptedNav` on rebuild, crashes on duplicate `rel="search"`, leaks accessory state, and miscomputes foldable safe rect

**Status:** Closed
**Resolution:** Detached adopted navigation controllers before replacing `slotControllers` on structure rebuild and tracked `selectedTabIndex` in `activeContainerController`, updated `tbc.tabBar.items` disabled state on iOS 18.0-18.3, limited `UISearchTab` creation to the first `rel="search"` item to prevent duplicate-identifier crashes, reset `autoresizingMask` and detached `layers[id]` in `releaseAccessory`, and measured `tbc.view` for multi-column splits in `contentSafeRect`.
**Systems:** apple/tabs (`TabBarHost.swift`), engine/core-engine (`src/tab_bar.rs`)
**Author:** audit
**Date:** 2026-12-11
**Severity:** P1
**Related:** LLP 1184 (OS-version cliffs; incomplete reset; UI modality disagreement), LLP 1059, LLP 1212

Verification: verified by reading at `72b1785593` (audited at `6de1dc0c0c`).

`apple/tabs/TabBarHost.swift` has five defects across tab mutation, iOS 18 APIs, search tabs, accessories, and foldables:

1. **Tab rebuild orphans `adoptedNav` and falls back to tab 0 (`TabBarHost.swift:446-509, 534-580`):** When tabs are dynamically added, removed, or reordered (`structureChanged == true`), `syncTabs` replaces `slotControllers` while `adoptedNav` is still a child of an old slot controller. On iOS 18+, `tbc.selectedTab?.viewController` can be `nil` on a newly assigned lazy `UITab`, causing `activeContainerController` to fall back to `slotControllers.first` and mount tab `N`'s navigation controller inside hidden tab `0`.
2. **Disabled tabs stay enabled on iOS 18.0-18.3 (`TabBarHost.swift:446-509`):** `tab.isEnabled` is gated on `#available(iOS 18.4, *)`, leaving disabled tabs visually enabled on iOS 18.0-18.3.
3. **Duplicate `rel="search"` crashes UIKit (`TabBarHost.swift:446-509`, `engine/core-engine/src/tab_bar.rs:237-244`):** Two tabs declaring `rel="search"` both create a `UISearchTab` with the same fixed system identifier, throwing `NSInternalInconsistencyException` ("duplicate tab identifier") when assigning `tbc.tabs = uiTabs`.
4. **`releaseAccessory()` leaks view/layer state (`TabBarHost.swift:641-680, 718-744`):** `syncAccessory` sets `view.autoresizingMask = [.flexibleWidth, .flexibleHeight]` and moves `layers[id]` into `wrap.layer`, while `releaseAccessory()` never resets `autoresizingMask = []` or detaches `layers[id]`.
5. **Foldable multi-column inset bug (`TabBarHost.swift:214-237`):** In multi-column split mode on unfolded foldables, `contentSafeRect` (line `219`) measures the narrow column-0 `adoptedNav` instead of `tbc.view`, dropping the right-edge tab rail inset.

### Reachable trigger
1. Dynamically add/remove/reorder tabs while on a non-zero tab on iOS 18+; mark a tab disabled on iOS 18.0-18.3; declare two `rel="search"` tabs; unmount a tab-bar accessory; or run a multi-column split view with a tab bar on an unfolded foldable.

### Actual vs. expected
- **Actual:** Navigation mounts into the wrong slot controller, disabled tabs remain enabled on iOS 18.0-18.3, duplicate search tabs crash with `NSInternalInconsistencyException`, accessory views retain mutated autoresizing/layer state, and right-edge rail insets are lost.
- **Expected:** Re-attach `adoptedNav` cleanly to the selected tab's slot controller without falling back to tab `0`, handle disabled state on iOS 18.0-18.3, enforce unique search tab identity (in engine and host), reset `autoresizingMask` and `layers[id]` in `releaseAccessory()`, and measure `tbc.view` in `contentSafeRect`.
