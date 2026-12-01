# Layout preparation

LLP 1177.020 §3 and §7 step 1. This independent workspace prepares the two
sets of defaults and their fixtures. It launches no author sessions.

From this directory, `cargo test --locked --no-fail-fast` sets the custom cfg
`exact_layout_trial` through `.cargo/config.toml`. The lowerer exposes
`layout_trial::apply(plan, Arm::C | Arm::D)`; the arm belongs to the call.
Ordinary app builds set neither the cfg nor an arm. There is no Cargo feature.
The four additional tags lower alike in both arms. A `zstack` places every
child in its one grid cell, unless that child authors a grid placement.

The reset is appended after lowering, beneath every existing style binding.
It asks the kernel for the properties its platform starts own. Native control
measurements, projected groups and list rows keep their floors. Dynamic display and position bindings keep their original lexical scopes;
possible semantic start contexts keep their rows unsaid.

`tests/platform.rs` reads the lowerer's whole tag vocabulary. SVG elements
are bare inside an SVG, since they are painted elements rather than layout
boxes. Contexts also cover projected tabs and radios, a route header and its
large title, and fields. Host projections report 80 × 44 through the kernel's
real intrinsic-size entry. A seeded `min-height: 0` on the projected tablist
moves its floor from 44 to 8 and is refused by the same frame comparison.
This is deterministic hostless geometry; simulator measurements remain pending.

`draw.json` records the fixed seed, every candidate and exclusion, the cap and
the draw. `cargo run --locked -- draw` reproduces it. `cargo run --locked --
migration` reports every app, including refusals, rather than deleting an app
from its denominator. The reading uses all literal routes at four widths,
boot content, deterministic text, the repository's seeded app data, and visible
solver boxes. Parameterized routes and later app states are outside this reading.
It reports the plan-row restoration and separately recompiles a mechanical source
rewrite in a generated app fixture. The original apps are unchanged. Omitting
those source rows is a retained seed of the same comparison.

The default set can also be selected in a trial app's manifest with
`layoutDefaults: "C"` or `"D"`; an unknown selector is refused. This lets the
ordinary web publication path emit the selected rows without process-wide state.
Dynamic displays and positions use bindings scoped to their original lexical
owners. Absolute and hidden children receive no item minimum.

`PLATFORM-STARTS.md` records the complete start audit. `readings/` keeps the
bounded migration reading, ordinary-product byte comparison and filesystem
proof. The migration is above 5%; it is a finding and changes no adoption rule.

Author tools contain only the prebuilt publisher. Their default set is fixed at
build time, they overwrite a changed manifest selector, and their installed
executables are read-only. The session contains an app scaffold, its one guide,
and its tools. Linux confinement permits reads in that directory and writes in
its app directory. The same probe denies the planted outside read and executes
the real static tool to publish the scaffold. The Mac isolation adapter and its
planted-file check are pending. No author process is launched by these checks.

`tasks.json` lists all thirty slots in the published group order. Eighteen
are complete for the web; a pending slot counts as none. Each complete task has
its brief, shown and held-out content, relation script, paired reference recipe,
four reference screenshots and six retained wrong solutions. Repair tasks also
have paired broken sources: their failing-condition masks must agree and be
nonempty in both content sets. Conditions live once in `conditions.json`.

Run `bun test prepare.test.mjs` and `CHROME_NO_SANDBOX=1 bun browser.mjs` from
this directory after `cargo build --locked`. The browser check selects complete
tasks and reports the pending slots separately. `LAYOUT_RECORD=1` records
screenshots while preparing a task; ordinary checks never replace them. Every
reference is exercised in all 64 arm/content/condition cases. Refusals stay in
the output and cannot count as compared cases. A generated list has an accepted
row floor and a dropped-row seed. A failed publication has its own negative
fixture, and a missing or repeated content anchor is refused.

Geometry uses the published resident session surface's nodes and presented
revision. The host record interface has no geometry, text-range, condition or
accessibility-tree operation, so the contributor browser harness reads those
facts through the existing browser transport and the external accessibility
domain. It sets the two root font sizes and both directions, checks the actual
publication loader and delivered content, and waits for the presented revision.
The prebuilt author publisher adds no JavaScript-runtime dependency.

`isolation::material` adds only the assigned brief, screenshots, assets and,
for a repair, that default set's broken source. It copies no conditions, held-out
content, grader, reference solution or repository. The installed tools and guide
remain read-only. Native simulator captures and the Mac confinement adapter
remain pending; there are no pilot or study results.

## Track B reference solver

The trial imports `layout-protocol-grid-engine` as `taffy`. In this workspace the kernel's solver dependency re-exports that package so the kernel's styles and the instrumented grid have one Rust type.

LLP 1177.021 fixes the trial's interface. The standalone workspace exposes it
in `src/model/interface.rs`. The solver takes the kernel's `TextMeasurer` by
mutable reference. Its source ceiling is 3,000 lines, excluding the fixture
instrument, grid algorithm, text service and grid bridge.

- `Offer` assigns one axis and gives the other an inclusive lower/upper range.
  The upper bound can be infinite. Percentage bases and quantum are separate.
- `Question` carries an axis, minimum/ideal/maximum kind, optional cross size
  and snapshot context. `Answer` returns a size and provisional status.
- `Evaluate` asks at a definite inline width under a block kind or range, with
  intrinsic or offered selection. It returns size and metrics without placement.
- `Fragment` returns a border-box size, independent first and last metrics,
  signed overflow and optional scroll extent. The parent writes each child's
  logical offset in a `Placement`.
- `Node`, the subtree stamp and the supplied context identify the input.
  A pass uses one tree snapshot. Tick arithmetic uses its declared quantum.

LLP 1177.018 §2 has fixed and available sizes but no cross-range lower bound.
Its min/max-content query has no axis, cross size, provisional result or
separate metric evaluation. Its fragment carries one optional baseline and
an overflow size. This model needs two tagged baselines and signed overflow
starts and ends as well as the separate scrollable extent. Grid uses
explicit callback roles, and the kernel's text metrics supply only a first
baseline. These differences are a finding for LLP 1172.004 E5.

The debug counter records requests, memo hits, distinct keys, computed scalar
answers, dry allocations and final measurements per node. A layout starts with
one root measurement and zero root requests. Each selected node is measured once,
and each requested key computes at most once. A cold pass can visit the entire
tree. A pass-local memo serves a layout or query batch. The optional settled
cache keeps successful answers for the same immutable tree across snapshots.
Environment and text-measurement revisions are in the key. A result read from
the settled cache is local to the rest of that snapshot.

| Parent | Requests per scalar answer | Requests per final measurement |
| --- | ---: | ---: |
| Padding | 1 | 0 |
| Frame | 9 | 9 |
| Spacer and fixed input box | 0 | 0 |
| Row | 5 | 6 |
| Column | 3 | 6 |

`cargo test --locked --lib model::acceptance -- --nocapture` compares the model
fixtures in development and release modes and prints the pass counts and times.
The default test run checks all 105 cases, including the expected refusals.

The text fixtures use the kernel's `MonospaceMeasurer` with one advance and
one line height per em, a 0.8 baseline fraction, and a 10 px resolved font
size (20 px in the scale fixture). These give 10 px advances, 10 px line
heights and an 8 px first baseline. The kernel chooses the breaks.
The adapter asks for an alphabetic end trim to read the last baseline
from the trimmed height. That requires a measurer that supplies the trim;
the bare `TextMetrics` contract still lacks an explicit last baseline.

The text service memo shares queries across intrinsic kinds at the same
width. For one text node and one environment and quantum in a pass, the
bound is `3 + 4W` service calls for `W` distinct definite widths. The
two intrinsic inline widths and the ellipsis glyph are shared across
widths. Block, alphabetic trim, unclamped and prefix probes are keyed by
width. A selected
text node has one final measurement. An intrinsic pass has none.

For a final row or column computation, each immediate text child receives
at most six scalar requests, including memo hits. A dry scalar block
computation may use five in a row or three in a column when no inline
size is given. The counted width-20 workload runs at 8 and 64 children,
with start and stretch alignment in both modes. It also injects a seventh
column request and a second final measurement, which the same check
refuses.

A metric evaluation shares the final box-planning code for block ranges.
It records its own memo keys and produces no fragments. A block Kind uses
the scalar rule and carries its selected baselines through temporary
offsets. Baseline rows keep first and last groups separate. In the measured
row workload, a baseline participant receives two metric questions in a
final computation and a third in an offered-range evaluation. The broader
bound is six scalar and three metric questions per child per computation.

Wrap partitions by inline ideals, then shares the row allocator and
baseline placement per line. A bounded partition visits each child once
per computation. The 8- and 64-child test checks equal-width line fits,
offered-range agreement and one final measurement per child, with and
without baseline alignment. A second partition exceeds the visit limit.

A frame can reuse a text child's inline triple after choosing its own
width, because the text answers are independent of percentage bases.
The 8- and 64-frame workloads count six scalar questions per text child
in final measurement and in a dry block query without a width. Repeating
the inline triple makes nine and fails the same count check.

Layers query only the sizing child for intrinsic answers. One scalar answer
requests at most two child scalars. Final layout visits and measures every
child once. Each overlay takes an inline triple and, with block stretch,
one block maximum. An offered evaluation also asks one range evaluation
per child and creates no fragments. The source-order paint and baseline
donor rules are independent of the overlay measurements.

Scroll asks at most two scalars per intrinsic answer or viewport sizing
operation. The release fallback for unbounded grow adds one minimum question.
Each scroll measures one content child. In the counted workload with N fixed
children inside that child, the pass makes 6N + 1 scalar requests for block
scroll and 9N + 2 for inline scroll, and N + 2 final measurements. Scroll
content extent is available separately from the clipped viewport. Sticky
presentation reads one scrollport, containing block and normal box per axis
and writes no layout state. Its inputs use one coordinate space.

Fits visits at most A alternatives per offered selection, making at most two
scalar requests per alternative and one final measurement of the selection.
An intrinsic computation uses the first alternative with at most two scalar
requests or one metric evaluation. Offered evaluation follows the same
selection and creates no fragment.

The layer, scroll and fits count checks use 8 and 64 children. A repeated
overlay question, repeated scroll content question and second fits scan fail
their respective bounds. Geometry and refusals run in both solver modes
and in an optimized build.

### Track B findings

**1. Fixture agreement and specification.** The solver agrees with all 105
fixtures in both modes, including 12 expected refusals.

- A clamped fixed frame gives its child the actual used size as the percentage
  base. LLP 1177.021 §5 says an authored fixed size establishes a base and
  leaves the clamped case implicit.
- Wrap's inline maximum uses the row rule. LLP 1177.021 §7 specifies the line
  partition and block aggregation and leaves the inline maximum implicit.
- Mixed first- and last-baseline groups require per-child `align_self`. An
  alignment on the row alone cannot express the mixed examples.
- LLP 1177.021 §4's worked layer example centers an overlay whose alignment is
  omitted. The specified default and the fixture place it at start.
- A fits alternative under an unbounded inline offer uses its inline ideal,
  clamped to its range, for the block minimum test when the block bound is
  finite. LLP 1177.021 §7 gives the test at a width without naming this case.
- LLP 1177.021 §3 deliberately omits priority and an independent shrink weight.
  The allocator uses scaled-basis shrink.
- The grid probe fixture records omit requested axes. The listed dry inputs are
  two-axis probes. The copied solver supplies requested axes on its live
  callbacks, and the tests capture its actual final inputs and cell lines.
  A pass-local probe retains both baseline tags. The copied grid consumes the
  first metric and the model synthesizes the grid's last metric at block end.
- The kernel's track grammar admits some calculations that lower to opaque
  handles. The model grid can consume fixed, intrinsic and percentage tracks
  through the copied solver. A calculation requiring the kernel's private
  runtime resolver refuses with `grid-calculation-resolver`. The closed corpus
  has no such track.

**2. Line ceiling.** The reference solver takes 3,578 formatted Rust lines,
578 over the 3,000-line ceiling. The grid bridge adds 1,202 separately counted
lines, including 191 for the trial's source attachment and grid seam. The
copied algorithms, text service, and acceptance code are outside both counts.

| Built-in or shared code | Lines | Fixtures agreeing |
| --- | ---: | ---: |
| Row and column | 643 | 20/20 and 7/7 |
| Frame | 397 | 10/10 |
| Text | 292 | 8/8 |
| Scroll and sticky presentation | 197 | 7/7 |
| Wrap | 184 | 3/3 |
| Padding, border and margin wrappers | 140 | 4/4, 1/1 and 1/1 |
| Fits | 85 | 3/3 |
| Layer | 77 | 3/3 |
| Environment edges | 44 | 5/5 |
| Shared allocation, protocol, memoization, geometry, fixed leaves and counters | 1,519 | Baseline 8/8, spacer 2/2, errors 14/14 |
| Solver subtotal | 3,578 | 96/96 |
| Grid bridge | 1,202 | 9/9 |

The largest dedicated rule groups are weighted row and column sizing with
cross alignment (643 lines), independent frame bounds, fill and percentage
transforms (397), and text min-content, width-dependent line and visible-ink
metrics (292). Their direct source adds 1,332 lines. Subtracting those groups
leaves 2,246 formatted lines before pricing a replacement. That remainder
would lose weighted allocation and cross alignment, adaptive frames and
measured text. Wrap would lose the row path it uses to lay out a line. Every
rule stays in the reference.

**3. Work laws.** The 8- and 64-child checks count scalar and evaluation
questions including hits, computations on distinct inputs, and final
measurements. The table uses the development build's `(questions,
computations, final measurements)` readings. The leaf, edge and frame rows
repeat independently selected instances because those built-ins have fixed
arity. Environment batches query each child twice at one key.

| Built-in or workload | 8 | 64 | Observed wall time at 8 and 64 |
| --- | ---: | ---: | --- |
| Row, fixed children | (40, 40, 9) | (320, 320, 65) | 0.39 and 2.74 ms |
| Column, fixed children, start | (48, 40, 9) | (384, 320, 65) | 0.39 and 2.92 ms |
| Baseline row with text | (40, 40, 9) | (320, 320, 65) | 0.86 and 5.27 ms |
| Wrap with text | (40, 40, 9) | (320, 320, 65) | 0.70 and 4.00 ms |
| Text children of a row | (40, 40, 9) | (320, 320, 65) | 0.64 and 4.81 ms |
| Frame with one text child | (48, 48, 16) | (384, 384, 128) | 0.75 and 5.72 ms, including its separate dry leg |
| Layer, stretch overlays | (28, 28, 9) | (252, 252, 65) | 0.19 and 2.06 ms |
| Fits, all alternatives visited | (16, 16, 2) | (128, 128, 2) | 0.11 and 0.93 ms |
| Scroll, block | (49, 49, 10) | (385, 385, 66) | 0.34 and 2.66 ms |
| Scroll, inline | (74, 74, 10) | (578, 578, 66) | 0.57 and 4.33 ms |
| Padding, border or margin | (0, 0, 16) | (0, 0, 128) | 0.16–0.19 and 0.47 ms |
| Spacer, image or platform control | (0, 0, 8) | (0, 0, 64) | 0.12–0.15 and 0.19–0.30 ms |
| Environment, new or settled revision | (16, 8, 0) | (128, 64, 0) | 0.12 and 0.99 ms |
| Environment, unchanged or paint-only | (16, 0, 0) | (128, 0, 0) | 0.04 and 0.56 ms |
| Grid, fixed columns | (24, 24, 9) | (192, 192, 65) | 0.91 and 6.22 ms |
| Grid, auto columns and baseline probes | (62, 47, 9) | (496, 376, 65) | 1.50 and 10.86 ms |

At each ordinary edge the ceiling is six scalar and three evaluation
questions per parent computation and one final measurement per selected child.
Wrap visits each child once per partition. Fits visits at most its number of
alternatives. A cold environment batch allows two requests and one computation
per child at each revision, or zero computations when the settled key survives.
A cold text leaf uses at most `3 + 4W` service calls for `W` queried widths.
These are laws for a traversal or a query batch. A cold pass can still visit
every retained node.

Grid allows 64N callbacks and 576N direct model requests per copied invocation
for N children, with at most two invocations per final grid. Bridge record visits
are bounded by `2T + 2S + 4N` per invocation, where T includes track entries
and gutters and S sums both spans. Four line lookups per final cell share the
conversion table. The fixed-column dry and placement calls make 16 and 24
callbacks at 8 children and 128 and 192 at 64. The auto-column variant makes
39 and 55 at 8 and 312 and 440 at 64. It maps 62 and 496 total model requests,
uses 117 and 754 setup and line-conversion records, and converts 9 and 30
distinct lines. The copied track scans are part of the future instruction
reading. An inserted repeat produces 1,040 callbacks against 512 allowed and
8,320 against 4,096 allowed.

**4. Layout contract.** The following distinctions are absent from LLP
1177.018's interface and matter to LLP 1172.004 E5.

- Axis and minimum, ideal or maximum with an optional cross size,
  infinity and provisional status in the answer.
- An inclusive cross range with a lower bound beside the parent's
  authoritative assignment. Available space and percentage bases have
  distinct provenance.
- Nonpublishing evaluation at a width with a block kind or range, including
  intrinsic versus offered fits selection and dry baseline metrics.
- Independent first and last metrics tagged real or synthesized. The text
  service gives first only, so the trial obtains last by alphabetic end trim.
- Signed visible-overflow starts and ends and a separate scrollable extent.
- Intrinsic-contribution, baseline, final-size and final-placement roles at
  the copied grid boundary, with a definite area or an absent percentage base.

The browser classification and paired instruction reading remain planned
measurements under LLP 1177.020. The trial adopts no production change.
