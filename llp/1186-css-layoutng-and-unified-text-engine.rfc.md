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
- **A float enters only through a named conversion.** `LayoutUnit::from_f32(v, Rounding)` and `from_f64` report `Saturated` when the rounded result exceeds the stored range, including infinities. Geometry uses `saturating_from_f64` to clamp to the corresponding edge. Both conversions refuse NaN. The compiler refuses non-finite authored numbers, and the layout job also refuses a computed style subtree containing a NaN length, including a `calc()` component, with `InvalidLength(NanInput)` before lookup or publication. The measurer boundary refuses a NaN measurement and keeps the previous value. Computed style holds pixel values and programmatic binary fractions as `f32`, and stores authored decimal percentages as `AuthoredPercentage`. A `calc()` expression keeps its authored percentage term as an `AuthoredPercentage` beside its pixel term and any programmatic binary fraction; it evaluates against the typed basis, the percentage term exact to the remainder of one integer division, and rounds once, so `29%` and `calc(29% + 0px)` resolve to the same units.
- **Indefinite is a variant, never a sentinel.** `Available` and `Option<LayoutUnit>` carry indefiniteness; `LayoutUnit::MAX` means saturated and nothing else. The boundary trial's wrappers left non-finite floats as sentinels (LLP 1177.005 §1).
- **The supported range is the oracle's.** A fragment's size, overflow and offsets are `i32`, like the oracle's own unit, so a single box or a single container's content past about 33.5 M px saturates. The checked conversion exposes the diagnostic. A list long enough to exceed that is virtualized (LLP 1172.002): its window holds realized rows in `i32` and owns its scroll position as `LayoutPos`. A composed scene position is `LayoutPos`. Saturation is tested at the range's edges.

### 1.2 Rounding where the specification divides

The boundary trial lost precision by truncating repeatedly through generic helpers (129.96875 px for a 130 px clamped image; LLP 1177.005 §4). The solvers instead:

- **Resolve authored lengths once.** Block, flex and grid use the interface's `resolve_length`. An `AuthoredPercentage` holds the decimal coefficient and scale of the authored percentage. It resolves against the typed containing-block length by integer multiplication and division and rounds toward zero. A missing basis leaves it unresolved. Programmatic binary fractions retain their own representation. The solver clamps the typed result by min and max as typed lengths.
- **An aspect ratio retains its authored width and height components.** Block, flex and grid transfer a length as an exact quotient of those components, truncating once to a raw length unit.
- **A preferred ratio also carries its reference box.** `BoxStyle::aspect_ratio_content_box` selects the content box for `aspect-ratio: auto <ratio>` (CSS Sizing 4 §4.1). A ratio by itself follows `box-sizing`, as do authored sizes and bounds in either case.
- **Distribute per phase.** Distribution follows CSS's own phases: flex's sum-of-factors-below-one rule, its freeze loop over min and max violations, and its scaled shrink factor (CSS Flexbox 1 §9.7); grid's track-sizing steps and `fr` resolution (CSS Grid 2 §12). Within one step the arithmetic is exact: a factor is clamped to 0 or the supported domain [2^-20, 2^20], reported when outside it, and is then an integer multiple of 2^-43, so factor times raw length fits in `i128`, and so does a sum of 2^31 such products. Each share is an exact quotient, converted to `LayoutUnit` once by the rule the conversion record below states for that phase, chosen from the pinned browser's answers; parity wins over conservation. Saturation happens only at that conversion. CSS admits no negative factor, and a step whose factors sum to zero distributes nothing. Property tests cover a 2^30-raw container with 17 items and non-dyadic `f32` factors, extreme factors and lengths, negative free space, freeze-and-redistribute rounds and remainders.
- **Compare in the unit.** Flex line wrapping compares `LayoutSum` hypothetical outer sizes with the container's typed inner size. The two 50.01 px items in a 100 px row are 3,200 raw units each (3,200.64 truncated), sum to 6,400 and fit, which is Chrome's answer (LLP 1172.004 §2).

Every conversion site is listed in one table the check reads, with its rounding mode and the capture or specification that chose it (W1). The named failures of LLP 1177.005 §3.4 and its regressed cases (§3.1) are the first entries.

**Conversion record.** Each rounding or ordering convention the solvers keep, with its mode and what it was checked against. A family named is a parametric family of the generated corpus's controls (`layout/corpus/src/controls`), captured from the pinned browser with parameters past the generator's range; its count is the controls that agree, all of them.

| Site | Rule and mode | Checked against |
|---|---|---|
| Flex inner base | A border-box basis's content size is floored at zero (CSS Box Sizing 3 §3.1) | flex-shares, 313: one to twelve items, sub-pixel and whole-pixel padding, −6 to +6 px free space |
| Flex share | Each round walks unfrozen items in reverse CSS order; a share is the remaining free space times its weight over the remaining weight, to the nearest raw unit, ties away from zero; the stack and general paths share it | flex-shares, 313; both paths equal on every one of the 3,394 controls |
| Flex fractional-factor limit | Initial free space times the factor sum, toward zero | flex-shares (quarter factors summing below one) |
| Flex distributed alignment and auto margins | The nearest raw prefix of equal shares, ties toward the next unit, counted in logical order on a reversed axis | flex-alignment, 758 |
| Flex centering | Half the free space toward zero, from the main-start edge; on a reversed main axis or a `wrap-reverse` cross axis, from the end, where a forward line starts; negative free space alike | flex-alignment, 758 (positive and negative free space, row, column, both directions, cross axis wrapped) |
| Column track width and placement | Resolve the sum of the in-box gaps before truncation. Divide the remaining inline size, floored at zero, toward zero for the common width. Add the separately resolved sum of one gap per column to the remaining size, then distribute that stride with cumulative half-up rounding. Reflect the offset and track width at the inline-start edge under right-to-left. | column-sizing (CSS Multi-column 1 §3.4 and §4.1) |
| Flex column first baseline | In horizontal writing, a same-axis item's synthesized cross baseline is its physical left border edge. Include its cross margins in the line's baseline group and use the line's resolved cross-axis direction. | flex-column-baseline (CSS Flexbox 1 §8.3, §9.4 and §9.6) |
| Cross size of an automatic flex column item | A column item with a preferred ratio and two unresolved preferred sizes transfers its flexed block size toward zero for cross sizing. The fitted inline size remains the offer for the content probe. | flex-column-ratio-cross (CSS Flexbox 1 §9.4) |
| Grid distributed alignment | One gap, the positive free space over the gaps toward zero, repeated at every gutter; `space-around` puts half a gap, toward zero, before the first track; a remainder stays at the end | grid-distribution, 606: two to 2,000 tracks, zero to 19,217 units, every value, both directions; 1,025 one-pixel tracks with 15 px under `space-between` leave the 15 px at the end, as the browser does |
| Grid centering | Half the signed free space toward zero | grid-distribution, 606 |
| Grid automatic track stretch | Each eligible track takes the remaining positive free space divided by the number of eligible tracks still to visit, toward zero, in logical order | grid-auto-track-stretch, 300: two to 48 tracks, zero to 49,153 raw units, both axes and directions, fixed tracks interleaved and sparse placements |
| Grid intrinsic growth limits | Resolve each intrinsic maximum from the eligible single-track contributions, including zero, before distributing spanning contributions. A spanning contribution can also make an infinite limit finite when its planned increase is zero. Clamp a fit-content maximum by its argument and floor every limit at the base size. | grid-single-track-limits (CSS Grid 2 §§12.5, 12.5.1) |
| Grid ratio item | Under an explicit inline alignment the item fits its content; under `normal` block alignment its inline size is the ratio transfer of the stretched block size and its block size the transfer back, each toward zero | grid-ratio, 640 (three ratios, every alignment pair, padding and borders in both sizing models) |
| Ratio transfer | Exact quotient of the authored components, toward zero | grid-ratio, 640 |
| Both-auto replaced size | With a natural size, transfer the clamped inline size to block, clamp block, and transfer back to inline. Use an exact quotient when the ratio has authored components or equals the measured natural dimensions' quotient. Each transfer rounds toward zero | replaced-ratio-transfer, 159: authored and natural ratios, explicit and automatic dimensions, signed bounds and border-box decorations |
| Replaced leaf with a cyclic inline percentage | The pinned browser uses the leaf's inline minimum plus its box edges for its min-content contribution when its preferred or maximum inline size depends on the percentage basis. Direct flex items still transfer their cross-axis size suggestion. A question that ignores the preferred size or the inline bounds takes no cyclic branch for it. At max-content, a ratio-only box with a percentage preferred size transfers the default object width to block and back, toward zero on each transfer. A surrounding block uses the leaf contribution once, then adds its margins. | cyclic-replaced-inline-minimum, cyclic-replaced-maximum and cyclic-replaced-preferred (CSS Sizing 3 §§5.1 and 5.2.1, CSS Flexbox 1 §4.5) |
| Positioned natural ratio | Give a replaced box the inset-modified inline offer without a shrink-to-fit probe, in a block, flex and grid containing block alike. A ratio-only box with both sizes automatic clamps that offer, transfers it to the block axis, and transfers the clamped result back, toward zero on each transfer. | positioned-natural-ratio and positioned-natural-ratio-solvers (CSS 2.2 §10.3.2 and §10.3.8) |
| Fixed natural measurement | When its stored ratio equals the quotient of the stored dimensions, a fixed measurement transfers using those dimensions before rounding toward zero | natural-ratio-exact-multiples, 75: natural and doubled dimensions, block, flex and grid parents |
| Ascent-side leading | Form the font height by adding ascent and descent at the shaper's precision. Floor ascent-side half-leading to a whole CSS pixel relative to each line. Give the descent the remainder of the line height | ascent-side-leading, 95: 1 to 129 px fonts, negative and positive leading, mixed alignment and fractional line origins |
| Line content area | Project the font's ascent toward −∞ and descent toward +∞ from the baseline placed by line layout | content-area, 229: five font sizes crossed with line heights 0 to 2 em + 3 px in half-pixel steps, mixed runs, tabs, padded and nested inline boxes |
| Inline piece edges | Keep the start decorations on the first piece and the end decorations on the last, on opposite physical sides in the two directions. Convert both inline border edges toward zero | inline-pieces, 44: one to eight lines, one to nine nested boxes, negative and positive margins, fractional padding and empty boxes inside and between words |
| Bidi inline fragments | A gap in visual order or an enclosing box's opening position separates a box's pieces. The opening position travels beside the following cell on the side selected by its line bidi level. A culled box exposes each descendant rectangle. A zero-width inline can extend the scrollable edge of a nonempty line without hanging space. | bidi-inline-pieces (CSS Writing Modes 3 §2.4.5, CSS Overflow 3 §3.3) |
| Atomic break after bidi space | A closing inline edge can force a rewind before the atomic item is added. If the separate bidi trailing-space run fits before that edge and overflows after it, break before the previous word. The trailing space still collapses when the line ends before the atomic item. | atomic-break-after-bidi-space (CSS Text 3 §§4.1.3 and 5.1) |
| Inline vertical alignment | Use the enclosing font size divided by five for `sub` and by three for `super`, both toward zero in layout units, plus one CSS pixel of displacement. For `middle`, compare the aligned subtree's midpoint, toward zero, with half the parent x-height rounded to nearest layout unit | inline-vertical-align, 68: both kinds of inline, signed lengths, differing line heights, mixed fonts and nested aligned subtrees |
| Line fit and alignment | An advance one layout unit beyond the available width still fits, by one predicate (`exact_layout_unit::fits`) for greedy and balanced lines. Alignment of that line uses its signed spare width. A line two units beyond the available width breaks when it has an opportunity. | line-fit-layout-unit and fit-predicate-modes, whose three balanced ties are awaited (`layout/parity/AWAITED.md`) (CSS Text 3 §5) |
| Overfull line | Start-aligned at its paragraph's resolved start edge whatever `text-align` says; no rounding | overfull, 360 |
| Justified space | Skip the end character in the paragraph's direction when counting expansion opportunities. Record each expanded space from the difference of its two placed edges converted toward zero | justify-line-end, 30 and justify-last-space, 42: both directions, forced and soft endings and fractional available widths |
| Justified break-spaces ranges | A line with leading spaces and following text, whose text crosses no shaping boundary but the one after the prefix (an undecorated inline box's edge is none), keeps that prefix as a separate shaped range and a separate piece of a culled box. When the line is justified, round the two ranges' widths up independently before placing the next range, expand only the leading spaces the expansion predicate expands, and include the resulting endpoint in the line's scrollable width, which the line record carries. | justify-break-spaces-ranges, justified-spaces-forms and line-end-in-border (CSS Text 3 §6.4) |
| Scrollable area | The scrollport united with every contribution, empty ones included, is discarded when it has no area | zero-area, 120 |
| Percentage | Authored decimal against the typed basis, toward zero. A `calc()` whose only term is a percentage takes the percentage's path (CSS Values 4 §10.10) | the corpus's percentage control, the recorded ledger, and both spellings of every control with a percentage |
| Automatic-ratio minimum | An `auto && <ratio>` box relates its content box: a minimum on one axis loses its padding and border before the transfer and gains the other axis's after it, in grid as in block and flex | auto-ratio-minimum-solvers (CSS Sizing 4 §5.1) |
| Right-to-left box narrower than its edges | Its in-flow children are placed from its inline-end content edge, the border box's end less its end padding, border and gutter, though that lies left of the clamped content box | mirrored-narrow-scrollers (CSS 2.2 §10.3.3) |

The session's `CalcTable` holds linear sums and bounded comparison trees.
A comparison is `min()`, `max()` or `clamp()` over linear or comparison
values. The style writer stores one with `CalcTable::insert_value`, which
flattens the tree into the table's entries and selects the comparison
evaluator for that table; a table without a comparison links none, and
plain lengths and linear expressions resolve as before. As the pinned
browser does, each term is evaluated in single precision as
`pixels + percent / 100 * basis`, the terms are compared, and the selected
value is truncated to layout units once. A comparison that reads no basis
is folded to its pixels when stored. A value that reads a percentage basis
is unresolved when that basis is indefinite, leaving the consumer to apply
its usual automatic sizing rule. A comparison tree has at most 64 nodes.
`CalcTable::insert` stores a linear expression whose fraction is not finite
as not a number, so only `insert_value` writes a comparison's entry;
`CalcTable::resolve` and `resolve_length` evaluate either kind, the column
gap resolves a comparison through `resolve_length`, and a comparison in
`vertical-align` is refused as `UnlinkedSolver("comparison vertical-align")`.
The recorded replay's writer holds a calculated padding that can be negative
at zero as `max(0px, value)`.

### 1.3 Text keeps its own domain

Shaped advances stay in the shaper's domain (`f32`) inside a shaped run. A line's fit is decided by `f64` prefix sums over them, with an allowance of one layout unit. A line crosses into layout once, after reordering and alignment: each glyph run's origin is the `f64` sum of the advances before it in visual order plus the line's start offset, where a `LayoutUnit` atomic inline or inline-box edge enters exactly as `raw / 64`, and each origin and the line's inline size convert by one named rule per field. The candidate for an intrinsic inline size is `Ceil`, so a box sized to its text never clips it; when the fit predicate accepts a line inside a definite container, its used inline size is clamped to the container's typed inner size while its glyphs keep their measured advances. Captures settle each field.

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
    pub ignore_own_bounds: [bool; 2],              // per axis: measure before applying the node's min/max size
    pub layout_root: bool,                        // the job supplies a containing block when no caller does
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
    pub scroll: Option<ScrollGeometry>,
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

- **Box children** follow CSS Display 3 §2.5. Block, flex and grid traverse descendants through `display: contents` in source order. The wrapper contributes no fragment, sizing, positioning or placement. A `display: none` subtree contributes no boxes. Flex and grid's `BoxChildren` cursor advances over at most one edge or returns one item per charged step. A node's own text precedes its children. In flex and grid, the container's own text and a wrapper's text each become an anonymous block item, keyed `NodeKey::anonymous_text(owner)`: the tree answers for that key with no children, the owner's text and text style, and a block style that inherits only the owner's writing mode and direction. Its fragment carries that key. Text that is only white space its `white-space` collapses generates no item, and in block flow it starts no anonymous block.

- **Spaces are interned and normalized** per session into a `SpaceId`, so a cache key is three words. The key is the full space unless a listed dependency proves a field unread, and each is a derived bit kept as a count over the subtree, so a removed property clears it without a scan: the percentage basis is dropped when nothing in the subtree resolves against the containing block (a percentage, a `calc()` with one, a keyword sized from the containing block, a ratio transferred from such a size); the available block size when nothing reads it; `bfc_offset` and `exclusions` when the exclusion space is empty and no clearance applies. Exclusion rectangles are in the block formatting context's coordinates. A child's vertical position in an ordinary block flow is therefore not in its key, so inserting a sibling above it leaves its key unchanged.
- **Margin collapsing and floats** (CSS 2 §8.3.1, §9.5). A child that starts a new formatting context receives no exclusions inside it; its parent places its border box beside the floats in force, trying each band between successive float edges from the top down, a finite list, until it fits, and its outer margins collapse with its siblings' as usual. Any other child's margins may collapse through it, and its fragment returns its resolved block offset and whether it is self-collapsing. The parent lays such a child out first with the offset unresolved, which resolves it; if floats are present and the assumed block offset, exclusion id or self-collapsing bit differs from the produced fragment, the parent lays it out again at the resolved state until all three match, capped at the number of exclusion bands plus two (hitting the cap is a development-build failure). A seed with three stacked floats, a negative margin and a band-dependent child height checks parity with a fresh layout.
- **A block's end margin** can collapse with its last in-flow child's only if its block size without the pending strut meets its minimum. Clearance on a self-collapsing child stops collapse with preceding siblings. Its remaining strut can collapse with a following sibling, and stops at the containing block's end. The minimum-height-end-margin and cleared-empty-block-margins controls exercise signed margins on both sides of these boundaries.
- **A normal independent block beside floats** takes the band's available width before laying out its contents. The used border box decides whether to try the next band. Floats themselves still fit to their intrinsic sizes. A line with zero available width and a zero minimum can use a zero-width interval at the prevailing float edge; that interval is resolved before either exclusion resolver, so a linked shape resolver gives the same lines and finishes. A float with content before it in its paragraph is placed when the line holding its anchor is broken, at that line's top, and the line is broken again with it (CSS 2 §9.5.1). A self-collapsing block that clears a float, moved or not, measures the margins collapsed through it back from its border edge, and they and its bottom margin follow it collapsed together. The block-formatting-context-float-band and zero-width-float-line controls cover explicit and automatic sizes and both inline directions.
- **Fragments live in a per-session arena,** reference-counted and immutable once a job finishes them, as are lines, exclusion spaces, break tokens and interned spaces. The scene producer holds the accepted root. Dropping a root pushes what reaches zero onto a release queue that each checkpoint drains by a bounded number of references decremented, so no release is a long walk.
- **Block flow takes a column fragmentainer only as the unbounded offer for anonymous column contents** (`BreakRules::COLUMN_CONTENT`, `available_block` at its maximum): it lays the content out once, unbroken, at the column width, and refuses a bounded offer or an `incoming_break` with `UnsupportedSpace`. The optional columns crate cuts the columns from that answer (`exact_layout_columns`, module `cut`), so an app with no multi-column container links no fragmentation code. Columns depend on the fragmentainer only through where they break; content whose layout depends on it otherwise is outside this design and refused by name before anything is published (`UnsupportedFragmentation`): a float, a nested multi-column container, or a flex or grid container whose items stand side by side, placed across a column end or moved whole to the next column only because it crosses it; a nested multi-column container in a balanced row; a box with `box-decoration-break: clone` that is cut; an absolutely positioned box placed at its static position past the first column of a single row; the multi-column container's own text; and boxes nested deeper than 64 below the content, which no cut descends. A column breaks at the latest point of the best appeal whose content before it fits: a forced break first; then perfect, then one that leaves fewer lines than `orphans` or `widows`, then one that violates `break-before`, `break-after` or an enclosing `break-inside: avoid`, then the first point past an overflow. A paragraph with fewer lines than `orphans` plus `widows` keeps `orphans`: a break with that many lines before it is perfect. The break values on a first child's block-start and a last child's block-end edge are its parent's at that edge (CSS Fragmentation 3 §3.1); a forced break before a float is offered between the float and the box before it. The break point past a forced break's kept margin is a last resort, taken only when the box after the margin does not fit. Points lie between siblings at any depth (class A), between line boxes (class B), between a box's last child and its own block-end edge or inside its own block size (class C), and before a paragraph's first line as a last resort. A box the band cuts is a piece that keeps the part of its border box in the band, reaches the column's end when it continues (or the end of a line or monolithic box it holds, if lower), takes its overflow from its own lines and pieces, and keeps its block-start decorations on its first piece and its block-end ones on its last (`box-decoration-break: slice`). A replaced box or scroll container moves whole and overflows a column it is taller than; a flex or grid container whose items stand in rows breaks between rows like block flow; a grid row of empty items divides at the column end. The first column holds what a negative margin lifts above the content's top, and a column holds a box after its break that a negative margin lifts above its start. Each piece publishes its ordinal in `Fragment::index`; a continuation holds where the next column starts in the unbroken content, the break's identity (the box it is inside, the child or line after it, whether it is forced) and the next ordinal of each box it cut. A forced break keeps the following margin, an unforced one truncates it. Each piece is a fragment of the same node, so the receipt addresses it by the node key and ordinal (CSS Fragmentation 3 §§3–5).
- **Offsets are physical integers relative to the parent's border box.** Algorithms work in logical coordinates and convert once, as a fragment is finished, so vertical modes add no field. Composition is exact by construction; in `f32` it failed on 768,335 of 1,000,000 pairs with the child at a negative position (LLP 1177.018 §2.3). A reused fragment therefore needs no condition that its box did not move, the condition that cut reuse after an insertion from 63.1 % to 6.0 % in the trial (§3.1).
- **An exported static position is the margin-box start corner.** The inline-start and block-start sides come from the formatting context that computed the point. The coordinates are physical and relative to the exporting fragment's border box. The receiver translates the point by the child's placement and adds the resolved start margins inward when placing the border box. A forwarded box keeps the nearest positioned ancestor's padding rectangle and writing mode once known, with the rectangle translated in the same coordinates. Fixed boxes continue to the root.
- **`ChildList` is a persistent chunked vector,** 32 entries a chunk, shared between a parent's versions, so replacing k entries copies O(k + n/32) words, and the cost law charges it.
- **The height proof is a field of the result.** A hit returns the fragment and its proof, so no side fact is lost (LLP 1177.005 §3.3; LLP 1172.004 step 8).

Grid alignment carries the safe-overflow modifier through resolution of physical and self-relative keywords. Grid track sizing caps a content-based automatic minimum at the fixed track maximum, preserving definite preferred sizes. Under CSS Grid §12.1 a row-dependent ratio contribution can repeat column sizing once for each layout or intrinsic size. A resolved block preference or a block stretch supplies the transfer; start alignment and auto margins keep the item's content-based fit.

An intrinsic inline question carries `ignore_inline_bounds` in its key. Flex asks for a content-based flex base without the item's own main-axis bounds, and applies those bounds when forming the hypothetical main size (CSS Flexbox 1 §§9.2 and 9.7).

Three flex rules follow measured Chrome geometry. A parallel non-replaced row item with a definite cross-size suggestion keeps its content minimum without the transferred cross maximum. Column, orthogonal and replaced items retain the cross cap, with a conflicting minimum winning. A row item whose content floor already gives its stretched height keeps its ratio-derived percentage basis on wrapped or indefinite-height lines. A definite single-line row resolves percentages against the stretched height. Wrapping rows re-resolve percentage flex bases at their resolved min-content width. These choices are scoped to the measured alignments and offers (CSS Flexbox §§4.5, 9.2 and 9.4).

Grid's non-replaced items without a preferred ratio fit an automatic inline size to their min- and max-content sizes when alignment or auto margins prevent stretch (CSS Grid 2 §§6.2 and 11). The grid area remains the percentage basis. At most one intrinsic question precedes each row contribution or final item layout that needs a fit.

`Fragment::overflow_for_parent` supplies the child's physical overflow for an ancestor. CSS Overflow 3 §2.2 limits the projection on each clipped axis to the border box. A scrolling block, flex or grid publishes the same reachable area in `Fragment::overflow`, translated to border-box coordinates and united with its own border box.

Computed `BoxStyle::overflow` carries inline and block overflow. Under CSS Overflow 3 §§2–4 a scroll container clips, establishes an independent formatting context and uses a zero automatic minimum as a flex or grid item. The host may post the physical thickness of each reserved scrollbar gutter in `BoxStyle::scrollbar_gutter`. The default reserves zero space. Layout reduces the scrollport by these insets. `Fragment::scroll` publishes the scrollport relative to the border box and the scrollable overflow rectangle relative to the scrollport's padding edge, including the end padding after in-flow content. It carries no scroll offset. Layout receipts carry both rectangles. A host learns each axis's scrolling policy (`auto`, `scroll`, `hidden`, `clip`) from the computed `BoxStyle::overflow` it wrote, not from the receipt: a policy-only edit, such as `hidden` to `auto` with zero gutters, changes no geometry and so no receipt entry, and the host applies it from its own style write. Offsets are measured from the scrollport's padding edge; a negative overflow origin is content that alignment placed before that edge, and the host sets its initial offset against that origin.

A flex item's base and bounds use the authored padding and border. Its assigned border-box size limits the gutter and scrollport. The flex-basis-with-classic-gutter controls exercise both axes, sizing models and sizes smaller than a gutter.

A self-collapsing in-flow block contributes its settled border position to the parent's scroll bounds. The parent includes the collapsed block-end strut once when it finishes the flow and the strut stops at that edge. The scroll-collapsed-block-margins controls cover signed margins, one to three adjoining empty blocks, preceding empty blocks followed by content, fixed heights and end padding.

A flex `OutOfFlow` entry carries a static-position rectangle and physical-axis alignment so the containing block places the final margin box (CSS Flexbox 1 §4.1). Other entries may carry a single logical-start corner. Forwarding either form translates its origin by the fragment's placement.

Block and flex ask `exact_layout_block::positioned::PositionedBox` for a descendant's intrinsic size or final layout in its containing padding box (CSS Position 3 §4). The resumable step is solver support, not interface: the interface crate keeps the records (`OutOfFlow`, `PositioningContainer`, the static rectangle) and the pure rules (`relative_offset`, `OutOfFlow::static_offset` and `static_offer`), and the step lives in the block crate, which holds absolute positioning and is always linked, so flex links no code it would not already. The solver that owns the containing block places the resolved fragment and includes its overflow before publication. A flex layout with no caller supplies the root containing box. The job assigns `layout_root` before cache lookup, so the same flex node can also answer a nested question that forwards its positioned descendants.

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

The box style's `leaf_sizing` distinguishes a control’s intrinsic inline size, a
font-relative block and a replaced element. Flex and grid read replaced status
there. The layout tree reports whether a host source is present, so block flow
gives a measured block its own formatting context and makes a measured inline
box atomic. A font-relative block’s content size is a stated
number of ems of its own font whatever its host reports, and its automatic inline
size fills a block container (a determinate progress: 10 by 1). A replaced element
with a ratio and no natural size fills a definite inline offer; its inline
contributions are zero, except that a percentage inline size that cannot resolve
keeps the default object width at max-content. A natural ratio relates the
content box even under border-box sizing. A parent using
the computed style can read a natural ratio there when its representation
preserves both the value and the box it relates. An inline replaced element
uses its resolved replaced size as the line item. The inline-replaced-auto-size
controls check this with a line narrower than the image, either dimension
definite, and with or without an authored ratio.

A host that draws a control supplies its content-box measurements through
`MeasureLeaf`. A button the solver lays out (HTML §15.5.3, as the pinned
browser and the copied kernel do) is prepared by
`exact_layout_block::configure_button_content`: a block or inline-block
button centres its content safely in the block axis (start alignment on
overflow, whatever `align-content` says), and a flex, grid, inline-flex or
inline-grid button keeps its formatting context. The style writer builds the
button's frame as an `exact_layout_block::ButtonFrame` around its block, flex
or grid frame; both style writers choose it by `exact_layout_block::button_fits`.
Asked for a block-level button (block, flex or grid) in block flow with an
automatic inline size, neither floated nor positioned, it lays the box out at its max-content inline size, and at its
min-content one when that does not fit, and then at
`min(max-content, max(min-content, offer))`, where the offer is the inline
size block flow gives after the button's margins. The browser gives a
button's content its own control font, for its text and for the strut of
every line box in it; until a host supplies that font, a button whose content
holds text or inline-level boxes is refused as `button-text-font`. A button whose content has no
baseline publishes its content box's block end as its last baseline, which
a line aligns; its first baseline stays unset, so a flex or grid container
synthesizes one from its border box. A line aligns an inline-flex or
inline-grid box on its first baseline and an inline-block on its last. A
tree without a button builds no such frame.

**Line clamping.** The pinned browser implements the legacy spelling,
`display: -webkit-box` with `-webkit-box-orient: vertical` and
`-webkit-line-clamp: N`, and ignores the standard `line-clamp` property; the
style writer refuses `line-clamp` by that key, a legacy box without all three
declarations as `webkit-box` or `line-clamp`, and a legacy clamp on a box that
is not a scroll container as `line-clamp-visible` (the browser computes the box
to `flow-root`, which the solver reads only from a scroll container). The
writer builds every block frame of a tree that holds a clamp as an
`exact_layout_block::ClampFrame` around its own block frame, passing the
clamp of a box whose block size is automatic; a tree without a clamp builds
none and links none of it. The frame lays the box out as a block, counts its
lines in block order through in-flow block descendants that do not establish
a formatting context (lines in floats, in atomic inlines and in nested
formatting contexts are not counted; an atomic inline counts as part of its
line box), and, when a line follows the Nth, lays the box out again with a
block size fixed at the end of the Nth line plus its end padding and border,
held within the box's own `min-height` and `max-height` and definite only as
its automatic size was. The search for that line keeps its own stack and is
charged to the budget, one unit for each block it enters and for each 64
lines it reads, so it resumes across polls.
Each block on the way to that line, and each later block in the clamp's
formatting context, is given its border-box size the same way, ending at its
own first line once no lines are left, its bottom margin excluded. Such a
size is given only to the clamped box's children: a clamp line deeper than a
child block is refused as `line-clamp-nested-path`, because the size given
below a child is no part of that child's cache key, and a child on the path
with its own block-size limits as `line-clamp-path-limits`. Content
after the clamp point is laid out as usual: it overflows, its lines are
published, and it counts in the scroll extent. A clamp line in a run of lines
that goes on past it before a block sibling is refused as
`line-clamp-anonymous-block` (the browser ends that run's anonymous block at
the clamp point and places the sibling there). Intrinsic inline sizes are read
from all the content, and a block size the parent fixes is kept. The
ellipsis is painted by the host; the solver publishes no geometry for it.
The browser reserves its width on the clamp's line, which moves text beside
an atomic inline there (a capture with an 11 px inline-block on the clamped
line breaks the following text into one more piece), so a clamp line holding
both text and an atomic inline is refused as `line-clamp-atomic-line`. A float after inline content in the
same block waits in the browser for a line it fits beside, which needs its
used width before the line is placed; the corpus writer refuses that shape
as `float-after-inline`. The recorded replay's standard `line-clamp` is the
copied kernel's paragraph clamp, which the pinned browser ignores, so the
replay refuses it by that key as the corpus does. Each layout of
the box lays each of its lines at most twice; an edit below the clamp lays
only the lines it changes, at most twice.

**Inline alignment in block flow** (CSS Box Alignment 3 §6.1). The rules
are linked by `BlockFrame::with_block_alignment`, which the style writer
calls for a tree that aligns; a frame without them refuses a block-level or
positioned child whose `justify-self`, or whose parent's `justify-items`, is
a position, as `UnlinkedSolver("block alignment")`. A block
container's `justify-items` (`BoxStyle::grid_container.justify_items`) is the
default for its children's `justify-self` (`grid_item.justify_self`). An
in-flow block-level box whose resolved alignment is a position (`start`,
`end`, `center`, `flex-start`, `flex-end`, `self-start`, `self-end`, `left`,
`right`; `baseline` falls back to `start`) fits its content like a float and
places its margin box at that position in the band the floats leave; the
default overflow is unsafe and `safe` holds an overflowing box at the start.
Auto inline margins place the fitted box instead of the alignment. `normal`
and `stretch` keep the box's width. An absolutely positioned box with both
inline insets automatic is aligned the same way in its static parent's
content box, with `left` and `right` read as that parent's start and end,
and held at the start on overflow only by a `safe` in its own
`justify-self`, not by one the parent's `justify-items` supplies, as the
recorded captures and the pinned browser's controls show; an inline inset
that is not automatic places it as before, unless the box's own
`justify-self` is a position: the browser aligns it in its inset-modified
containing block, which the rules refuse as `UnlinkedSolver("positioned
alignment between insets")`. A positioned box's own `align-self` position,
which the browser applies in the block axis, is refused by every block frame
as `UnlinkedSolver("positioned block alignment")`. The
writer refuses `legacy` as `justify-items-legacy`, and an aligned fixed box as
`justify-self-positioned`.

For an explicit grid template without repetition, the style writer
can use `exact_layout_grid::GridLineNames` to split out bracketed line names,
and `GridLineNames::from_areas` to read a `grid-template-areas` value's
implicit `name-start` and `name-end` lines in each axis (each named area a
rectangle; otherwise the declaration is refused as `grid-area`), merged with
the explicit names so that a name both give keeps its first line, in line
order. The area matrix sizes the explicit grid (`GridLineNames::area_tracks`)
whether or not an item names an area; tracks past the template take
`grid-auto-rows` and `grid-auto-columns` in turn. A placement edge named `name` resolves, as CSS Grid 2
§8.3.1 gives it, to the first line named `name-start` (a start edge) or
`name-end` (an end edge), else to the first line named `name`
(`resolve_edge`); `grid-area: name` sets all four edges that way. The solver
receives numeric placement and needs no table of names. Named spans and
names that require implicit or repeated tracks are refused at style
conversion; both writers resolve a named edge with `resolve_edge`, and the
recorded replay's writer, which does not lower areas, refuses
`grid-template-areas` by that key.

### 2.2 Reuse

A block constraint in the same formatting context can carry a `clearance_floor` in that context's block coordinates. A box moved below a float by clearance passes the floor to normal-flow descendants. Negative margins in that context stop at the floor. A new formatting context starts without the inherited floor (CSS 2.2 §8.3.1 and §9.5.2).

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
| Block content alignment | placed children c, pending positioned entries p, stored block coordinates g | records translated | ≤ c + p + g per recomputed fragment |
| Definite-height sequential columns | n direct in-flow children, f published pieces, and k columns, including empty columns from forced breaks | child questions, columns cut and pieces placed | cold: one unbroken-content question (n child questions in block flow), k columns cut and f placements; after an edit to one child: every column whose band the changed child reaches, before and after the edit, is cut, until a cut column's continuation is a recorded one past the change. For one monolithic child a column that keeps its height or moves the tail by one offset, that is at most 3 columns (the one whose cut weighed the child's first break point, the child's, and the next); a divisible child that grows from one column to eight cuts the eight it now fills. Each cut reads the container's direct children once to find the content's end |
| Balanced columns | k columns, r runs between forced breaks, h heights tried | columns cut | r + 1 + hk, h ≤ 64, then k published; each cut a charged step |
| Flex cross-axis baseline alignment | baseline-aligned items b on recomputed flex lines, and q distinct flex measurement or placement questions | cross answers reduced into baseline groups | ≤ bq per turn, including wrapped lines. A positioned capped column uses at most two such questions after a change and zero on a replay of the accepted answer |
| Grid intrinsic growth limits | n single-track contributions and s spanned tracks summed over spanning contributions across recomputed axes and sizing passes, zero contributions included | tracks the growth-limit scan visits, affected or not | ≤ 2(n + s), zero on an unchanged replay |
| Scrollable overflow | in-flow child placements c, directly contained lines l, positioned child placements p | rectangles visited, and folds into the overflow rectangle a scroll container discards | ≤ 2c + l + p per recomputed fragment, plus one for a grid's track rectangle or a scrollable block's final strut; a scroll container folds each contribution into its scroll bounds only, any other box into its overflow rectangle only |
| Independent boxes beside floats | floats f, floats and independent blocks laid out b, float bottoms a box moves past k | block-interval index queries | ≤ 2b + k per recomputed fragment |
| Clearance floor | n in-flow block boxes in the cleared block's formatting context, to depth h below it, one preceding float and no new formatting contexts | child questions including provisional placement, counted by the job for every question a solver asks | ≤ 2(h + 1)n + 16 on a cold layout or when one margin changes (4n + 16 for direct children), zero on an unchanged replay |
| Longest run | any of the above | instructions between charges | ≤ 1,000,000 on the three trees of LLP 1177.018 §5 and the adversarial set |

The development budget records actual line-box output, visits to grid items during ratio review, visits while collecting flex items, and child questions. With a slice of eight charges, each recorded count is at most eight per poll. A paragraph with n output lines records n line boxes, a grid's one ratio review visits at most n contributing items, and a capped flex column's intrinsic, measurement and publication questions collect at most 4n items. A grid item asks, a phase, at most one child question for an intrinsic column's contribution, two in row sizing (its fit-content answer and its measurement) and two at publication (its fit and its layout): 4n questions for n items in fixed columns, 5n with an intrinsic column, cached answers included. The checks cover a cold publication and a publication after an edit, at eight and 64 inputs. Their seeds repeat the corresponding traversal inside a poll.

The adversarial set adds a 50,000-character unbreakable word, a sparse grid of 2,000 auto-placed items with `grid-auto-flow: dense`, a balanced paragraph under `word-break: break-all`, a 10,000-child block whose first child is removed, and a cancelled job's release. The check asserts each bound at two sizes eight times apart, beside a seeded solver that re-lays out an unchanged sibling, which it refuses.

## 4. Link units (E4)

| Crate | Holds | Linked when |
|---|---|---|
| `exact-layout-unit` | `LayoutUnit`, sums, `mul_div`, distribution | always |
| `exact-layout` | the interface: spaces, fragments, jobs, receipts, the `Shaper` boundary | always |
| `exact-layout-block` | block flow, margin collapsing, rectangular floats, absolute and fixed positioning; the inline formatting context when registered through `block_factory` | always |
| `exact-text` | white space, segmentation, UAX #14, UAX #9, itemization, greedy lines, edit receipts | always on native hosts |
| `exact-text-tables` | generated Unicode tables: line break, East_Asian_Width, bidi class and brackets, Script_Extensions, grapheme break | always on native hosts |
| `exact-layout-flex` | flex, with the single-pass stack path (§6a) | the plan can produce `display: flex` or `inline-flex` |
| `exact-layout-grid` | grid | the plan can produce `display: grid` or `inline-grid` |
| `exact-layout-table` | table layout | the plan can produce a table display |
| `exact-layout-sticky` | sticky positioning | the plan can produce `position: sticky` |
| `exact-layout-columns` | multi-column fragmentation | the plan can produce a block container with a non-auto `column-count` or `column-width` |
| `exact-layout-shapes` | `shape-outside` and `wrap-flow` geometry | the plan has either |
| `exact-text-balance` | `text-wrap: balance` | the plan has it |

- **The compiler decides at build** (P18). It enumerates every value each of these properties can take in a plan, through conditional styles, states, defaults and values bound to data of a closed enum type. A value it cannot bound links every crate the property selects, with a warning naming the binding. An entry an app does not use is a generated stub that refuses by name (P13), and the solver it would call is never referenced, so the linker drops its code and tables. There are no Cargo features and no constructor-time registration (P9).
- **What it saves.** Hello links 264,956 bytes of the copied solver, built with flex, grid and block together, and 7,092 bytes of `exact_textflow` (`apple/ledger.toml`): 272,048 bytes. The core's code ceiling is half the copied solver, 132 KB (LLP 1177.010 §7, question 1); the combined ceiling including the packed Unicode tables is 192 KB, verified against the generated tries at step 3 before 4a. Each optional crate gets its ceiling at its first slice, and release artifacts are measured for block-only, flex-only, grid-only and mixed plans on the pinned toolchain. None of it ships on the web.

A registry may carry a job-owned factory for configured questions. The factory can supply grid options or the configured font services for a block. Questions it leaves unhandled use the registered solver.

The computed column style (`BoxStyle::columns`, a `ColumnStyle` boxed only for a box that declares a column, break, spanner or decoration-break property, read through `column_style()`) selects the columns question for a block container. The job asks it only on a cache miss: a block question for a multi-column container, asked by any frame but the container's own, is answered by the columns frame and cached as the block question it is, so a tree without columns pays nothing on the cache-hit path. The optional crate installs its factory in `SolverRegistry::columns`. A columns answer asks block flow once for the unbroken content of the anonymous content box and cuts each column from it, carrying the continuation; asking per column would evict the unbroken content from the node's two layout slots. The columns answer places the pieces in its own fragment. Anonymous columns have no scene keys. The retained scene sees each authored child's fragments by its node and ordinal.

A `column-span: all` child divides the columns into rows: each row before a spanner balances, the spanner is laid out at the content width below the row, after its block-start margin, and the last row fills in sequence against the height left under `column-fill: auto` with a definite height, and balances otherwise. A row balances at the shortest block size at which its content fits in the column count with no column ending at a break that violates a break-avoidance rule, never shorter than an even share of its content or its tallest monolithic box or line box, and at most the height left; the count limits implicit breaks only, so each run between forced breaks takes a column of its own. The search is one cut a layout step, each charged to the budget: the runs, then heights grown by the least shortage (to the next perfect break point past an avoid violation). At the height left it takes that height; a row that has not fitted after 64 heights is refused. A column is at least 1 px. Sequential filling uses a definite height when offered; under automatic height it fills against the resolved maximum. An absolutely positioned box the multi-column container contains is laid out against the container's padding box and is not fragmented.

The columns answer of a single row keeps a record of its last cut in the arena (`ColumnRecord`): its container, the unbroken content, the column width and block size, and for each column its pieces, its continuation and the band of the unbroken content its cut read (from its start to the farthest break point it weighed, `RecordedColumn::reach`). The next layout of the same container takes a column back only when no top-level child that changed, in the old content or the new, reaches that band (a child's reach is its border box joined with its overflow): before the change, a column that resumes where the record's did; after it, once a cut column's continuation is a recorded one moved by the unchanged tail's offset and no child before the tail reaches a later column, every later column. So an edited layout is the fresh layout. The arena refuses, whole, a record for another container or naming a fragment it does not hold or another node's content; it evicts a record when its container is removed or stops establishing columns. The table is made only where a record is set, so an arena that never holds one links none of its code. The record is a cache: a layout that is cancelled after writing it leaves a record the next layout checks the same way.

Block flow registers with inline formatting (`block_factory`) or without it (`block_factory_without_inline`): a plan that lays out no text links neither `exact-text` nor `exact-text-tables`, and a paragraph offered to that registration is refused as `UnlinkedSolver("inline")`. The block frame holds its inline phase as a block-local trait object started by an optional entry, so its type names nothing of the text crates.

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

An empty inline box keeps its paint position, which the item list derives wherever items are built (a paragraph's collection or an edit's window), so an edited paragraph equals a fresh one. The position is a word joiner: no white space, no script, removed by the bidi algorithm (UAX #9 X9); the painter gives it, like every character X9 removes, the level of the character before it or the paragraph's beside trailing white space. White space collapses across it, and a shaping run continues across an undecorated one. The breaker makes one pass over the cells of a paragraph containing such a box to omit the empty item and map the remaining scalars back to their positions. A soft break keeps an intervening empty box on the preceding line. A forced break leaves it on the next line, and a line a forced break ends keeps its strut. A line holding only empty boxes is a phantom line: it leaves the flow cursor and the pending margin as they were. An undecorated empty inline neither protects a trailing collapsible space nor stops the bidi reset at the line end. An insertion at a box edge lands at the deepest point of the run of edges there, the earlier of equals.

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
- **Fit and equality are different predicates.** The one-unit allowance decides whether a width fits; glyph equality decides whether a line is the reference. Neither stands in for the other.

A font instance carries the catalogue face and its CSS pixel size through fallback, shaping requests and metrics. A substituted face takes the requested size. The engine shapes once per metric identity (text, the style fields that move glyphs, the font catalogue's revision, level, script, language) and retains the last 256 distinct validated metric identities in a session, evicting the oldest on insertion. A font arriving raises the catalogue's revision and gives every box that shaped against the old one a new epoch (LLP 1172.004 E7).

### 5.5 Lines: greedy, balanced, around shapes

- **Line overflow** includes the line box and the content area of every inline box on the line. Each content area uses its font's ascent and descent from the baseline placed by line layout, extended by the box's block-axis padding and border (CSS Inline 3 §5 and CSS Overflow 3 §2.2). The same placed baselines reach the glyphs, inline pieces and overflow. Glyphs and the content area of a preserved tab, on its box's placed baseline, fold into the line's extent, at most 128 of each a step. Tab stops are measured in the block container's space advance (CSS Text 3 §4.2). One rectangle per line enters the scroll accumulator. Authored line height still determines the layout advance. An overfull line starts at the start edge of its paragraph's resolved base direction and overflows toward the end, whatever `text-align` says (CSS Text 3 §6.1).
- **Greedy breaking** walks break opportunities with `f64` prefix sums, evaluates fit after white-space phase II (removed or hung trailing spaces), `text-indent` on the first line and tab stops recomputed from reshaped advances, shapes the line (§5.4), and emits it. A break opportunity and each preserved tab consume one work unit. Painting can process up to 128 steps per work unit, including glyph and cell visits, inline box ancestry, visual ordering and slot reclamation. The host shaping call has its own boundary (§5.4).
- **Trailing collapsible space** has no advance and contributes no glyph on a settled line, including before a closing inline edge. The closing margin, border and padding still advance the line. A second prefix sum retains their advance in a break candidate's trimmed suffix with one fold per prepared cell and two reads per candidate. At a soft wrap the edges on a removed collapsible space take no part in the line's fit, so a box closed after it may overflow; at a forced break and the paragraph end they do. The published piece contributes its border rectangle to overflow even when a negative margin shortens the line advance (CSS Text 3 §4.1.2 and CSS Overflow 3 §2.2). The trailing-inline-space controls compare both directions and the three collapsing modes with nested boxes.
- **Line-end alignment** includes the part of a preserved space that fits before a forced break or the paragraph end in `pre-wrap`. At a soft break the preserved end spaces hang, also when they carry a box's closing edge, which is placed after them; hanging white space takes no part in an inline piece's scrollable overflow. Hanging space is placed at the inline end, including to the left of the aligned text in right-to-left paragraphs. A line with no justification opportunity aligns to the paragraph start. Inline piece bounds follow the visual order of the remaining cells after collapsible spaces are removed (CSS Text 3 §4.1.2, §6.1, §6.4).
- **Inline pieces** use at most `C + 2A + 2P + 3` additional paint steps per candidate line, where `C` counts visual cells, `A` counts their visits to enclosing inline boxes, and `P` counts pieces. Count each candidate paint, including refits and replays after shaping replies. Publishing a settled piece consumes one block work unit and its receipt uses the ordinary fragment diff (§6).
- **Vertical alignment** measures the layout area of an inline box and its aligned descendants together. `text-top` and `text-bottom` use the parent font's ascent and descent. Top and bottom align an entire subtree to the nearest enclosing aligned subtree or the line, growing its height as required (CSS 2 §10.8.1, CSS Inline 3 §4). The line walk visits at most `C + 7P + 2` steps per candidate over its cells and inline pieces, with one font metrics read per box in preparation and one placement lookup per piece in painting. A percentage or `calc()` vertical alignment resolves against the box's own used line height.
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
- **Inline pieces.** A non-atomic inline publishes a fragment for each rectangle it generates, in order: line order, and left to right within a line, so a line can hold several. The indices start at zero and follow that order for the node. Its offsets are relative to the block containing the paragraph. A box that generates its own box (one with padding, border or margin on any side, a relatively positioned one, or one with an inline child that has an inline margin, another font or a shifted baseline) publishes a border rectangle for each visually contiguous part of a line (CSS Writing Modes 3 §2.4.5), its own font's content area extended by its own block-axis padding and border (it does not enclose a descendant's), with its inline-start and inline-end decorations on the first and last pieces respectively, following the box's direction (CSS 2 §8.6). Any other box is culled and publishes its contents' rectangles: each run of its own or one culled descendant's text, broken where the bidi level changes and before a space hanging at a soft wrap, in its font at its baseline; each tab; each descendant box that generates a rectangle (one with edges, or an empty one), as that box's border rectangles; and each atomic inline's border box. Inline margins advance the line outside the border rectangle. Relative positioning moves a box's pieces and the text inside it after the line is laid out. Inline pieces use the same receipt ops and acceptance point as other fragments.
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

The generated corpus, recorded geometry ledger and web-platform-tests ledger keep the identities of every match. The generated corpus names development documents in their result rows and held-out documents by seed alone after digest comparison. Recorded geometry names cases in their result rows and web-platform-tests names files beside the directory census. Replay refuses both missing and newly matching identities by name. Each measure's refresh command records new matches only after all previously matching identities still match.

The recorded adapter projects the containing blocks of its identity transforms and filters into relative positioning. Pixel translations on a static box also project the captured offset. These observations concern absolutely positioned descendants and the measured border boxes (CSS Transforms 1 §2, CSS Transforms 2 §5, Filter Effects 1 §5 and Filter Effects 2 §2.1). The positioning-effects controls compare the browser's effected boxes with that projection.

For the recorded control matrix, the adapter also compares the plain 400 px viewport wrapper at the fixture's origin. Its definite height is authored. An automatic-height wrapper has one in-flow, marginless control, so its height is the recorded bottom of that child. Those cases are `derived`, never `matched`: the browser recorded only the control, and the wrapper's frame is the adapter's. The pinned browser cannot recapture them through the corpus's writer, which has no element for a host-measured control.

The recorded adapter places a block-aligned fixture in its captured viewport direction. The 24 viewport-containing-direction controls matched before and after that rule; the recorded fixture whose x moves from 0 to 700 px is its witness. An embedded SVG's hidden overflow is a physical default, filled before the pair maps to logical axes.

- **The recorded Chrome corpus** (`kernel/ORACLES.md`): 4,223 comparator invocations, 113 column cases, 100 browser integration tests and the paint-order probes, through an adapter that lays the same trees out with the new engine, under the source comparison rules, including the fractional, grid and snapped-ratio cases. A case the copied kernel passes and the new engine fails blocks cut-over for that formatting context.
- **Where Chrome and a specification disagree,** Chrome is the oracle for authored layout (LLP 1172.004 E1): the case is recorded in the corpus's retained list with the specification's text, and a difference a platform user would notice is decided by LLP 1115's test.
- **`layout_equality`** with zero retained differences: incremental, fresh, cache-off and rehydrated layouts equal bit for bit in every fragment field, compared through a canonical serialization in which each id is replaced by what it names and shared subtrees stay shared; id identity serves only pruning within a session. In integer geometry this is attainable: both boundary modes already reduced the multi-column drifts to zero (LLP 1177.005 §3.2). The generator gains masked sibling edits, a second equal-height fragmentainer, a paragraph moved beside a float, cancellations at random checkpoints, and two sessions interleaved.
- **Differential against the copied kernel** over the 512-seed generators: each difference is captured in Chrome and decided by it, never by the copied kernel's answer.
- **The geometry ledger** in `layout/parity/ledger.tsv` records each case from the kernel's browser captures and generated equality worlds. A match requires all four frame edges for every laid-out node to agree, and for each scroll container its scrollport and both scroll extents; a scroll container that publishes no scroll geometry differs. A partial entry reports how many edges were compared and names each unrecorded node, edge, scrollport or extent. A difference reports the first recorded disagreement. An unsupported entry names the feature. Browser rows use their source comparison rule. Generated worlds compare exactly, as their source does: frame edges, padding-origin scroll sizes with the same padding-box floor as the reference browser check, and each scroll container's scrollport and overflow origin; they record a digest of the ordered turn outcomes. This projection covers horizontal left-to-right boxes without end borders. The viewport supplies the containing rectangle without restyling the root. The `layout-parity` hourly row runs `cargo test --release -p exact-layout-parity --test parity -- --skip recorded_geometry_full` to compare every twentieth entry and exercise the comparator's offset seeds. The `layout-parity-full` hourly row runs `cargo test --release -p exact-layout-parity --test parity recorded_geometry_full` to compare all 7,703 entries; the ledger's first line states the five totals. A `derived` entry agrees in every recorded field and in a field the adapter computes; it names the rule that derives the field and is never counted as matched. Each refresh reads the live ledger and replaces it under one lock on its directory.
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
