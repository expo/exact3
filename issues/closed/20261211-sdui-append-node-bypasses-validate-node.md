# `Frame::AppendNode` bypasses `validate_node`, admitting `ForbiddenStringSink` and `IslandRef` in `X3WD`

**Status:** Closed
**Systems:** SDUI wire codec (`sdui/wire/src/codec.rs`)
**Author:** audit
**Date:** 2026-12-11
**Resolution:** Extracted `validate_node_stateless` in `sdui/wire/src/codec.rs` and ran it alongside `r.item()` when decoding tag `4` (`Frame::AppendNode`), refusing `ForbiddenStringSink`, `IslandRef` in `Sandboxed`, `TextSink > 5`, duplicate `AssignOp.target_cell`, and over-budget items; added seeded regression coverage in `sdui/wire/tests/sdui_wire.rs`.
**Severity:** P1
**Related:** LLP 1184 (Trust boundary, Asymmetric wire validation), LLP 1210.000 D2, P13

Verification: verified by running at `72b1785593` (audited at `6de1dc0c0c`).

Decoding tag `4` (`Frame::AppendNode`) in `sdui/wire/src/codec.rs:576-582` skips `validate_node` and does not charge `r.item()`. This violates both the doc contract at `codec.rs:170` (`ForbiddenStringSink` is always refused on decode with `NonTextStringSink`) and `LLP 1210.000` D2 (`IslandRef` forbidden in `Sandboxed`, `TextSink > 5` forbidden, duplicate `AssignOp.target_cell` forbidden, and bounded item counts).

### Reachable trigger
Pass a tag `4` (`Frame::AppendNode`) frame containing `NodeAttr::ForbiddenStringSink("href")` and `NodeAttr::IslandRef { .. }` to `decode_x3wd`.

### Actual vs. expected
- **Actual:** `decode_x3wd` returns `Ok(Frame::AppendNode(...))`, admitting forbidden string sinks, `IslandRef`, excessive `TextSink` counts, duplicate `AssignOp.target_cell`, and uncharged items.
- **Expected:** Run all stateless `validate_node` checks and `r.item()` budget charging on tag `4` (`Frame::AppendNode`), returning `Err(WireError::NonTextStringSink)` (or the corresponding validation error).
