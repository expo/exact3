# LLP 1186: One CSS layout engine on immutable fragments in 1/64 px, and one text engine for the inline formatting context

**Type:** RFC
**Status:** Draft, 2026-11-26
**Systems:** `kernel/` (layout, text measurement, publication), `textflow/`, `vendor/taffy/`, `scene/` (receipts), each native host's shaping seam; proposed new crates under `layout/` and `text/`
**Governs:** `layout/`, `text/`
**Related:** LLP 1172.002, LLP 1172.004 (E1, E3 to E7, E10, E13; steps 1, 8, 9, 13, 15, 16), LLP 1172.005 E7, LLP 1172.006, LLP 1172.023.000 (R3, R5 to R7), LLP 1177.005, LLP 1177.010 (W1 to W10), LLP 1177.018, LLP 1177.020, LLP 1177.020.000, LLP 1177.021, LLP 1185.000, LLP 1185.001 (D3, E1), LLP 1115, LLP 1043.000

## Properties

| Id | Statement | Check | Status |
|---|---|---|---|
| `1186/unit-throughout` | Every length the layout crates store or pass between steps is a `LayoutUnit`, `LayoutSum` or `LayoutPos`, a float enters only through a named conversion with a stated rounding mode, and a lint refuses float arithmetic on lengths outside a distribution step and `exact-text`'s advance domain (E1). | — | unmeasured |
| `1186/distribution-deterministic` | The layout-unit check compares CSS-order cumulative-floor shares with their exact integer prefixes at seven totals, and checks the cumulative and per-item remainder on a three-way split (E1). | `cargo test -p exact-layout-unit exact_distribution_in_css_order` | holds |
| `1186/parity-not-lower` | Under the corpus's source comparison rules every one of the 4,223 Chrome comparator invocations the copied kernel matches is matched, as are the 50.01 px wrap and the 130 px clamped image (E1, E11). | — | unmeasured |
| `1186/incremental-equals-fresh` | Canonical fragment bytes agree across incremental, fresh, cache-off and rehydrated layouts after an insertion in each of 128 generated 32-node trees, with masked sibling edits and fragmentainer cases pending (E2, E11). | `cargo test -p exact-layout-block --test end_to_end_reuse_and_receipts insertion_reuse_without_origin_and_incremental_equals_fresh -- --exact --ignored --nocapture` | holds |
| `1186/reuse-without-origin` | After an insertion in each of 128 generated 32-node trees, 3,759 of 4,224 fragments are reused, including 836 at changed parent-relative offsets (E2). | `cargo test -p exact-layout-block --test end_to_end_reuse_and_receipts insertion_reuse_without_origin_and_incremental_equals_fresh -- --exact --ignored --nocapture` | holds |
| `1186/height-proof-carried` | A cached answer carries its `HeightProof` and replays it on a hit, so no policy loses a proof the cache-off layout keeps, and a seeded hit that drops a measured proof is refused (E2). | `cargo test -p exact-layout independent_cache_slots_replay_proof_and_refuse_provisional_geometry` | holds |
| `1186/bounded-runs` | In a release build on arm64, the longest run of retired instructions between checkpoints, counting intrinsic sizing, receipt diffing and reclamation and excluding the host's shaping calls, is at most 1,000,000 on the three trees of LLP 1177.018 §5 and on the adversarial set of §3.3 (E3). | — | unmeasured |
| `1186/line-paint-work` | A line containing one unbreakable ASCII word of 512 or 4,096 scalars completes with at most 128 paint steps in a one-unit poll and at most 11 steps per scalar plus 32 per line, including slot reclamation. A one-glyph line reshaped across 512 or 4,096 joining scalars charges the scan, validation and projection, at most three steps per scalar plus 64, under the same poll ceiling (E3). | `cargo test -p exact-text --lib lines::tests` | holds |
| `1186/no-process-state` | The layout and text source scan refuses thread-local declarations, mutable statics and statics naming standard lock, lazy initialization or atomic types, and two sessions laid out in interleaved slices on one thread each equal their solo run (E3). | `cargo test -p exact-layout-block no_process_state_and_interleaved_sessions` | holds |
| `1186/cancel-and-restart` | A layout cancelled by a write at any checkpoint and restarted, and a shaping result delivered to a cancelled job, leave the accepted root and the next result equal to a fresh layout of the final revision (E3). | `cargo test -p exact-layout a_write_at_each_checkpoint_restarts_to_the_same_final_tree` | holds |
| `1186/paid-by-use` | GNU-flavor LLD maps and symbol tables for three hand-built release examples show flex and grid contribute code and read-only data only when the example registers the corresponding solver (E4). | `cargo test -p exact-layout-block --test paid_by_use -- --ignored --nocapture` | holds |
| `1186/fast-path-equal` | Flex produces equal canonical trees on 600 generated inputs with and without the stack solver, with at least 300 roots selecting it for every line and at least 100 roots selecting the general solver in the development check (E12). | `cargo test -p exact-layout-flex --test fast_path_equal fast_path_equal_600_trees -- --exact --ignored` | holds |
| `1186/unicode-conformance` | The default tests run in-tree samples and the hourly suite verifies the input digests under the same absolute `EXACT_UCD_DIR` read by both suites and passes 853 grapheme cases, 19,346 line-break cases, 770,241 bidi paragraph-mode cases and 91,707 bidi character cases (E6, E7). | `cargo test -p exact-text -p exact-text-tables unicode_full -- --ignored --nocapture` | holds |
| `1186/east-asian-width` | The 479 of 3,000 random strings on which the copied walker breaks differently from Chrome break as Chrome does, and the other 2,521 do not regress (E6). | — | unmeasured |
| `1186/shaper-safe-lines` | With pinned fonts and host versions, every line's glyph ids, advances, offsets and cluster map equal the reference shaping of that line on the LLP 1185.001 E1 corpus, on each shaper, whether or not it reports unsafe-to-break (E8). | — | unmeasured |
| `1186/edit-law` | Incremental line output agrees with fresh layout on the adversarial edit fixtures in the check (E9). | `cargo test -p exact-text --test streaming_edits adversarial_edits` | holds |
| `1186/stream-law` | At 500 and 4,000 appends, the streaming check caps retained lines revisited at two and retained scalars included in preparation windows at 40 per append, bounds newly included scalars and lines by token length, and compares final lines with fresh layout (E9). | `cargo test -p exact-text --test streaming_edits stream_at_two_sizes` | holds |
| `1186/receipts-equal-walk` | Applying receipts to a model scene gives the same result as a fresh fragment walk across edits, moves, removals, same-offset reorders and return to a cached root (E10). | `cargo test -p exact-layout-block receipt_edits_moves_removals_and_cached_return` | holds |

## Summary

The copied layout solver (`vendor/taffy/`, 76 numbered patches) and the text pieces around it (`textflow/` with `unicode-linebreak`, host line breaking, and on exact2's painted hosts third-party text layout and font matching) are replaced by one engine written fresh against the CSS specifications and held to the same oracles, as a core and optional solvers each in its own link unit. Authored CSS does not change (LLP 1115, LLP 1177.020.000); only its implementation does. The web keeps the browser's layout and ships none of this (LLP 1172.004).

Three measured findings make a fresh engine the cheaper path to what LLP 1172.004 and LLP 1185.001 D3 already ask for:

1. **The unit has to be typed throughout the solver, not at its boundaries.** Converting the copied solver to 1/64 px at resolved-length boundaries lowered Chrome parity (4,209 → 4,208 → 4,206 of 4,223) and could not restore the lost leaf height proofs (LLP 1177.005). Its own conclusion names what works: a 1/64 px type for stored and intermediate lengths, remainders preserved in distribution, percentages resolved once, a proof carried in the cache's result. Retrofitting that touches every length in the copied solver.
2. **The three long runs need checkpoints inside the algorithms.** With yields at every question, a 10,001-node resize still runs 26.8 M instructions in the kernel's publication, 6.1 M in one grid's setup and 21.0 M in one paragraph's measurement (LLP 1177.018 §5). Fixing them in the copied solver means a state machine through the 7,623 of its 11,849 lines that ask a child, a breaker in the kernel, and publication folded into fragment emission (LLP 1177.018 §6 (iii)).
3. **The kernel has no inline formatting context.** LLP 1172.004 E5 already directs block and inline to be written fresh, and E6 puts one line breaker in the kernel. This document adds flex and grid, so that one length type, one fragment contract and one job model hold across all four.

LLP 1185.001 D3 pauses a different layout model (Track B) and custom layout (Track C), and asks for the three runs to be fixed. This document is the means for D3 item 3. It does not depend on Track A's outcome: the safe reset changes style defaults the compiler emits, which this engine takes as computed values like any other.

The end state, in twelve properties:

- **E1.** One length type, `LayoutUnit` (signed 32-bit count of 1/64 px), stored and carried throughout every solver, with deterministic distribution.
- **E2.** Layout maps an interned, normalized `ConstraintSpace` to an immutable `Fragment` with parent-relative integer offsets, reused by (node, space, subtree epoch), carrying its height proof.
- **E3.** Layout is a resumable job over type-erased state machines, with checkpoints inside every loop whose length the input sets, cancelled by a layout write, under a work budget, with no process-wide state.
- **E4.** Block and inline are the core link unit; every other formatting context and feature is a separate link unit reached only from the generated registry.
- **E5.** Inline formatting is the engine's own: CSS white-space processing, inline boxes and atomics, line boxes, `vertical-align`, tabs, soft hyphens.
- **E6.** One UAX #14 breaker at the current Unicode version, with East_Asian_Width and CSS's `line-break`, `word-break` and `overflow-wrap`.
- **E7.** One UAX #9 resolver and one Script_Extensions itemizer per paragraph, resumable from checkpoints.
- **E8.** Shaping sits behind one boundary; each line's glyphs are the reference shaping of that line whether or not the shaper reports unsafe-to-break.
- **E9.** Edits and streamed appends are receipts; a paragraph reflows from checkpoints until its lines and states converge.
- **E10.** A finished layout hands the scene a receipt diffed from the accepted root; publication is a root swap, not a walk.
- **E11.** Each property is held by the existing oracles, made exact by integer geometry, before any copied piece is deleted.
- **E12.** Common shapes of CSS take measured fast paths that equal the general algorithm bit for bit, and the compiler tells an author when a container leaves one.

## 1. The length type (E1)

### 1.1 Representation

```rust
pub struct LayoutUnit(i32);   // raw count of 1/64 px; −33,554,432 to 33,554,431.984375 px
pub struct LayoutSum(i64);    // an accumulator over many lengths
pub struct LayoutPos(i64);    // a composed absolute coordinate or a virtualized list's scroll position
pub enum Available { Definite(LayoutUnit), MinContent, MaxContent }
pub enum Rounding { Trunc, Floor, Ceil, NearestAway }   // toward 0, −∞, +∞; ties away from zero
```

- **Add and subtract saturate.** A sum over children is taken in `LayoutSum` and saturated once on conversion back, so it does not depend on grouping (LLP 1177.005 §2) while it stays within ±2^63 raw units, which 2^31 children of `i32` lengths cannot leave.
- **No length times a length.** A product of two `LayoutUnit`s does not type-check. `mul_div(len, num, den, Rounding)` computes in `i128` and saturates on narrowing; a zero denominator is a programming error, refused with a diagnostic and zero in every build so development and release never diverge.
- **A float enters only through a named conversion.** `LayoutUnit::from_f32(v, Rounding)` and `from_f64` report `Saturated` when the rounded result exceeds the stored range, including infinities. Geometry uses `saturating_from_f64` to clamp to the corresponding edge. Both conversions refuse NaN. The compiler refuses non-finite authored numbers, and the layout job also refuses a computed style subtree containing a NaN length, including a `calc()` component, with `InvalidLength(NanInput)` before lookup or publication. The measurer boundary refuses a NaN measurement and keeps the previous value. Computed style holds authored lengths and percentages as `f32`. A mixed `calc()` evaluates against the typed basis in one `f64` and rounds once.
- **Indefinite is a variant, never a sentinel.** `Available` and `Option<LayoutUnit>` carry indefiniteness; `LayoutUnit::MAX` means saturated and nothing else. The boundary trial's wrappers left non-finite floats as sentinels (LLP 1177.005 §1).
- **The supported range is the oracle's.** A fragment's size, overflow and offsets are `i32`, like the oracle's own unit, so a single box or a single container's content past about 33.5 M px saturates. The checked conversion exposes the diagnostic. A list long enough to exceed that is virtualized (LLP 1172.002): its window holds realized rows in `i32` and owns its scroll position as `LayoutPos`. A composed scene position is `LayoutPos`. Saturation is tested at the range's edges.

### 1.2 Rounding where the specification divides

The boundary trial lost precision by truncating repeatedly through generic helpers (129.96875 px for a 130 px clamped image; LLP 1177.005 §4). The solvers instead:

- **Resolve authored lengths once.** Block, flex and grid use the interface's `resolve_length`. A percentage resolves against its typed containing-block length and rounds toward zero. The solver clamps the typed result by min and max as typed lengths.
- **An aspect ratio retains its authored width and height components.** Block, flex and grid transfer a length as an exact quotient of those components, truncating once to a raw length unit.
- **Distribute per phase.** Distribution follows CSS's own phases: flex's sum-of-factors-below-one rule, its freeze loop over min and max violations, and its scaled shrink factor (CSS Flexbox 1 §9.7); grid's track-sizing steps and `fr` resolution (CSS Grid 2 §12). Within one step the arithmetic is exact: a factor is clamped to 0 or the supported domain [2^-20, 2^20], reported when outside it, and is then an integer multiple of 2^-43, so factor times raw length fits in `i128`, and so does a sum of 2^31 such products. Sums are taken in CSS item order; each share is an exact quotient, converted to `LayoutUnit` once by the rule recorded for that phase. Saturation happens only at that conversion. Two rules are candidates: per-item conversion with `Trunc`, which can leave raw units unassigned (100 px in three equal shares is 6,399 raw units), and cumulative conversion, `share_i = conv(total × W_≤i / W) − conv(total × W_<i / W)`, which assigns them. Which phase uses which, and which item takes a remainder, is decided from captured Chrome cases before step 7, and parity wins over conservation. CSS admits no negative factor, and a step whose factors sum to zero distributes nothing. Property tests cover a 2^30-raw container with 17 items and non-dyadic `f32` factors, extreme factors and lengths, negative free space, freeze-and-redistribute rounds and remainders.
- **Compare in the unit.** Flex line wrapping compares `LayoutSum` hypothetical outer sizes with the container's typed inner size. The two 50.01 px items in a 100 px row are 3,200 raw units each (3,200.64 truncated), sum to 6,400 and fit, which is Chrome's answer (LLP 1172.004 §2).

Every conversion site is listed in one table the check reads, with its rounding mode and the capture or specification that chose it (W1). The named failures of LLP 1177.005 §3.4 and its regressed cases (§3.1) are the first entries.

### 1.3 Text keeps its own domain

Shaped advances stay in the shaper's domain (`f32`) inside a shaped run. A line's fit is decided by `f64` prefix sums over them, with the copied walker's 0.005 px allowance kept as a measured compatibility choice and tested on both sides of it, until a capture justifies another (LLP 1177.005 §4). A line crosses into layout once, after reordering and alignment: each glyph run's origin is the `f64` sum of the advances before it in visual order plus the line's start offset, where a `LayoutUnit` atomic inline or inline-box edge enters exactly as `raw / 64`, and each origin and the line's inline size convert by one named rule per field. The candidate for an intrinsic inline size is `Ceil`, so a box sized to its text never clips it; when the fit predicate accepts a line inside a definite container, its used inline size is clamped to the container's typed inner size so `Ceil` plus the 0.005 px allowance never overflows by one unit. Captures settle each field.

### 1.4 What a host does with it

A host converts to device pixels only at rasterization, by snapping edges in `LayoutPos` and deriving extents, as LLP 1177.005 §4.1 states. With the `LayoutPos` (`i64`) raw count and the display scale as a ratio `num / den` (Android's densities are such ratios), an edge is `floor_div(raw × num + 32 × den, 64 × den)` in `i128`, flooring toward −∞ so negative edges snap as positive ones do and ties go toward +∞; an extent is the difference of snapped edges. CSS geometry receives no device-pixel feedback, so a scale change relayouts nothing.

## 2. Constraint spaces and fragments (E2)

### 2.1 The types

The interface crate holds these and nothing else (W3). It extends the trial's interface (LLP 1177.018 §2) where it lacked a field.

```rust
pub struct ConstraintSpace {
    pub available: [Available; 2],                 // inline, block
    pub fixed: [Option<(LayoutUnit, Definite)>; 2], // a size the parent fixed: a stretched or flexed item
    pub percent_basis: [Option<LayoutUnit>; 2],    // inline, block (percentage margins and padding use [0]); normalized away when unread
    pub ignore_own_size: [bool; 2],                // per axis: size from content, ignoring the node's own size
    pub new_formatting_context: bool,              // margins do not escape; floats do not enter
    pub margin_strut: MarginStrut,                 // incoming collapsible margins (largest positive, most negative)
    pub bfc_offset: Option<LayoutPoint>,           // present only while an exclusion or clearance can apply
    pub exclusions: Option<ExclusionSpaceId>,      // floats and shapes in force, interned; None when empty
    pub fragmentainer: Option<Fragmentainer>,      // block size left and break rules
    pub incoming_break: Option<BreakTokenId>,      // where a fragmented box resumes
    pub writing: Writing,                          // writing mode and direction
    pub env: EnvRevision,                          // §2.3
}

pub struct Fragment {
    pub node: NodeKey,                             // generation-checked
    pub index: u32,                                // which fragment of a fragmented box
    pub key: (SpaceId, Epoch),                     // what it was computed from
    pub size: LayoutSize,
    pub children: ChildList,                       // parent-relative offsets and fragment ids
    pub lines: Option<LinesId>,                    // an inline formatting context's line boxes
    pub overflow: LayoutRect,
    pub baselines: Baselines,                      // first and last, per writing mode
    pub padding: LayoutSides, pub border: LayoutSides,
    pub bfc_block_offset: Option<LayoutUnit>,      // resolved, when margins collapsed through
    pub self_collapsing: bool,
    pub end_margin_strut: MarginStrut,
    pub exclusions_out: Option<ExclusionSpaceId>,
    pub break_token: Option<BreakTokenId>,
    pub out_of_flow: Box<[OutOfFlow]>,             // positioned descendants awaiting their containing block
    pub proof: HeightProof,                        // Definite | Measured | Unproved, replayed on reuse
    pub provisional: Option<EstimateRevision>,     // built on an estimate (LLP 1172.004 E7)
}
```

- **Spaces are interned and normalized** per session into a `SpaceId`, so a cache key is three words. The key is the full space unless a listed dependency proves a field unread, and each is a derived bit kept as a count over the subtree, so a removed property clears it without a scan: the percentage basis is dropped when nothing in the subtree resolves against the containing block (a percentage, a `calc()` with one, a keyword sized from the containing block, a ratio transferred from such a size); the available block size when nothing reads it; `bfc_offset` and `exclusions` when the exclusion space is empty and no clearance applies. Exclusion rectangles are in the block formatting context's coordinates. A child's vertical position in an ordinary block flow is therefore not in its key, so inserting a sibling above it leaves its key unchanged.
- **Margin collapsing and floats** (CSS 2 §8.3.1, §9.5). A child that starts a new formatting context receives no exclusions inside it; its parent places its border box beside the floats in force, trying each band between successive float edges from the top down, a finite list, until it fits, and its outer margins collapse with its siblings' as usual. Any other child's margins may collapse through it, and its fragment returns its resolved block offset and whether it is self-collapsing. The parent lays such a child out first with the offset unresolved, which resolves it; if floats are present and the assumed block offset, exclusion id or self-collapsing bit differs from the produced fragment, the parent lays it out again at the resolved state until all three match, capped at the number of exclusion bands plus two (hitting the cap is a development-build failure). A seed with three stacked floats, a negative margin and a band-dependent child height checks parity with a fresh layout.
- **Fragments live in a per-session arena,** reference-counted and immutable once a job finishes them, as are lines, exclusion spaces, break tokens and interned spaces. The scene producer holds the accepted root. Dropping a root pushes what reaches zero onto a release queue that each checkpoint drains by a bounded number of references decremented, so no release is a long walk.
- **Offsets are physical integers relative to the parent's border box.** Algorithms work in logical coordinates and convert once, as a fragment is finished, so vertical modes add no field. Composition is exact by construction; in `f32` it failed on 768,335 of 1,000,000 pairs with the child at a negative position (LLP 1177.018 §2.3). A reused fragment therefore needs no condition that its box did not move, the condition that cut reuse after an insertion from 63.1 % to 6.0 % in the trial (§3.1).
- **An exported static position is the margin-box start corner.** The inline-start and block-start sides come from the formatting context that computed the point. The coordinates are physical and relative to the exporting fragment's border box. The receiver translates the point by the child's placement and adds the resolved start margins inward when placing the border box. A forwarded box keeps the nearest positioned ancestor's padding rectangle and writing mode once known, with the rectangle translated in the same coordinates. Fixed boxes continue to the root.
- **`ChildList` is a persistent chunked vector,** 32 entries a chunk, shared between a parent's versions, so replacing k entries copies O(k + n/32) words, and the cost law charges it.
- **The height proof is a field of the result.** A hit returns the fragment and its proof, so no side fact is lost (LLP 1177.005 §3.3; LLP 1172.004 step 8).

Grid alignment carries the safe-overflow modifier through resolution of physical and self-relative keywords.

### Host-measured content

A measured leaf carries an immutable host measurement source for its epoch. The
host posts a source citing the node's epoch it measured against; a post citing an
older epoch is refused, so a late write cannot replace newer metrics, and reposting
the installed source, or absence, changes nothing. A change of the node's text style
withdraws its source, and a question about the leaf is refused as unavailable until
the host posts again. A tree that never posts a leaf holds no table of them and its
layout consults none. The registered leaf frame answers block, flex and grid layout,
measure and intrinsic questions through the ordinary child registry; any other
question goes to its own solver. Its query supplies the known content-box axes in logical
order. With neither axis fixed the source returns its natural or default object
size. With one fixed it returns the corresponding size on the other axis. The
reply distinguishes natural size from default object size and includes both
axes’ min-content and max-content contributions, the optional inline-to-block
ratio and the optional baseline from content block-start.
The solver applies CSS sizes, box edges and bounds. One uncached question reads
the snapshot at most three times, independently of tree size: once for the
initial constraints, once if the used inline size differs from the one the block
size was measured at or a bound changes the block size, and once if the final size
requires a different baseline. Reading it does no UI
work. The host posts a new snapshot on a metric change, so a resumable job needs
no platform call or outstanding measurement ticket. Refused or invalid replies
end the job before publication and never enter the answer cache.

The box style distinguishes a control’s intrinsic inline size, a font-relative
block and a replaced element. A font-relative block’s content size is a stated
number of ems of its own font whatever its host reports, and its automatic inline
size fills a block container (a determinate progress: 10 by 1). A replaced element
with a ratio and no natural size fills a definite inline offer; its inline
contributions are zero, except that a percentage inline size that cannot resolve
keeps the default object width at max-content. A natural ratio relates the
content box even under border-box sizing. A parent using
the computed style can read a natural ratio there when its representation
preserves both the value and the box it relates.

### 2.2 Reuse

- **The key is (node, solver, `SpaceId`, `Epoch`).** Each turn that writes anything whose schema row has `affects_layout` or `affects_text` takes the session's next epoch, a strictly increasing counter, and sets it on each written box and on each ancestor's subtree epoch, stopping at the first ancestor already at that epoch, so a turn's writes share their ancestor walks. Jobs run only between turns, and each turn's epoch exceeds every earlier one, an ancestor's subtree epoch rises on every descendant write, so a hit cannot hide one. The trial's digest stood in for this at 647.6 M instructions on 10,001 boxes (LLP 1177.018 §3).
- **What takes an epoch.** A write to a box's own inputs; an insertion, removal, reorder or reparenting, as a write to each parent whose children changed; a change of an inherited computed value, as a write to each box whose computed values changed, which style recalculation already finds; a font arriving or a measured size (an image's, a control's) changing, as a write to each box that read it.
- **Each node keeps two layout slots, one measure slot and two intrinsic slots** (so min-content and max-content do not evict each other). Measure questions (a flex item's hypothetical size, a grid item's contribution) go to their own slot so they never evict a final layout. The two layout slots serve the one case the trial found a space-keyed cache adds: a size that returns (1 question against 4,002 on the notes list of 1,000; LLP 1177.018 §4.2). A slot answers only its exact key and evicts the older entry. A provisional fragment is never stored in a slot; if an accepted root holds provisional geometry, settling the estimate raises the box's epoch and triggers relayout like any layout write. The store's bytes count in LLP 1172.006's totals.
- **Intrinsic sizes are a separate question** whose key includes the solver, the writing mode, the subtree epoch, the environment revision and, when a descendant's contribution depends on them, the percentage bases and a definite block size (for `aspect-ratio` and column flex). The question distinguishes the box's intrinsic contribution from a content-size suggestion that ignores its preferred inline size. It runs as a job frame like layout, so a paragraph's min-content and max-content are as resumable as its lines.
- **Few questions.** Each algorithm states what it asks a child: a flex item's automatic minimum (CSS Flexbox 1 §4.5) is deferred only when its flex base size is its definite specified main size, since the minimum is then at most that size and cannot clamp it, and is computed when its line shrinks; every other item's is computed when line collection or flexible-length resolution reads it. Otherwise a flex item is asked for its intrinsic sizes at most once and laid out at most twice, LLP 1172.004 E5's floor of 3 or 4. A text leaf's size question for a definite inline offer at least its max-content width is answered by its max-content size, since no line breaks; its final fragment, which alignment and indentation place, is still laid out at the offer.

### 2.3 The environment

`EnvRevision` covers the region's safe area, viewport segments, title-bar area, text scale, root font size, border scale, terminal cell rules and control fonts (`kernel/src/style/env.rs`), as one revision per region. Viewport units and media queries resolve during style recalculation and give the boxes that use them a new epoch, so a viewport change does not change every space (LLP 1177.018 §3.1 item 4). The font catalogue's revision is not in the environment; it reaches the boxes that shaped text through epochs (§5.4).

## 3. Resumable jobs (E3)

### 3.1 The job

```rust
pub trait Job {
    fn step(&mut self, budget: &mut Budget) -> Poll;   // Yielded | NeedsShaping(ShapeBatch) | Done(Accepted) | Refused(LayoutRefusal)
    fn deliver_shaping(&mut self, ticket: ShapeTicket, runs: ShapedRuns) -> Result<(), Stale>;
    fn cancel(self);
}
```

- **Every algorithm is a state machine of type-erased frames.** A job owns a stack of frames, one per box in progress, each a solver's state behind one small trait object dispatched through the generated registry (§4), so the job never names the flex or grid frame type. A frame is a layout, measure or intrinsic question; a child question pushes one and a finished answer pops it. A refusal from a frame or an unlinked factory ends the job with `Poll::Refused` and preserves the accepted root. Nothing is held on the native stack between steps. Written fresh, this costs no retrofit; in the copied solver it was the 7,623-line rewrite of LLP 1177.018 §5.
- **One mutation model: a layout write cancels.** The kernel mutates in place on the session's thread, and a job's slices run between turns on that thread. A turn that writes anything with `affects_layout` or `affects_text` cancels the job in flight; a paint-only write does not. Every fragment the job finished is in the cache under its own key, so the restarted job takes back each one whose key still matches and costs the changed path. After two consecutive cancellations the next job runs to completion, still in budgeted slices, before another layout write is applied; those writes stay queued as posted turns and coalesce (P2). The hold covers solver work only: a job waiting on shaping holds no write. `cancel` is constant-time: it moves the job's frames and scratch onto the release queue. The scene keeps the last accepted root until a job is done: a layout is never presented half done (LLP 1172.004 E5).
- **Shaping never blocks a job.** A job collects every paragraph in the slice that needs runs into one batch of per-paragraph tickets and returns `NeedsShaping`. Each ticket carries the session, generation, job and the paragraph's epoch, minted by the runner (P14); the shaping runs where the host allows (LLP 1172.005 E7) and comes back through `deliver_shaping`. Only validated shaped runs enter the session's shape store under their metric identity, whatever became of the job, so a restarted job finds them; only resuming is refused for a ticket whose job was cancelled or whose paragraph has a newer epoch. An inverted or invalid UTF-8 request range reaches no host and resolves locally as `ShapeFailure::InvalidReply`. The batched and synchronous boundaries reject clusters outside the target, between UTF-8 boundaries or out of run order, and non-finite glyph measurements. Equal clusters are allowed. A synchronous preparation or line reshape with a rejected reply returns an empty run for that reply and records `ShapeFailure::InvalidReply` on the preparation or line. A shaping failure or session teardown delivers an error, and the paragraph lays out at provisional geometry (LLP 1172.004 E7) with a diagnostic.
- **No process-wide state.** The environment is a field of the job; `calc()` resolves through the session's style table. The copied kernel's thread-local `LayoutEnv` and process-wide `calc()` table (LLP 1177.018 §2.1; P12) have no counterpart.

### 3.2 Checkpoints

The grid accepts at most 4,096 tracks per axis across its explicit and implicit extent. Placement refuses a wider extent with `GridTrackLimit` before reserving track storage.

A checkpoint sits in every loop whose trip count the input sets, and every inner operation is charged to the budget:

- **Block:** each child; each float placement probe.
- **Flex:** each item in collection, each line, each item and each freeze round in flexible-length resolution.
- **Grid:** each item placed, and each 64 cells an auto-placement cursor probes; each track and each item in each track-sizing step.
- **Inline:** each 1,024 code points of item collection, segmentation, bidi resolution (including bracket pairing) and itemization; each line; each 1,024 code points scanned for a break inside one unbreakable line; each 256 candidates balance's dynamic program scans.
- **Publication:** receipt diffing per 256 child-list entries compared; reclamation per 256 references decremented; the consumer's apply and a catch-up snapshot each have their own cost statement in §6.

The budget is counted work, not time. A host maps its frame budget to units; a development build records instructions per unit so the mapping can be fitted per device. Release decrements one counter per charge. Line paint visits at most 128 steps per charge, including isolated shaping preparation and reply projection. Per reshape with S target scalars and G glyphs returned across both font attempts, the engine visits at most 2S + 2G + 8 steps before placing the retained glyphs. A line that probes several candidates pays that bound for every reshape it starts. A host shaping call cannot be split by the engine; its latency is measured separately per host at step 5, and a paragraph with no safe split point (a long run of a contextual script) is reported by the development build as an indivisible call of the measured length.

### 3.3 The cost law (W10)

| Operation | Workload | Counted work | Bound |
|---|---|---|---|
| Unchanged layout | n boxes | charges | 1 |
| A paint-only write | n boxes | charges | 0 |
| One box's input changed | path depth d; children re-placed s; subtree boxes whose spaces changed m | fragments recomputed, child-list words copied | ≤ d + m + s + n_d/32, n_d the child counts on the path |
| Resize | boxes whose space changed, m | fragments recomputed | ≤ m + 1 |
| Longest run | any of the above | instructions between charges | ≤ 1,000,000 on the three trees of LLP 1177.018 §5 and the adversarial set |

The adversarial set adds a 50,000-character unbreakable word, a sparse grid of 2,000 auto-placed items with `grid-auto-flow: dense`, a balanced paragraph under `word-break: break-all`, a 10,000-child block whose first child is removed, and a cancelled job's release. The check asserts each bound at two sizes eight times apart, beside a seeded solver that re-lays out an unchanged sibling, which it refuses.

## 4. Link units (E4)

| Crate | Holds | Linked when |
|---|---|---|
| `exact-layout-unit` | `LayoutUnit`, sums, `mul_div`, distribution | always |
| `exact-layout` | the interface: spaces, fragments, jobs, receipts, the `Shaper` boundary | always |
| `exact-layout-block` | block flow, margin collapsing, rectangular floats, absolute and fixed positioning, the inline formatting context | always |
| `exact-text` | white space, segmentation, UAX #14, UAX #9, itemization, greedy lines, edit receipts | always on native hosts |
| `exact-text-tables` | generated Unicode tables: line break, East_Asian_Width, bidi class and brackets, Script_Extensions, grapheme break | always on native hosts |
| `exact-layout-flex` | flex, with the single-pass stack path (§6a) | the plan can produce `display: flex` or `inline-flex` |
| `exact-layout-grid` | grid | the plan can produce `display: grid` or `inline-grid` |
| `exact-layout-table` | table layout | the plan can produce a table display |
| `exact-layout-sticky` | sticky positioning | the plan can produce `position: sticky` |
| `exact-layout-columns` | multi-column fragmentation | the plan has `columns` or `column-*` |
| `exact-layout-shapes` | `shape-outside` and `wrap-flow` geometry | the plan has either |
| `exact-text-balance` | `text-wrap: balance` | the plan has it |

- **The compiler decides at build** (P18). It enumerates every value each of these properties can take in a plan, through conditional styles, states, defaults and values bound to data of a closed enum type. A value it cannot bound links every crate the property selects, with a warning naming the binding. An entry an app does not use is a generated stub that refuses by name (P13), and the solver it would call is never referenced, so the linker drops its code and tables. There are no Cargo features and no constructor-time registration (P9).
- **What it saves.** Hello links 264,956 bytes of the copied solver, built with flex, grid and block together, and 7,092 bytes of `exact_textflow` (`apple/ledger.toml`): 272,048 bytes. The core's code ceiling is half the copied solver, 132 KB (LLP 1177.010 §7, question 1); the combined ceiling including the packed Unicode tables is 192 KB, verified against the generated tries at step 3 before 4a. Each optional crate gets its ceiling at its first slice, and release artifacts are measured for block-only, flex-only, grid-only and mixed plans on the pinned toolchain. None of it ships on the web.

A registry may carry a job-owned factory for configured questions. The factory can supply grid options or the configured font services for a block. Questions it leaves unhandled use the registered solver.

## 5. The inline formatting context and text (E5 to E9)

### 5.1 The pipeline

An inline formatting context lays out in eight stages, each producing an artifact kept per paragraph and reused when its inputs are unchanged:

1. **Items.** One flat UTF-8 text per context, with items for text, inline box start and end, atomic inlines (an inline block, an image, a Markdown atom), floats, out-of-flow boxes, forced breaks, tabs and soft hyphens. A UTF-16 index is built lazily for shapers that address UTF-16.
2. **White space, phase I** (CSS Text 3): collapsing and segment-break transformation by `white-space-collapse`; preserved spaces, tabs and segment breaks kept.
3. **Bidi** (§5.3).
4. **Segmentation and break opportunities** (§5.2).
5. **Itemization** (§5.3) into shaping runs.
6. **Shaping** behind the boundary (§5.4).
7. **Lines:** greedy by default (§5.5), balanced when asked; white space phase II (CSS Text 3) at each line's end, removing or hanging trailing spaces; each line's inline boxes, atomics, `vertical-align` and `line-height` give its box (CSS 2 §10.8, CSS Inline 3), with half-leading from the font's ascent, descent and line gap and the root inline box's strut.
8. **Reordering** (UAX #9 L1, which sees the line's trailing white space after phase II, then L2) of each line's runs into visual order, alignment, and conversion into layout units once (§1.3).

Every item keeps its source range, so a collapsed space, a transformed segment break, an atomic inline, a synthetic bidi control and an inserted hyphen each map to the source text that hit testing and selection read. Emergency wrapping takes at least one typographic character unit a line, so it always progresses; without it, an unbreakable word overflows its line.

| `white-space` | Spaces and tabs | Segment breaks | Wraps at soft opportunities | Trailing spaces at a soft wrap |
|---|---|---|---|---|
| `normal` | collapse | transform (remove between East Asian wide, else space) | yes | removed |
| `nowrap` | collapse | transform (remove between East Asian wide, else space) | no | removed |
| `pre` | preserve | preserve, forced break | no | kept |
| `pre-wrap` | preserve | preserve, forced break | yes | hang |
| `pre-line` | collapse | preserve, forced break | yes | removed |
| `break-spaces` | preserve | preserve, forced break | yes, after every preserved space | wrap |

Which UAX #14 mandatory-break characters other than a preserved segment break force a line under each mode follows CSS Text 3 and the captured corpus; the copied walker forces one at every mandatory break (LLP 1172.004 §2).

### 5.2 Breaking (E6)

- **One UAX #14 implementation at the current Unicode version,** its tables generated from the Unicode Character Database by a build script whose version is pinned in one place. The breaker is a table-driven machine whose state carries every rule that reads context beyond a pair: quotation context (LB15a, LB15b), numeric sequences (LB25), regional-indicator parity (LB30a), Indic aksara (LB28a) and the rest. The untailored machine passes `LineBreakTest.txt` with no deviation.
- **CSS tailorings are a separate layer** over the untailored machine, each checked by its own cases: `line-break` (`auto`, `loose`, `normal`, `strict`, `anywhere`), `word-break` (`normal`, `break-all`, `keep-all`; `break-word` is `normal` with `overflow-wrap: anywhere`, min-content included) and `overflow-wrap` (`anywhere` counts toward min-content; `break-word` does not).
- **No break falls inside an extended grapheme cluster** (UAX #29): an opportunity UAX #14 or a tailoring produces inside one is dropped, under every value, `line-break: anywhere` and emergency wrapping included, since CSS breaks between typographic character units.
- **East_Asian_Width** enters through LB30 and CSS's strictness levels. The copied walker's Unicode 15.0 table ignores it and breaks 479 of 3,000 random strings differently from Chrome (LLP 1172.004 §2); those strings are regression inputs, and the other 2,521 must not regress. The count does not establish that East_Asian_Width caused every difference; each is triaged against the capture.
- **Soft hyphens** (`hyphens: manual`, the default): U+00AD is a break opportunity; taken, it shows the font's hyphen, shaped with the line's end (§5.4). `hyphens: auto` needs dictionaries and is not proposed (§8).
- **Tabs:** a preserved tab advances to the next tab stop, at multiples of `tab-size` (default 8) times the space advance of its run's font, measured from the block container's start content edge (CSS Text 3 §4.2), so `text-indent` and a float shift text but not the stops; captured cases confirm the float case.
- **Scripts without spaces** (Thai, Lao, Khmer, Myanmar) take word boundaries through the boundary (`Shaper::word_boundaries`), from the platform's segmenter, whose provider and version are recorded with each result; where a host has none, an optional dictionary module linked by declared locales (§10 Q2). Without either, those characters break as UAX #14 resolves SA when no dictionary is present (as AL), so a line wraps only at spaces or by `overflow-wrap`, and a development build reports the paragraph.

### 5.3 Bidi and itemization (E7)

- **UAX #9 runs per paragraph** (between hard breaks) at the level CSS gives it: `direction` sets the paragraph level, and `unicode-bidi` (`normal`, `embed`, `isolate`, `bidi-override`, `isolate-override`, `plaintext`) maps to the corresponding controls as CSS Writing Modes 3 §2.4 specifies. Levels are kept; each line reorders its own runs. The untailored resolver passes `BidiTest.txt` and `BidiCharacterTest.txt` with no deviation.
- **Resolution resumes from a checkpoint.** The resolver keeps checkpoints through the paragraph, each at a position whose levels no later text can change (after a strong character outside any open isolate, embedding or bracket pair), with its embedding and isolate stacks, open bracket stack and last strong type (`AL` kept distinct from `R`, as UAX #9 W2 needs). A paragraph under `unicode-bidi: plaintext`, whose base level an edit can change, keeps none, and an edit resolves it whole. An edit after the checkpoint resolves from there; an edit before it resolves the paragraph. There is no shortcut that guesses a level: appending European or Arabic digits after an `R` or into an `L` paragraph is resolved by the rules, from the checkpoint.
- **Script runs use Script_Extensions** by UAX #24's script-run resolution: a character whose extensions include the current run's script continues the run; Common and Inherited characters resolve to their neighbours, paired brackets to their opening bracket's run.
- **Runs split** at a bidi level, a script, a font (§5.4), a style that moves glyphs (font, size, weight, letter and word spacing, features, variation settings), a `lang` change, and an inline box boundary with nonzero inline-axis margin, border or padding or a `vertical-align` other than `baseline`. An inline box without them, such as a `<span>` that only sets a colour, does not split a run, so ligatures and kerning survive it (CSS Text 3).

### 5.4 The shaping boundary (E8)

```rust
pub trait Shaper {
    fn shape(&mut self, req: &ShapeRequest) -> ShapedRun;
    fn metrics(&mut self, font: FontId) -> FontMetrics; // ascent, descent, line gap, x-height, alphabetic/ideographic/hanging baselines per writing mode
    fn fallback(&mut self, text: &str, style: &FontStyle, lang: Lang) -> Vec<(Range<usize>, FontId)>;
    fn word_boundaries(&mut self, text: &str, lang: Lang) -> Option<Segmentation>;
    fn capabilities(&self) -> ShaperCapabilities;   // which facts its runs carry; whether it shapes a range in context
}

pub struct ShapeRequest<'a> {
    pub paragraph: &'a str,
    pub target: Range<usize>,      // what to return glyphs for
    pub context: Range<usize>,     // what the shaper may read around it (joining, lookups)
    pub font: FontId, pub features: FeatureSetId, pub level: BidiLevel, pub script: Script, pub lang: Lang,
}

pub struct ShapedRun {
    pub glyphs: Box<[Glyph]>,                // id, advance, offset, cluster start (source byte)
    pub font: FontId,                        // the font actually used
    pub unsafe_to_break: Option<BitSet>,     // per cluster; None when the shaper cannot say
    pub unsafe_to_concat: Option<BitSet>,    // per cluster; a separate contract from breaking
}
```

**The reference.** Two operations cover all breaks. At a space, forced break or taken soft hyphen, each itemized run on the line is shaped in isolation (`context` equal to the run, with a visible hyphen as a real cluster) so no ligature or kerning crosses the line's ends. At an emergency break inside a cursive joining run (under `word-break: break-all`, `line-break: anywhere` or `overflow-wrap`), either a virtual zero width joiner (U+200D) is placed at the edge and its glyph dropped, or the whole joining run is shaped once and glyphs assigned by cluster (stepping back if a ligature cluster spans the candidate); step 5 picks the operation each platform shaper reproduces against pinned expected-glyph fixtures verified from font tables (cut `fi` ligature, equal-advance contextual alternate, Arabic emergency wrap, Nastaliq, Devanagari). Equivalence is equality of glyph ids, advances, offsets and cluster map, which painting and hit testing read.

**Fallback** returns ranges, each a whole number of extended grapheme clusters, honouring emoji presentation selectors (UTS #51), so a base and its marks or a ZWJ sequence stay in one font. When a run comes back with a font other than the one requested, the boundary reports it and the engine re-itemizes that range.

LLP 1185.001 E1 found that Core Text's `CTRun` and Android's `TextRunShaper` report glyphs, positions and fonts and no unsafe-to-break flags. Correctness never depends on them:

- **Every line is shaped as the reference.** Greedy breaking chooses a candidate from the paragraph's advances; the candidate line is then shaped as the reference defines, and its glyphs replace the paragraph's slice. If the line's width changed and it no longer fits, the breaker narrows the candidate by binary search over earlier break opportunities (bounding host reshape calls logarithmically even under `word-break: break-all`), and takes an emergency break under `overflow-wrap` when none fits. A later opportunity that a narrower reshaped line would admit is not taken, matching the oracle; captured cases confirm it.
- **Faster paths are certified, never assumed.** Reshaping every line costs a second shaping of the paragraph on a resize. An optimization skips full-line shaping only where safety is established, never from sampling alone: either the shaper sets `unsafe_to_break` / `unsafe_to_concat` on the boundary clusters, or step 5 proves for a (shaper, script, font, features and variations) identity from the font's shaping tables that its lookups do not cross a space. Until then, every committed line is shaped by the reference operation above, and development builds compare every line on the corpus against it.
- **Core Text,** whose shaping is reached through `CTTypesetter`, receives each itemized run with its font fixed by attribute and its embedding level forced by `kCTTypesetterOptionForcedEmbeddingLevel`, so it neither reorders nor substitutes silently; a substitution it still makes appears as a `CTRun` font and is re-itemized. Whether `CTTypesetterCreateLine` over a subrange shapes it in its context is a question step 5 answers; if not, the context range is passed as the typesetter's whole string and the target's glyphs are taken from it.
- **Long paragraphs** are shaped in chunks split at hard breaks, then at boundaries the shaper reports or the spike certifies safe to concatenate (`unsafe_to_concat` where present). A chunk's advances serve only to choose breaks; a line spanning a chunk join is reshaped whole like any other, so the join is never shaped as a line edge. A paragraph with no such boundary is one call, reported as §3.2 says.
- **Fit and equality are different predicates.** The 0.005 px allowance decides whether a width fits; glyph equality decides whether a line is the reference. Neither stands in for the other.

A font instance carries the catalogue face and its CSS pixel size through fallback, shaping requests and metrics. A substituted face takes the requested size. The engine shapes once per metric identity (text, the style fields that move glyphs, the font catalogue's revision, level, script, language) and retains the last 256 distinct validated metric identities in a session, evicting the oldest on insertion. A font arriving raises the catalogue's revision and gives every box that shaped against the old one a new epoch (LLP 1172.004 E7).

### 5.5 Lines: greedy, balanced, around shapes

- **Greedy breaking** walks break opportunities with `f64` prefix sums, evaluates fit after white-space phase II (removed or hung trailing spaces), `text-indent` on the first line and tab stops recomputed from reshaped advances, shapes the line (§5.4), and emits it. A break opportunity and each preserved tab consume one work unit. Painting can process up to 128 steps per work unit, including glyph and cell visits, inline box ancestry, visual ordering and slot reclamation. The host shaping call has its own boundary (§5.4).
- **`text-wrap: balance`** keeps greedy's line count k and chooses breaks by dynamic programming over break opportunities, minimizing the sum over lines of the squared slack. The line limit above which balancing is skipped, and the cost function's exact form, are read from captured Chrome cases, which the copied walker's narrowest-width search fails (LLP 1172.004 §2).
- **Exclusions.** A float's margin box or a `shape-outside` shape enters the exclusion space; a line asks it for the free segments of its inline axis between its block offset and its block end, takes the first that fits the line's minimum, and moves down to the next band otherwise. Rectangular floats are core; shapes (`circle()`, `ellipse()`, `inset()`, `polygon()`, an image's alpha above `shape-image-threshold`, with `shape-margin`) are in the shapes crate. The copied `textflow` band and shape geometry is compared with the new crate, and each difference is captured in Chrome and decided by it, as for flex and grid.

### 5.6 Edit receipts and streamed text (E9)

A paragraph's artifacts are items, bidi levels with their checkpoints, break opportunities with the breaker's state at each, shaped runs, and lines. An edit arrives as a receipt: the byte range replaced, the new text's length and the content epoch. The touched byte range first expands to whole extended grapheme clusters and any enclosing joining run; every artifact's offsets after the edit are then mapped through it. Each stage below reports its earliest changed output, and lines reflow from the earliest line any stage changed. A stage with no restart rule for an edit, or a paragraph split or joined by it, recomputes the whole paragraph. Then:

1. **Items** are re-collected over the touched range.
2. **Bidi** resolves from the last checkpoint before the touched range (§5.3) through the edited range and any unresolved tail, exiting early only at a mapped offset where the stacks, last strong type, bracket stack, resolved level and resolved bidi class all match and no weak (`ET`/`ES`/`CS`), neutral, `NSM` or open-bracket lookahead is pending.
3. **Break opportunities** are recomputed from the last opportunity before the touched range, starting from the breaker's saved state there, and exit early only at a mapped offset where the machine's state matches after any one-character lookahead is consumed.
4. **Itemization and shaping** are redone from the last safe boundary before the touched range through the first safe boundary after it, Script_Extensions included; itemization checkpoints leave any trailing `Common`/`Inherited` run uncommitted until a following character resolves it. A safe boundary for shaping is one marked safe by the shaper or a space proven non-contextual by §5.4.
5. **Lines** reflow from the line before the earliest changed line, unless that line ends in a forced break, since a shortened first word can move up a line. They converge when a new line ends at an old line's mapped end and the state entering the next line equals the old: the bidi and breaker checkpoints, the open inline boxes, and, only where an exclusion or fragmentainer is active, the block offset. Every later line is then the old line, re-placed. A balanced paragraph re-breaks all its lines, at most the balance limit.

**The edit law.** A general edit costs the text from the checkpoints before it to the point where bidi, the breaker and the lines re-synchronize. That tail can be the rest of the paragraph: a regional-indicator pair whose parity flips, digits that change an earlier neutral's level, a taller fallback font or a float band that moves every later line.

**The streaming case** is the special case the replay exercises, and its bound holds only under its conditions: the append is at the paragraph's end and starts at a break opportunity; it adds no paired bracket, no European or Arabic digit or terminator, no strong class absent from the paragraph's last level run and no bidi control; the paragraph has no unclosed bracket and is not balanced; the append leaves the existing lines' metrics unchanged; and no exclusion band is in force. At most two retained lines are revisited per append in the single-paragraph fixture. The preparation-window law counts scalars included in each window, including lookahead and each retry, with a cap of 40 retained scalars per append and newly included scalars bounded by the token length. The host probe independently caps scalars sent for shaping at 40 plus the token length. A seed that prepares from paragraph start exceeds the same bounds. Adversarial edit fixtures compare the result with fresh layout. The paragraph's box then takes a new epoch: its fragment is recomputed from its lines, its ancestors re-place it, and everything else comes back (§2.2).

## 6. Receipts into the scene (E10)

Today the kernel settles and then publishes every moved node's absolute frame, and the scene reads `layouts_since`; on a 10,001-node resize the work after the solver is 26.8 M instructions in one run (LLP 1177.018 §5).

- **A receipt is a transition between two roots.** When a job's last frame finishes, a final, budgeted phase diffs the accepted root against the new root. Two fragments with the same id are the same immutable subtree, so the diff prunes there; elsewhere it emits, keyed by (node, fragment index): a node inserted, updated (size, overflow, padding, border, lines or baselines), re-placed, removed, or its children reordered. A fragment taken from the cache that the accepted root does not hold, such as a size that returns or a subtree computed by a cancelled job, differs in id and is emitted in full.
- **Other changes keep their path.** Paint, stacking and every non-layout fact keep reaching the scene through the kernel's structural and property receipts (`receipts_since`); the layout receipt replaces only `layouts_since`.
- **Publication is a root swap.** The receipt names its base root; the producer accepts the new root and hands the receipt on in one step. A consumer whose revision is not the base gets a whole snapshot, by LLP 1172.023.000 R5's catch-up.
- **One scene revision per turn.** The producer joins the layout receipt with the kernel's structural and property receipts of the same turns into one change against the consumer's acknowledged revision (LLP 1172.023.000 R5, R13), so a reparenting and its re-placement arrive together; a consumer that missed one gets a whole snapshot.
- **The scene applies the receipt.** Its records already hold parent-relative positions (LLP 1172.023.000 R3), so a re-placed child updates one record and its descendants none. The producer's diff costs the child-list entries compared, the consumer's apply costs the records changed, and a catch-up snapshot costs the scene's size, as it does today. This closes `1172.023.000/cost-follows-change`, held there as unmeasured.
- **The reference is the fresh walk.** Each receipt applied to the scene the consumer held equals a fresh walk of the new root, bit for bit (LLP 1172.023.000 R6's equation, kept). Seeds: a receipt that omits a re-placed child, one that skips a cache hit the scene does not hold, and one that drops a removal.

A resize still changes every box whose space changed, and an insertion at the top of a block shifts every later sibling's offset; the receipt lists them. That is work in proportion to the change (P1), sliced inside the job instead of one run after it.

## 6a. Fast paths and what authors are nudged toward (E12)

The fast-path diagnostic returns the first exit reason, or a length-resolution error for invalid input. A job reports the same length-resolution error through `LayoutRefusal::InvalidLength`.

Common shapes of CSS get paths that cost less than the general algorithm and answer exactly as it does. Each is admitted by derived style bits kept with the epoch, and each is checked against the general path on the generator corpus, bit for bit, with a seed that drops one admission condition.

- **The single-pass stack.** A flex container whose bits show `flex-wrap: nowrap`, no `order`, no baseline alignment, no auto margins, no `aspect-ratio` item, no percentage that depends on an indefinite size, no item with a definite maximum main size, every item's minimum main size zero, a definite cross size or no item that stretches, and grow factors summing to zero or at least one is laid out by a single distribution: each child is asked for its base size at most once and laid out once at its final size. After the bases, the path checks the free space: if it is negative and any item can shrink, the container takes the general path from there, keeping the answers already cached. With no maximum, a zero minimum and non-negative free space, no item can violate a bound, so CSS Flexbox 1 §9.7's freeze loop ends after one round; one line and fixed cross sizes need no second pass; so the answer is the general algorithm's. Everything else takes the general path, and the admission conditions widen only as the comparison admits each.
- **Leaves and empty boxes.** A childless block or flex box is sized without entering its container algorithm (a childless grid can still have tracks and gaps); a text leaf answers a wider definite offer from its max-content measure (§2.2).
- **Scratch per pass.** Per-pass tables are cleared by raising a generation, not by freeing, and scratch vectors are pooled per session, so a warm layout allocates nothing per box.

**What authors write does not change.** The record has twice settled against a layout vocabulary of Exact's own: P17's one way to say each thing withdrew the shorthands when CSS's logical insets tied them (LLP 1177.020.000), and a model outside CSS needed a bridge to the browser's grid and a fallback on the web that could not answer intrinsic or baseline questions (LLP 1177.020, LLP 1177.021; paused by LLP 1185.001 D3). A constraints-down, sizes-up way of composing screens is already expressible in CSS: rows and columns as `display: flex` with `gap`, overlays as a positioned box over an in-flow sizing child with logical insets, and the safe reset's `box-sizing: border-box` and `min-width: 0` on eligible items. Written that way it lowers to the web unchanged, since the browser lays out the same CSS, and on native hosts it takes the single-pass stack. So the nudge is a development diagnostic, not a language: the compiler names each container that falls off a fast path and the property that caused it, with the CSS that would keep it on (P19). Where the nudge and an author's CSS disagree, the author's CSS wins and is laid out by the general algorithm.

**Parallel layout is not adopted.** Laying out independent subtrees on several threads, or several forked revisions at once, would need shared arenas across threads and costs thread wakes larger than most app trees' layouts. One job per session, sliced, bounds latency (LLP 1172.004 §5). A measurement on virtualized lists above a node count may reopen it for batches of independent rows.

## 7. Oracles (E11)

No copied piece is deleted until its replacement passes every oracle that reads it (W5).

The `layout-text` unit runs one filtered Cargo test command across all ten packages. It checks arithmetic, authored-length resolution, block and inline layout, flex, grid, shape exclusions, balancing, Unicode line breaks and bidi, and refusals in layout and in the parity comparator. Its largest processor-time reading from five runs of `scripts/gate measure layout-text` stays under 500 ms.

The `layout-unit`, `layout-api`, `layout-block`, `layout-flex-captures`, `layout-grid`, `layout-shapes`, `text-css`, `text-tables` and `text-balance` hourly rows run their packages' default `cargo test -p` suites. The separate hourly commands run the larger generated cases, link checks and pinned Unicode tests.

- **The recorded Chrome corpus** (`kernel/ORACLES.md`): 4,223 comparator invocations, 113 column cases, 100 browser integration tests and the paint-order probes, through an adapter that lays the same trees out with the new engine, under the source comparison rules, including the fractional, grid and snapped-ratio cases. A case the copied kernel passes and the new engine fails blocks cut-over for that formatting context.
- **Where Chrome and a specification disagree,** Chrome is the oracle for authored layout (LLP 1172.004 E1): the case is recorded in the corpus's retained list with the specification's text, and a difference a platform user would notice is decided by LLP 1115's test.
- **`layout_equality`** with zero retained differences: incremental, fresh, cache-off and rehydrated layouts equal bit for bit in every fragment field, compared through a canonical serialization in which each id is replaced by what it names and shared subtrees stay shared; id identity serves only pruning within a session. In integer geometry this is attainable: both boundary modes already reduced the multi-column drifts to zero (LLP 1177.005 §3.2). The generator gains masked sibling edits, a second equal-height fragmentainer, a paragraph moved beside a float, cancellations at random checkpoints, and two sessions interleaved.
- **Differential against the copied kernel** over the 512-seed generators: each difference is captured in Chrome and decided by it, never by the copied kernel's answer.
- **The geometry ledger** in `layout/parity/ledger.tsv` records each case from the kernel's browser captures and generated equality worlds. A match requires all four frame edges for every laid-out node to agree. A partial entry reports how many frame edges were compared and names each unrecorded node or edge. A difference reports the first recorded disagreement. An unsupported entry names the feature. Browser rows use their source comparison rule. Generated worlds compare frame and content extents and record a digest of the ordered turn outcomes. The `layout-parity` hourly row runs `cargo test --release -p exact-layout-parity --test parity -- --skip recorded_geometry_full` to compare every twentieth entry and exercise the comparator's offset seeds. The `layout-parity-full` hourly row runs `cargo test --release -p exact-layout-parity --test parity recorded_geometry_full` to compare all 7,703 entries; the ledger's first line states the four totals.
- **The layout contract trial's corpus and seeds** (LLP 1177.018 §3.1): 1,545 trees, seven changes and its four seeded failures, over the new engine's fragments without the moved-box condition.
- **web-platform-tests:** geometry-asserting tests (`check-layout-th.js` with `data-expected-*`) in `css-flexbox`, `css-grid`, `css-text` and the bidi subset of `css-writing-modes`, converted by the compiler's CSS parser; and `css-text` reference tests that use the Ahem font, run against a deterministic Ahem measurer. Each feature reports selected, converted, run, passed and unsupported counts; an unconverted test is never counted as passing, and each feature step sets a non-zero minimum converted-and-passed floor (at least 100 cases each for block, flex, grid and `css-text`) so an empty converted set cannot pass.
- **The Unicode test files** at the pinned version, untailored; CSS tailoring cases separately; the stored break corpus (`textflow/tests/corpus/breaks.txt`); the 3,000 random East_Asian_Width strings.
- **The shaper corpus** of LLP 1185.001 E1, with pinned fonts and host versions: Latin with kerning, ligatures and contextual alternates (including an equal-advance substitution), Arabic and Nastaliq with emergency wrapping, Devanagari, Thai, CJK, ZWJ emoji, at 20 widths, through each platform shaper, compared on glyphs, not advances.

## 8. Not proposed

- **A different layout model, or Exact-specific layout vocabulary** (§6a). Track B and Track C stay paused (LLP 1185.001 D3).
- **Layout or text code on the web.** The browser lays out and shapes (LLP 1172.004).
- **`hyphens: auto`.** Dictionaries per language are a separate optional module with its own document.
- **Vertical writing modes in the first slices.** The types carry `Writing` from the start, so adding them changes no interface; the solvers refuse a vertical mode by name until then.
- **Parallel layout** (§6a).
- **`text-wrap: pretty`.** Its cost function is not specified; it waits for captured cases.

## 9. The path

Steps keep their numbers. Phase 2 is steps 1 to 6; it is the thin slice and begins on sign-off of this document.

1. **The interface crate, first, by one author** (W3): `exact-layout-unit` and `exact-layout` with the types of §1 to §6 and the `Shaper` trait. Its interim is the copied kernel behind the `Job` trait, finishing in one step and refusing every space but a root's, as the trial's wrapper does (LLP 1177.018 §3). *Acceptance:* the trial's equality check, ported to the interface's types, passes over the interim. This validates the transport and the copied geometry only; restart inside a paragraph, space normalization and bounded inner loops are validated from 4a on.
2. **The failing checks land before the code** (W1), each on a list the test reads: the 50.01 px wrap; the 130 px clamped image; LLP 1177.005 §3.1's regressed cases; the 3,000 East_Asian_Width strings; `pre` against `pre-wrap` on one narrow string with a space and a line feed; a ligature across an unstyled span against one with inline padding; captured balance cases; the four Unicode test files; `vertical-align` and inline-block baselines; margin collapsing through and clearance; a masked sibling edit; a second equal fragmentainer; cancellation during shaping; an A → B → cached-A receipt, a deletion and a same-offset reorder against the fresh walk; two interleaved sessions; the longest-run bound on the three trees and the adversarial set; zero grid bytes in hello. Each has a seed that the check refuses while the unmutated reference passes, and the inputs are generated from the interface: every field of `ConstraintSpace` and `Fragment` has set, change and remove operations, by exhaustive destructuring.
3. **The unit,** with property tests: saturation, grouping-independent sums, `mul_div` in each rounding mode and at the `i128` edges, both distribution rules, and a seed for each.
4. **The vertical slice, in two parts** (W4).
   - *4a:* block flow without floats and the inline formatting context for Latin text, greedy lines and whole-line reshaping, on macOS with Core Text behind the boundary, publishing each accepted root to the scene as a whole snapshot, from `apps/hello` source to the screen and through the deterministic measurer hostlessly. It proves the step 1 interface on a host early. *Not done.*
   - *4b:* floats, positioned boxes, UAX #14 with East_Asian_Width, bidi, itemization and soft hyphens, after step 5 has fixed the boundary's contract, with the block, float, clearance and positioning tests of web-platform-tests added to the selection. *Acceptance:* the corpus's block and text cases and `layout_equality` over block trees at parity or better, and the paragraph's run bounded.
   The plan chooses the engine at build through the generated registry, not a Cargo feature, and the choice is removed at cut-over. An app that needs flex (`apps/notes`) moves with step 7; until then it stays on the copied kernel whole, since the interim cannot nest. Likewise a plan that uses container queries stays on the copied kernel until Q5 is decided: the registry refuses the new engine for it by name.
5. **The shaper spike on the boundary** (LLP 1185.001 E1), in parallel with 4a, on Core Text and Android's `TextRunShaper`: whether each shapes a range in context, glyph equality of whole-line reshaping against the reference, the cost of whole-line reshaping per resize and per streamed token, the longest indivisible call, and bytes for strategies (A), (B) and (C). Its results certify windows per identity and fix the boundary's contract before 4b. A host on which no window certifies keeps whole-line reshaping, which is always correct and costs a second shaping per resized paragraph. *Not done.*
6. **Incremental receipts into the scene** (§6) for the slice, replacing 4a's whole snapshots, with the fresh-walk check and its seeds. *Not done.*
7. **Flex,** as a state machine with the distribution rules the captures chose and the single-pass stack, against the flex cases of the corpus and web-platform-tests.
8. **Grid,** with placement and track-sizing checkpoints, against the grid cases; the 6.1 M setup run bounded.
9. **Streamed edits, balance and shapes** (§5.5, §5.6) against the 4,000-token replay, captured balance cases and the copied `textflow` shapes.
10. **Tables, sticky positioning, multi-column and fragmentation,** each behind its own crate and against its cases. *Not done.*
11. **Cut-over and deletion** per formatting context and host, once every oracle passes: `vendor/taffy/`, `textflow/`, `unicode-linebreak`, the kernel's publication walk, the interim, and each host's own line breaking (W5). *Not done.*

### Decisions, with confidence and what reverses them (W9)

| Decision | Confidence | Reversed by |
|---|---|---|
| `LayoutUnit` is `i32` raw 1/64 px with `i64` sums and composed positions, and the oracle's range | 75 | a captured case the oracle answers at a precision 1/64 px cannot hold, an app whose unvirtualized content passes the range, or a release cost over 5 % on LLP 1177.005 §3.5's shapes |
| Distribution per CSS phase, each share converted once, rule chosen by capture | 75 | captured cases no grouping-independent rule reproduces |
| Type-erased explicit state machines rather than a stack per job | 80 | 4a's block and inline solver exceeding its line ceiling by half, or a per-charge cost over 2 % of a cold layout |
| A layout write cancels a job; no snapshot of the kernel | 70 | the streamed-reply replay showing more than one restart per accepted layout on average |
| Every line shaped as the reference, with certified windows as the only shortcut | 70 | step 5 showing whole-line reshaping over 30 % of shaping time on a resize with no window certifiable for Latin |
| Flex and grid fresh rather than wrapped | 60 | step 7 failing to reach the copied kernel's flex parity within three passes (W9); then copied flex stays behind the interface as an interim, laid out whole, which gives up E1's unit and E3's checkpoints inside flex subtrees until it is replaced and amends `1186/unit-throughout`, `1186/bounded-runs`, E1 and E3 in the same change |

## 10. Open questions

- **Q1. Remainder order.** Which item takes a rounding remainder in flex and grid distribution where the specification is silent; captures decide at steps 7 and 8.
- **Q2. Word boundaries where the platform has no segmenter.** Linux's source for Thai, Lao, Khmer and Myanmar word boundaries: an optional dictionary module linked by declared locales, or no dictionary scripts on that host. *Recommendation:* the module, after step 5.
- **Q3. The interim's lifetime.** Whether the copied flex and grid solvers stay behind the interface past step 11 if their fresh replacements trail on parity, at the cost of two length types in the build.
- **Q4. Shaping in context on each platform.** Which platform calls shape a target range with surrounding context; step 5 answers for Core Text and `TextRunShaper`, and the other shapers at their own steps (LLP 1172.004 step 16).
- **Q5. Container queries.** A container's size, once laid out, is an input to its descendants' computed styles and container units. Whether the job hands the size to style recalculation mid-layout and gives those descendants new epochs, or container units enter `ConstraintSpace` directly, is decided with LLP 1172.004 E2's region environment before step 10.
