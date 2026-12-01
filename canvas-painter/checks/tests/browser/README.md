# Recorder-to-painter Canvas pixels

Run both the development and release gallery on macOS with Metal and Bun.

`cargo test --manifest-path canvas-painter/checks/Cargo.toml --test canvas_browser -- --include-ignored --nocapture --test-threads=1`

Add `--release` after `test` for the release run. The browser probe checks
only the browser executable and the version in `capture.mjs`; the harness is
imported after it, so an error in the harness fails the run. Set `CHROME` if
that build is not at the default location. An absent build leaves the hourly
job unqualified.

`programs.mjs` generates the calls and imports every painting case from the
recorder's case file. A call to `flush()` in a program ends one callback; the
lists between are one batch, translated against one context and drawn onto
one canvas. Canvas 2D reads a 64 × 64 bitmap at DPR 1. The gallery is sRGB
except for explicitly Display P3 recorder cases.

The rule lives in `compare.rs`. A pixel whose isolated browser coverage is 0
or 255 and that touches no partial pixel must match exactly; edges of a draw
that a later opaque draw, clear or copy fully covers no longer count. A
partial pixel or its neighbour may differ by the browser's own sub-scanline
error. Each draw is also drawn alone as opaque black, the real draw
(`drawImage` and `putImageData` with their own alpha): with its clip at the
bitmap's scale, and its shape alone against the browser's drawn at four
times the scale and averaged down, by pixel and by signed area. A shadowed
draw is also drawn with its shadow, both opaque black, and compared where
its shape leaves the shadow uncovered: unblurred by the same rule, blurred
within `SHADOW_DELTA`. A shadow never changes how a bitmap pixel is classed,
so its edges there are exact where no shape's are partial. `putImageData`
has no geometry to resolve: its pixels alone are compared exactly, and
uploaded alpha never marks a pixel partial. A `drawImage`'s shape at the
finer scale is the same draw from an opaque source of the image's size, so
its destination geometry is checked apart from its texels and sampling; an
image drawn without smoothing has unantialiased edges the browser decides at
the scale it draws, so that reference is taken at the bitmap's scale. Sampled
colour is judged by the bitmap against the browser's own pixels.

The gallery's images are `tile`, 2 x 2 with its first pixel opaque black,
`photo`, 4 x 4 colours with one translucent texel (`PHOTO` in `capture.mjs`),
and `pair`, 2 x 2 opaque black and white, whose texels share an alpha.
A program marked `whole` draws integer rectangles source-over only, so no
draw has a partial pixel; it is compared as a bitmap alone.

After the ledger, each seeded painter (`defects.rs`) rewrites the records or
the paint list of every case it touches; it must turn a matched case to
`differs`, fail a comparison that passed, or take a case noted `one-step`
past one step. Five are wrong in exactly what a comparison rule admits: an
alpha step on translucent shadow edges, a shadow half a pixel off, nearest
sampling of `pair`, an image one unit off and a put one column off. The translucent grid's distance
from the browser, by layers, is printed.

The first 16 programs are calibration seeds: each body must come out
`matched` and its seed, a deliberately wrong rendering, `differs`.

Ledger columns are case, status, interior over/max, edge over/max, signed
area/allowance of a failing shape, worst pixel x,y/delta, a digest of the
ordered differences, where the verdict was reached and a note: `one-step`
when every difference is one step, `edges` when only the bitmap's edge
pixels differ, by less than half a pixel's coverage, and every shape matches the finer browser rendering; `sliver` when every shape matches the finer rendering, edges are in the band and only pixels the browser decided wholly differ, by at most 32 steps (a sliver its four sub-scanlines dropped or filled).
Unsupported rows name the refused operation. Set
`EXACT_PAINTER_LEDGER=candidate` to write a candidate to `target/`: it is
refused, and nothing written, when it loses a matched case or a seeded
painter survives. It still fails on drift; inspect the changes before
replacing the checked-in ledger.

`dash-ends.mjs` reads where the pinned browser ends a dash: by area, by its
own containment test to a thousandth of a unit, and pixel by pixel at a
closed seam. Its last lines read a ring by the containment test: a circle
of radius 100 under [4, 4], as the browser's arc and as the recorder's
four cubics, with the number of dash ends found, the farthest from its
multiple of four and the farthest from the same end of the arc.
`--fixture` writes `canvas-painter/dash/src/dash_ends.tsv`, which the dash
unit's measure is held to (`a_dash_ends_where_the_pinned_browser_ends_it`).

`dash-seam.mjs` draws the seam family, 226 strokes on a 48-pixel bitmap,
and stores each one's calls and the browser's alpha: closed contours whose
last dash ends at, a unit in the last place either side of, and well short
of the seam, at coordinates near 0, 10^6 and 1.6 x 10^7 under each cap; a
rectangle authored by `rect`, `strokeRect` and four lines under each
matrix, and with the matrix changed between authoring and stroking; six
long paths (four lines, unit diagonals, short trips, 65,536 chords, a line
with its shadow); a slanted contour with and without a pattern; and six
curves the browser's measure stops halving, at its eighth halving, while
they are not flat. `--fixture` writes `canvas-painter/dash/src/dash_seam.tsv`, and
the dash unit replays every row through the recorder and the adapter and
compares by the rule above (`the_seam_family_is_drawn_as_the_browser_draws_it`).
Read at the pinned browser, 216 rows match; the test names
the other ten with their causes (four slivers of one to three steps, three
by the browser's outline in single precision far from the origin, two in
pixels that two dashes share, and one stroke of 187,500 dashes refused by
the callback's points).

## Dashed strokes

A dashed stroke is cut in the pinned browser's arithmetic (LLP 1187 D5) and
matches its pixels on the captured families, read at the pinned browser:
216 of the seam family's 226 strokes, 29,751 of the dash family's 69,120,
and 12 of the gallery's 42 dash rows. Of the long paths and the quarter turn set as a matrix, five
match (`long/four-lines-8388673`, `long/512-trips`, `long/65536-chords`,
`long/shadow-140000`, `rectangle/lines-set-quarter-turn`) and two differ by
one step in 19 and 17 pixels (`long/845-diagonals`, `long/577-diagonals`).
The seam family's ten differing rows are by sub-scanline coverage, the
painter integrating area where the browser samples (four slivers, two rows
in pixels two dashes share), by the browser's single-precision outline far
from the origin (three) and by the callback's points (one); the sections
below give the gallery's and the family's by cause. `dash-range/04` and
`dash-range/06` each moved one pixel by one alpha step when the measure
took single precision (127 to 128 against the browser's 123; 0 to 1 against
0): rounding, in rows that differed already, and their ledger digests are
that build's until the pinned capture confirms or replaces them. One draw
is known to differ and is left: `rect(2**24 + 0.75, 8, 0.5, 16)` under
`translate(16 - 2**24, 0)`, [4096, 8] and a line width of 2, where the
spacing of single precision, two units, exceeds the rectangle's width. The recorder decides
the rectangle from corners in single precision, whose sides coincide, and
writes the path's far corners as double-precision sums, which the adapter
rounds to sides two units apart: 55 pixels differ by up to 255, and 16
would with the sides coincident. No other draw was captured at
coordinates of 2**24 or beyond, and nothing is claimed there.

### The thirty differing rows, by cause

Of the 42 `dash*` rows, 12 match and 30 differ. The table gives each
differing row's cause, its first pixel past the rule's allowance and the two
alphas there (the channel that differs most), its maxima, and two diagnostic
readings that are not the ledger's rule.

The pinned browser gives all 42 rows as the checked-in ledger has them
(status, counts, maxima, worst pixel and digest of the ordered
differences). The table's two diagnostic readings were taken against
Chrome for Testing 156.0.8078.4, which gives these 42 rows the same ledger
entries and so stands in for the pinned build on dashes alone: over the
whole gallery it reproduces 526 of 755 rows and differs on blend modes,
gradients and colour spaces. A pinned run prints the ledger's columns
(`EXACT_PAINTER_DASH_READINGS`, below).

| Row | Cause | Fails at | First pixel | Painter | Browser | Inside max | Edge max | Both at four times (of 16) | Arcs as cubics, edge max |
|---|---|---|---|---|---|---|---|---|---|
| `dash-curve/arc-to-across-segments` | conic | bitmap | 47,39 | 5 | 0 | 5 | 45 | differ, edge 13, inside 3 | 30 |
| `dash-curve/arc-zero-length-round` | conic | bitmap | 28,8 | 114 | 36 | 0 | 133 | differ, edge 34 | 52, shape only |
| `dash-curve/arc-zero-length-square-scaled` | conic | bitmap | 26,14 | 152 | 208 | 2 | 68 | differ, edge 17, area -49/36 | 22 |
| `dash-curve/circle-wrap` | conic | bitmap | 31,10 | 0 | 65 | 0 | 119 | differ, edge 23 | 55 |
| `dash-curve/ellipse-offset` | conic | bitmap | 19,16 | 237 | 186 | 0 | 88 | differ, edge 28 | 48 |
| `dash-curve/round-rect-odd` | conic | bitmap | 19,8 | 255 | 199 | 0 | 88 | differ, edge 24 | 39 |
| `dash-range/00` | conic | bitmap | 32,9 | 96 | 169 | 0 | 77 | differ, edge 25, area 3/14 | 104, shape only |
| `dash-range/05` | conic | bitmap | 25,18 | 23 | 0 | 23 | 75 | differ, edge 24 | 109, shape only |
| `dash-range/10` | conic | bitmap | 27,15 | 3 | 0 | 3 | 57 | agree, edge 13 | 54 |
| `dash-curve/quadratic-odd` | finer | shape 0 | 30,18 | 52 | 31 | 0 | 38 | agree, edge 10 | - |
| `dash-range/06` | finer | shape 0 | 56,12 | 27 | 48 | 0 | 83 | agree, edge 12 | - |
| `dash-curve/cubic-scaled-negative-offset` | sampling | bitmap | 18,34 | 23 | 0 | 23 | 66 | agree, edge 16 | - |
| `dash-range/01` | sampling | bitmap | 22,30 | 1 | 0 | 1 | 51 | agree, edge 11 | - |
| `dash-range/02` | sampling | bitmap | 16,35 | 255 | 178 | 0 | 77 | agree, edge 7 | - |
| `dash-range/04` | sampling | bitmap | 57,43 | 4 | 0 | 27 | 42 | agree, edge 14 | - |
| `dash-range/07` | sampling | bitmap | 3,15 | 108 | 57 | 13 | 64 | agree, edge 13 | - |
| `dash-range/08` | sampling | bitmap | 8,45 | 154 | 64 | 0 | 90 | agree, edge 7 | - |
| `dash-range/09` | sampling | bitmap | 34,52 | 3 | 0 | 3 | 29 | agree, edge 7 | - |
| `dash/00` | sampling | bitmap | 29,16 | 15 | 0 | 15 | 40 | agree, edge 16 | - |
| `dash/01` | sampling | bitmap | 21,19 | 10 | 0 | 10 | 22 | agree, edge 12 | - |
| `dash/06` | sampling | bitmap | 31,15 | 175 | 126 | 0 | 49 | agree, edge 15 | - |
| `dash/10` | sampling | bitmap | 29,16 | 203 | 255 | 0 | 57 | agree, edge 9 | - |
| `dash/13` | sampling | bitmap | 16,28 | 10 | 0 | 10 | 42 | agree, edge 9 | - |
| `dash/zero-on-square` | sampling | bitmap | 21,16 | 246 | 255 | 26 | 26 | agree, edge 8 | - |
| `dash/03` | square dot | bitmap | 27,7 | 7 | 0 | 7 | 27 | differ, edge 8, inside 7 | - |
| `dash/09` | square dot | bitmap | 32,12 | 32 | 0 | 32 | 43 | differ, edge 8, inside 8 | - |
| `dash/15` | square dot | bitmap | 27,7 | 12 | 0 | 28 | 32 | differ, edge 8, inside 4 | - |
| `dash/12` | round dot | bitmap | 26,12 | 153 | 205 | 11 | 72 | differ, edge 19 | - |
| `dash/zero-on-round` | round dot | bitmap | 56,35 | 7 | 0 | 7 | 31 | differ, edge 21 | - |
| `dash-range/11` | cap notch | bitmap | 12,29 | 205 | 145 | 14 | 60 | differ, edge 21 | - |

`Both at four times` draws the painter's shape at four times the scale as
well, averages it down and compares it with the browser's finer drawing
under the finer comparison's bounds: exact inside, 16 at an edge, and the
signed area. It separates a difference in geometry from the browser's
sampling at bitmap scale. `Arcs as cubics` redraws the row in the browser
from the recorder's own cubics (`bezierCurveTo` in place of each arc) and
gives the bitmap's edge maximum against the unchanged painter.

- **conic** (9 rows; the cause is inferred, not measured row by row). The
  browser measures an arc on its conic pieces; the list carries the
  recorder's cubics, which the adapter measures as the browser measures a
  cubic. Redrawn from those cubics, `arc-zero-length-round`,
  `dash-range/00` and `dash-range/05` pass the bitmap and their coverage
  and fail only the finer shape, whose maximum the column then gives; in
  the other six the bitmap's edge maximum falls, to between 22 and 55.
  That redrawing changes the browser's outline and its dash measure
  together, so it shows that the arc's representation moves these pixels
  and not which of the two does. The measure is read apart from coverage
  by the browser's containment test (`dash-ends.mjs`), on two probes that
  are not ledger rows. On a circle of radius 45, one dash's end lies up to
  0.17 of a unit from the adapter's. On a ring of radius 100 under [4, 4],
  the 156 dash ends of the browser's arc lie up to 0.832 of a unit from the
  same ends of the recorder's cubics, and up to 1.151 from their multiples
  of four along the true circle, where the cubics' lie within 0.331 (read
  at the pinned browser). So at that radius no
  whole dash or gap moves, and a dash end moves by most of a pixel. The
  four quarter-circle cubics themselves add about 0.088 of a unit to that
  ring's circumference, 2.2 per cent of one dash. Each row's attribution
  to the measure stays an inference until its own ends are read. The list
  has no record for a conic segment, so the adapter cannot measure one: it
  would need the control point and weight of each piece the browser draws.
  `dash-range/10` is the weakest of the nine labels: both drawings already
  agree at four times (edge 13 of 16).
- **finer** (2 rows). Only the finer comparison fails. The browser's chord
  measure is flat to half a unit over the scale, so drawn at four times it
  ends its dashes elsewhere than at bitmap scale: the finer reference is
  not the stroke the bitmap shows. With the painter drawn at four times
  too, both rows agree (edge 10 and 12 of 16).
- **sampling** (13 rows). The browser decides a pixel on four sub-scanlines
  at bitmap scale: it drops or fills a sliver the painter's area coverage
  keeps, or moves an edge pixel past 48. Every shape is in band at the
  finer scale and, drawn at four times, both agree: that establishes, for
  all thirteen, that the difference depends on scale. The four
  sub-scanlines themselves are reconstructed for four rows (`dash/03`,
  `09`, `15` and `dash/zero-on-square`, below), one of them among these
  thirteen; for the other twelve that sampling is the inferred mechanism.
- **square dot** (3 rows). A stroke of zero-length square caps: the slivers
  between dots that the browser drops, at four times as well (inside 7, 8
  and 4).
- **round dot** (2 rows). The browser's dot is a chord polygon, 2 to 3.5 per
  cent smaller than the circle (areas 18.95 to 19.28 against 19.63 at
  width 5; the centroids agree within 0.016 of a pixel).
- **cap notch** (1 row). `dash-range/11`: the notch between two overlapping
  square caps on a sheared cubic, 21 of 16 at four times.

No row matches by a change in the adapter that keeps the rule, and the rule
is unchanged. `gpu/painter/awaited.toml` names what would close each cause.

### What the family found

Six differences were the adapter's and are repaired, each with a seeded
test in `canvas-painter/dash/src`; each rule was confirmed in the browser
pixel for pixel against an equivalent undashed or explicit drawing.

| Repair | Family rows gained | Lost |
|---|---|---|
| A dash that ends within rounding of a corner takes no join there | 267 | 0 |
| A lone rectangle is dashed as its four sides, open at the seam, with the seam's corner when the pattern is on at both ends | 700 | 0 |
| A closed subpath's first dash is joined to one still on at its end under every cap; a dash that holds the whole subpath is open at the seam | 178 | 0 |
| A zero-length dash that would fall on the end of a subpath draws no cap | 16 | 0 |
| `strokeRect` is traced from its corner of least x and y, and closed between two corners when one side is zero | 0 (the control: 30 interior pixels to none; 54 of 54 separate cases, 12 before) | 0 |
| The pattern, its sum and the offset are single precision | 0 (12 of 12 separate cases; before, 2 matched, 8 differed and 2 were refused) | 0 |

Two of these rules have edges the family does not reach, held by seeded
draws in `canvas-painter/dash/src/dash_drawn_tests.rs`. A dash meets a
closed subpath's seam exactly when the browser's comparison of the running
distance with the single-precision length takes its interval, so [5, 5]
round a quadrilateral or a triangle at x = 1,000,000 leaves its gap at the
seam open whether its first side is 1, 30 or 300 collinear pieces. A path
is the rectangle only where its author wrote each side with its two ends
exactly equal in one coordinate, which the recorder decides and the list
carries: a side off its axis by a unit in the last place, by 1/512 or by a
pixel is a general closed path under each of the family's five matrices.
The seam family (`dash-seam.mjs`) holds both against the browser's pixels.

A `strokeRect` with one side zero is read against the browser's bitmap by
two controls. In the browser at that build, `strokeRect(10,20,40,0)` and
`strokeRect(20,10,0,40)` under [7, 4] at width 6 are the closed subpath of
the two corners pixel for pixel (none of 240 inked pixels differs), and
not the open line, which differs from them in 72 pixels (24 under round
caps and joins). The controls `flat-stroke-rect` and `tall-stroke-rect`
draw those two strokes through the painter: both match the browser's
bitmap with no pixel differing. The adapter's own test of a flat
`strokeRect` compares two painter lists and no bitmap.

The family's reading against the same build: before any repair, after
the six repairs, and with the cut in the browser's arithmetic:

| Rows | Population | Differ before | After the repairs | In the browser's arithmetic |
|---|---|---|---|---|
| At most one device pixel wide (width 0.25; width 1 unscaled or rotated) | 24,192 | 12,530 | 12,391 | 12,376 |
| Wider arcs, circles and ellipses | 11,232 | 10,481 | 10,481 | 10,481 |
| Wider quadratics and cubics | 7,488 | 6,847 | 6,847 | 6,847 |
| Wider straight paths | 26,208 | 10,705 | 9,683 | 9,665 |
| All | 69,120 | 40,563 | 39,402 | 39,369 |

The last column loses no matched row and gains 33: the two-subpath path
under the rotation and the skew, with round and square caps, where
[9, 3, 0, 3] puts a zero-length dash on the first subpath's end, 27 units
along. Measured in user space the length is 27, and the dash is not taken.

Of the wider straight paths, by what fails, before and after the repairs:
only the bitmap and coverage with the finer shape in band (the browser's
sampling) 7,198 and 7,618; the pattern [0.25, 0.5] 1,486 and 1,400;
zero-length caps 503 and 310; round caps 368 and 96; the finer shape alone
373 and 186; anything else (joins, seams, rectangles) 777 and 73. The
last column was not split so; 186 still fail the finer shape alone. Of the
curves, 1,620 fail the finer shape alone. The 73 are 62 rectangles under the non-uniform scale or
the skew with the seam's corner drawn, and 11 triangles under the
non-uniform scale; the one examined,
`rect/nonuniform/10/one/1.25/butt/miter`, differs at four times by 7 of
255 at that corner. Four of the fourteen controls match: the two that
matched before the repairs, and the two flat rectangles.

Four pages of wider straight paths were read with the painter drawn at
four times as well (the line at width 3, the triangle at width 10 under
the uniform scale, the two subpaths at width 3 under the non-uniform
scale and the acute corner at width 10 under the skew; 1,152 rows): 688
match, 406 differ at bitmap scale alone, and 58 differ at both, all of
them square dots (inside at most 6), round caps (edge 17 and 18 of 16) or
the pattern [0.25, 0.5] (edge 13 to 29).

The wider quadratics and cubics differ as their strokes without dashes
do. For the family's quadratic and cubic at widths 3 and 10, unscaled and
under the skew, the stroke without dashes and the row of one long dash
give the same reading in all eight pairs, to the worst pixel: at bitmap
scale every one differs (edge maxima 18 to 100), and at four times six of
the eight still do (19 to 37 of 16; the cubic of width 10 under the skew
by a signed area of 186 over 126). The class is the curve's stroke outline
and the browser's sampling, not where the dashes are cut. On the page of
the quadratic at width 3, unscaled, 186 of the 273 differing rows agree at
four times and the rest differ there by a median of 17 of 16.

A path's stroke of width 1, unscaled, is drawn by the browser without
joins, with dashes or without: the dashed `strokeRect` controls, a
rectangle path and a polyline of two segments each differ at their corner
pixels alone, 64 against 0. `strokeRect` without dashes keeps its corners
in both, and at width 0.5 the difference is 16, inside the edge band. At
width 0.25 the finer reference is itself a stroke of one device pixel:
6,793 of the 8,608 differing rows of that width fail the finer shape
alone. This is the stroke's, not the dash's, and is not repaired here.

Bounds, as the browser draws them at that build and as the painter does:

| Case | Browser | Painter |
|---|---|---|
| [0.001, 0.001] along a line a million units long | the visible part, alpha 0 to 17 where half coverage is 128 | refuses the callback (`setLineDash stroke complexity`) before the first cut |
| The same along a bent path | the stroke whole, undashed | refuses, as above |
| A thousand lengths, with an offset of 2^1000 | the pattern, from the offset in single precision | the same pixels |
| An offset of 16777217.5 under [6, 3] | as an offset of 3 | the same pixels |
| Lengths whose sum is zero or infinite in single precision ([1e-46, 1e-46]; [3, 3e38, 3, 3e38]) | the stroke whole, undashed | the same pixels |
| [1, 1] under a horizontal scale of 1/16, width 4 | alpha 95 at bitmap scale, 110 at four times | alpha 128, half of each pixel; fails the finer shape alone |

### Bounds from the recorded maxima


The 43 gallery cases include 28 generated strokes. The witness table beside
the ledger records the largest observed discrepancy for each of the 30
differing cases. An interior pixel of these single opaque strokes can only
be clear or the full stroke colour. Each of its four neighbours must also
be clear or full. This recovers signed witnesses from the stored maxima.
Reject a candidate if any of the five readbacks is farther from both
colours than the global maximum. Apply the interior maximum and the count
over two to the centre. Earlier pixels must have deltas below the first
maximum. In three rows these bounds leave one possible first failure.
For `dash/06` only a maximum can fail, so its first location is known,
with either sign possible. Six more rows have a unique interior maximum.

The two 4× columns redraw the shape at four times the scale and reduce
it to 64 × 64. One uses the finer dash measure and the other holds the
original measure fixed. At the worst fine pixels in `quadratic-odd` and
`dash-range/06`, refining the measure alone changes alpha from 103 to 72
and from 138 to 214. Their recorded fine deltas are 38 and 83. A comparison
at four times the scale changes where the dashes end.

For the square dots of `dash/03`, `09`, `15` and `dash/zero-on-square`,
intersect the authored squares with each of four evenly spaced horizontal
lines through each pixel. Take the union of the horizontal intervals,
average their lengths and truncate to 256 steps saturated at 255. This
reproduces all four recorded peak locations and deltas. At those pixels the
sampled alpha is 64, 184, 128 and 255. The integrated painter alpha is 37,
141, 96 and 229. Other edge counts differ. The gallery prints the signed
values from the actual capture for each failing dash case.

The authored alpha interval and whole-bitmap error columns bound coverage from the authored straight subpaths for
all 4,096 pixels in each of sixteen cases. Walk the Euclidean segment
lengths from the authored offset. For ten strokes of dots, cut every pixel
into 2,048 horizontal strips. For each square or ellipse, intersect the
strip's horizontal sections to get an inner interval and take their union
to get an outer interval. Union the caps' inner and outer intervals
separately, clip to the pixel and sum strip areas. For the six strokes with
positive-length dashes, form segment rectangles, caps and joins. Bound a
round sector by chords and their endpoint tangents at angles at most π/64
apart. Integrate the union of each set of polygons by horizontal slices
split at vertices, edge intersections and pixel boundaries. Between those
ordinates the covered width is linear. Apply the authored opaque colour to
both area bounds. The table gives the largest possible channel error over
the bitmap, rounded up.

All five square-dot bitmaps agree with the area bounds within one step.
The interior maxima of `dash/03`, `09`, `15` and `dash/zero-on-square`
are 7, 32, 28 and 26. At the first failing pixel of `09`, the overlap is
31.6283 alpha steps, the painter gives 32 and the ledger requires 0.
At (16,35) in `dash-range/02` the ideal square fills the pixel, the
painter gives the full stroke colour, and a channel differs by 77. Even
the edge allowance of 48 would require moving that channel by 29. These
five rows cannot meet both the polygon area bound and the gallery rule.
For `dash-range/08` the same conflict occurs on a square-ended stroke of a
rectangle. Its coverage at (8,45) is 154.375 steps and the painter gives
154. The recorded channel delta is 90. Joining the last dash to the first
at the exact seam would instead change (11,10) by 255, while the finer
shape already matches. The rule and ledger retain these differences.

For each of the nine conic rows, replaying its cubic control points through
public `bezierCurveTo` calls, with explicit straight segments and closes,
reproduces the entire original list. The table gives the number of cubics
and the identical byte count. The record carries neither the authored conic
nor the weight that distinguishes it from this polynomial curve.

For each of the five quadratic and cubic rows, cut the authored polynomial
at three sets of distances: the recorded chord rule at bitmap scale, the
same rule at four times the scale, and a dense length estimate from 32,768
chords. On each interval evaluate the polynomial and its analytic unit
normal at 192 subdivisions, add the caps, transform the outline and
integrate its polygon union inside the reported pixel. Doubling from 96
subdivisions changes these estimates by less than 0.006 alpha step. The
curved bitmap peaks in `cubic-scaled-negative-offset` and `dash-range/01`
stay at 189.01 and 128.83 under all three measures. `dash-range/11` spans
204.41 to 207.60. Their ledger deltas of 66, 51 and 60 exceed these changes
in phase. At the two finer-shape peaks the scale of the measure changes
the predicted coverage by 31.06 and 75.51 steps. For `dash-range/06` the
dense estimate is 219.44. The ledger admits browser alpha 53 or 219.

### The family

For the full dash family, give the gallery a new output file.

```sh
EXACT_PAINTER_DASH_READINGS=target/dash-readings.tsv cargo test --offline --manifest-path canvas-painter/checks/Cargo.toml --test canvas_browser browser_canvas_ledger -- --ignored --exact --nocapture
```

Use a fresh filename for each reading. The 69,120 combinations cross eight
patterns, four offsets, three caps, three joins, twelve paths, four widths
and five matrices. Each page keeps path, matrix and width fixed. Fourteen
controls exercise invalid patterns, endpoints, signed and flat rectangles, a change
of matrix at stroke time, dashes below one device pixel and an arc with the
same recording as an explicit cubic. The recorder and pixel comparisons
are the gallery's. Each output row includes the usual ledger columns and
the first pixel beyond its allowance, with premultiplied RGBA values in
painter and browser order. An area-only failure carries its signed area and
allowance. The subpixel control also records alpha at (32,16).
