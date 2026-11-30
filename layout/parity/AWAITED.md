# Generated layout parity awaiting support

The full replay compares the case names in `ledger.tsv` with the case names
that match. New matches require a refresh. Run `EXACT_LAYOUT_PARITY_REFRESH=1
cargo test --release -p exact-layout-parity --test parity recorded_geometry_full
-- --exact` to update the ledger after an intended change. A lost match is
refused by name before the refresh writes the ledger.

## Flex and grid in the recorded corpus

The full replay assigns one context per document and prints counts by context. In `engine::context` the
first applicable class wins, in this order: paint, a control, a replaced
element, sticky, columns, absolute or fixed positioning, grid, flex, inline
text, block. Grid and flex test the display declarations anywhere in the
document. For a generated world the replay takes the context on the first
differing turn, then the first unsupported, partial or unit turn if there is
no difference, otherwise turn zero. A generator mode counts once. The
placing context in the first-discrepancy tables below answers a different
question about one node.

| Context | Source bar | Matched | Differs | Unsupported | Partial | Derived | Unit | Departs | Recording |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| Flex at census | 1,092 | 743 | 8 | 1 | 318 | 0 | 0 | 22 | 0 |
| Flex now | 1,092 | 744 | 8 | 0 | 318 | 0 | 0 | 22 | 0 |
| Grid at census | 390 | 172 | 2 | 0 | 216 | 0 | 0 | 0 | 0 |
| Grid now | 390 | 172 | 0 | 0 | 217 | 0 | 0 | 1 | 0 |

The copied kernel supplies the 30 generated flex reference answers by
construction. Its browser assertions cover the other 1,062 flex cases and
all 390 grid cases under the source comparison rules (LLP 1186 E11).
All 318 flex and 217 grid partials agree exactly on every recorded edge.
The source counts these observations even when an enclosing frame or a
scroll extent was never recorded. The by-name floor requires more evidence
to count a complete match.

Of the eight flex differences, six first dispute a fractional scroll
extent. Both candidates give the measured integer in four height cases
(`8f` geometry, both modes of `9a`, `116` geometry) and two width cases
(both modes of `152`). Both modes of `1e6` first dispute root content
width. The browser agrees with the solver there. The integer paragraph
limit on child 35 keeps one line where the browser lays out two, changing
its height, its centred position and root content height. In the 50 px
ratio-item row, the adapter parses the later `max-height:none` as an
unbounded maximum, clearing the earlier 60 px cap.
The pinned browser gives the item a width of 120 px for twelve 10 px
advances and a height of 80 px. Removing the reset gives 60 px in both
the browser and the solver.

The 22 flex departures agree with the browser throughout the comparable
fields of the disputed turn. Their first fields are five widths, five
vertical positions, four content widths, two content heights, two heights,
two scrollport heights and two horizontal overflow origins. Four of the
positions are percentage root margins (both modes of `c7` and `139`).
Both overflow origins belong to the reversed row in `1e2`. The individual
fields, rounding windows and text advance controls are in `attribution.tsv`.

The grid resize assertion compares one track with the binary32 value of
650/3, within 0.02 px. After a resize from 150 to 650 px the browser gives the three tracks
216.65625, 216.671875 and 216.671875 px. The solver agrees on all four
border rectangles, so the resize is a recording departure.

Reversing flex share order changes none of the 1,062 source fixtures.
It changes the turn digest of `random/0000008f/geometry` only among
the 30 generated flex worlds. Its first disputed scroll height stays
59.515625 px. The reversed rule fails 85 of 313 flex share controls.
Three equal items sharing 65 layout units measure 21, 22 and 22 in
source order, including in a right-to-left row. Three equal grid tracks
at that width measure 21, 22 and 21. The grid solver carries a binary32 residue. The carry can leave a unit unused.
At 650 px, assigning the grid carry in reverse breaks the first track of
the explicit comparison at `browser_cases.rs/921` and the browser rectangles
of the resize at `browser_cases.rs/998/650`. Carrying the binary32 grid
remainder also reconciles the held-out scroll seed 9529 and deep seed
13710 with their stored browser captures.

The 12 grid fixtures with explicit row or column placement all match. In
the two included-fraction fixtures, the style supplies a span from line 1
to line 3. The browser gives the column item a width of 50 px and the row
item a height of 50 px. Removing the respective declaration makes each
60 px, in the browser and in the replay. The other ten fixtures give the
same recorded edges with the declaration removed.

### Reduced flex documents

The reductions preserve the recording and solver values of the named
field on the same 320 × 480 offer. A slash separates parent and child.
Braces group siblings. Text has a 0.6em advance, 1.2em line height and
16 px font unless a size is given. The 22 departure readings come from
the stored full-page browser attribution.

| Cause | Cases and modes | Reduced document and disputed reading |
|---|---|---|
| Percentage margin | 4, `c7` and `139` both | One flex root with a 27% or 47% top margin. Its y is 86.390625 or 150.390625 px. |
| Percentage width | 2, `1dc` both | A 76 px flex row / 28% width with 10 px left padding. Width is 31.265625 px. |
| Text advances and line heights | 4, `65` geometry, `67` geometry, `1f3` both | A flex row capped at 169 px / {“delayed by 4 minutes”, 20 px “departs”} gives the first item three lines at 57.609375 px. A flex row / “northbound” with a medium left border measures 99.015625 px. A flex row / 12 px “train” measures 36.015625 px. |
| Lines sizing an automatic scrollport | 2, `16c` both | A 15%-wide vertical scroller / {12 px “delayed by 4 minutes”, empty flex box of height 44 px, top padding 7 px and top margin 35.5 px}. Port height is 129.71875 px. |
| Baseline alignment | 3, `65`, `67`, `8f` baseline | In a baseline row / {“northbound”, empty 22 px-high box with 8 px top padding and 69 px top margin}, the text starts at y = 85 px. The other two baseline rows move the scroll endpoint along with the text. |
| Anonymous flex text placement | 4, `161` and `177` both | A 31 px-wide centred flex row with 8 px left padding and 20 px “train” gives a positive reach of 53.5 px. An end-aligned 34 px-wide flex row with 1 px left padding and “northbound” reaches 35 px. The recording places the text as a leaf. |
| Anonymous flex text wrapping | 1, `116` baseline | A 15.5 px-wide flex box with 7 px top padding and 20 px “delayed by 4 minutes” is 79 px high. The recording gives four lines and 103 px. |
| Negative scroll origin | 2, `1e2` both | A 17.5 px-wide centred reverse flex row with hidden vertical overflow / “train” with 6 px left padding. The minimum scroll offset reads −18 px for the −18.25 px origin. |

The local 0.6em text control reproduces the listed first browser readings
except for the 12 px “train”. It measures 36 px there. The stored pinned-face
reading for both modes is 36.015625 px.

Six further cases have one whole-pixel reading for two candidate ends.
Moving every direct child of the disputed box together by one layout unit
at a time leaves line layout fixed. When the getter first increases at
step *k*, the original end in layout units is `64 × (getter + 0.5) − k`.
The positive extent must already exceed the port. The following reductions
preserve both candidate values. In the pinned browser the text controls
use a local monospace face adjusted to the source advance. The first two
reductions contain no text.

| Cases | Reduced document | Getter | First step | End (px) |
|---|---|---:|---:|---:|
| `8f` geometry | Flex row, maximum width 135 px, top padding 2 px / 31% top margin / 78% top margin, top padding 11 px and left padding 6 px | 60 | 63 | 59.515625 |
| `9a` both | Block of height 31.5 px / {24% height, 7 px top padding and 140 px top margin; empty flex box of height 16.5 px} | 171 | 29 | 171.046875 |
| `116` geometry | Block / flex row with top padding 6 px and left padding 4 px / 10 px “platform 2” with top padding 4 px and top margin 48% | 174 | 53 | 173.671875 |
| `152` both | Block capped at 34 px, left padding 4 px / relative flex box shifted left 4 px with left padding 5 px and “Caltrain” | 82 | 44 | 81.8125 |

The solver gives all four ends. The six complete turns retain their
integer-getter verdict. The existing fractional-offset browser check
also sweeps their original pages with the pinned face.

In both modes of `1e6`, a 14.5 px-wide column with left padding 2 px
contains “platform 2” with a 2 px left border and an unprefixed line
limit of one. The browser reads 81 px with and without the unprefixed
limit. A vertical legacy box with a one-line limit changes the child's
height from 38.40625 to 19.203125 px and keeps the 81 px width reading.
Removing the left border then gives 79 px. In the original centred column
the recording omits the translated border from its 78.799995 px endpoint
and applies the integer line limit. The width stays disputed after the
lines return, so it does not qualify for the recording-only class.

## Reference dispute

- Descendant border origin. Both modes of random seed `00000055`, turns 26 and 27, first differ at node 1's padding-origin right endpoint. Reduce to a 5.5 px wide absolute block at x = 0 with 4 px left padding, 5 px top padding and no border. Its absolute text child starts at x = 24, y = 25 relative to the padding origin, has width 68% of 9.5 px and a 3 px left border, and contains `10:42` on a 19.2 px line. Five 9.6 px advances reach 48 px from the child's padding origin. The kernel publishes 24 + 48 = 72 px. CSS Overflow 3 §2.2 includes the translated scrollable overflow of boxes for which the block is the containing block, so the endpoint is 24 + 3 + 48 = 75 px. The fragment reaches 75.015625 px after quantization. Chrome with 12 px Ahem and −2.4 px letter spacing measures 48.015625 px of text and reports a scroll width of 75 px. A reference that includes the child's 3 px border in translation closes the discrepancy.

## Recording units

A recorded value off the 1/64 px layout-unit grid cannot have come from the
pinned browser's layout; it is the recording engine's binary32 arithmetic.
The ledger compares each field by equality (in binary32, as the browser's
values are). A compared field whose recorded value is off the grid and whose
solver value is the grid value nearest it (within half a unit) is a unit
field; the farther grid neighbour, and two values both on the grid, differ,
even where the source assertion's tolerance accepts them (the difference
says so). A case whose compared fields are all equal or unit, with every
edge recorded, is `unit`, a class counted apart from `matched` with its own
floor: a unit case stays unit or becomes matched. A unit field beside an
unrecorded edge leaves the case `partial`. A generated world is judged over
all its turns (differs, then unsupported, then partial, then unit). For
example, `panes/00000584` turn 31 resolves a 66% child of a 4 px padding box
to 2.64 px; its right edge is 6.64 px in the reference and 6.625 px in the
solver, the farther grid neighbour of 6.64 (6.640625 is nearer), so the
field differs.

The parity adapter projects raw content dimensions for nodes 1 and 2 in
the two `browser_flex.rs/173` grid text overflow fixtures. The case options
select the grid and its scrolling parent. Each has one marginless placed
child, including the anonymous grid item. Its offset plus its overflow end
gives the raw endpoint. The pinned browser reads 200 px of scroll width in
the 200 px port and 100 px when the port narrows to 80 px. The grid child
stays 100 px wide and reaches 200 px vertically in both captures. Each
fixture compares all four raw dimensions. The port, scroll sizes, border
rectangles and anonymous item rectangle remain unrecorded.

## Attribution by the pinned browser

A departure requires agreement with the solver on every comparable field and a distinguishable difference from the recording at the disputed field. A solver row agrees with the recording throughout and disagrees with the solver. In a neither row each side has a measured disagreement. An unattributable first field can still accompany a measurable disagreement elsewhere on the page.

| First differing turn | Rows |
|---|---:|
| `departs` | 1834 |
| `neither` | 432 |
| `unattributable` | 500 |

Of 2766 generated rows, 2739 contain a measured disagreement with the recording.

| Why the first field is unattributable | Rows |
|---|---:|
| a box with no client rectangle, whose position the page does not read | 7 |
| both values of the differing scroll size fall in the browser's whole-pixel window | 493 |

Each world contributes one row per generator mode that departs. The 938 departing worlds include 322 with a first difference of at least 1 px.

The first difference is at most 1/64 px in 1133 departure rows, over 1/64 and under 1 px in 98, 1 to under 4 px in 146, 4 to under 16 px in 118, and at least 16 px in 325. In 14 departure rows the first difference is a rectangle count. In 458 rows every measured disagreement is at most 1/64 px. In 393 a first difference that small accompanies another measured disagreement of at least 16 px. In 186 unattributable rows the solver agrees throughout and another measured field differs from the recording by at least 16 px.

Of the departure rows, 1591 use modelled advances for visible text and 1510 change class when the advance changes from 0.6em to 1em. The recording engine makes columns only for views and text and lays out text as a leaf regardless of its flex properties. The first differing node is text in 303 departure rows (273 with flex properties, including 189 with `display:flex`), a block scroll view declaring columns in 30, and another block excluded from columns in 0.

The pinned browser’s element scroll getters round the extent itself to a whole pixel. A difference in the rounded extents distinguishes the candidates at any box offset.

In `random/00000118/geometry`, turn 0, the root is at y = 34.5 px. The getter reports 571 px. At that offset the control returns 572 for 571.5 px and 571 for 571.484375 px. The getter distinguishes the recording from the solver.

`attribution.tsv` gives the disputed reading and the fractional padding-box offset used for each located scroll field. The text control names every visible node measured at the modelled 0.6em advance. It gives the class and whether the disputed reading changes when those nodes use the pinned font’s full 1em advance. Both observations use the same 1.2em line height. A dash means the page has no visible text using the model.

Each generated in-flow root is the root of a 320 × 480 offer. Its own
margins place it, its insets do not move it, and its position contains
absolute descendants without a nearer positioned ancestor. The browser
viewport supplies the offer. The generated root is the sole child of the
page body and its own scroll dimensions are read directly. Replay uses a
containing rectangle for an absolutely positioned root. Browser fixtures
that authored a flex child of a page body keep that body in replay.

Generated pages use the 320 × 480 viewport. Recorded host fixtures with an 800 × 600 offer use that viewport. A request with a mismatched offer returns the measuring error to the caller, and the next fixture can use the same browser session.

The hourly check compares the document's root sizes and placement and
definite absolute insets against a reconstruction from the generated input.
It checks every differing and departing turn, and 300 matched turns across
the generated formatting contexts. It also compares the generated input
nodes with the snapshots in `attribution-inputs.tsv`. The hourly check redraws every stored page. The blocking check redraws every 97th page, checks both captures' measuring-script digests, refuses
duplicate case identifiers and checks departure membership in both directions.

The five disputed fixtures have their first field in `fixture-attribution.tsv`. Four have a measured fragment or line discrepancy and one has a confirmed resize departure. In the auto-height percentage fixture the getter agrees at 59 px and the solver places the line at 0 px where the browser places it at −1 px.

### First measured solver difference

The starting 823 cases comprised 817 neither rows and six solver rows. Each row groups the first browser–solver disagreement by the context that places the box and the field it affects. The three size columns count absolute differences in CSS pixels. One generated turn can expose several independent errors. A group identifies where to reduce a control.

| Formatting context | Field | Rows | <1 px | 1–<10 px | ≥10 px | Representative (turn) |
|---|---|---:|---:|---:|---:|---|
| flex child | y | 181 | 80 | 71 | 30 | `multicol/0000002b/baseline` (26) |
| flex child | content-height | 130 | 18 | 39 | 73 | `multicol/000000fe/geometry` (28) |
| flex child | content-width | 84 | 0 | 27 | 57 | `multicol/00000067/baseline` (0) |
| positioned | height | 56 | 3 | 9 | 44 | `multicol/00000004/baseline` (0) |
| positioned | content-height | 48 | 3 | 20 | 25 | `multicol/0000003a/baseline` (0) |
| flex child | height | 37 | 13 | 12 | 12 | `multicol/00000048/baseline` (23) |
| root | height | 37 | 1 | 9 | 27 | `multicol/0000002f/baseline` (12) |
| positioned | content-width | 34 | 0 | 8 | 26 | `multicol/00000050/baseline` (7) |
| column flow | content-height | 26 | 1 | 1 | 24 | `multicol/00000089/baseline` (25) |
| column flow | height | 26 | 3 | 7 | 16 | `multicol/00000006/baseline` (1) |
| root | content-width | 25 | 0 | 5 | 20 | `multicol/0000005c/baseline` (21) |
| flex child | width | 20 | 20 | 0 | 0 | `multicol/000000aa/baseline` (13) |
| column flow | x | 19 | 0 | 0 | 19 | `multicol/0000004f/baseline` (1) |
| root | content-height | 18 | 4 | 7 | 7 | `multicol/00000013/baseline` (9) |
| block child | content-height | 14 | 1 | 3 | 10 | `multicol/0000013a/baseline` (0) |
| column flow | content-width | 14 | 0 | 4 | 10 | `multicol/00000008/baseline` (20) |
| positioned | y | 14 | 1 | 2 | 11 | `multicol/000000ad/baseline` (30) |
| block child | content-width | 12 | 0 | 4 | 8 | `multicol/00000027/baseline` (7) |
| block child | height | 11 | 5 | 0 | 6 | `multicol/00000030/baseline` (8) |
| column flow | y | 6 | 0 | 0 | 6 | `multicol/00000057/baseline` (12) |
| block child | x | 4 | 0 | 0 | 4 | `multicol/00000118/baseline` (12) |
| positioned | width | 4 | 4 | 0 | 0 | `multicol/00000026/baseline` (9) |
| positioned | x | 2 | 2 | 0 | 0 | `multicol/0000015f/baseline` (5) |
| flex child | x | 1 | 1 | 0 | 0 | `panes/000001ca/geometry` (0) |

### Remaining first differences

Of the 523 cases previously measured as neither, the readings by name are 376 neither, 128 departs, 17 unattributable, 2 recording. Of the 543 formerly unattributable cases, the readings are 454 unattributable, 72 departs, 17 neither. The final column groups every current first discrepancy.

| Formatting context | Field | Starting neither | Still neither by name | Current first discrepancy |
|---|---|---:|---:|---:|
| flex child | content-height | 95 | 83 | 97 |
| positioned | height | 52 | 41 | 50 |
| flex child | y | 50 | 25 | 27 |
| flex child | content-width | 44 | 34 | 50 |
| flex child | height | 27 | 26 | 44 |
| column flow | content-height | 26 | 23 | 22 |
| positioned | content-height | 26 | 21 | 27 |
| root | height | 25 | 8 | 19 |
| flex child | width | 23 | 3 | 4 |
| column flow | height | 21 | 17 | 19 |
| positioned | content-width | 19 | 15 | 13 |
| block child | content-height | 18 | 16 | 18 |
| column flow | x | 17 | 9 | 9 |
| root | content-width | 15 | 11 | 13 |
| positioned | y | 11 | 11 | 17 |
| root | content-height | 10 | 5 | 10 |
| block child | content-width | 8 | 8 | 10 |
| column flow | content-width | 8 | 6 | 14 |
| block child | height | 6 | 6 | 13 |
| positioned | width | 6 | 0 | 0 |
| positioned | x | 6 | 4 | 4 |
| block child | x | 4 | 2 | 0 |
| flex child | x | 4 | 0 | 0 |
| column flow | y | 2 | 2 | 0 |
| column flow | fragment 0 height | 0 | 0 | 18 |
| column flow | fragment 0 x | 0 | 0 | 2 |
| column flow | fragment 1 height | 0 | 0 | 2 |
| column flow | fragment 3 height | 0 | 0 | 2 |
| column flow | fragments | 0 | 0 | 38 |
| positioned | overflow x | 0 | 0 | 2 |

The original node and field were remeasured on all 523 original turns. Removing a single effective unprefixed limit tests whether the missing lines explain that field.

| Placing context | Field | Original | All observed fields agree | Other field differs | Refused | Restoring a line reconciles this field | Still differs after each single-limit control |
|---|---|---:|---:|---:|---:|---:|---:|
| flex child | content-height | 95 | 11 | 3 | 0 | 67 | 14 |
| positioned | height | 52 | 4 | 6 | 4 | 30 | 8 |
| flex child | y | 50 | 21 | 4 | 2 | 18 | 5 |
| flex child | content-width | 44 | 8 | 0 | 2 | 16 | 18 |
| flex child | height | 27 | 1 | 3 | 0 | 21 | 2 |
| column flow | content-height | 26 | 2 | 0 | 0 | 6 | 18 |
| positioned | content-height | 26 | 6 | 0 | 0 | 16 | 4 |
| root | height | 25 | 11 | 0 | 0 | 4 | 10 |
| flex child | width | 23 | 20 | 3 | 0 | 0 | 0 |
| column flow | height | 21 | 2 | 0 | 1 | 12 | 6 |
| positioned | content-width | 19 | 2 | 5 | 0 | 2 | 10 |
| block child | content-height | 18 | 0 | 0 | 0 | 17 | 1 |
| column flow | x | 17 | 4 | 4 | 3 | 0 | 6 |
| root | content-width | 15 | 0 | 0 | 2 | 0 | 13 |
| positioned | y | 11 | 0 | 0 | 0 | 8 | 3 |
| root | content-height | 10 | 5 | 3 | 2 | 0 | 0 |
| block child | content-width | 8 | 2 | 0 | 0 | 4 | 2 |
| column flow | content-width | 8 | 2 | 0 | 2 | 0 | 4 |
| block child | height | 6 | 0 | 0 | 0 | 6 | 0 |
| positioned | width | 6 | 6 | 0 | 0 | 0 | 0 |
| positioned | x | 6 | 2 | 0 | 0 | 0 | 4 |
| block child | x | 4 | 0 | 0 | 0 | 0 | 4 |
| flex child | x | 4 | 4 | 0 | 0 | 0 | 0 |
| column flow | y | 2 | 0 | 0 | 2 | 0 | 0 |
| **Total** | | **523** | **113** | **31** | **20** | **227** | **132** |

Of the 490 original whole-pixel window readings, the classifications are 447 unattributable, 30 departs, 13 neither. Of the 9 original missing position readings, the classifications are 7 unattributable, 2 departs. Of the 42 original overflow origin readings, the classifications are 38 departs, 4 neither. The getter separates both original offset ties.

The attribution contains no case where the browser agrees with every recording field and disagrees with the solver.

### Remaining disagreements in flex item contexts

The recorded first difference on a flex child can come from paragraph truncation, column layout or a positioned descendant’s scroll area. The by-name attribution records the node, field and values on the disputed turn. Removing the paragraph limit or column declaration from the complete document distinguishes those effects from flex placement.

The flex control families replay content-sized percentage margins, widths and bases, independent inline overflow and alignments, text baselines under reversed wrapping, nested column bases and bounded ratio transfer. The padded static-position controls also measure the containing block’s influence on the last layout unit of a centred absolute box, where the flex container holds it and where a block, a multi-column container or a grid receives it. The flex rule-removal tables name each previously matching control that changes and its first changed edge.

### Solver rows

Coordinates and extents are in CSS pixels. The turn identifies the measured field. The pinned browser and solver both give the root of multicol/000000ae a 163.5 px scrollport on turn 14.

| Baseline row and turn | Geometry row and turn | Browser observation and solver result |
|---|---|---|
| `multicol/00000122/baseline` (1) | `multicol/00000122/geometry` (1) | The forced break keeps the adjoining start margin. Nodes 15 and 19 start at y = 27.5 in both. Both give the root a scroll width of 484. |
| `multicol/00000174/baseline` (1) | `multicol/00000174/geometry` (1) | A resumed empty box occupies the intervening column. Nodes 10 and 13 start at x = 221.671875 in the third column in both. |
| `multicol/000001e6/baseline` (8) | `multicol/000001e6/geometry` (8) | The empty row contributes zero to the root’s height above its padding. |

A definite-height overflow column contributes its full anonymous track to scrollable overflow. The browser and solver give the root scroll widths of 484 px on multicol/00000122 turn 1 and 644 px on random/0000002d turn 15. On random/00000040 turn 10 the growable flex item contributes its preferred width of 7.5 px within its 43 px maximum. Both give the root a scroll width of 364 px.

The 18 scale-one flex baseline controls span 10 to 20 px, with normal or negative leading. Restoring fractional ascent and descent changes 14. Font sizes below 3.75 px and additional device scales await a separate browser measurement. Controls for an anonymous flex paragraph keep its owner’s alignment with an unbound line limit. Column controls isolate empty boxes’ overflow, forced margins, continued empty boxes and a positioned descendant’s contribution to the row height. Each control compares the same browser field as the reduced case.

### Block flow's part

Of the attributed rows whose first measured browser–solver disagreement is a root, a block child or a positioned box outside every multi-column container, none is decided by block flow alone. Each holds, inside the disputed box, a feature another record already awaits, or sits under a flex container.

| Cause inside the disputed box | Rows | Representative (turn) |
|---|---:|---|
| a paragraph limit the recording contract keeps (`line-clamp`) | 47 | `random/000000a1/baseline` (0) |
| a multi-column box | 23 | `random/00000046/baseline` (0) |
| block flow under a flex container; the positioned box's y differs by 1/64 px | 2 | `panes/000001a7/baseline` (0) |

## Fragmentation and host observations

- An automatic static position in sequential columns follows its hypothetical in-flow track. A zero-height parent supplies its actual placed origin even after a collapsed margin. A fixed-size absolute block can carry an aligned child through the same cut. Nested positioned flows that require their own containing fragment or independent breaks retain their refusal.
- An empty inner column container resolves its inline size and margins against the enclosing track. Its sequential inner track can fill the remaining block space while its border box keeps its natural height. An endpoint inside its block-end border requires separate scroll geometry. A populated inner container that redistributes lines at the outer boundary requires a new inner layout.
- Fixed parallel rows can place a direct absolute child with a percentage block size against its unbroken containing block. Parallel items can propagate a forced break from a common row edge. Independent continuations, crossing text and an unresolved percentage basis retain their refusals.
- An automatically sized sequential scroll container measures the used row after a forced break. Its unbroken end can be taller than every resulting column. The eight scroll controls vary the track count, preceding height and kept margin.
- A first positive margin can occupy a whole track. The next track can hold a zero-height first piece. An indivisible first leaf or a zero-height monolithic first box with descendants keeps its margin in the balancing floor. The remaining block space after the last line can divide. The paragraph in multicol/00000116 turn 27 has three client rectangles, 25.34375, 25.34375 and 25.3125 px tall. The hourly capture compares every rectangle on that page and refuses a missing piece. The recording can store one frame per node.
- In an empty block with zero content height the two block edges stay together when the row balances. Across two, three and four columns the row holds the full border and padding. The 24 controls distinguish this from an equally tall block with breakable content.
- A button keeps its descendants together at an enclosing column break. Its own break applies while an internal forced break stays inside. The block, flex and grid controls put short and over-tall children between siblings.
- Host offers use a measured leaf. Rectangular clips, in-flow groups, positioned stacking levels and activated top-layer boxes have browser hit stacks. The 23 recorded paint cases agree on hit order and contribute zero frame edges. The 44 generated trees contribute 3,520 complete hit stacks over a regular grid. Nineteen of 38 host-block records match and the other 19 lack edges or scroll extents. All four top-layer records have partial geometry.

### First refusal by case

| Refusal | Cases |
|---|---:|
| button label in a nested formatting context | 166 |
| column button in a flex, grid or fragmented flow | 50 |
| static position of a nested box or subtree past the first column | 18 |
| a nested multi-column container in a balanced row | 12 |
| anonymous flex paragraph across a column break | 11 |
| side-by-side flex or grid items across a column boundary | 6 |
| column break before the first paragraph line | 4 |
| flex or grid box after a discarded column margin | 4 |
| positioned contents of parallel column flows | 4 |
| positioned subtree in fragmented flow | 4 |
| zoom | 4 |
| the multi-column container's own text | 3 |
| aligned columns with percentage block sizes | 2 |
| leading margin beyond an unbroken column | 2 |
| percentage-sized nested button in fragmented flow | 2 |
| unfilled sequential track inside a populated column | 2 |
| a nested multi-column container across a column boundary | 1 |
| **Total** | **295** |

## Balanced lines with equal squared slack

The `fit-predicate-modes` controls (`layout/corpus/src/controls/every_solver.rs`) balance five 20 px words at 10 px Ahem into three lines in a 50 px offer, at two units over, at and one unit under. Three balances have equal squared slack. The pinned browser lays out `XX XX / XX / XX XX`, with the short line in the middle; the engine's balancer keeps the first optimum it reaches, `XX / XX XX / XX XX`. Both modes agree on fit at every offer of the family (a line one unit over its offer fits, two units over does not). The three controls are named in the test and await a tie rule taken from the browser's balancer.

## A cleared box's adjoining child

The `cleared-nested-negative-descendant` controls (`layout/corpus/src/controls/clearance_nested.rs`) put a block with `clear` below a 143 px float, a child with no padding or border inside it, and a grandchild with a negative top margin. With 7 px padding on the cleared box and a margin of −97 or −179 px, the pinned browser places the grandchild at the float's edge (143 px) and leaves the child at the cleared box's content edge (150 px), 12 px tall; the engine places both at 143 px. The eight controls (two directions, two prior heights, two margins) are named in the test. Every grandchild that stays below the floor keeps its margin in both.

## A flex item's bars after an outer scroller gains one

The `scrollbar-offer-change` controls put an `overflow: auto` item, 50 px tall with 80 px of content, in a grid or flex container inside a 100 px `overflow: auto` scroller that overflows. Both scrollers gain a vertical bar in the first round; the outer gutter then narrows the item. The pinned browser keeps the item's bars as its first layout chose them: no horizontal bar, even where its content now overflows its narrower scrollport. The ten grid controls match through the host's measured-item rule. In the five flex controls whose content overflows after narrowing, the host adds a horizontal bar, because a flex item is laid out rather than measured and the host has no measurement to keep. They are named in the test.

## Writing modes, grid constraints and sticky geometry

The product schema has no vertical writing mode. Vertical layout is a withdrawn capability. A participating vertical box or a vertical offer refuses at job dispatch as `UnsupportedWritingMode`. The block-axis min-content offer survives cache normalization. Two equally flexible rows with unequal bases keep their bases under this offer. The generated horizontal parent controls agree with the browser under both track keywords.

A sticky box publishes its in-flow fragment. Its host can request the accepted layout's physical sticky constraints and resolve offsets against the owning scroller without another layout. Tables, fragmented column contexts and nested sticky boxes within one scrollport are outside that projection. The 11 recorded sticky fixtures compare rectangles at their individual scroll positions. Seven source relations have no captured rectangle and retain their named refusal.

## Clamping, button contents, grid names and length math

- The pinned browser lays out the legacy clamp spelling and ignores the
  standard property. The generated family's legacy documents (437 of 500 in
  each half) match; its standard-spelling documents refuse by `line-clamp`.
  The integer product property is compared against the recording's paragraph
  measurements. A measured browser departure keeps its verdict. To judge a
  difference by the recording alone, removing one limit must restore a line
  on that turn. The disputed field on the named node must change when those lines return. All 27 recording-only cases differ on that field. Intrinsic width uses the kept lines in shrink-to-fit,
  floating, positioned and flex-row controls. The browser fairness sample
  excludes turns on which the paragraph actually loses a line.
- The browser admission check covers 40,518 formerly refused turns across 2,344 stored cases and checks an additional observation for selected worlds. The solvers publish 2,071 turns. Of these, 476 agree on all fields, 1,237 have an unmeasured field, 146 publish known geometry defects and 212 provide partial paragraph evidence. The other 38,447 refuse before publication. The 314 whole-world cases bring the complete agreement count to 480. Of 1,036 observations with divided boxes, 210 disagree on a rectangle count or coordinate.
- A supplied-font button lays out nested block, flex and grid labels at automatic and definite sizes. The 360 controls include inline-block and shrink-to-fit outer boxes. The solver refuses compound labels whose percentage or scrolling context needs an independent offer.
- Supplied-font reset buttons lay out auto-sized compound labels in block, flex and grid contexts. A definite in-flow, non-scrolling button in block flow can also lay out a label with definite dimensions. Percentage-height nested buttons inside a flex or grid button in fragmented flow, and column buttons in fragmented or item contexts retain named refusals. Hidden controls contribute no client rectangles. The replay compares the visible boxes in those documents. A reset button takes its content font from the host. Generated documents supply the inherited 0.6em advance and a 1.2em line height. Two recorded text controls supply their own measurer’s advance. Their observed edges agree and other edges remain unrecorded. Block buttons centre content that fits, flex and grid buttons keep their formatting contexts, and a column button fits its outer track widths. A native button with an unknown control font still refuses text and inline struts by `button-text-font`.
- Clearing the limit in the recording engine and in the solver changes the originally disputed width in four of the 44 width cases. Both changes differ by at most one layout unit. In the other 40 neither width changes. Of five own-height cases two have zero change and three have unequal changes. Of 39 other-geometry cases 20 have zero change in both, seven equal nonzero changes, ten unequal changes and two a solver-only change. Of the 27 recording-only cases, six have unequal width changes. The other 21 concern changes to other geometry. Seven changes agree and 14 differ.
- **Departures** are written by the browser's attribution (below).
- Grid line names, area names and their implicit lines lower to numeric
  placement. The 195 recorded `justify-items-from-style` cases are laid out
  with block and positioned inline alignment: 146 match and 49 are partial
  (unrecorded edges). A positioned box holds at the start on overflow only
  for a `safe` in its own `justify-self`, which reconciles the two capture
  sets.
- The adapter reads bounded linear or comparison lengths. Two recorded
  cases that formerly reached `calc` are recorded under `multicol`, the
  next refusal they reach. A comparison's terms are evaluated in single
  precision, as the pinned browser does (`max(2px, 53% + 5px)` at 800 px is
  429 px minus one unit); both halves of the generated family match.

LLP 1177.010 W2 suspends the source ceiling verdict until M2. The piece check prints the current counts when run with its ignored ceiling test.

## Browser admission by solver refusal

Each turn is counted at its first newly selected product refusal. The two counts refer to formerly published turns compared with the pinned browser. The witness is the smallest observed or reduced document that still has a visible disagreement without the refusal and reaches that refusal with it. Each reduced node gives its ID, parent after `<`, kind, declarations and text in source order. It uses the generated document’s usual 320 × 480 viewport and font. The last row is decided by the block solver. All other rows are decided by the columns solver.

| Product refusal | Disagreements refused | Agreements refused | Witness (mode, turn, boxes) | Why the cut or offer matters | Smallest document |
|---|---:|---:|---|---|---|
| anonymous flex paragraph across a column break | 1095 | 319 | `multicol/000000b1/baseline`, 22, 2 reduced | At the selected cut the anonymous flex item needs its own line offer. A sole collinear paragraph at a legal track-edge line break and a definite sequential empty tail have independent controls. | `1 View column-count:2`<br>`32<1 Text padding-top:5px;display:flex "San Jose"` |
| column break before the first paragraph line | 447 | 19 | `multicol/0000009a/baseline`, 28, 2 reduced | The actual cut precedes the first line. A coordinate at that line cannot decide which track owns the paragraph start. | `1 View column-count:3`<br>`34<1 Text margin-top:140px "train"` |
| leading margin beyond an unbroken column | 126 | 2 | `multicol/00000008/baseline`, 16, 2 reduced | The first nonempty direct box starts beyond the band after its margin. Empty boxes and starts within the band keep their ordinary offer. | `1 View column-count:3`<br>`9<1 View height:8.5px;margin-top:13.5px;display:flex` |
| percentage block size across a column break | 126 | 29 | `panes/000001e7/baseline`, 0, 4 reduced | The resumed percentage needs its containing block’s height. A direct percentage below a pixel-sized column keeps its known basis. | `1 View height:480px;flex-direction:column;display:flex`<br>`3<1 ScrollView column-width:104px`<br>`13<3 Text height:82% "northbound"`<br>`10<3 View height:51%` |
| flex or grid box after a discarded column margin | 52 | 28 | `panes/0000010b/geometry`, 39, 8 captured | The next flex or grid sibling starts at the selected cut past the band. Its discarded margin does not determine the track of its indivisible contents. | Full generated document at the named turn. |
| line break within a paragraph of independent block size | 46 | 0 | `multicol/00000054/baseline`, 7, 2 reduced | Soft wrapping supplied the internal line cut but a separate block size fixes the border end. Explicit line breaks retain their existing continuation. | `1 View column-count:2`<br>`6<1 Text width:3.5px;height:32.5px;font-size:12 "San Jose"` |
| forced break inside a fragmented flex item container | 40 | 0 | `multicol/000001b6/baseline`, 6, 5 reduced | The forced edge lies inside the flex item container. Moving its unbroken fragment misses that edge. | `1 View column-count:2`<br>`2<1 View display:flex`<br>`3<2 View`<br>`5<3 Image height:118px`<br>`25<3 Text break-before:column "delayed by 4 minutes"` |
| leading margin and populated monolithic box across a column end | 34 | 0 | `panes/00000032/baseline`, 4, 6 reduced | The leading margin fits separately from a populated indivisible box that crosses the band. An empty item has no inner offer to preserve. | `1 View`<br>`3<1 ScrollView display:flex`<br>`20<3 Text margin-top:121px "train"`<br>`8<3 View margin-top:auto;column-count:3`<br>`29<8 View margin-top:11%;overflow-y:hidden`<br>`31<29 Text "10:42"` |
| unfilled sequential track inside a populated column | 22 | 0 | `multicol/000000fd/baseline`, 1, 3 reduced | The nested sequential column’s measured overflow ends short of the enclosing track. A natural border size alone cannot supply its inner extent. | `1 View column-width:111px`<br>`11<1 View column-width:48px;column-fill:auto`<br>`18<11 Pressable` |
| zero-height inline overflow in a divided block | 18 | 0 | `multicol/0000000e/baseline`, 24, 3 reduced | The zero-height child reaches beyond the unbroken inline extent inside this band. A sliced border cannot supply its scroll endpoint. | `1 View height:480px;max-width:81px;column-count:2`<br>`2<1 View height:62%`<br>`3<2 ScrollView width:119px` |
| forced break between overlapping column flex items | 16 | 0 | `multicol/0000014e/baseline`, 13, 4 reduced | A forced edge separates overlapping column-axis flex items. Their visual positions cannot identify the next item in flow order. | `1 View column-count:3`<br>`3<1 View flex-direction:column;display:flex`<br>`4<3 Image`<br>`24<3 Text break-before:column "departs"` |
| forced break within an intrinsically sized sequential column item | 12 | 0 | `random/0000018d/baseline`, 6, 6 reduced | An internal forced edge changes the natural height offered to a sequential column item. A definite offer does not have this dependency. | `1 View`<br>`6<1 View align-items:center;display:flex`<br>`10<6 View position:absolute;column-width:66px;column-fill:auto`<br>`17<10 View`<br>`25<17 Text "10:42"`<br>`27<17 Text break-before:column "departs"` |
| interior line break in a paragraph that fits the column | 6 | 0 | `panes/000001de/baseline`, 23, 5 reduced | The soft line cut is internal even though the paragraph fits before the band end. The later break competes with the following margin. | `1 View`<br>`3<1 ScrollView height:158px;column-width:55px;column-fill:auto`<br>`7<3 View height:37px`<br>`32<3 Text margin-top:36.5px;orphans:1 "platform 2"`<br>`17<3 View margin-top:80%;break-before:avoid` |
| percentage-height control sizing its own column flex item | 6 | 8 | `random/000000fd/baseline`, 4, 8 reduced | A visible percentage-height compound control depends on the same automatic item whose height it helps set. | `1 View`<br>`2<1 ScrollView`<br>`3<2 ScrollView`<br>`4<3 Pressable display:flex`<br>`11<4 View column-width:48px`<br>`18<11 Pressable height:85%`<br>`21<18 View`<br>`26<21 View height:26.5px` |
| uncut block containing an indivisible box across the column end | 4 | 4 | `panes/00000056/baseline`, 1, 5 reduced | The parent offered no internal break but its indivisible child straddles the actual band. A whole-parent placement cannot place the child independently. | `1 View height:480px`<br>`3<1 ScrollView height:57%`<br>`14<3 View height:48%;column-width:42px`<br>`20<14 View margin-top:15.5px`<br>`23<20 View height:131px;overflow-y:hidden` |
| automatic cut through overlapping column flex items | 2 | 2 | `panes/00000120/geometry`, 14, 22 captured | The automatic cut enters nonstacked items in a column-axis flex container. Their progress cannot be expressed by one flow position. | Full generated document at the named turn. |
| forced scrolling flex or grid item across a column boundary | 2 | 0 | `random/0000002d/geometry`, 0, 25 captured | The forced edge crosses the block end of a scrolling flex or grid item. Its child’s overflow goes beyond the track. | Full generated document at the named turn. |
| relative compound control supplying a flex item baseline | 2 | 0 | `random/00000170/baseline`, 8, 21 captured | A shifted compound control supplies the baseline of a row flex item. Its shifted position cannot supply the normal-flow baseline. | Full generated document at the named turn. |

Of the original 2,447 disagreements, 2,197 were in the divided-box cohort (1,582 with a divided browser box and 615 divided only by the solver), 248 were in the hidden-control cohort and two involved parallel flows. Every hidden-control disagreement includes a measurable difference on a visible box. Missing coordinates on a hidden control do not explain them.

Two column offers also refuse at the product boundary in both generator modes. Positioned inline overflow in a later scrolling column refuses `multicol/00000108`, turns 4 and 5. A forced percentage paragraph in an automatic column flex item refuses `multicol/000001b5`, turn 11. In both modes of `multicol/0000015b`, turns 0 through 3 publish the browser’s 98.1875 px root height with the scroller at y = 98.1875.

## Published disagreements and partial evidence

The integer paragraph limit in the recording contract keeps one 19.203125 px line in the two-node “San Jose” witness at 30.5 px width (`multicol/00000033/baseline`, turn 7). The pinned browser ignores the unprefixed declaration and measures two lines at 38.40625 px. Removing only the solver’s integer limit reconciles all measured fields on 212 turns, so the contract supplies partial evidence about browser layout on those turns.

The columns and paragraph paths publish 146 known geometry defects. The class names describe which control reconciles the complete page. A combined control removes the named declaration on its recorded node and the limit on its recorded paragraph. Ten turns lack a control that reconciles the page by changing the disputed property on one node.

| Control | Turns | Smallest captured witness | Turn | Boxes |
|---|---:|---|---:|---:|
| Integer paragraph limit (partial) | 212 | `multicol/00000148/baseline` | 8 | 6 |
| Height | 47 | `multicol/00000145/baseline` | 27 | 4 |
| Top margin | 29 | `random/00000092/geometry` | 40 | 8 |
| Column count or width | 31 | `random/000001cd/baseline` | 3 | 14 |
| Line limit and height | 10 | `multicol/00000101/baseline` | 13 | 20 |
| Line limit and block inset | 8 | `random/00000027/baseline` | 28 | 37 |
| Break avoidance | 3 | `panes/00000178/geometry` | 15 | 19 |
| Block padding | 3 | `panes/0000009e/baseline` | 18 | 19 |
| Inline size | 4 | `multicol/00000057/baseline` | 9 | 9 |
| Unreconciled fragment counts and geometry | 10 | `panes/0000009e/geometry` | 18 | 19 |
| Line limit and block padding | 1 | `panes/0000017b/geometry` | 21 | 20 |

`admission-disputes.tsv` binds each class to its turn identities, disputed browser and solver values, control nodes, count and smallest witness. The hourly check remeasures each disputed turn and its control, checks both complete and unmeasured counts, and caps refusals by diagnostic. A refresh records improved coverage and preserves the complete-agreement floors. An unlisted turn or field, a changed disagreement or a failed control fails the check. A repaired field must agree with its recorded browser reading. The record must drop repaired fields and resolved turns on the same change. After an improvement, run `EXACT_ADMISSION_REFRESH=1 cargo test --release -p exact-layout-parity --test parity -- --ignored --exact admission::browser_admission` to remove reconciled turns and lower the counts. Copy the resulting class counts and smallest witnesses into this table.

A direct percentage-height block with an automatic basis and fixed-height block children keeps its automatic geometry. Extending this to every direct child of an automatic column admits 27 disagreements, including `panes/0000009e/baseline` turn 1. Requiring a divided box for the percentage-height control refusal admits eight agreements and six disagreements. In `random/000000fd/baseline` turn 4 the control measures 26.5 px and the solver gives 22.515625 px.

The forced edges in parallel items and in nested sequential tracks account for two refusals each. A baseline from a padded paragraph in a later scrolling column accounts for two block-padding turns and three break-avoidance turns. A positive margin preceding a divided parallel row in balanced tracks accounts for ten height turns. Each of these nineteen refusals replaces a measured disagreement. Four top-margin turns have their recorded height after balancing.

Broader refusals would take away complete browser agreements. Among the measured admissions, 100 complete agreements have divided text of definite height, eight have divided text with break avoidance and 36 have a definite-width flex paragraph. With a visible limited paragraph, 88 complete agreements have a definite-height flex box, 91 have a positioned box with a definite block inset and 40 have a divided flex box with top padding. A sequential column beside or inside another column with divided content occurs in 49 complete agreements. The admission check remeasures a supported example of each condition.
