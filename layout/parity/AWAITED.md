# Generated layout parity awaiting support

The full replay compares the case names in `ledger.tsv` with the case names
that match. New matches require a refresh. Run `EXACT_LAYOUT_PARITY_REFRESH=1
cargo test --release -p exact-layout-parity --test parity recorded_geometry_full
-- --exact` to update the ledger after an intended change. A lost match is
refused by name before the refresh writes the ledger.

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

The recorded grid text overflow case uses a kernel content width of 100 px inside a 200 px scroll container. The browser scroll area includes the scrollport, so the fragment's scroll geometry reports 200 px. The source assertion and the browser scroll area describe different fields.

## Gross transitions by repair

Each line counts rows whose state changed against the ledger before that repair.

- Flex lines stretch hypothetical cross sizes; block alignment moves the whole flow: 7 differs → partial, 2 differs → unsupported.
- Flex static alignment uses final size; authored percentages round once: 2 differs → partial, 24 differs → unsupported (16 multicolumn, 6 scroll container and 2 button content refusals reached first).
- Flex publishes positioned descendants' overflow in its containing block: 13 differs → unsupported, 7 unsupported → differs.
- Measured leaves in block flow, one replaced classification: 15 differs → partial.
- Standalone flex resolves its absolute descendants: 2 differs → matched.
- Scroll containers publish padding-origin overflow and honour gutters: 444 unsupported → differs, 19 unsupported → partial.
- Unreachable positioned boxes leave scroll geometry unchanged: 4 differs → unsupported.
- Scroll container rows require scroll geometry; generated worlds compare exactly: 48 matched → partial (a scroll container's scrollport and extents are unrecorded in its browser capture), 116 unsupported → differs (a turn within the former 0.01 px tolerance now differs: 69 on a frame field, 47 on a scrollport field).
- A replaced absolutely positioned box keeps its natural size between opposing insets: 17 differs → partial.
- Buttons are laid out in every context with automatic sizes and synthesized baselines: 137 unsupported (`button-content-layout`) → partial, 114 → differs, 151 unsupported (`multicol`) → differs (worlds whose button turns now run).
- Block and positioned inline alignment: 146 unsupported (`justify-items-from-style`) → matched, 49 → partial.
- The standard clamp is refused by key and a button whose content forms lines as `button-text-font`: against `main`, 116 unsupported → differs (button turns of kernel worlds), of which 88 → departs by their browser pages and 4 → unsupported by another key once the wrapped root's margin is lifted; 137 unsupported (`button-content-layout`) → partial, 10 → unsupported (`button-text-font`), 81 → unsupported (`multicol`), 48 → unsupported (`line-clamp`).

## Balanced lines with equal squared slack

The `fit-predicate-modes` controls (`layout/corpus/src/controls/every_solver.rs`) balance five 20 px words at 10 px Ahem into three lines in a 50 px offer, at two units over, at and one unit under. Three balances have equal squared slack. The pinned browser lays out `XX XX / XX / XX XX`, with the short line in the middle; the engine's balancer keeps the first optimum it reaches, `XX / XX XX / XX XX`. Both modes agree on fit at every offer of the family (a line one unit over its offer fits, two units over does not). The three controls are named in the test and await a tie rule taken from the browser's balancer.

## A cleared box's adjoining child

The `cleared-nested-negative-descendant` controls (`layout/corpus/src/controls/clearance_nested.rs`) put a block with `clear` below a 143 px float, a child with no padding or border inside it, and a grandchild with a negative top margin. With 7 px padding on the cleared box and a margin of −97 or −179 px, the pinned browser places the grandchild at the float's edge (143 px) and leaves the child at the cleared box's content edge (150 px), 12 px tall; the engine places both at 143 px. The eight controls (two directions, two prior heights, two margins) are named in the test. Every grandchild that stays below the floor keeps its margin in both.

## A flex item's bars after an outer scroller gains one

The `scrollbar-offer-change` controls put an `overflow: auto` item, 50 px tall with 80 px of content, in a grid or flex container inside a 100 px `overflow: auto` scroller that overflows. Both scrollers gain a vertical bar in the first round; the outer gutter then narrows the item. The pinned browser keeps the item's bars as its first layout chose them: no horizontal bar, even where its content now overflows its narrower scrollport. The ten grid controls match through the host's measured-item rule. In the five flex controls whose content overflows after narrowing, the host adds a horizontal bar, because a flex item is laid out rather than measured and the host has no measurement to keep. They are named in the test.

## Clamping, button contents, grid names and length math

- The pinned browser lays out the legacy clamp spelling and ignores the
  standard property. The generated family's legacy documents (437 of 500 in
  each half) match; its standard-spelling documents refuse by `line-clamp`.
  The recorded replay's `line-clamp` is the standard property (the copied
  kernel's paragraph clamp), which the browser ignores, so the replay refuses
  it by that key as the corpus does; no recorded case is laid out with a
  clamp.
- Buttons lay out by one rule in both writers (`button_fits`). The browser
  gives a button's content its control font, for text and for every line
  box's strut, so a button whose content forms lines refuses as
  `button-text-font` in both. (The web host resets a `Pressable`'s button
  with `all: unset`, so its text would inherit; the replay refuses it all
  the same until a corpus control lays out a text button.) Kernel-published
  worlds whose button turns hold only boxes now run those turns: against
  `main`, 116 rows reach a difference on such a turn.
- **Departures.** Each of those 116 first differing turns is drawn as a page
  (`suite/departures.rs`: the host's reset button, an `img` with no source
  for an image, the measurer's 0.6 em advance as integer-size Ahem with
  `-0.4em` letter spacing on a `1.2em` line, no scrollbars) and measured by
  the pinned browser: each element's `getBoundingClientRect()`, its scroll
  size (whole pixels) and its border widths, in the body of a page that
  loads the pinned Ahem with `margin: 0`. In 88 the browser gives the
  solver's value and not the recording's; `departures.tsv` holds each with
  its first difference, the browser's value and the page's digest, and the
  ledger counts them as `departs`, with a floor: a departure stays one or
  comes to match, and a case leaves the class when its page or first
  difference changes. Of the other 28 rows, 4 had the browser agreeing with
  the recording: an absolutely positioned child of a flex root that the
  replay wraps in the outer rectangle, with a top margin on the root, which
  collapses through the rectangle and carries the child's containing block
  down. The replay now lifts that margin onto the rectangle's origin
  (`random/0000010b` and `random/000001c3` then reach another refusal), and
  no other row changed. The remaining 24 stay `differs`: 11 are scroll sizes
  within the browser's whole-pixel rounding of both values, 4 are overflow
  origins the page does not read, and 9 give a third value.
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

The explicit suspended ceiling check counts 5,173 / 2,956 source lines in
`layout/api` (main 4,786), 4,341 / 2,401 in `layout/block` (main 3,744),
2,645 / 2,500 in `layout/flex`, 3,833 / 2,606 in `layout/grid` (main
3,622), 17,315 / 4,641 in `layout/corpus` (main 15,722), 1,926 / 408 in
`layout/columns` (main 1,921), and 5,900 / 4,122 in `text/engine`. The growth over main
is the comparison table and its hostile-input refusals, the clamp's search
and the button frame, block alignment, area names, and the corpus controls,
generators and rule seeds for them. LLP 1177.010 W2 suspends the ceiling verdict until M2.
