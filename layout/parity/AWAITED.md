# Generated layout parity awaiting support

The full replay compares the case names in `ledger.tsv` with the case names
that match. New matches require a refresh. Run `EXACT_LAYOUT_PARITY_REFRESH=1
cargo test --release -p exact-layout-parity --test parity recorded_geometry_full
-- --exact` to update the ledger after an intended change. A lost match is
refused by name before the refresh writes the ledger.

The `fields=` column keeps exact and recording-unit agreements even after the first disagreement.
Each run starts with a turn number, followed by comma-separated
`node[.record]=mask` entries. The hexadecimal mask follows the field order
in `tests/suite/agreements.rs`, pinned by an append-only prefix digest. Indices 0–63 hold binary32 equality. The corresponding indices 64–127 hold agreement with the nearest layout unit to an off-grid recording. Exact equality also satisfies a prior recording-unit bit. A vertical bar starts the next changed turn and `@N` includes the final turn N. Independently measured rectangles and derived wrapper rectangles have their own fields.
Frame presence, coordinates, scroll extents and ports, anonymous items,
individual column rectangles and lines, sampled sticky edges, host sizes and
paint probes have distinct fields. An omitted or refused field earns no bit.
Both replay and locked refresh report the turn, box, record and field lost.
Before the generated product-input replay the ledger held 7,906,862 exact agreements and 957,401 recording-unit agreements. It now holds 8,079,584 exact bits and 945,351 recording-unit bits. The exact-bit positions include 48,644 measured supersessions, whose precision is given by the corresponding observation. Every earlier protected field is present. An exact bit also satisfies an earlier recording-unit bit. In multicol/055 baseline turn 11, box 22 records a content width of 101.33333587646484 px. Moving the solver from 101.328125 to 101.34375 px loses the named recording-unit agreement while the first difference remains box 22 height. The earlier source comparison increased the block total from 2,274 to 3,732 fields and the replaced total from 323,483 to 339,168.

The source selects 701 block and replaced fixtures with an unrecorded rectangle coordinate or scrollport, zero additional fixtures. The originals cite browser versions 151 through 155. Version 156.0.8078.4 recaptures them. Direct comparison covers 7,527 rectangle fields, including all 7,291 literal Rust-port fields, and 12 scroll extents rounded to the integer getters. The four zoom matches include embedded-frame sizing and border snapping in the test adapter.

## Block and replaced documents at the source comparison

The first table gives the census before the field floor and repairs. The source bar counts each fixture or generated mode once. The copied kernel passes all 100 browser integration tests. A partial can pass every source assertion while lacking evidence of a complete layout. The 209 block fixtures all pass their recorded fields. Of 615 replaced fixtures, 611 pass every asserted field and four refuse zoom. The other 274 replaced rows compare whole generated worlds.

| Context | Source bar | Copied kernel¹ | Matched | Differs | Unsupported | Partial | Derived | Unit | Departs | Recording |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| Block | 209 | 209 | 123 | 0 | 0 | 86 | 0 | 0 | 0 | 0 |
| Replaced | 889 | 889 | 0 | 76 | 6 | 611 | 0 | 0 | 189 | 7 |
| Inline text | 12 | 12 | 5 | 0 | 0 | 7 | 0 | 0 | 0 | 0 |
| Absolute or fixed | 842 | 842 | 300 | 21 | 0 | 488 | 0 | 0 | 33 | 0 |
| Sticky | 18 | 18 | 11 | 0 | 0 | 7 | 0 | 0 | 0 | 0 |
| Columns | 1397 | 1397 | 98 | 492 | 23 | 23 | 0 | 0 | 753 | 8 |
| Control | 2831 | 2827 | 4 | 339 | 266 | 165 | 1208 | 0 | 837 | 12 |
| Paint | 23 | 23 | 0 | 0 | 0 | 23 | 0 | 0 | 0 | 0 |
| Flex | 1092 | 1092 | 744 | 8 | 0 | 318 | 0 | 0 | 22 | 0 |
| Grid | 390 | 390 | 172 | 0 | 0 | 217 | 0 | 0 | 1 | 0 |

¹ The copied kernel produces the generated reference. Its own incremental equality comparison retains four differences in the control context, both modes of multicolumn seeds 138 and 291. Its source test expects those four differences. The other contexts have none.

The groups below cover every partial, unsupported and differing block or replaced document at census. The shortest witness minimizes box count, then total bytes of declarations and text. Generated names give the family, hexadecimal seed and mode (B for baseline, G for geometry). The input at the disputed turn is in `attribution-inputs.tsv`; the two measured comparisons and the first disputed value are in `attribution.tsv`. A “neither” control disagrees with each candidate. The table names its first measured solver disagreement where the recording’s first disputed field alone cannot establish a solver cause.

| Context and first field | Cause or first measured solver disagreement | Count | Shortest document | Members |
|---|---|---:|---|---|
| block, unrecorded frame | Source omits the enclosing frame | 83 | `browser_zoom.rs/19/5` | All block partials first missing this field |
| block, scrollport | Source records rectangles but omits the port | 3 | `browser_block_justify.tsv/Chrome 151 block justify child overflow:hidden` | All block partials first missing this field |
| replaced, unrecorded frame | Source omits the enclosing frame | 611 | `browser_replaced.rs/428/canvas bare` | All replaced partials first missing this field |
| replaced, content-height | both values of the differing scroll size fall in the browser's whole-pixel window | 19 | `multicol/04f B` | multicol/04f B, multicol/11f B, multicol/11f G, multicol/1cc B, multicol/1cc G, multicol/1d4 B, multicol/1d4 G, random/005 B, random/041 B, random/041 G, random/0a7 B, random/0a7 G, random/120 G, random/137 B, random/137 G, random/1a0 B, random/1a0 G, random/1fd B, random/1fd G |
| replaced, content-width | both values of the differing scroll size fall in the browser's whole-pixel window | 19 | `random/0eb G` | multicol/02c B, multicol/02c G, multicol/05d B, multicol/05d G, multicol/05e B, multicol/05e G, multicol/06f G, multicol/0d3 B, multicol/0d3 G, multicol/134 B, multicol/134 G, random/020 B, random/020 G, random/0eb B, random/0eb G, random/157 B, random/157 G, random/1d9 B, random/1d9 G |
| replaced, content-width | Neither, height | 7 | `multicol/1d0 G` | multicol/0d1 B, multicol/0d1 G, multicol/1d0 B, multicol/1d0 G, multicol/1f6 B, multicol/1f6 G, random/174 G |
| replaced, content-width | Neither, fragments | 4 | `random/140 G` | multicol/140 B, multicol/140 G, random/140 B, random/140 G |
| replaced, height | Neither, height | 4 | `multicol/055 B` | multicol/055 B, multicol/055 G, random/1f6 B, random/1f6 G |
| replaced, scrollport height | Neither, height | 4 | `multicol/106 G` | multicol/062 B, multicol/062 G, multicol/106 B, multicol/106 G |
| replaced, refusal | zoom | 4 | `browser_zoom.rs/19/3` | browser_zoom.rs/19/1, browser_zoom.rs/19/2, browser_zoom.rs/19/3, browser_zoom.rs/19/4 |
| replaced, content-height | Neither, height | 3 | `random/1d4 B` | multicol/1e0 B, multicol/1e0 G, random/1d4 B |
| replaced, content-width | Neither, content-width | 2 | `random/0f9 G` | random/0f9 B, random/0f9 G |
| replaced, content-width | Neither, fragment 0 height | 2 | `multicol/057 G` | multicol/057 B, multicol/057 G |
| replaced, overflow x | Neither, content-width | 2 | `multicol/0f9 G` | multicol/0f9 B, multicol/0f9 G |
| replaced, overflow x | Neither, height | 2 | `multicol/1b2 G` | multicol/1b2 B, multicol/1b2 G |
| replaced, refusal | positioned subtree in fragmented flow | 2 | `multicol/1d9 G` | multicol/1d9 B, multicol/1d9 G |
| replaced, scrollport height | Neither, content-height | 2 | `multicol/1ec G` | multicol/1ec B, multicol/1ec G |
| replaced, x | a box with no client rectangle, whose position the page does not read | 2 | `multicol/0e4 G` | multicol/0e4 B, multicol/0e4 G |
| replaced, x | Neither, content-height | 2 | `multicol/115 G` | multicol/115 B, multicol/115 G |
| replaced, y | Neither, height | 2 | `multicol/048 G` | multicol/048 B, multicol/048 G |

The 701 named rows of `fixture-geometry.tsv` enumerate the incomplete fixture groups and the four zoom refusals. The three missing-port names are the block-justify child with `overflow:hidden` and both root modes of `browser_containing_block.tsv/ratio inline limits block;overflow:hidden`. Removing those three and the four zoom refusals leaves exactly the 83 block and 611 replaced missing-frame rows under the context order below.

### Source comparisons before the product-form reread

| Context | Source bar | Copied kernel | Matched | Differs | Unsupported | Partial | Derived | Unit | Departs | Recording |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| Block | 209 | 209 | 209 | 0 | 0 | 0 | 0 | 0 | 0 | 0 |
| Replaced | 889 | 889 | 615 | 33 | 2 | 0 | 0 | 0 | 233 | 6 |
| Inline text | 12 | 12 | 5 | 0 | 0 | 7 | 0 | 0 | 0 | 0 |
| Absolute or fixed | 840 | 840 | 300 | 6 | 0 | 488 | 0 | 0 | 46 | 0 |
| Sticky | 18 | 18 | 11 | 0 | 0 | 7 | 0 | 0 | 0 | 0 |
| Columns | 1399 | 1399 | 98 | 270 | 23 | 23 | 0 | 0 | 975 | 10 |
| Control | 2829 | 2825 | 4 | 126 | 267 | 165 | 1208 | 0 | 1049 | 10 |
| Paint | 23 | 23 | 0 | 0 | 0 | 23 | 0 | 0 | 0 | 0 |
| Flex | 1094 | 1094 | 744 | 2 | 0 | 318 | 0 | 0 | 30 | 0 |
| Grid | 390 | 390 | 172 | 0 | 0 | 217 | 0 | 0 | 1 | 0 |

The pinned browser supplies the missing geometry for 86 block and 611 replaced fixtures. Each text-free document has its own viewport. The reading includes every single-fragment border rectangle (CSSOM View §6) and each scroll container's padding box and integer scroll extents (CSS Overflow 3 §2.2). Native elements keep their tag, natural dimensions and SVG view box. A source popover opens in the top layer. The page checks image decoding, fragment count and client sizes. `fixture-geometry.tsv` binds each reading to its input and the measuring scripts. The original source assertions and the measured fields must both agree. All 209 block documents meet the bar by name. All 615 replaced source fixtures match. The embedded viewport uses its local zoom for pixel lengths, including the pixel terms of calculations and the CSS Images 3 §5.2 default object size. Percentage lengths retain the containing block as their basis. A 400 px width at 1.5 measures 600 px; 100% in the same offer measures 400 px. At 2, the default frame measures 600 × 300 px and a 100 px content width with 10 px start padding measures 220 px. The 233 browser departures and 41 outstanding names are generated worlds. Of the latter, 33 differ, two refuse and six compare only to the recording. The per-world controls are in `attribution.tsv`, `departures.tsv` and `clamp-verdicts.tsv`.

For ten generated turns, the far border of a direct child gives an exact positive scroll end. The measured border and the padding box form the lower bound. Clipped content stops at its border. The original integer getter bounds each visible child's propagated content to within half a pixel. An end beyond the port at which the lower and upper bounds coincide distinguishes the recording and solver under CSS Overflow 3 §2.2. The table gives the child that reaches each end. All ten original pinned-face measurements already agreed with the solver on every comparable field. The checked-in square-face control independently reproduces their complete original comparisons. The text advance control compares the original DOM getter at both advances. Under the scroll-size rule the recording and the solver read the same whole pixel at each of the 40 departing rows whose first field was a measured scroll end; all 40 still depart, at a later field.

| World and mode | Turn | Child | Getter | Scroll end (px) |
|---|---:|---:|---:|---:|
| multicol/04f B | 16 | 13 | 133 | 133.390625 |
| multicol/06f G | 7 | 5 | 235 | 235.015625 |
| multicol/0d3 B, G | 12 | 10 | 178 | 177.8125 |
| multicol/1d4 B, G | 10 | 14 | 33 | 33.1875 |
| random/137 B, G | 20 | 2 | 813 | 812.875 |
| random/1fd B, G | 5 | 4 | 688 | 688.390625 |

Nine further turns have a measured positive-area border beyond the recording's scroll end. The row carries both observations. The solver must reach the border and round to the DOM getter. A recording within half a layout unit of its nearest border value retains the recording-unit allowance. The other content can extend past the witness, so the border supplies a minimum.

| World and mode | Turn | Child | Getter | Scroll end at least (px) |
|---|---:|---:|---:|---:|
| multicol/05d B, G | 26 | 27 | 191 | 190.8125 |
| random/005 B | 27 | 16 | 59 | 59.328125 |
| random/041 B, G | 10 | 3 | 482 | 482.109375 |
| random/157 B, G | 4 | 18 | 96 | 96.015625 |
| random/1d9 B, G | 0 | 20 | 248 | 248.015625 |

An undecorated inline around one unbreakable word measures its right edge (CSS 2 §9.4.2). The page must retain every original rectangle, scroll reading, offset and fragment. Both modes of multicol/02c, turn 9, have “northbound” 72.015625 px wide in box 24. Its inline end reaches 52.015625 px inside the scroller and the getter reads 52. Both modes of multicol/05e and multicol/134 have “Caltrain” 76.8125 px wide at 16 px. The words of boxes 32 and 8 reach 85.8125 and 76.8125 px respectively, with getters 86 and 77. All three controls reproduce the original complete comparisons with the checked-in square face. Independent pinned-face width readings for the same words and sizes are box 16 of multicol/185 turn 4 and box 36 of random/0e8 turn 26 in `attribution.tsv`.

In both modes of random/020, turn 19, box 32 has a 36 px flex item containing the word “train”. An undecorated item replaces the anonymous text item (CSS Flexbox §4); an inline inside it measures 48.015625 px. With 1 px of start padding the word reaches 49.015625 px. The original source gives exactly 49 px. Box 26 in random/0eb, turn 10, independently records the same pinned-face word width. Both text advances retain their original complete page comparisons.

Eleven scroll extents have a leaf that can move independently. Relative positioning preserves its flow space (CSS 2 §9.4.3); an absolute leaf moves by its start margin (CSS 2 §§10.3.7, 10.6.4). The browser reads the page at each of 129 offsets from −1 to +1 px. The leaf alone changes coordinates. The negative control lowers the integer getter by one, excluding a stationary end in the original rounding interval. The positive transition fixes the end to one layout unit. A missing step, a second moving box or any change to an unrelated extent rejects the control.

| World and mode | Turn | Leaf | Getter | Scroll end (px) |
|---|---:|---:|---:|---:|
| multicol/11f B, G | 6 | 17 | 196 | 195.625 |
| multicol/1cc B, G | 18 | 9 | 66 | 66.109375 |
| random/0a7 B, G | 9 | 28 | 198 | 198.21875 |
| random/0eb B, G | 10 | 25 | 62 | 62.015625 |
| random/120 G | 0 | 21 | 544 | 543.890625 |
| random/1a0 B, G | 22 | 5 | 557 | 556.578125 |

For the signed offsets, the original pinned-face page and its 1em text comparison are preserved in the attribution record. The independent square-face replay maps the ASCII digits and colon to its existing one-em square, keeping each original code point and its line-breaking class. Its original comparisons in both advances reproduce all eleven stored pinned-face rows. The hourly reader repeats the offsets with the pinned face.

CSS 2 §9.2.4 suppresses the entire hidden subtree. The source still publishes zero-size node records at the parent's unfragmented origin. A root column's completed layout owns its unbroken block tree. At multicol/0e4 turn 4 in both modes, box 18 is painted at (164, 42.5); its hidden child 27 keeps (0, 73.5). The next difference is box 4's horizontal extent. Its word reaches 96.015625 px in both controls; the source gives 95.99999237060547 px. The 16 px word width is also recorded on box 33 in random/111 B, turn 33. Both modes of multicol/06c move to a measured 30.359375 px width of box 9 in the control context. There are 839 control departures, 336 differences and 267 refusals. The hidden-origin difference at multicol/0d8 B turn 18 resolves, leaving a separate unsupported turn. The historical comparison checks that the box has no browser rectangle, its parent is at the previously published coordinate and its current coordinate agrees with the recorded value to the nearest layout unit. It checks every observable solver field on that page. A partial fixture can clear an earlier source discrepancy only when the original field and value are still present and that field now agrees exactly.

All 274 generated replaced modes include a recorded binary32 field that differs even from the nearest 1/64 px value under the source's binary32 equality. To check a mode, read the six fields of each box from its rehydrated reference and compare each value with `round(value × 64) / 64`. The 615 source fixtures are therefore the strict whole-document match ceiling for this context. Every further name needs a browser departure. The field floor limits which departures can be established on the currently disputed turn. In both modes of multicol/055, turn 11, the copied kernel and the new solver give box 6 a height of 24 px. The pinned browser gives it 72 px with the unprefixed integer line limit. Switching to 72 px would lose that protected field. In the one-field seed, changing only box 6 from 24 to 25 px leaves box 22 as the first difference. The full replay refuses multicol/055 B, turn 11, box 6 height. On the same turn the recording gives box 22 a height of 28.80000114440918 px, between two representable layout units. The browser gives it 28.8125 px. Exact agreement with every recorded field and complete agreement with the browser are therefore both unavailable under the field floor for these two names. The current recording-only controls below are bound to their turns in `clamp-verdicts.tsv`.

### Replaced departures before the product-form reread

All 233 replaced departures have world names of the form `layout_equality/size_cache.rs/{family}/{seed}/{mode}`. Pad the hexadecimal seed to eight digits. Each name identifies its first differing turn and field, browser value, reading and page digest in `departures.tsv`. The same name in `attribution.tsv` gives the whole-page comparison and the independent text-advance control.

| Family | Mode | Names | Hexadecimal seeds |
|---|---|---:|---|
| multicol | baseline and geometry | 126 | 007, 008, 013, 017, 02c, 044, 046, 05d, 05e, 069, 06f, 070, 079, 09d, 09f, 0b0, 0b2, 0b5, 0b9, 0c6, 0c8, 0d3, 0db, 0e1, 0e2, 0e4, 0eb, 0f5, 105, 111, 112, 116, 11f, 120, 122, 126, 134, 14b, 154, 155, 156, 157, 15a, 166, 16b, 174, 176, 17e, 18c, 18d, 199, 19a, 19d, 1a2, 1ab, 1ac, 1af, 1c8, 1c9, 1cc, 1d4, 1f7, 1fa |
| multicol | baseline | 1 | 04f |
| multicol | geometry | 2 | 090, 14f |
| random | baseline and geometry | 102 | 005, 006, 013, 014, 017, 020, 026, 02c, 03e, 041, 044, 053, 05e, 062, 069, 06e, 06f, 091, 094, 09f, 0a2, 0a7, 0b9, 0c8, 0db, 0eb, 0ff, 111, 120, 125, 126, 137, 13b, 151, 154, 157, 15a, 166, 16b, 176, 17d, 189, 19a, 19f, 1a0, 1a2, 1b3, 1bf, 1d9, 1eb, 1fd |
| random | geometry | 2 | 012, 1d4 |

### Replaced paragraph and column measurements

The kernel web renderer projects a positive block line limit as a vertical legacy box with hidden overflow. The original generated pages used the bare integer CSS declaration. The historical legacy controls supplied all four declarations. The product skips the limit on a paragraph that is itself flex, grid or scrolling. In multicol/1e0 the flex paragraph keeps its three browser lines and measures 51.21875 px. In multicol/055 the web paragraph has a 24 px border box and 72 px of scrollable content. Drawing the product CSS alone reconciled zero of the 26 original line-limit turns. Passing that CSS to block layout reconciles all 26. The mixed image controls also compare each text character after a leading image. An 11 px image and a 30 px text run fit with the shaped 10 px ellipsis at a width of 51 px. At 50 px the browser splits the selected text and the solver retains its named refusal. The paired drawings, original disputed turns and fractional extent controls are in `replaced-clamp-contexts.tsv`, `replaced-disputes.tsv` and `replaced-scroll-ends.tsv`.

All ten column disputes concern fragmentation. Each row represents baseline and geometry. The original and single-change controls in `replaced-columns.tsv` give the page digest, measured box, rectangles and remaining solver differences. CSS Fragmentation 3 §§3–5 and CSS Multicol 1 §7.1 govern the breaks.

| Documents | Measured turn | Fragmentation evidence |
|---|---:|---|
| multicol/057 B, G | 9 | Box 31's first fragment measures 70.5 px. The solver gives 61.5 px. Keeping the paragraph together or selecting sequential fill reconciles the page. |
| multicol/062 B, G | 11 | The root measures 112.5 px, the solver gives 118 px and the browser splits box 29. Clearing its break avoidance or its parent's top margin reconciles the page. |
| multicol/106 B, G | 10 | The balanced roots measure 88.203125 and 233.953125 px. Image 16 measures 101.328125 × 0 and 101.328125 × 54.5 px. Keeping row 4 together or selecting sequential fill reconciles both pages, including the image. Zeroing the image size leaves the fragmented anonymous paragraph unresolved. |
| multicol/140 B, G and random/140 B, G | 0 | The browser gives box 8 two rectangles. The solver gives one. Clearing the forced break on box 19 reconciles all four pages. |

### Measured paragraph and image contexts

The browser reproduces both draws of all 576 pairs. The engine agrees on both draws of 404 pairs. `layout/corpus/src/controls/clamp-awaited.tsv` names each of the 172 differing pairs and the draw or draws that differ.

| Context | Pairs | Awaited behaviour |
|---|---:|---|
| Column box | 64 | The column solver refuses the container’s own inline content on both draws. Lay out its text and image in the columns and measure the following edge. |
| Flex box | 40 | The limited and control draws use the same flex page, with no clamp. Resolve the anonymous text and image items into the container’s single rectangle. |
| Grid box | 40 | The limited and control draws use the same grid page, with no clamp. Resolve the anonymous text and image items into the container’s single rectangle. |
| Inside columns | 16 | An inline image following the paragraph forms anonymous inline content in the outer columns. Both draws refuse the multicolumn container’s own text. |
| Float | 12 | Four limited draws refuse a leading image on the clamp line beside a float. On eight visible-overflow draws the float escapes the legacy box’s formatting context and shifts the following image 14 px to the right. |

### Replaced source bar with the product input

Keep the original 889 document names when comparing repairs. All 615 literal replaced fixtures match. Of the 274 generated modes, 266 have a first-turn browser departure, six differ and two refuse. This gives **881/889** on the first differing turn. A document also has to answer its original measured dispute and protect every published turn when switching its native input. Of the 274 modes, 256 meet all three conditions. The resulting document bar is **871/889**. All **209/209** block documents match.

| Documents outside the 871 | Modes | Evidence |
|---|---:|---|
| multicol/057, 062, 106, 140 and random/140, B and G | 10 | The original column turns still differ. Both 057 modes now depart at turn 8. Their turn 9 fragmentation evidence still counts against the document. |
| multicol/013 B and G | 2 | Turn 8, box 11. The recording and browser give one rectangle of height 340.796875 px. The retained solver gives two and a first height of 322.453125 px. The product-input candidate refuses the leading margin and populated monolithic box across the column end. |
| multicol/174 B and G | 2 | Turns 6, 7, 23, 24 and 25. The product input needs an anonymous flex paragraph fragmented across a column break. The refusal would remove protected observations. |
| random/120 B and G | 2 | Turns 1–4. A hidden control has no measurable position. For example, on baseline turn 1, box 5 would move from x = 285.5 to 272.71875 px. R2 retains the original publication. |
| multicol/1d9 B and G | 2 | All 31 turns per mode refuse a positioned subtree in fragmented flow. Both roots measure 113 × 189.5 px on turn 1. |

All generated families use the product declarations for both sides of their browser comparison. On 790 turns in 163 documents, an independent replay also preserves the source geometry because the product input would lose an agreement without a contradictory measurement. The original replaced group contributes 22 turns in eight modes and 492 of the 10,816 pending fields. Both modes of multicol/013 refuse at turn 8 and depart on a later measured turn. The earlier kernel geometry remains protected on the kernel input. The first-turn replaced context contains 887 documents, with 615 matches, 264 departures, six differences and two refusals.

All six earlier recording-only modes now depart on the pinned measurements. They are multicol/1f1, random/055 and random/174, each in baseline and geometry. Of the previous 37 modes whose protected fields contradicted the old page, all 37 have a stored supersession on some turn. On their original disputed turns, 96 supersessions in 29 modes follow the product-form readings. The other eight retain the cited column disputes.

A supersession protects the browser reading at its measured precision. The original 2,288 observations in 126 documents comprise 1,437 exact readings and 851 measured lower bounds. Of 948 original getters, 118 now have an exact end and 830 have a lower bound. Line-end rows name their matching control digest in `replaced-scroll-ends.tsv`. An exact row pins the measured value. A bounding row protects the measured minimum and the integer getter. The replay admits each layout unit at or above the minimum with that getter. An integer row stores only the getter and accepts each layout value with that getter. A measured edge or line end can supplement the getter on the same pinned page, turn, box and field. A later bound must preserve the getter and meet the previous minimum. A different integer or a weaker witness loses the protected measurement.

Across all families, `protected-measurements.tsv` contains 31,695 exact readings, 16,923 bounding readings, 22 scroll-size getters and four minimum-offset getters in 1,458 documents. Each entry names its source value, box, record, field, turn, page, reading and browser version. The 5,812 getters supplemented by a measured bound retain the same allowed layout units because the getter already implies that minimum. On multicol/1ec G turn 16, box 20 has a measured minimum of 220.40625 px and a getter of 220. A height of 220.421875 px satisfies both. On multicol/046 G turn 20, box 32’s stored end is 30.5625 px, above the source 30.5, with a getter of 31. The blocking unit checks the table, field masks, ledger mirror and precision seeds. The hourly full replay binds every row to the engine through `enforce`. Enforcing the original 126 documents alone took 0.74 s against the blocking budget of 0.50 s. The gate has no pinned browser, so the hourly `recapture_superseded_fields` binds each row to its measured page and controls.

| Whole ledger (7,703 documents) | Matched | Differs | Unsupported | Partial | Derived | Unit | Departs | Recording |
|---|---:|---:|---:|---:|---:|---:|---:|---:|
| Original replaced study, before | 2,158 | 437 | 292 | 1,248 | 1,208 | 0 | 2,334 | 26 |
| Original replaced study, after | 2,158 | 412 | 292 | 1,248 | 1,208 | 0 | 2,365 | 20 |
| With the flex source recapture | 2,476 | 412 | 292 | 930 | 1,208 | 0 | 2,365 | 20 |
| All generated product inputs | 2,476 | 130 | 288 | 930 | 1,208 | 0 | 2,671 | 0 |

The original replaced study changed 35 classes. Names expand to `layout_equality/size_cache.rs/{family}/{eight-digit hexadecimal seed}/{mode}`. B and G denote baseline and geometry. R3 supplies the product page, R1 decides the publication, and R2 applies only where a protected field changes with a stored witness.

| Before → after | Modes | Rule | Documents |
|---|---:|---|---|
| Differs → departs | 25 | R1, R2, R3 | multicol/048, 055, 057, 0d1, 0f9, 115, 1b2, 1d0, 1ec, 1f6 B/G, random/0f9 and 1f6 B/G, random/1d4 B |
| Differs → departs | 2 | R1, R3 | multicol/1e0 B/G |
| Recording → departs | 6 | R1, R2, R3 | multicol/1f1 B/G, random/055 and 174 B/G |
| Departs → differs | 2 | R1, R3 | multicol/013 B/G |


### Documents reclassified by the flex recapture and the generated product inputs

The shared scroll-size rule also changes later turn digests in 23 generated documents. They are multicol/bb G and 187 B/G, panes/035, 040, 05d, 0b8, 0bb, 1ca and 1f0 B/G, and random/0bb and 1c3 B/G, 189 B and 1b5 G. Their first fields, classes and protected bits survive the move. The scroll-size section gives the 56 later turn outcomes.

The flex recapture changes the 318 partial fixtures. The product projection and measured supersessions change 311 generated documents. B and G stand for baseline and geometry. A seed denotes the full zero-padded hexadecimal name in its family. Re-reading the original supersessions at the browser’s precision alone changes zero classes.

| Previous → current class | Documents | Names |
|---|---:|---|
| departs → differs | 2 | panes B/G 17d |
| differs → departs | 36 | multicol B/G 02d, 034, 038, 05a, 081, 088, 098, 0ba, 0bf, 0f1, 0fa, 13a, 142, 148, 1b0, 1d6, 1da, 1e5 |
| differs → departs | 1 | multicol B 010 |
| differs → departs | 1 | multicol G 1e1 |
| differs → departs | 196 | panes B/G 005, 011, 012, 01c, 020, 022, 027, 028, 02c, 030, 037, 03a, 03c, 051, 057, 05c, 06c, 072, 073, 076, 07e, 07f, 082, 093, 09f, 0a5, 0a6, 0a9, 0ab, 0b0, 0b1, 0b4, 0ba, 0bb, 0c1, 0c3, 0c4, 0c9, 0cb, 0cc, 0d0, 0d1, 0d2, 0db, 0dc, 0e0, 0fa, 0fc, 0fe, 0ff, 102, 103, 104, 105, 108, 109, 10d, 10e, 111, 115, 11a, 12d, 134, 138, 139, 13b, 13d, 140, 142, 14e, 14f, 150, 155, 157, 15a, 15d, 170, 17e, 183, 189, 192, 197, 19c, 1a4, 1a6, 1aa, 1ae, 1c0, 1ce, 1d1, 1d6, 1da, 1dc, 1e5, 1ed, 1f5, 1f8, 1fb |
| differs → departs | 3 | panes B 079, 14a, 154 |
| differs → departs | 1 | panes G 0b6 |
| differs → departs | 38 | random B/G 027, 032, 038, 05a, 081, 0a1, 0ba, 0e2, 101, 13a, 155, 182, 1a6, 1b0, 1b7, 1c8, 1e5, 1e6, 1fa |
| differs → departs | 1 | random B 010 |
| differs → departs | 2 | random G 0a5, 108 |
| differs → departs | 6 | multicol B/G 013, 101, 106 |
| partial → matched | 318 | Every fixture name in `flex-geometry.tsv`. |
| recording → departs | 4 | multicol B/G 093, 182 |
| recording → departs | 1 | multicol G 010 |
| recording → departs | 2 | panes B/G 0f3 |
| recording → departs | 2 | panes B 0b6, 107 |
| recording → departs | 1 | panes G 052 |
| recording → departs | 6 | random B/G 02f, 0fd, 106 |
| recording → departs | 2 | random B 108, 1cb |
| recording → departs | 1 | random G 010 |
| recording → differs | 1 | panes G 107 |
| unsupported → departs | 4 | random B/G 093, 149 |

### Historical replaced modes below the source bar

The 45 documents at the 844/889 source comparison comprise 36 differences, two refusals and seven recording-only modes. A name expands to `layout_equality/size_cache.rs/{family}/{eight-digit hexadecimal seed}/{mode}`. B means baseline and G means geometry. A row shared by B and G has the same readings in both independent replays.

A departure (A) requires the pinned browser to distinguish the solver from the recording at the first differing field and agree with the solver everywhere comparable on that turn. B means the whole page agrees with the recording and C means both publications disagree with the browser. The tables give CSS pixels. A getter is the integer CSSOM scroll size, an offset is the minimum reachable integer scroll offset, and ≥ gives a measured lower bound on the scroll end.

| Original difference | Turn | Box and field | Recording | Solver | Browser | Class | Cause | Current protected field (solver → browser) |
|---|---|---|---|---|---|---|---|---|
| `multicol/048` B, G | 23 | #11 y | 231.1999969482422 | 231.1875 | 231.1875 | C | Paragraph #13 keeps 1 of 2 lines | #13 height, 27 → 51 |
| `multicol/055` B, G | 11 | #22 height | 28.80000114440918 | 28.8125 | 28.8125 | C | Paragraph #6 keeps 1 of 3 lines | #6 height, 24 → 72 |
| `multicol/057` B, G | 9 | #1 content-width | 166 | 171 | 171 (getter) | C | Fragmented paragraph #31 and line limit on #3 | #3 content-height, 22 → 31 |
| `multicol/062` B, G | 11 | #1 scrollport height | 49.33333206176758 | 118 | 112.5 | C | Balanced columns divide empty child #29 | #29 fragments, 1 → 2 |
| `multicol/0d1` B, G | 14 | #2 content-width | 112.98199462890625 | 113 | ≥113 (getter 113) | C | Paragraph #33 keeps 1 of 3 lines | #33 height, 14.40625 → 43.21875 |
| `multicol/0f9` B, G | 5 | #1 overflow x | 0 | -98.34375 | -98 (offset) | C | Paragraph #3 keeps 1 of 2 lines | #3 content-height, 33.5 → 38 |
| `multicol/106` B | 10 | #1 scrollport height | 173 | 79.078125 | 88.203125 | C | Image #16 has a 173 px top margin in divided row #4. Paragraph #3 keeps one line | #1 content-height, 173 → 88 |
| `multicol/106` G | 10 | #1 scrollport height | 173 | 79.078125 | 233.953125 | C | Image #16 has a 173 px top margin in divided row #4. Paragraph #3 keeps one line | #1 content-height, 173 → 234 |
| `multicol/115` B, G | 12 | #3 content-width | 103.99999237060547 | 104.015625 | ≥104.015625 (getter 104) | C | Paragraph #16 keeps 2 of 3 lines | #4 content-height, 29.75 → 42 |
| `multicol/140` B, G | 0 | #20 content-width | 37 | 23.5 | 24 (getter) | C | Forced column break on #19 inside row #10 | #8 fragments, 1 → 2 |
| `multicol/1b2` B, G | 27 | #15 overflow x | 0 | -11.296875 | -11 (offset) | C | Paragraph #35 keeps 2 of 3 lines | #35 height, 48 → 72 |
| `multicol/1d0` B, G | 25 | #1 content-width | 48.5 | 15.5 | 16 (getter) | C | Paragraph #35 keeps 1 of 3 lines | #35 height, 12 → 36 |
| `multicol/1e0` B, G | 19 | #1 content-height | 424.3999938964844 | 424.390625 | 424.390625 | C | Paragraph #30 keeps 2 of 3 lines | Required limit on #30 |
| `multicol/1ec` B, G | 16 | #3 scrollport height | 109.77999877929688 | 109.765625 | 109.765625 | C | Paragraph #28 keeps 1 of 2 lines | #28 height, 27.203125 → 46.40625 |
| `multicol/1f6` B, G | 5 | #7 content-width | 114.767822265625 | 114.78125 | 114.78125 | C | Paragraph #17 keeps 1 of 2 lines | #17 height, 24 → 48 |
| `random/0f9` B, G | 11 | #1 content-width | 70.39500427246094 | 31.5 | 32 (getter) | C | Paragraph #3 keeps 1 of 2 lines | #3 content-height, 33.5 → 38 |
| `random/140` B, G | 0 | #20 content-width | 37 | 23.5 | 24 (getter) | C | Forced column break on #19 inside row #10 | #8 fragments, 1 → 2 |
| `random/174` G | 15 | #10 content-width | 76.79999542236328 | 76.8125 | ≥76.8125 (getter 77) | C | Paragraph #34 keeps 1 of 4 lines | #34 height, 14.40625 → 57.625 |
| `random/1d4` B | 16 | #1 content-height | 426.6000061035156 | 631.59375 | 632 (getter) | C | Paragraph #17 keeps 1 of 2 lines | #17 height, 20.203125 → 39.40625 |
| `random/1f6` B, G | 5 | #2 height | 318.1999816894531 | 318.1875 | 318.1875 | C | Paragraph #17 keeps 1 of 2 lines | #17 height, 24 → 48 |

All 36 original differences are C. In 32, the first field favors the solver. Five word-end measurements and four signed-offset measurements distinguish nine of those fields even though the integer size on its own admits both answers. The four first fields with a third value are the two root scrollport heights in both modes of multicol/062 and multicol/106.

In 26 of the 36 documents, removing the specified integer limit in the solver restores all comparable browser fields on that turn. The recording requires the limit and the pinned browser ignores the unprefixed declaration (CSS Overflow 4 §5.1). On the two multicol/1e0 turns, for example, the positioned paragraph has a two-line limit. The solver gives it 36.8125 px. The browser draws three lines at 51.21875 px. The extra line accounts for the full height difference.

The 24 cases in `replaced-paragraph.tsv` vary the paragraph width, word count and integer line limit above a percentage-width image with a 61 px maximum (CSS Overflow 4 §5.1 and CSS 2 §9.4.1). Each pair records all three border rectangles with the unprefixed declaration and with the legacy clamp control. The solver with the recording’s line limit agrees with 19 of the 24 authored pages and all 24 legacy controls. Removing the limit agrees with all 24 authored pages. In the five binding cases the image starts higher and retains its width and height. For example, at a 37 px width and one kept line, a two-word paragraph places the 23.125 × 9.5 px image at 24 px. The authored page places the same image at 48 px. The replay seeds a dispute on each of the image’s width and vertical position. Only a position changed by restoring lines earns the recording-only verdict.

The other ten documents have differences in column fragmentation (CSS Fragmentation 3 §§3–5 and CSS Multicol 1 §7.1). In multicol/057, restoring the second line of #3 still leaves #31’s first fragment 61.5 px high against 70.5 px in the browser. Keeping #31 together or switching the container to sequential fill resolves that fragment discrepancy. In multicol/062 the browser splits #29, placing #6 at 5.5 px where the solver and recording give 0. Clearing #29’s break avoidance gives 49.34375 px for the root in both engines. Clearing its parent’s top margin instead gives 30 px in both. In multicol/106 both modes keep a protected root content height of 173 px. The browser reads 88 and 234 px. In both families’ 140 modes the solver and recording agree on a single frame for #8. The browser returns two. Clearing the forced break on #19 reconciles every measured field on all four pages. The whole-ledger comparison protects the original frame count.

| Original recording-only document | Turn | Box and field | Recording | Solver | Browser | Paragraph and lines, kept → restored | Field change (px) | Current protected field (solver → browser) |
|---|---|---|---|---|---|---|---|---|
| `multicol/1f1` B, G | 20 | #16 content-height | 214.125 | 214.109375 | 238 (getter) | #9: 2 → 3 | 24 | #9 height, 58 → 82 |
| `random/014` B, G | 10 | #6 content-width | 54 | 54.015625 | 57 (getter) | #16: 1 → 2 | 2.984375 | Departure (A) |
| `random/055` B, G | 12 | #1 height | 159.3000030517578 | 159.328125 | 231.328125 | #6: 1 → 4 | 72 | #6 height, 24 → 96 |
| `random/174` B | 15 | #1 height | 245.04000854492188 | 258.859375 | 302.078125 | #34: 1 → 4 | 43.21875 | #34 height, 14.40625 → 57.625 |

These seven modes publish engine geometry. The label records which reference can judge the authored paragraph limit. Removing just the named limit restores lines and changes the disputed field by the measured amount. All seven original browser pages disagree with both candidates at that field. On the current first dispute, random/014 B and G qualify as departures. Random/174 G enters the recording-only class, with #34 going from one to four lines and #31’s content height changing by 43.21875 px.

Both modes of multicol/1d9 refuse all 31 turns, or 62 turns in total. The author-facing reason is `positioned subtree in fragmented flow`. At turn 1, each 24-box document contains absolute scroller #23 with 73% height against a relative ancestor that spans columns (CSS Position 3 §2.1 and CSS Fragmentation 3 §5.5). The pinned browser gives the 113 px wide root a height of 189.5 px. The recording gives 181.53335571289062 px. The solver publishes no root. Hiding #23 on that turn leaves the measured 189.5 px root unchanged and the solver publishes 167.15625 px. On turn 0 the browser gives the 25-box document a root height of 193 px. Hiding #23 then exposes a separate nested balanced-column refusal.

| Document with a new first dispute | Turn | Box and field | Recording | Solver | Browser | Current class |
|---|---|---|---|---|---|---|
| `multicol/0d1` B, G | 14 | #14 x | 21.024999618530273 | 21.015625 | 21.015625 | C |
| `multicol/115` B, G | 15 | #4 content-width | 117.19999694824219 | 125.203125 | 125 (getter) | C (columns) |
| `multicol/1e0` B, G | 19 | #10 content-width | 14.135000228881836 | 55.40625 | 55 (getter) | C |
| `multicol/1f1` B, G | 20 | #22 height | 148.6999969482422 | 148.6875 | 172.6875 | Recording (C) |
| `multicol/1f6` B, G | 5 | #12 x | -61.75933074951172 | -61.78125 | -61.78125 | C |
| `random/014` B, G | 13 | #6 scrollport width | 21.08563232421875 | 21.09375 | 21.09375 | A |
| `random/174` G | 15 | #31 content-height | 49.400001525878906 | 38.90625 | 82 (getter) | Recording (C) |

The context belongs to the first differing turn. In multicol/115 the image present on turn 12 is absent on turn 15. Both modes now count in columns. Conversely, both multicol/008 modes move from controls into replaced at turn 27. Their new first dispute is #23 scrollport width, with 97.640625 px from the solver and browser and 97.6500015258789 px from the recording. Together with the two random/014 departures this accounts for the increase from 844 to 848. The 41 outstanding names in the current replaced context are the 33 C differences, both multicol/1d9 refusals and six recording-only modes listed above. The whole-field floor rules out a browser departure on 37 of the 39 published disputes in this context. Each has a protected field on that turn which the measured page contradicts. The two remaining modes are multicol/1e0 with the authored two-line limit. All 615 replaced source fixtures match.

Across all 1,525 turns of the original 45 modes, the independent square-face control observed 640 refusals. Of the 885 published turns, 612 agreed with every comparable browser field, 157 had a protected source field in conflict with the browser, and 116 had another browser disagreement. Clearing the limits of flex and grid paragraphs throughout the full replay lost fields in 610 documents. The first loss was multicol/004 B at turn 12, box 8 content height.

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
| Flex source alone | 1,094 | 744 | 2 | 0 | 318 | 0 | 0 | 30 | 0 |
| Flex with supplementary rectangles | 1,094 | 1,038 | 2 | 0 | 24 | 0 | 0 | 30 | 0 |
| Flex with all supplementary fields | 1,094 | 1,062 | 2 | 0 | 0 | 0 | 0 | 30 | 0 |
| Grid at census | 390 | 172 | 2 | 0 | 216 | 0 | 0 | 0 | 0 |
| Grid now | 390 | 172 | 0 | 0 | 217 | 0 | 0 | 1 | 0 |

The copied kernel supplies the 32 generated flex reference answers by
construction. Its browser assertions cover the other 1,062 flex cases and
all 390 grid cases under the source comparison rules (LLP 1186 E11). A
generated world counts in the context of its first differing turn: both
modes of `random/00000156` count as flex now and counted as positioned at
the census.
The source alone compares 2,772 of 4,714 required geometry fields in 318
flex fixtures. It supplies every asserted edge and extent and the recorded
anonymous line origins. The other fields have no source observation. The
217 partial grid fixtures also agree on every recorded edge.

Of the flex fixtures, 294 omit a whole rectangle (368 boxes), including
225 that omit only the root. Within those 294, 23 also omit individual
edges of another box, 36 omit scroll geometry and six omit an anonymous
item. The other 24 lack only scroll geometry. Across both groups 60
fixtures lack 61 ports and 52 of the 60 also lack both extents. The
originals consist of 219 captured rows and 99 assertion ports.

The pinned face and browser supply all 294 sets of missing rectangles in
`flex-geometry.tsv`. The 2,500 overlapping rectangle coordinates and 16
scroll getters agree with the source. All 294 documents match, including
the six anonymous items measured from the browser's flex inspector on the
generated page. In the baseline-aligned `browser_flex.rs/18` row and column
the item starts at (0, 41) and is respectively 10 and 100 px wide.
The 24 scroll-only fixtures retain their 256 original rectangle coordinates.
Their measured ports and getters all agree. There are 1,081 measured boxes,
61 ports with both extents and six anonymous items in the two groups.
Every source overlap agrees. All 318 fixtures match. The client getter of the borderless 100.25 px scroller is 100. Replay retains the 100.25 px port. It compares captured coordinates in layout units, including 262144 and 262144.015625. A recorded anonymous item is checked in its owner’s content coordinates before writing the capture.

A scroll size is compared as the pinned browser reports it (LLP 1186 E11;
`The scroll-size rule` below). Six flex documents first disputed a
fractional scroll extent that the browser reports as one whole pixel for
the recording and the solver alike. Each now first disputes a frame edge,
where the browser's reading of the page agrees with the solver on every
comparable field and not with the recording, so each is a departure:
`8f` geometry at `#28` y (48.515625 px against the recorded 48.53), both
modes of `9a` at `#34` height (14.546875 against 14.56), `116` geometry
at `#35` y (361.671875 against 361.68) and both modes of `152` at `#38` y
(86.4375 against 86.45). Both modes of `random/00000156` join them from
the positioned context: their first difference moved from the root's
scroll width at turn 23 to its scrollport height at turn 31 (364.1875
against 364.2).

Before the product projection, the two flex differences were both modes of `1e6`, at turn 30. They
first dispute the root's content width, and there the browser agrees with
the solver: it reads 81 px for 80.8125 px, and the recording's 78.8 px
omits the child's translated 2 px border. They are not departures because
the browser and the solver disagree elsewhere on the page. Child 35 holds
“platform 2” under an integer line limit of one. The recording and the
solver keep one line. The page writes the limit as the standard
`line-clamp: 1`, which the pinned browser ignores on every element, so it
draws two lines, which changes the child's height, its centred position and
the root's content height. In this form the browser cannot judge child 35's
line count. That is the paragraph contract's difference and not flex's:

| Row for the text engine | Shortest paragraph | Recording and solver | Pinned browser |
|---|---|---|---|
| Integer paragraph limit: `random/000001e6`, both modes, turn 30, child 35 | A 20 px-wide block holding “a b” at 16 px with `line-clamp: 1` | One line: 19.2 px recorded, 19.203125 px solved | Two lines, 38.40625 px: it ignores the standard `line-clamp` on every element, so the limit changes nothing |

`an_integer_line_limit_keeps_one_line_of_two_words` holds the paragraph
and the first two readings. The original turn's browser getters are 81
and 158 px. Disabling only child 35's paragraph limit reproduces every
comparable browser field. On the same turn this loses three protected
recording-unit fields of child 35 in each mode. Its y changes from
209.40625 to 199.796875 px and its height and content height from
19.203125 to 38.40625 px. The width dispute survives. A complete browser
departure and the source field floor therefore require different values
for the same published fields. The pinned-browser test
`flex_item_preferred_size_in_the_recorded_document` checks both modes with
the ledger's field-loss comparison.

With the product declarations the two modes depart on turn 2. Box 10 gives a getter of 8 for the solver’s 7.5 px and the recording’s 9.5 px would read 10. On the original turn 30 the root getter is 17, the solver’s extent is 16.5 and the recording has 78.79999542236328. Both turns agree with the browser on every comparable field. The first turns are in `departures.tsv` and the turn-30 pages are in `replaced-disputes.tsv`. All 1,062 flex source fixtures match and all 32 generated flex source modes depart, qualifying 1,094 of 1,094.

A maximum reset to `none` clears the earlier maximum on its axis. In
`browser_position.tsv/Chrome 151 ratio inline probe text uncapped` a 50 px
flex row holds a ratio item with `max-height:60px;max-height:none`. The
pinned browser gives the item a width of 120 px for twelve 10 px advances
and a height of 80 px. Removing the reset gives 60 px in both the browser
and the solver. The row matches.

The 30 flex departures agree with the browser throughout the comparable
fields of the disputed turn. Their first fields are five widths, nine
vertical positions, four content widths, two content heights, four heights,
four scrollport heights and two horizontal overflow origins. Four of the
positions are percentage root margins (both modes of `c7` and `139`).
Both overflow origins belong to the reversed row in `1e2`. The individual
fields, rounding windows and text advance controls are in `attribution.tsv`.

The grid resize assertion compares one track with the binary32 value of
650/3, within 0.02 px. After a resize from 150 to 650 px the browser gives the three tracks
216.65625, 216.671875 and 216.671875 px. The solver agrees on all four
border rectangles, so the resize is a recording departure.

Free space that does not divide among flexible items goes out in reverse
CSS order: each share is the space left times the ratio of its weight to
the weights left, to the nearest unit, so the first item takes what the
others' rounding leaves (CSS Flexbox 1 §9.7). Reversing that order changes
none of the 1,062 source fixtures. It changes the turn digest of
`random/0000008f/geometry` only among the 30 generated flex worlds. Its
first disputed scroll height stays 59.515625 px. Flex containers inside
generated worlds of other contexts feel the order too: it changes 290 of
their rows (208 in columns, 63 in controls, 13 replaced, 6 positioned),
and no fixture. Shares rounded toward zero change 811 generated rows, four
of them flex, and no fixture. The reversed rule fails
85 of 313 flex share controls. The pinned browser forms the ratio first,
in binary64. A share of exactly half a unit then falls on the side the
ratio's last bit puts it. Of 361 drawn two-item halves, ten go below. Of
the 4,096 drawn flex containers (`layout/corpus/README.md`), 982 hold such
a share: 514 of the 613 built for it and 468 of the 3,483 drawn. The
recorded replay's rows and turn digests were the same under the exact
quotient as under the browser's ratio, and are the same again with each
operand formed in binary64 as the browser forms it; the shares of exactly
half a unit in the recorded documents were not counted.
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

The solver gives all four ends. Under the scroll-size rule the getter's
one reading no longer disputes the six turns, and each departs at the
frame edge named above. The fractional-offset browser check also sweeps
their original pages with the pinned face.

In both modes of `1e6`, a 14.5 px-wide column with left padding 2 px
contains “platform 2” with a 2 px left border and an unprefixed line
limit of one. The browser reads 81 px with and without the unprefixed
limit. A vertical legacy box with a one-line limit changes the child's
height from 38.40625 to 19.203125 px and keeps the 81 px width reading.
Removing the left border then gives 79 px. In the original centred column
the recording omits the translated border from its 78.799995 px endpoint
and applies the integer line limit. The width stays disputed after the
lines return, so it does not qualify for the recording-only class.

## The scroll-size rule

`scrollWidth` and `scrollHeight` report a whole pixel. The pinned browser
rounds the scroll extent, which it holds in layout units, to the nearest
pixel with a half going up, and takes no account of where the box is.
`scroll-getter-controls.tsv` holds the measurement: 184 rows of 129 boxes
whose extent runs from 59 px to 61 px a sixty-fourth at a time, 23,736
readings. The rows cover both axes; a box laid out forward and reversed
(right to left, and a reversed flex column); an extent that is a child's
overflow of a 20 px port and one that is the port's own size; a scroll
container without a gutter, one with 15 px classic scrollbars and a box
with visible overflow; and eight fractional positions of the box. Each
drawn extent is checked by its client rectangle. Every row reads 59 below
59.5 px, 60 from 59.5 px and 61 from 60.5 px. A box that is not a scroll
container has no scrollable overflow above its start edge, so the
reversed column with visible overflow draws no extent and has no row.
`stored_scroll_getters_round_a_half_up` replays the rows and refuses five
other roundings: a half going down (368 readings), a half going to the
even pixel (184), truncation (11,776), a ceiling (11,408) and the far
edge snapped at the box's position (5,888). The hourly
`scroll_extents_at_fractional_offsets` redraws them.

One function compares a scroll size, `scroll_size::judge` in the suite,
and it gives two separate verdicts, stated in integers. An extent is a
count *c* of layout units of 1/64 px, and the browser's getter of it is
⌊(*c* + 32) / 64⌋. A getter reading is an integer. A recording that carries
a finer extent *w* stands for the layout units around it: on the grid it is
the count 64*w* and its recorded getter is that count's; off the grid the
browser, whatever it makes of *w*, holds ⌊64*w*⌋ or ⌊64*w*⌋ + 1 units, and
when both read the same pixel that pixel is the recorded getter.

1. The scroll verdict holds when the engine's getter equals the recorded
   getter, compared as integers. Otherwise it differs, below or above.
   A recording that is its own whole extent holds only when the engine's
   count of layout units is 64 times the recorded integer.
2. The field verdict is the protected-field agreement main's check needs,
   in the recording's own unit: equal integers for a getter reading;
   binary32 equality for an extent, or for an extent off the grid the
   layout unit nearest it (`Recording units` below). It alone keeps a
   field, and it never makes a scroll size agree.

Where ⌊64*w*⌋ + 1 = 64*n* + 32, the two units read *n* and *n* + 1, and
only the browser's own getter for the recording's document decides. An
engine reading neither differs. An engine reading one of them leaves the
field unrecorded (`browser getter unread`) until that getter is stored
beside the case; a stored getter other than *n* or *n* + 1 decides
nothing. Neither the recording rounded itself nor its nearest layout unit
will do: the pinned browser reads 69 for a recorded 68.4843978881836 px,
whose nearest unit reads 68. The full replay meets 2,765 such fields. Each
lies behind the first differing field of a turn already differing, so none
decides a ledger class and none needs a capture. The 115 on first
differing turns are on pages the attribution measures in the pinned
browser, which reads every box's getter. The 17 scroll-padding fixtures
record nothing finer than their scroll sizes and are drawn in whole
pixels, so a recorded integer is also the extent: the engine's count of
layout units must equal it times 64, and the binary32 field verdict still
keeps the field for the ledger. A generated world's scroll sizes and a captured `scrollWidth` or
`scrollHeight` are scroll sizes. A raw content assertion is not a getter
reading and compares as any field.

An integer-only reference gives the same two verdicts as the function on
10,593 pairs, each with five browser readings
(`the_function_and_the_integer_reference_agree_at_every_boundary`). The
pairs are every recorded value on the 1/128 px grid, four getter readings
and four whole recordings, against every engine extent within six layout
units of the boundary *n* + 0.5 and the four whole pixels around it that
a layout unit holds (a getter judged as an extent, as the source check
and a departure's getter reading judge it). They take 19 values of *n*: −3 to 4, 250, 65,535,
65,536, 131,071, 131,072, 262,143, 262,144, 16,777,215, 16,777,216,
16,777,217 and 33,554,431, the largest boundary a layout unit holds. A
scroll extent is never negative, since the browser and the engine floor it
at the padding box; the negative boundaries hold the arithmetic below zero.
The enumeration refuses five earlier rules: a whole recording agreeing
by its getter and binary32, a recording-unit bit standing in for the
getter, getter integers compared in binary32, an off-grid recording
rounded as if the browser held it and a half going to the even pixel
(`the_enumeration_refuses_each_earlier_rule`).
`the_named_edges_take_both_verdicts_apart` names the five holes earlier
rules left:

- an exact half, which goes up;
- 250.25 px against a whole-pixel fixture's 250, one getter and no field;
- 262,144.5 against 262,144.484375 px, one binary32 value and two getters;
- the off-grid midpoint 250.4921875 px, whose neighbours 250.484375 and
  250.5 px both earn the recording unit and read 250 and 251;
- the getter readings 16,777,216 and 16,777,217, one binary32 value.

Fifteen places outside the function class or compare a scroll extent, and
each asks it: the engine judge (a recorded extent, or a whole-pixel
fixture's own extent), the column judge (a captured getter), the
supplementary fixture's judge and its source check (a
recorded extent against the captured getter, as the browser's reading of
the recording's document), the departures' getter reading and exact
scroll end (the field verdict and the scroll verdict both), the
attribution's scroll-end controls (a child's border end, signed offsets
and a word's end) and the clamp evidence's earlier difference. The client port, anonymous line end, paragraph scroll extent, protected measurement and redrawn getter have their own sites. No judge
converts a getter integer to floating point. `judge` requires its caller's
`Site`, and `every_place_that_compares_a_scroll_extent_is_named` holds a
table of the fifteen to the sources: each site is passed exactly once, in the
file and function its row names, every site passed is a row, and each
place's own path refuses its seed pair. It reads the sources for
`Site::`, so a comparison written without calling `scroll_size` is beyond
it. The pinned-browser checks of a solver extent read it through the
departures' getter reading. Both the engine judge and the column judge
take a fragmented box's extent from `scroll_size::fragments`, its
fragments' extents summed in layout units with every addition checked in
an `i64`; a sum beyond a layout unit's range is a stated difference before
any comparison (`a_generated_fragment_sum_past_the_layout_unit_range_is_a_verdict`).
Against the ledger before it, the first rule cost no match and no
protected field. The integer rule moves no class, no first difference and
no protected field. It changes the outcome of 56 turns after a first
difference in 23 rows: 42 differ at a later field, 10 unit turns and 4
partial ones name an unread getter. Those rows' turn digests and 13
clamp-verdict digests change, with the same cause turns. Fourteen
`attribution.tsv` rows lose a whole-pixel disagreement with the recording
that the browser's getter, one of the recording's two readings, cannot
make.

| Context | Matched | Differs | Unsupported | Partial | Derived | Unit | Departs | Recording |
|---|---:|---:|---:|---:|---:|---:|---:|---:|
| Columns before | 98 | 492 | 23 | 23 | 0 | 0 | 753 | 8 |
| Columns after | 98 | 270 | 23 | 23 | 0 | 0 | 975 | 10 |
| Controls before | 4 | 336 | 267 | 165 | 1,208 | 0 | 839 | 12 |
| Controls after | 4 | 126 | 267 | 165 | 1,208 | 0 | 1,049 | 10 |
| Flex before | 744 | 8 | 0 | 318 | 0 | 0 | 22 | 0 |
| Flex after | 744 | 2 | 0 | 318 | 0 | 0 | 30 | 0 |
| Positioned before | 300 | 21 | 0 | 488 | 0 | 0 | 33 | 0 |
| Positioned after | 300 | 6 | 0 | 488 | 0 | 0 | 46 | 0 |
| Replaced before | 615 | 36 | 2 | 0 | 0 | 0 | 229 | 7 |
| Replaced after | 615 | 33 | 2 | 0 | 0 | 0 | 233 | 6 |
| Block, both | 209 | 0 | 0 | 0 | 0 | 0 | 0 | 0 |
| Grid, both | 172 | 0 | 0 | 217 | 0 | 0 | 1 | 0 |
| Inline, both | 5 | 0 | 0 | 7 | 0 | 0 | 0 | 0 |
| Sticky, both | 11 | 0 | 0 | 7 | 0 | 0 | 0 | 0 |
| Other, both | 0 | 0 | 0 | 23 | 0 | 0 | 0 | 0 |
| All before | 2,158 | 893 | 292 | 1,248 | 1,208 | 0 | 1,877 | 27 |
| All after | 2,158 | 437 | 292 | 1,248 | 1,208 | 0 | 2,334 | 26 |

The rule moved the first difference of 600 generated rows. Each was
measured again by the pinned browser at its new first turn, and
`attribution.tsv` holds the field it now disputes and the browser's
reading of that field. 455 differences and two recording-only comparisons
now depart: the browser agrees with the solver on every comparable field
and reads the solver's value at the new first field. The 40 departures
whose first field was a measured scroll end depart at a later field. 94
differences and two recording-only comparisons now differ at a later
field, three differences are recording-only comparisons and four
recording-only comparisons stay so at a later field.

Of the 96 new differences, both modes of multicol/115 first differ at
turn 15, box 4 content width (125.203125 against 117.2 px). The other 94
were measured as `neither` at their old first field, or are the two
recording-only comparisons. Their new first fields are 19 widths, 17
content widths, 13 vertical positions, 10 scrollport widths, 9 heights, 8
horizontal positions, 8 scrollport heights, 7 horizontal overflow origins
and 3 content heights. In 89 the box where the browser and the solver
first disagree holds a paragraph under an integer line limit; in four it
sits in or holds columns, and in one it holds flex text.

Removing every integer line limit from the document reconciles the solver
with the browser's reading on every comparable field in 81 of those 94, so
the text engine's row above is their cause. In the other 13 a disagreement
remains: a flex child's content height in six, a divided box's fragment
count in two, a positioned box's overflow origin in two, and a positioned
box's content height, a flex child's vertical position and a block child's
content height in one each. `limit_removal_against_the_browser` prints the
control for every differing generated case. Of 433, the removal reconciles
301, leaves fewer disagreements in 22 and as many in 80, and in six the
solver refuses the document without its limits; 22 hold no limit, and in
two the browser agrees with the solver as the document stands.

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

A departure attributes the first difference. On the first differing turn the pinned browser agrees with the solver on every comparable field, and its reading of the first differing field excludes the recording. Later turns are outside that attribution. The cited specifications describe how to measure the fields. Browser conformance to those specifications is a separate question. The pinned face and browser reproduce the 264 current replaced departures and both multicol/06c control departures. A solver row agrees with the recording throughout and disagrees with the solver. In a neither row each side has a measured disagreement. An unattributable first field can still accompany a measurable disagreement elsewhere on the page.

| First differing turn | Rows |
|---|---:|
| `departs` | 2670 |
| `neither` | 124 |
| `unattributable` | 2 |

Of 2796 generated rows, 2794 contain a measured disagreement with the recording.

| Why the first field is unattributable | Rows |
|---|---:|
| a box with no client rectangle, whose position the page does not read | 2 |

Each world contributes one row per generator mode that departs. The 1341 departing worlds include 486 with a first difference of at least 1 px.

The first difference is at most 1/64 px in 1604 departure rows, over 1/64 and under 1 px in 157, 1 to under 4 px in 189, 4 to under 16 px in 200, and at least 16 px in 508. In 12 departure rows the first difference is a rectangle count. In 597 rows every measured disagreement is at most 1/64 px. In 641 a first difference that small accompanies another measured disagreement of at least 16 px. In 0 unattributable rows the solver agrees throughout and another measured field differs from the recording by at least 16 px.

Of the departure rows, 2401 use modelled advances for visible text and 2308 change class when the advance changes from 0.6em to 1em. The recording engine makes columns only for views and text and lays out text as a leaf regardless of its flex properties. The first differing node is text in 532 departure rows (469 with flex properties, including 324 with `display:flex`), a block scroll view declaring columns in 35, and another block excluded from columns in 6.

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
| the multi-column container's own text | 3 |
| aligned columns with percentage block sizes | 2 |
| leading margin beyond an unbroken column | 2 |
| percentage-sized nested button in fragmented flow | 2 |
| unfilled sequential track inside a populated column | 2 |
| a nested multi-column container across a column boundary | 1 |
| **Total** | **291** |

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
  on that turn. The disputed field on the named node must change when those lines return. All 20 current recording-only cases differ on that field. Intrinsic width uses the kept lines in shrink-to-fit,
  floating, positioned and flex-row controls. The browser fairness sample
  excludes turns on which the paragraph actually loses a line.
- The original bare-declaration admission check covered 40,518 formerly refused turns across 2,344 stored cases and checks an additional observation for selected worlds. The solvers publish 2,095 turns. Of these, 492 agree on all fields, 1,245 have an unmeasured field, 146 publish known geometry defects and 212 provide partial paragraph evidence. The other 38,423 refuse before publication. The 314 whole-world cases bring the complete agreement count to 496. Of 1,036 observations with divided boxes, 210 disagree on a rectangle count or coordinate.
- A supplied-font button lays out nested block, flex and grid labels at automatic and definite sizes. The 360 controls include inline-block and shrink-to-fit outer boxes. The solver refuses compound labels whose percentage or scrolling context needs an independent offer.
- Supplied-font reset buttons lay out auto-sized compound labels in block, flex and grid contexts. A definite in-flow, non-scrolling button in block flow can also lay out a label with definite dimensions. Percentage-height nested buttons inside a flex or grid button in fragmented flow, and column buttons in fragmented or item contexts retain named refusals. Hidden controls contribute no client rectangles. The replay compares the visible boxes in those documents. A reset button takes its content font from the host. Generated documents supply the inherited 0.6em advance and a 1.2em line height. Two recorded text controls supply their own measurer’s advance. Their observed edges agree and other edges remain unrecorded. Block buttons centre content that fits, flex and grid buttons keep their formatting contexts, and a column button fits its outer track widths. A native button with an unknown control font still refuses text and inline struts by `button-text-font`.
- Clearing the limit in the recording engine and in the solver changes the originally disputed width in four of the 44 width cases. Both changes differ by at most one layout unit. In the other 40 neither width changes. Of five own-height cases two have zero change and three have unequal changes. Of 39 other-geometry cases 20 have zero change in both, seven equal nonzero changes, ten unequal changes and two a solver-only change. Of the 26 recording-only cases before the product-form reread, four have unequal width changes and four unequal changes of the paragraph's own height. The other 18 concern changes to other geometry. Seven changes agree and 11 differ.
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

With the product declarations, the 212 formerly clamp-partial turns give 66 complete agreements, 140 agreements on the measurable fields and six disagreements. No turn in this group refuses. Of 40,518 formerly refused turns, 38,269 refuse, 627 agree completely, 1,477 lack a reading and 145 publish a disagreement. The admission controls confirm 102 of those disagreements. The unchanged admission check reports the rest, including multicol/033 B turn 8, where the browser reads 483 and the solver 384 for root content width. The following table describes the original bare-declaration controls.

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
