# iOS `WorkerCoreTextMeasurer` uses inverted `WhiteSpace` enum discriminants, corrupting `pre-wrap` and `nowrap` layout

**Status:** Closed
**Systems:** apple/worker (`CoreTextMeasure.swift`), kernel (`tables/schema.json`)
**Author:** audit
**Date:** 2026-12-11
**Resolution:** Aligned `apple/worker/CoreTextMeasure.swift` `WhiteSpace` discriminants with `kernel/tables/schema.json` (`0=normal, 1=pre-wrap, 2=nowrap, 3=pre-line, 4=pre`) so `pre-wrap` preserves spaces and wraps, `nowrap` collapses spaces and clamps to one line, and `pre` preserves whitespace without wrapping.
**Severity:** P0
**Related:** LLP 1184 (closed vocabularies; two sources of truth), LLP 1250.001 D1, RULES.md P11

Verification: verified by reading at `72b1785593` (audited at `6de1dc0c0c`).

`kernel/tables/schema.json:2429-2439` defines `WhiteSpace` as `0=normal, 1=pre-wrap, 2=nowrap, 3=pre-line, 4=pre`. However, `apple/worker/CoreTextMeasure.swift:95-101, 166` hardcodes `1=nowrap, 2=pre, 4=prewrap`: line `96` preserves raw whitespace for `2` (`nowrap`) while collapsing `1` (`pre-wrap`), and line `166` clamps `1` (`pre-wrap`) to a single line while allowing `2` (`nowrap`) to wrap (contrast `apple/tool/src/build/swift_hooks.rs:1094-1096`, where `rowRasterTextStyle` correctly uses `2 == nowrap`).

### Reachable trigger
1. Measure any text node with `white-space="pre-wrap"` (1) or `white-space="nowrap"` (2) on the iOS worker thread (`WorkerCoreTextMeasurer`).

### Actual vs. expected
- **Actual:** `pre-wrap` collapses spaces and clamps to one line; `nowrap` preserves raw whitespace and wraps across multiple lines.
- **Expected:** Match `kernel/tables/schema.json` (`0=normal, 1=pre-wrap, 2=nowrap, 3=pre-line, 4=pre`), ideally derived from generated constants under P11/P15.
