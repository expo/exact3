# Incomplete `Stmt` walks silently skip `Stmt::MatchArms` across Contract compiler passes

**Status:** Closed
**Systems:** Contract type checker, analyzer, lowerer, and CLI (`contract/types/src/posts.rs`, `contract/analyze/src/gates.rs`, `contract/lower/src/origin.rs`, `contract/cli/src/modules.rs`, `contract/cli/src/shape_schema.rs`, `contract/cli/src/grants.rs`, `contract/lower/src/fetches.rs`, `contract/cli/src/picker.rs`, `contract/types/src/vnext.rs`, `contract/types/src/component.rs`, `contract/lower/src/warnings/`)
**Author:** audit
**Date:** 2026-12-11
**Resolution:** Replaced `_ =>` wildcards with exhaustive `Stmt` matches traversing `Stmt::MatchArms` (and `Stmt::Call` where missed) across `posts.rs`, `gates.rs`, `origin.rs`, `modules.rs`, `shape_schema.rs`, `grants.rs`, `fetches.rs`, `picker.rs`, `vnext.rs`, `component.rs`, and `warnings/{root_replace,launch,sounds}.rs`, covered by `stmt_match_arms_walks_cover_posts_gates_child_actions_and_picker`.
**Severity:** P1
**Related:** LLP 1184 (Incomplete walks, Closed vocabularies)

Verification: verified by running at `72b1785593` (audited at `6de1dc0c0c`, `posts.rs` and `gates.rs` reproduced by running; remaining sibling walks verified by reading).

Multiple compiler passes match `Stmt` using catch-all `_ =>` wildcards and omit `Stmt::MatchArms`, silently dropping validation, analysis, desugaring, and lowering inside `match` arms:
1. **`contract/types/src/posts.rs:52-99` (`stmts`):** Skips `postMessage` checks inside `Stmt::MatchArms`.
2. **`contract/analyze/src/gates.rs:201-225` (`effects`):** Skips cycle/effect tracking inside `Stmt::MatchArms`.
3. **`contract/lower/src/origin.rs:732-765` (`write_bound`):** Skips `Stmt::MatchArms`, bypassing the 8-write-per-turn collection cap (`lower-collection-write-limit`) and omitting named write collection.
4. **`contract/cli/src/modules.rs:114-208, 657-683` and `contract/cli/src/shape_schema.rs:22-41`:** Native module calls/sends inside `Stmt::MatchArms` skip keyword-arg desugaring, kind/answer checks, `declares`, and `tool_inputs` schemas.
5. **`contract/cli/src/grants.rs:73-98` (`commands`) and `contract/lower/src/fetches.rs:439-454` (`send_using`):** `requestMIDIAccess()`/`sendMIDI()`, module sends, and `paging` source sends inside `Stmt::MatchArms` are invisible to grant and source analysis.
6. **`contract/cli/src/picker.rs:191-217` (`targets`), `contract/types/src/vnext.rs:609-660` (`check_child_action_calls_in_stmts`, missing `type-action-signature`), `contract/types/src/component.rs:1160-1180` (`handed_on`), and `contract/lower/src/warnings/{root_replace.rs:72, launch.rs:83, sounds.rs:187}`:** All silently drop `Stmt::MatchArms`.

### Reachable trigger
1. Place `postMessage("bad", "hello")` inside a `match` arm (`Stmt::MatchArms`) and run `contract check`.
2. Declare `task t when k > 0 key=k: change(bump)` where `bump` mutates `k` inside a `match` arm, and run `contract check`.
3. Place >8 collection writes, native module calls, MIDI commands, or mismatched child action calls inside `Stmt::MatchArms`.

### Actual vs. expected
- **Actual:** `postMessage("bad", "hello")` inside `Stmt::MatchArms` passes `contract check` (`ok`, vs. `type-post-message` inside `if`); `bump` mutating `k` inside `Stmt::MatchArms` passes `contract check` (vs. `analyze-change-cycle` inside `if`); and the sibling lowering/grant/module/warning passes skip `Stmt::MatchArms`.
- **Expected:** Replace `_ =>` wildcards over `Stmt` with exhaustive matches traversing every arm body of `Stmt::MatchArms`.
