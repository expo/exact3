# Generated layout corpus

LLP 1172.004 E1 and LLP 1186 E11 govern this oracle. A typed tree supplies
inline CSS and the engine's computed styles. The CSS and engine writers
share the declaration table in `src/property.rs`, whose value types admit
only declarations CSS accepts. The engine writer applies inherited text
properties and direction during tree construction, and sets the values the
browser computes for an unstyled `div` that the engine's defaults leave
otherwise (`unicode-bidi: isolate`, and `normal` for the grid container's
`align-items` and `justify-items`). A percentage reaches the engine as the
authored decimal (`29%` as twenty-nine hundredths), not as a binary
fraction; a row control compares `1%` and `29%` exactly with the browser's
computed value and the engine's field.

The paragraph draw uses 8,192 distinct inputs per seed. The development and confirmation seeds are 1186 and 1187. Its grammar joins
letters, whitespace, discretionary hyphens, hard breaks, inline boxes with
zero to three nested edges, positioned boxes and floats. Brackets delimit a
plain inline, braces a bordered inline and parentheses a padded one. The atoms
`~`, `!`, `@` and `%` represent a discretionary hyphen, a hard break, a
positioned box and a float. A hard break is a preserved newline in the solver
and a break element on the page. A text sibling remains anonymous on the page.

`bun layout/corpus/src/draw-paragraphs.mjs --seed 1186 --count 8192`
renders the draw. Each face glyph must measure 16 px and then 32 px when only
the bundled face is doubled. A second rendering maps the letters to the
face's blank space glyph with the same advance and isolates the pixels of a
discretionary glyph. The page measures each source text's rectangles on each
line, all inline pieces, frames, positions and scroll extents. A missing
piece or an unreadable layout is a difference. `--reference` takes another
revision's corpus reader built with the same observer. `--shrink` deletes
atoms, subtrees and inline boundaries while retaining a disagreement. With two readers,
`--losses` reduces each paragraph matched only by the reference reader.

The compressed development capture holds the inputs and browser readings.
`--replay layout/corpus/data/drawn-paragraphs.jsonl.gz` uses it offline.
`--floor layout/corpus/data/drawn-paragraphs.floor` requires each recorded
match, one bit per paragraph in draw order, low bit first. The confirmation
capture and floor use the suffix `-confirmation`. The two draws retain 5,788
and 5,683 matches. Together their compressed inputs and observations occupy
758,495 bytes. `--live-every 32` replays the entire floor and checks every
thirty-second observation in the pinned browser.

The reductions have 12,547 variations in width, direction, text
and inline ownership, plus 194 minimal witnesses outside those variations and the draws. Their capture uses the suffix `-reductions`, occupies
99,225 compressed bytes and retains 9,598 matches. Pass the capture to
`--cases` and `--replay` to read its recorded inputs and observations.

The flex draw uses 4,096 containers per seed. A container declares its
direction, wrapping, writing direction, main and cross sizes, both gaps,
`justify-content` and `align-content`; an empty item declares its basis,
grow and shrink factors, a minimum, a maximum and a cross size. Lengths are
sixty-fourths of a pixel. Factors come from one of four sets a container:
primes, large against small (0.001 to 4,096), decimals from 0.05 to 2.3,
and zero beside a quarter, whole numbers and a thousand. A bound falls within 40 px of its
item's basis, so items freeze in different rounds. The first 613 containers
are not drawn. In 513 a share is exactly half a unit: the last of two
growing items for every even weight sum from 2 to 46, the middle of three,
the last of two shrinking items and the last of six to twenty equal items.
The other 100 give weights of 1, 1,000 and 1 each width from 21,500 to
21,599 units, one of which halves. The 613 take each direction in turn.
Over the whole draw 982 containers hold a share of exactly half a unit:
514 of the 613 and 468 of the 3,483 drawn.

`bun layout/corpus/src/draw-flex.mjs --seed 1186` renders the draw and
compares every box's border rectangle exactly. The reader lays each
container out through the product's flex factory and through the general
path alone, and a container whose two readings differ is a difference. Its summary counts the
containers whose authored first round leaves a fraction of a unit (a share
of a line's free space, or the space `justify-content` or `align-content`
puts between or around items or lines, each divided as its own property
divides it): 3,270 of the 4,096. It also counts the containers that hold a
share of exactly half a unit, a share being the space left times its
weight over the weights left, last item first: 982. Both counts first
limit a line whose factors sum below one to that part of its free space,
toward zero, as the share does: a line of two items growing 0.3 in 2,991
units shares 1,794, 897 each, and holds no half. A difference is
named by direction, wrapping, box and field, sizes before positions.
`--shrink` deletes items and resets declarations while a difference of the
same name remains, and prints the shortest container of each name with both
readings. `--save` writes the compressed inputs and readings, and
`--replay layout/corpus/data/drawn-flex.jsonl.gz` uses them offline.
`--floor layout/corpus/data/drawn-flex.floor` requires each recorded match,
one bit per container in draw order, low bit first; `--record` rewrites the
floor after that check. `--live-every 32` also checks every thirty-second
reading in the pinned browser. `--cases` reads containers from a file in
place of the draw. A replay reads no container its capture does not hold:
it requires one saved reading for every container it is given, no
container saved twice, and in each reading one rectangle of four numbers
for the container and for each item. A capture that lacks any of these
stops the replay, with `--live-every` or without.

A second capture, `layout/corpus/data/drawn-flex-probes.jsonl.gz`, holds
9,854 single-line containers that decide the share's arithmetic one clause
at a time; pass it to both `--cases` and `--replay`. It has 4,830
containers that step the width one unit at a time under weights of 1,
1,000 and 1, growing and shrinking, and under decimal factors at and below
a sum of one; 1,670 shares of exactly half a unit; 54 shrinking sets whose
scaled weights single precision would round; 3,000 mixes of factors from a
millionth to a million; and 300 decimal sets where a single-precision
factor sum would change the limit below one or a share.

A third capture, `layout/corpus/data/drawn-flex-edges.jsonl.gz`, holds the
draw `--edges --seed 1186`: 4,608 single-line containers of two to eight
items at the limits of the pinned browser's arithmetic. The browser holds a
declared length in single precision, so 24 significant bits, and the
largest it accepts is 33,554,428 px, which is 2^31 - 256 units; a larger
declaration computes to that, and an edge past 2^31 - 1 units stays there.
A flex factor is single precision too: a value above the largest finite
one, or infinite, computes to 3.4028235e38 and one that is not a number to
zero. An edge container is `[direction, main, items]` and an item `[basis,
padding, grow, shrink, minimum, maximum]`, border-box lengths in units with
`box-sizing: border-box`, so a base wider than 24 bits is a basis less a
main-start padding and a capacity is a main size less a rigid item. The
browser returns a rectangle in single precision, exact to 262,144 px, so
the draw reads each corner of a box through an empty positioned child moved
back by a multiple of 16 px: offsets add in layout units, the child's own
rectangle is small, and the corner is that reading plus the move.

The family opens with two containers. Bases of 65,535, 1, 1, 1, 1 and
65,536 units with shrink factors 65,537, x, x, x, 0.25 and 65,536, where x
is 0.25 + 9 × 2^-25, lose one unit; their weights sum to 2^33 + 27 × 2^-25.
Bases of 2^28 + 11 and 2^30 - 3 units with shrink factors 602931.1875 and
524288.0625 lose 78,289,914 units; the second weight needs 54 bits. Then
five draws in sixteen are a share of exactly half a unit over a sum
binary64 cannot hold: one item weighs 2^a, counters weigh m - 1 times that
for m of 2, 4 or 8, terms near the sum's last place lie among them, and in
a third of them a heavy last item takes all but the tied units first. A
third of these keep every factor between 2^-20 and 2^20. Three in sixteen
reach such a tie in a second round, after a far heavier item freezes at a
bound a unit or two from its base. Two have factors that sum to one place
below one, with terms that reach one only when added to each other first.
Two put one shrink factor on bases of 28 to 31 bits, the tied base a
quarter or an eighth of their sum. Four draw bases to 31 bits, factors
spread to 60 binary places, bounds that freeze, and free space from one
unit to all that fits; one of the four spreads factors to 2^126 and 2^-126.
Every container agrees with the browser through both paths, and
`layout/corpus/data/drawn-flex-edges.floor` holds them.

`--table layout/flex/tests/share-edges.tsv` writes the family's first two
containers and every eighth, 577, each item with its factors as
single-precision bits and its measured main size. The flex crate's
`share_edges` example lays the table out through both paths and ends
abnormally on a difference or when a size moved one unit is not refused;
`cargo test -p exact-layout-flex --test share_edges` runs it on the
building target and, with `--include-ignored`, as wasm32 under Bun.

None of these reaches the stack path: an omitted minimum is automatic and
a positive one is a bound, and either sends a line to the general path. A
fourth capture, `layout/corpus/data/drawn-flex-stack.jsonl.gz`, holds the
draw `--stack --seed 1186`: the 850 edge containers that grow, declare no
bound and whose factors do not sum below one in CSS order, each item
declaring a zero main-axis minimum, which the container writes as a
minimum of -1. The reader reports how many lines of the container took
each path, by a counter that only a build with debug assertions has, so
the draw reads this set through such a build and refuses a container whose
line did not take the stack path. All 850 agree with the browser through
both paths, and `layout/corpus/data/drawn-flex-stack.floor` holds them.

Twelve rules seeded into the flex solver are kept with the other rule
removals, in `layout/corpus/tests/flex-seeds/rules.toml` under the family
`drawn`: each is a substitution in the solver's source.
`python3 layout/corpus/tests/flex-seeds/check.py drawn` builds each in a
private workspace with debug assertions and replays the four captures
against it, and the
rule's table holds, for each capture, the containers it loses and the
digest of which. Every rule loses containers:

| Seeded rule | Of the 4,096 drawn | Of the 9,854 probes | Of the 4,608 at the edges | Of the 850 on the stack path |
|---|---|---|---|---|
| `share-css-order`: shares walked in CSS order | 1,093 | 2,635 | 1,375 | 394 |
| `share-toward-zero`: a share rounded toward zero | 2,314 | 7,905 | 2,571 | 682 |
| `share-product-first`: the product formed before the division | 11 | 24 | 18 | 0 |
| `share-single-precision`: a share passed through single precision | 36 | 200 | 872 | 349 |
| `shrink-weight-single-precision`: shrink weights formed in single precision | 0 | 54 | 175 | 0 |
| `factor-sum-single-precision`: the factor sum added in single precision | 7 | 150 | 270 | 0 |
| `factor-bound`: a factor held between 2^-20 and 2^20 | 0 | 0 | 908 | 224 |
| `weights-left-subtracted`: the weights left formed by subtracting those served | 0 | 3 | 75 | 54 |
| `distributed-toward-zero`: distributed alignment rounded toward zero | 433 | 0 | 0 | 0 |
| `center-larger-half`: a centre on an unreversed axis taking the larger half of an odd space | 136 | 0 | 0 | 0 |
| `reversed-from-start`: reversed alignment counted from the start | 197 | 0 | 0 | 0 |
| `stack-share-from-first`: the stack path's shares walked from the first item | 0 | 0 | 0 | 771 |

The generator emits 500 documents per family in each set. The seed-range
table in `src/ranges.rs` selects the sets. The original six families use
0–2999 for development and 3000–5999 for held-out. Each added family
uses the first and second halves of its own 1,000-seed range. Both sets
use the same generators. Use the development set for repairs. The
held-out set stores a digest of the browser's measured frames per seed.
Those digests support equality checks without publishing geometry. Its ledger records counts by family and stratum and the seeds that match. The
CLI refuses to print, reduce or compare a held-out case.

The held-out set is a regression floor, not a count-only evaluation: its
ledger stores the runs of matching seeds, so the seeds that differ follow
from the public family ranges (the floats half's one difference is seed
8835). What it withholds is the browser's geometry of those documents. A
count-only evaluation would need a third set whose matching seeds are not
stored, only their count; this corpus has none.

In each added family no held-out document is a development document, and
a held-out digest is keyed by its document's digest, so equal frames in two
documents do not share one (a test, a family). A held-out row whose digest
is that of any development capture's frames under the held-out document's
key has its answer in the tree: the ledger counts it as `recoverable` and
scores it in no other column. The ledgers publish, a family and a set, the
number of distinct documents, distinct layout shapes (element, display,
text presence and ordered children) and distinct topologies (ordered
children alone); a test holds each family to at least 495, 60 and 30.

## Comparison

The authored root is inside an 800 × 600 block viewport. Chrome runs in
standards mode at device scale 1. The original six families keep the v2
harness, which disables scrollbars. The added families use the v4
harness, which disables overlay scrollbars and styles the classic
scrollbar width to 13 px and height to 11 px. It measures both with a
scroll probe at startup and checks the published host observation.
Both harnesses load Ahem with `@font-face`. Capture begins after the face
reports loaded,
`document.fonts.ready` resolves, and the viewport and client sizes match.

A frame is a principal box's border-box x, y, width and height in
sixty-fourths of a CSS pixel relative to the page, so a subtree moved as a
whole moves its root, and its scrolling area's width and height in whole
CSS pixels. Every principal box has a frame, empty ones included. On the
engine side, presence comes from the fragments the engine emitted: a box
with no fragment is absent and a box with two differs, whatever the style
says. A missing principal box is distinct from a zero-sized box.

The v4 harness measures three more things, each compared exactly:

- **Lines.** For a box with text of its own, the browser's rectangles of
  a range over that text, merged to one rectangle a line. The engine's
  are read from the block solver's line records: for each line, the span
  of the box's glyphs (inline position to position plus advance), from
  the glyphs' baseline less the font's ascent to its descent below. The
  source range of each glyph names its box (the solver collects a
  paragraph's text in tree order). With Ahem the ascent is fixed, so a
  rectangle's top is its line's baseline less a known amount. A document
  whose boxes agree and whose lines do not is `differs`.
- **Inline boxes.** A non-atomic inline box is measured in pieces, the
  browser's ordered client rectangles, and compared piece by piece, in
  order, with the engine's fragments for that box, placed by their published
  `Fragment.index` (which must run 0, 1, … without a gap or a repeat; a seed
  swaps two indices and is refused). A box with no fragment at all is counted
  in the `unpublished` class, by family, and the comparison continues: its
  text's lines, every other box, the ports and the extents are compared. A
  document that agrees in all of those and holds such a box reads
  `unpublished`, not `matched`.
- **Scroll containers.** Every box whose computed overflow makes it a
  scroll container (`hidden`, `auto` or `scroll` on either axis) has its
  scrollport measured: the bars the browser shows are read from its
  client geometry, and the port is the border box less the borders and
  those bars, checked against the client rectangle. The engine's port is
  the published `Fragment::scroll` port; its extents are the published
  scrollable overflow.

The columns family also records a block's ordered client rectangles when
it straddles a column break, along with the union rectangle and the
ordinary observations. The browser exposes no element for a column.
The fragment list is part of both the development comparison and the
held-out digest. A fragmented box's scrolling area is its padding box
stitched across its pieces: the sum of the pieces' block sizes less the
borders each keeps (the first keeps the block-start border, the last the
block-end one), and the widest piece's inline extent, its text included.
The engine visits a fragment's children in order, so a box's pieces in
successive columns read their lines in column order.

The corpus is the host. It posts the observed gutter thickness for the
bars it shows, on the physical right, or the left under `direction: rtl`,
and at the bottom. It shows the bars `overflow: scroll` asks for, lays the
document out, adds a bar on each `auto` axis whose published scrollable
overflow exceeds its scrollport, and lays out again until no bar changes.
The pinned browser shows a bar when the overflow rounds, half up, to more
whole pixels than the scrollport (`src/scroll_hosts.rs`); a control puts
content one unit under, at and one unit over the scrollport, at 31 and 32
units over, and with a bar that appears only because the other took space,
in both directions, and refuses a host that never adds a bar.

The browser's `scrollWidth` and `scrollHeight` are whole pixels. The
pinned browser rounds the scrolling area's extent half up, whatever the
box's position (controls at 31, 32 and 33 sixty-fourths above a whole
pixel). The engine's extent in sixty-fourths corresponds to the browser's
pixel `p` exactly when it lies in `[64p − 32, 64p + 32)`; nothing wider is
allowed. The engine's extent runs from the padding edge at the start of the
overflow direction to the farthest content edge. A box that is not a
scroll container extends right, or left under `direction: rtl`, and down;
a flex scroll container's reversed main or cross axis turns its axis
around (controls for each direction, flex direction and wrap). The
fragment's overflow is united with its border box, so an end within the
end border is read from the children's contributions and the line boxes.
A zero-area child rectangle supplies no extent. A child with visible
descendant overflow can still supply a nonempty contribution.

The comparison reports the first difference in box order across presence,
border boxes and inline pieces, then lines, then scrollports, then the
two scroll extents (an inline box has none), and the count of unpublished
inline boxes it passed. The held-out comparison is digest equality over exactly the fields the
development comparison reads (`captures::compared`: an inline box's
scrollport, lines and ordered pieces; every other box's border box,
extents, scrollport and lines). Every development document is also scored
that way during the replay, and the two verdicts must agree. The replay
names each seed that ceased to match and each new match that requires a
ledger refresh. The refresh holds a lock on the data directory from reading
the stored ledgers on disk to its last write, and refuses to write if a match
is lost in either set.

The text of a box is read from its glyphs and its published glyphless text
ranges. A preserved newline has a zero-width range at its visual position,
including on a line with a positioned box. A box whose own text is only
untaken soft hyphens has a zero-width rectangle at its content edge in
each piece. For ranges an older writer omitted, the reader uses the
line edge for a forced newline, adjacent advances for an isolated tab, and
coincident caret edges for a directional mark. Ambiguous gaps require the
published intervals.

The test font is Ahem from the pinned web-platform-tests checkout. Its
face is ascent 800 and descent 200 of 1,000 units with no line gap; the
browser's font backend rounds each to a whole pixel at the used size, and
the engine's shaper hands over the same whole pixels (a baseline control
at every generator font size and a 16 px `line-height: normal` control).
The browser harness requires the exact font content digest and the version
string `Google Chrome for Testing 156.0.8078.4`. Set `EXACT_WPT_DIR` to the
checkout and `EXACT_CORPUS_CHROME` to the executable when the harness
cannot find them. It checks for `wpt` under the system temporary directory
and for the browser on PATH or in the Playwright browser cache.

## Equivalent inputs

`src/controls/equivalent.rs` rewrites every development document and the
control families into forms the specifications treat as the same and
requires the engine's geometry to stay the same: each percentage as
`calc()` of itself, a box's own text in an undecorated span, the whole
document mirrored (directions and physical sides swapped; block-level boxes
compared mirrored about the root), and `box-sizing` swapped with each pixel
size moved by its padding and border. A rule that does not apply to a
document leaves it out, and each rule has a floor of documents compared.
Mirroring leaves out a column flex container's baseline alignment (its
line-left is physical left), fixed boxes and absolute boxes the viewport
contains; it compares text lines only for collapsible, start-aligned text,
whose edges carry no preserved space. Every length reaches the engine in
pixels, so no rule rewrites units. The pinned browser lays out `calc(p%)`
as `p%` in every control with a percentage (`browser_` test).

## Kept lists

Two results are lists kept in the tree and compared row for row, so a
control that changes sides fails by name.
`data/controls-space-before-a-positioned-box-differing.tsv` judges every
control of its family. Its header counts the controls that match, the ones
with places that stand beside a differing place-free baseline (every place
where the browser puts it, every other box differing exactly as the
baseline does), and the ones that differ. Each differing control has a
row with its name, its cause and its first differing field. All 6,824
controls match, including every place-free baseline.
`data/block-seeds/` has one list for each rule a positioned box's place
depends on: the controls that turn when a development build leaves the
rule out, each with the edge that differs. A control that is unpublished
or not read as frames under a seed fails the test, and a control that
differs before the seed is not counted as turned.
`EXACT_CONTROLS_REFRESH=1` rewrites a list from the current solver.

The paragraph-line-edges controls contain no positioned boxes. The companion
places-at-text-edges controls repeat the inline boundaries beside a place.
Both pages use the pinned browser and their checked-in Flow Square face
(1,000 units per em, ascent 800, descent 200, zero line gap, one em per
printable glyph). The face includes the two Han and two Hebrew letters in
the controls. It keeps fallback fonts out of the comparison. A contents
node in the solver supplies a bare text sibling in the page. The frame
rows bind the face, measuring page and document. The soft-hyphen-ranges
rows also measure just U+00AD, distinguishing its zero-width source
position from the rectangle of its visible hyphen. The replay compares the
published glyph's position, baseline and advance with each nonempty range.
At 64 px in normal whitespace, both `x ab&shy;<span> cd</span>` and
`x ab&shy; <span>cd</span>` lay out on three lines with empty hyphen
ink rectangles. Their speculative word fit includes the discretionary
advance; the settled lines omit it.
In pre-wrap at 32 or 40 px, the whole source text `ab&shy; ` before a new
inline measures 64 px. The raster contains only the two letters. The
complete text fragment carries its selection extension separately from the
characters’ advances. The left-to-right scroll width is 48 px. Closing an
inline after the positioned box in `XXX ` puts the place on the word's
line; closing it before the box puts the place on the next line at 40 px.

## Writers

Both writers start from the browser's user-agent values: a `div` is a
block with `unicode-bidi: isolate`, a `span` is inline, and an image is
inline with `overflow: clip`. A flex or grid item, a float and an
absolutely positioned box are blockified, so an image directly in a flex
or grid container is a block on both sides (a control checks a real image
in block, flex and grid). An image is a measured leaf: the browser decodes
an inline SVG of fixed positive pixel size and checks its natural size, and
the engine receives the same size and ratio. The engine is told to take
the host's ratio only where no preferred `aspect-ratio` is authored, as the
parity adapter posts it. The computed-style check decodes the engine's
float and clear sides itself, not through the writers' table (a seed swaps
a side).

## Captures

In the scroll replay, a bar acquired during a grid or flex item's own
measurement freezes the other axis while the accepted fragment still has the
measured size and scroll geometry. If the accepted geometry diverges, it can
request another bar. Forced bars are present before the first question.

The grid-fractional-tracks controls use empty boxes. Their page digest
covers the authored markup and the script that reads each border rectangle
and both integer scroll extents. The inline grid’s parent has zero font
size and line height, so the readings require only the pinned browser.
The same page reader measures the four rectangles of the recorded grid
resize. The `layout-grid-fraction-captures` row reproduces both readings.

Every stored capture row is bound to a digest of the serialised document
and the browser script that holds the page fixture and the measuring code.
Replay fails for a seed whose document the writers would now serialise
otherwise. Each capture pair carries one generation identity, a digest of both
bodies, and a mixed pair is refused. New families have their own pairs and
ledgers. A held-out row is a seed and two digests of exactly 32 lowercase
hexadecimal digits. A v4 development frame appends `;t=` and the text's
line rectangles and, for an inline box, `;i=` and its pieces, each
`x,y,w,h` joined by `/`. The recapture checks 16 seeds of each family in each set,
chosen by `EXACT_CORPUS_ROTATION`.
The hourly row sets it to `hour`, the hours since the Unix epoch at the
run, so every document is rechecked every 32 hours; the run prints the
value, and a failure is reproducible with it.

The standalone control pages in `data/controls-calculated-width.html`,
`data/controls-text-properties.html` and `data/controls-paragraph-runs.html` publish their observations in the
`readings` element. Its text is the matching TSV after the header.
Paragraph rows include the observed space advance used by the tab controls.
The replay compares the same box, first glyph, tab stop and inherited height
in layout units. Intrinsic widths cover floats and row flex items. The
first-line and tab controls also measure text in an inline child. Calculated
offsets include division by signed zero and a zero numerator.

## Commands

```sh
cargo test --locked --release -p exact-layout-corpus -- --nocapture
EXACT_CORPUS_ROTATION=0 cargo test --locked --release -p exact-layout-corpus browser_ -- --ignored --nocapture
cargo run -p exact-layout-corpus -- case 438
cargo run -p exact-layout-corpus -- reduce 438
cargo run -p exact-layout-corpus -- cluster
```

The style families begin with a refusal check. Each document reaches the
adapter and must be refused by its family’s diagnostic key. Both halves
still bind every document to a browser capture. Their admission floors
start at zero while the feature is unimplemented. Geometry comparison
and the existing floors still apply to the admitted families.

The first command replays all stored readings with no browser,
refuses any ledger difference, requires at least 400 accepted layouts per
family per set, counts named refusals, and checks the cluster file's
binding. A failure of tree construction, shaping delivery, projection
or the harness's slice budget
fails the instrument; only the solver's own execution is a trap. The
second command recaptures the rotation's sample, compares the browser's
computed style for an unstyled box and for every declaration the generator
and reducer write with the engine's fields, and runs the font and geometry
controls. Use the default profile for the CLI so a solver panic can be
classified as a trap.

The reducer considers deleting a subtree, lifting its children, deleting
declarations or text, and simplifying typed values. It measures each
candidate in Chrome and in the engine, and keeps a candidate only when its
first difference is on the same authored box, display and formatting
context, field, sign and magnitude. The cluster key (`src/shape.rs`) is the
reduced tree with every declaration's value and each box's element and
natural image size, and the first difference's box, field and delta. Each
cluster row records the rule from
`data/cluster-rules.tsv` or the word `unattributed`, and is bound by digest
to the development ledger, the reducer and the key's construction, the
rule table and the capture generation; the replay suite checks the
binding, its own body and that its counts are the ledger's differing
cases, and re-runs each cluster's document in the engine against its
stored frames, first difference and recomputed key.
Several cases that reduce to one shape can have different causes.

`capture` records both seed sets. `capture`, `refresh-ledger` and
`cluster` accept a family name or `legacy` to select one capture pair.
`refresh-ledger` replaces the replay ledgers after an intended solver
change. Review the outcomes and regenerate the clusters before committing.

## Strata

The ledgers publish, beside the family table, the documents in each
stratum that moves the matched share: one visible box, an authored zero
width or height, an empty leaf box, text at `line-height: normal`, a
percentage that is not a binary fraction, right-to-left, and a reversed
flex axis. Each is a predicate over the generated document, so both sets
are divided alike. The block scenario that only sets `max-*: none` is drawn
at half the weight of the others.

Every added family varies its tree (counts, nesting, order, and which
boxes carry which role) as well as its values; sizes are drawn from ranges.

- **Wrapping**: one to three paragraphs of one- to five-glyph words in
  blocks of drawn width, font size, line height and alignment, among
  fillers and up to two wrapping blocks; per-paragraph or root
  right-to-left; preserved and collapsed white space with drawn space and
  newline runs; a long word anywhere, under each `white-space` mode and
  drawn `overflow-wrap` and `word-break`, so it may break inside itself;
  paragraphs as flex items and as grid items in drawn tracks. Lines are
  compared.
- **Inline boxes**: a block of text with one to four spans, inline blocks
  and nested spans; drawn padding, border and margin on either side;
  spans split across narrow lines; mixed font sizes and line heights;
  every `vertical-align` keyword and two offsets.
- **Floats**: one to three floats of drawn size, side and margins, and one
  to three text or sized blocks in drawn order; clearance on a drawn block,
  sometimes empty, on a physical or logical side; a container shorter than
  its floats; right-to-left with physical and logical (`inline-start`,
  `inline-end`) sides; an `overflow: hidden` block or a new one beside
  them.
- **Scroll**: content placed on each axis at an offset from the scrollport
  drawn from 64 under, 1 under, at, 1 over, 31 over, 32 over, 64 over and
  640 over (sixty-fourths); a bar that appears only because the other bar
  took space, and one that does not; the same in right-to-left with the
  gutter on the left; nested scrollers each at a threshold; flex and grid
  items with `auto`, `scroll`, `hidden` and `clip`. Each threshold kind
  holds about one eighth of its stratum's documents.
- **Margins**: two to five blocks, each a leaf, an empty block or a parent
  of up to three such, to depth two, with drawn positive and negative
  margins; parents separated by padding, border or `overflow: hidden`; a
  float between collapsing siblings with or without clearance, on a sized
  or empty block; a parent `min-height`.
- **Sizing**: one to three intrinsic grid columns (`min-content`,
  `max-content`, `fit-content()`, `auto`) with one to four items; the same
  keywords on rows of a grid with a definite height, where `auto` takes the
  free space and the content keywords do not; one to three items with drawn
  ratios, with content and with conflicting limits; percentage height
  chains one to four deep, definite and indefinite; both box-sizing values.
- **Replaced**: one to three images of drawn natural size among sized
  boxes, with or without a declared display, in block (inline beside text),
  flex and grid containers of drawn tracks, under every sizing input.
- **Deeper trees**: the seven fixtures above in a flex column and a grid,
  in drawn order, one or two levels deeper in two strata.
- **Columns**: definite-height sequential flow, auto-height balancing,
  breaks and text, mixed contents, and nested formatting contexts. The five
  strata vary count and width in their longhand and shorthand forms, gaps,
  direction, block and line heights, forced and avoided breaks, widows and
  orphans, decoration breaks, spanning boxes, rules and scroll containers.
  The solver admits the two direct block strata. The other strata exercise
  the limits of its fragmentation geometry.

## Readings at this capture

Development and held-out counts are matched / differs / refused / trapped /
unpublished (held out also recoverable); variety is distinct documents /
layout shapes / topologies. The ledgers are the record; this table is their
reading on the solvers of the capture.

| Family | Development | Held out | Variety (development) |
|---|---:|---:|---:|
| Wrapping | 499 / 1 / 0 / 0 / 0 | 499 / 1 / 0 / 0 / 0 / 0 | 500 / 229 / 34 |
| Inline boxes | 498 / 2 / 0 / 0 / 0 | 497 / 3 / 0 / 0 / 0 / 0 | 500 / 206 / 111 |
| Floats | 500 / 0 / 0 / 0 / 0 | 499 / 1 / 0 / 0 / 0 / 0 | 500 / 215 / 42 |
| Scroll | 499 / 1 / 0 / 0 / 0 | 500 / 0 / 0 / 0 / 0 / 0 | 500 / 229 / 200 |
| Margins | 500 / 0 / 0 / 0 / 0 | 498 / 2 / 0 / 0 / 0 / 0 | 500 / 215 / 215 |
| Sizing | 500 / 0 / 0 / 0 / 0 | 500 / 0 / 0 / 0 / 0 / 0 | 500 / 127 / 88 |
| Replaced | 500 / 0 / 0 / 0 / 0 | 500 / 0 / 0 / 0 / 0 / 0 | 500 / 445 / 87 |
| Deeper trees | 497 / 3 / 0 / 0 / 0 | 499 / 1 / 0 / 0 / 0 / 0 | 500 / 500 / 500 |
| Columns | 354 / 20 / 126 / 0 / 0 | 359 / 29 / 112 / 0 / 0 / 0 | 500 / 308 / 276 |

The five threshold strata of the scroll family put their decided axis at
these offsets from the scrollport, development / held out: 64 under 62 /
51, 1 under 45 / 49, at 45 / 49, 1 over 49 / 59, 31 over 57 / 58, 32 over
48 / 57, 64 over 56 / 35, 640 over 55 / 59. All 417 of each set match; a
seed that biases the published overflow by half a pixel makes 365 of the
development 417 differ.

## What the generator cannot produce

Vertical writing, tables, sticky and fixed boxes, and mixed-script or
bidirectional text. By family:

- Wrapping: Ahem advances are whole pixels, so no break is decided at a
  sixty-fourth; no `line-break`, `hyphens` or soft hyphen.
- Inline boxes: no float inside an inline box (the inline-repairs
  controls have some), no inline box with a background or outline (which
  the browser does not cull).
- Floats: logical sides only under right-to-left; no float inside an
  inline box.
- Scroll: thresholds on block containers without padding; no scroll
  container's own text; scrollbar thickness is the host's input, not
  measured per box.
- Margins: no margins in the inline axis, no percentages.
- Sizing: no intrinsic keyword as a box's width or height (the box-size
  fields carry lengths and `auto`); in a row, `min-content`, `max-content`
  and `fit-content()` size alike for horizontal text, so the row stratum
  tells `auto` from the content keywords and not those from each other.
- Replaced: images only, of positive natural size; no `object-fit`.

## Known limits

- The text engine makes a line `ceil(ascent + descent)` units high and puts
  its baseline at `trunc(ascent)`; metrics that do not sum to a whole unit
  lengthen the line by one unit (a seed keeps the `f32` 0.8 and 0.2 em
  metrics, which read 1,025 units at 16 px against the browser's 1,024).
- The browser's whole-pixel extents leave a 64-unit window of engine
  extents that round to the same pixel; rectangles are exact.
- Within an end border the scrolling area is read from the children's
  overflow contributions and the block solver's line records; a solver that
  leaves a child out of its own overflow there reads as including it. A
  line contributes its typed scrollable inline extent, block offset and height.
- The browser serialises `normal` gaps and spacing, which the engine
  stores as zero; the observation compares those as zero.
- A held-out digest says per seed whether the engine matched. It also
  confirms a guess: anyone can test candidate frames against it. The
  ledger counts rows whose answer is a development capture's frames as
  `recoverable`; frames near a development capture's are not detected.
- The engine's text rectangles are read from glyph positions and advances
  with the face's rounded ascent and descent; a line box's own top and
  height (its strut and leading) are not measured by the browser, only
  through the boxes' heights.
- A line's text is otherwise read from glyphs: a preserved tab that starts
  a box's text has no glyph, so the engine's rectangle begins at the next
  glyph where the browser's includes the tab.
- The two capture files are written one after the other; a pair a crash
  leaves mixed is refused by its generation identity, not prevented.
