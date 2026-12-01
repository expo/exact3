# Offscreen cube frames

Run `game/trials/compare/run frames` on an arm64 Mac with the pinned Bun on the path.
Set `EXACT2` to the predecessor checkout and `CMP_TARGET` to a directory outside
all checkouts. The default is a smoke run. Set `FRAME_RUN=quiet` for the reading.
Each invocation archives its mode, gate, revisions, binary hashes, diagnostics, raw
nanosecond samples, system load, report and per-comparison `qualification.json` under `CMP_TARGET/readings/frames-*`.
Replay with `python3 -B game/trials/compare/frames.py <readings-directory>`.

## What each path draws

Every cell draws one tick per frame to an offscreen 1280×720 RGBA8 unorm
target at one sample. The camera orbits even when no cubes move. The grid has
1,000, 8,000 or 64,000 opaque unit cubes. All cubes turn, the first N/100 cubes in
entity order turn, or none turn. Each cube has 24 vertices, 36 indices and one
shared material. Each predecessor lit versus current lit or unlit comparison
charges the predecessor's three GPU cull stages. At 64,000 it also charges
a reduced-resolution occluder depth pass and an occlusion pyramid. Forward
triangle counts exclude those extra passes. Both renderers encode and submit
on the calling thread.

* **Predecessor lit.** The primitive game uses the asset-free specialization
  of its renderer. Its normal host feeds the last ticks after presentation.
  Here one live tick calls the same feed, then takes frame inputs at phase one
  and draws through the native queue. Transform writes follow dirty pages.
  The translucent-primitive feed still visits every mesh and tests its material
  even when all cubes are opaque and still. The ordinary primitive pipeline
  culls back faces. With the bench sun, uniform ambient, shadows off and no
  local lights, the renderer prepares its environment and frame uniform. The
  local-light and cascade work exits early. At one sample it draws direct on
  this Mac, clearing the background and writing its target directly. Its unmeasured
  four-sample desktop default adds a multisampled target, a resolve and its output pass.
* **Current unlit.** The mesh producer draws a white single-part box at phase
  one into the target. Its ordinary pipeline draws both faces. The renderer
  syncs changed poses and retains ordered batch spans. It issues no equivalent
  frustum compute or occlusion pyramid.
* **Current lit.** The same world and orbit present boxes to `Solids` in a lit
  view. The single-sided white dielectric has roughness 0.6. The sun points
  along (−0.38, −0.77, −0.51), at π illuminance in the predecessor shader's
  scaled units. Ambient is one, with linear RGB (0.35, 0.38, 0.45) at zenith,
  horizon and ground. There is no disc, fog, local light or shadow. The producer
  retains light payloads, draws back-face-culled boxes and a sky into the
  float scene. The lit post chain converts that scene to the output target.
  The differing tone/output paths and the unlit path's face policy affect
  encoding as well as raster work.

The predecessor build uses its own compiler, floating-point flags, lock,
release profile and Metal backend patch. Its public renderer alias selects
assets. The harness assembles its renderer crate in the external build
directory, linking the original source and build script. Two source files get
additive declarations there only. One exposes the renderer type, the other
borrows the active camera-draw buffers for diagnostics. Both builds call the
original renderer methods. The current build uses the game workspace release
profile and ordinary native wgpu executor. Neither path uses a window.

## Admission and attribution

Both current paths must pass against the predecessor before the runner starts
timing a grid and movement mode. Probes run the same warm-up and tick schedule.
The count of changed world rotations between ticks 99 and 100 must match the
requested movers. At tick 100 the predecessor and current unlit path read back
the final RGBA image against black. The current lit path also reads its final
RGBA image and retains the cube pass's reversed-depth attachment in that probe.
A sky-coloured cube pixel still counts when its depth is positive. Clear-depth
pixels must match the uniform sky, the four corners must match the background,
and every final image must contain coloured cubes. The coverage counts must
be positive and within a factor of 1.01.

Each process identifies its hardware adapter and target. At every tick from
101 through 400 both probes must report N retained/submitted and N forward-drawn
instances with 12N forward triangles. Predecessor counts come from the
post-cull indirect arguments and the direct-frame counter. Current counts come
from submitted indexed ranges. Both cameras project the eight corners of the
rotated grid's enclosing box inside their clip volumes. Screen x and y must
agree to 0.0001. Both orbits are twice the bench radius and height, at the
same 60° field. The predecessor has finite depth and the current camera has
infinite reversed depth.

At ticks 101 and 400 the predecessor maps the compacted camera slot list,
current transform and material buffers, and the indexed mesh. The probe
includes primitive dimensions in its final scale. Both current probes follow
actual buffer writes, bindings, order entries, draw records, pose slots and
indexed vertices. The unlit mesh part must have an identity local transform.
Each side must supply one finite, unit-scale, unit-quaternion pose per
cube slot. Translation, rotation (up to quaternion sign), and scale must agree
per component to 0.0001. Indexed triangles must form the six outward-wound
faces of a unit box. The four Python seeds mutate the evidence records: a
missing instance, a wrong transform, a reversed triangle and a zero scale.
Each demonstrates that the admission check refuses the faulty record. Whether
capture detects the corresponding fault in a renderer remains untested.

The gate checks instance and forward triangle counts, submitted transforms
and winding at selected ticks, one frame's coverage and the camera. It does
not check image equality, fragment overdraw or the pixels of timed frames.
The predecessor estimates bytes from dirty transform pages. The current path
sums actual bytes written to buffers and textures. These diagnostics measure
different quantities and cannot establish a relative upload volume.

In a separate attribution process with indirect-count readback disabled,
the predecessor reads calling-thread CPU around `Feed::feed`, `Feed::frame`
and `Renderer::draw` individually. The report gives their median milliseconds
at each cell. Quad feeding is private. The smallest public interval containing
that walk is the whole feed. The split cannot assign all feed time to quads.

## Clocks and precision

Every process discards 100 warm-up frames and measures ticks 101–400, with the
previous frame drained before the next tick. The tick split ends at the
post-present callback, before feed or view/sync. Draw CPU runs from that
boundary through synchronous submission. Their per-frame sum is calling-thread
CPU from tick through submission. The adjacent Darwin process CPU clock covers
user plus system across all threads over that same interval. The clocks are
sampled consecutively, so short windows include clock-read overhead.

Monotonic elapsed time starts before the tick and ends when the subsequent
queued one-pixel copy has been mapped and delivered. Wait after submission is
the tail of that interval, including the copy, polling and delivery. The
predecessor blocks in device poll and the current executor polls with a
50 microsecond sleep. This tail cannot bound either CPU time or whole-frame elapsed time.
Output, frame cleanup, probes, process startup and setup are outside the CPU
window. The result describes drained offscreen frames. A window would add
acquisition, pacing and presentation.

Each group launches the predecessor lit, current unlit and current lit paths
once, then repeats all three in fresh processes. Even groups reverse the order
of each triplet. Fresh processes still share the machine's thermal state and
load. Within a group, each primary process supplies its median for each clock.
The paired ratio divides the current primary median by the predecessor primary
median. A same-path repeat ratio divides the repeat median by its primary.
The tables show milliseconds, paired ratios and repeat ratios with their
observed ranges over groups. Within-process frame quartiles appear separately.

### Resolution

On the M4 Pro, an optimized Rust loop took 1,000,001 consecutive readings of
each clock in isolation. It stored the differences, then sorted them. The
smallest positive steps were 41 ns for calling-thread CPU, 1,000 ns for process
CPU and 41 ns for monotonic elapsed (`Instant::now`). Of the million differences,
0, 769,905 and 489,312 respectively were zero. These are observed steps with
read overhead.

The robust gate uses a common 20 µs floor. For a ratio near one, budgeting
one 1 µs step on each side consumes a tenth of a 20 µs interval. This floor
is a reporting policy. When **both** primary medians across groups fall below
it, the table gives milliseconds and the full range for each path and marks
the column **below resolution**. A quoted column below the floor prevents the
cell from qualifying. A median exactly at the floor is eligible.

### Qualification and stopping

The default gate qualifies process CPU through submission and elapsed through
readback independently. Each column, including the four diagnostics, uses
its own current/predecessor ratio and two repeat/primary controls. For each
of those three series, sort the group ratios by value, breaking ties by group
number. Over six or eight groups the spread is the width of the middle
`n − 2` values. Each ratio reports the median of all groups, the middle and
full ranges, and the number and one-based IDs of the groups set aside at the
low and high ends. The three series can set aside different groups.

* The paired spread must be at most a tenth of its median.
* Each repeat spread must be at most a tenth of its own median, and that
  median must lie in [0.9, 1.1] inclusive.

The middle range tolerates one disturbed group at each end. Two disturbances
on the same side leave one inside the range. Drift across the run remains in
the middle groups. Either can fail the same spread bar. A repeat consistently
twice its primary fails the median bar even with zero spread. The verdict
describes the observed groups and has no confidence level attached.

Smoke runs one group, exercises admission and capture, retains the samples
and exits 1. Quiet checks at six and eight groups. A workload stops as soon
as both quoted measures qualify for **both** lighting comparisons, or after
eight groups. The sentence gives each quoted measure its own verdict. The
heading names any quoted measure that missed. Diagnostics retain their own
verdicts in the table. The first line collects the reasons among the quoted
measures and any admission refusals. Capture and replay exit 0 only when
all comparisons qualify.

`FRAME_GROUPS=8` collects all eight groups whatever the earlier groups say: a quiet run
otherwise stops at the first even count whose quoted measures pass, which lets a lucky
six stand for eight. A reading meant for use is taken with it, twice, and a measure is
quoted only where it qualifies in both readings and the second paired median is within
a tenth of the first; both reports are kept.

`FRAME_GATE=strict` reproduces the legacy cell gate. It checks at four, six
and eight groups, uses the full range for each spread and includes every
column, including tiny clocks, in its veto. In strict output both quoted
measures inherit that cell verdict. The “Own controls” row identifies the
individual columns that failed. Replay uses every archived group even if the
selected gate could have stopped earlier. It uses the saved gate by default,
or robust for an archive without a gate record. To compare rules on the
same samples, run the replay command once with `FRAME_GATE=robust` and once
with `FRAME_GATE=strict`. Replay leaves the archive untouched.

Caller and process CPU agreement needs enough balanced groups and valid
**process CPU repeat controls on both paths**. Under the robust gate process
CPU must also clear the reporting floor. Otherwise agreement is “not
established.” With valid controls, the caller/process gap in each launch of
every group must fit that group and path’s process CPU repeat discrepancy
plus one microsecond. A noisy caller cannot enlarge its own agreement band. The verdict is “agree” if all gaps fit and “differ”
otherwise. The reading quotes process CPU in either case.

## A reading

Two quiet readings on Apple M4 Pro (arm64, macOS 27.2.1) used commit
`0e1b2b94b` and the predecessor at `e6aba39dd`. Reading 1 (R1) is
`frames-h6zcc4p6` and reading 2 (R2) is `frames-7byetopb`. Each ran
eight process groups per workload. A measure may be quoted only where it
qualifies in both readings and the second paired median is within a tenth
of the first, inclusive. Seven process CPU measures and fourteen elapsed
measures met that rule out of 36 candidates.

The rule changed after a first reading failed the stricter rule in every
cell. These two readings were taken under the revised rule. Qualification
describes the observed groups and can occur by chance. These ranges carry
no confidence level.

Both runs drew offscreen at 1280×720 and one sample, with one tick per draw
at phase one and the camera moving. Process CPU runs from the tick's start
through submission. CPU after submission is not counted. Elapsed includes
the one-pixel copy and two different waits. The predecessor blocks in poll
and the current poll uses a 50 microsecond sleep. These are offscreen
measurements, not GPU time and not a displayed frame rate.

The predecessor's frame includes three cull stages and, at 64,000, an
occluder depth pass and a depth pyramid. It clears a background and writes
its target directly. Current unlit draws both faces. Current lit draws a
sky into a float scene and converts it in one output pass. Both lit paths
cull back faces.

For each reading, P / C gives median milliseconds for the predecessor lit
path and the current path. The ratio is the median of the eight paired
current/predecessor ratios. The first bracket spans the middle six group ratios and
the second spans all eight. The two group numbers identify the low and high groups set
aside from the middle range. To regenerate the table, run
`python3 -B frame_reading.py <R1 archive> <R2 archive>` beside this file.
Add `--check` to compare it with the table below.

<!-- reading table -->
| Cubes | Turning | Current | Clock | R1 ms (P / C) | R1 ratio, middle, full, low/high | R2 ms (P / C) | R2 ratio, middle, full, low/high |
| ---: | --- | --- | --- | ---: | --- | ---: | --- |
| 1,000 | all | unlit | Elapsed through readback | 0.4521 / 0.2094 | 0.4629 [0.4575, 0.4744] [0.4572, 0.4954] g6/g5 | 0.4625 / 0.2106 | 0.4553 [0.4523, 0.4594] [0.4435, 0.4643] g1/g4 |
| 1,000 | 1% | lit | Elapsed through readback | 0.4602 / 0.4131 | 0.9018 [0.8888, 0.9266] [0.8878, 0.9634] g7/g6 | 0.4615 / 0.4090 | 0.8901 [0.8740, 0.9001] [0.8670, 1.3991] g3/g8 |
| 1,000 | 1% | unlit | Elapsed through readback | 0.4602 / 0.2086 | 0.4584 [0.4486, 0.4664] [0.4454, 0.4812] g2/g6 | 0.4615 / 0.2062 | 0.4474 [0.4406, 0.4494] [0.4345, 0.4555] g8/g6 |
| 1,000 | still | lit | Elapsed through readback | 0.4574 / 0.4101 | 0.9005 [0.8804, 0.9260] [0.8749, 0.9285] g1/g8 | 0.4619 / 0.4055 | 0.8835 [0.8716, 0.8942] [0.7914, 1.0781] g4/g5 |
| 1,000 | still | unlit | Elapsed through readback | 0.4574 / 0.2062 | 0.4543 [0.4442, 0.4609] [0.4392, 0.4720] g6/g4 | 0.4619 / 0.2046 | 0.4449 [0.4389, 0.4506] [0.4033, 0.5965] g4/g5 |
| 8,000 | all | lit | Process CPU through submission | 0.9345 / 0.2225 | 0.2381 [0.2329, 0.2539] [0.2302, 0.2649] g5/g3 | 0.9405 / 0.2250 | 0.2389 [0.2362, 0.2404] [0.2268, 0.2568] g5/g6 |
| 8,000 | all | unlit | Elapsed through readback | 1.3898 / 0.3163 | 0.2273 [0.2233, 0.2320] [0.2228, 0.2348] g5/g7 | 1.4042 / 0.3225 | 0.2298 [0.2101, 0.2320] [0.1644, 0.2330] g8/g7 |
| 8,000 | 1% | lit | Process CPU through submission | 0.9093 / 0.1390 | 0.1510 [0.1490, 0.1599] [0.1483, 0.1716] g2/g4 | 0.9120 / 0.1330 | 0.1462 [0.1387, 0.1525] [0.1371, 0.1579] g5/g8 |
| 8,000 | 1% | lit | Elapsed through readback | 1.3542 / 0.5031 | 0.3710 [0.3675, 0.3782] [0.3591, 0.4588] g2/g4 | 1.3604 / 0.5006 | 0.3658 [0.3614, 0.3730] [0.3424, 0.4842] g5/g8 |
| 8,000 | 1% | unlit | Elapsed through readback | 1.3542 / 0.2862 | 0.2114 [0.2093, 0.2147] [0.2044, 0.2747] g2/g4 | 1.3604 / 0.2899 | 0.2118 [0.2101, 0.2143] [0.1998, 0.4543] g5/g8 |
| 8,000 | still | lit | Process CPU through submission | 0.8840 / 0.1370 | 0.1551 [0.1512, 0.1558] [0.1501, 0.1575] g5/g2 | 0.9040 / 0.1285 | 0.1410 [0.1386, 0.1473] [0.1375, 0.1484] g3/g5 |
| 64,000 | all | lit | Process CPU through submission | 7.1007 / 0.9802 | 0.1383 [0.1365, 0.1476] [0.1364, 0.1501] g5/g3 | 7.1532 / 0.9930 | 0.1390 [0.1372, 0.1410] [0.1323, 0.1429] g2/g6 |
| 64,000 | all | lit | Elapsed through readback | 9.2526 / 2.1229 | 0.2300 [0.2291, 0.2330] [0.2286, 0.2338] g2/g4 | 9.2765 / 2.1345 | 0.2301 [0.2295, 0.2313] [0.2236, 0.2319] g2/g4 |
| 64,000 | all | unlit | Process CPU through submission | 7.1007 / 0.3360 | 0.0475 [0.0452, 0.0477] [0.0450, 0.0481] g7/g5 | 7.1532 / 0.3300 | 0.0464 [0.0460, 0.0475] [0.0447, 0.0479] g2/g3 |
| 64,000 | all | unlit | Elapsed through readback | 9.2526 / 1.2248 | 0.1326 [0.1313, 0.1329] [0.1306, 0.1336] g7/g6 | 9.2765 / 1.2210 | 0.1312 [0.1305, 0.1333] [0.1282, 0.1656] g2/g3 |
| 64,000 | 1% | lit | Process CPU through submission | 6.7263 / 0.1830 | 0.0270 [0.0269, 0.0276] [0.0267, 0.0282] g3/g5 | 6.7530 / 0.1795 | 0.0267 [0.0264, 0.0269] [0.0260, 0.0298] g6/g8 |
| 64,000 | 1% | lit | Elapsed through readback | 8.8094 / 1.2606 | 0.1429 [0.1401, 0.1437] [0.1393, 0.1439] g5/g8 | 8.8226 / 1.2640 | 0.1432 [0.1428, 0.1448] [0.1427, 0.1460] g2/g8 |
| 64,000 | 1% | unlit | Elapsed through readback | 8.8094 / 0.9508 | 0.1077 [0.1059, 0.1079] [0.1056, 0.1089] g3/g8 | 8.8226 / 0.9513 | 0.1081 [0.1078, 0.1085] [0.1075, 0.1346] g4/g2 |
| 64,000 | still | lit | Elapsed through readback | 8.7612 / 1.2504 | 0.1428 [0.1420, 0.1433] [0.1406, 0.1433] g8/g4 | 8.7727 / 1.2529 | 0.1437 [0.1426, 0.1445] [0.1403, 0.1988] g3/g5 |
| 64,000 | still | unlit | Process CPU through submission | 6.6973 / 0.0600 | 0.0090 [0.0089, 0.0093] [0.0085, 0.0098] g8/g5 | 6.7068 / 0.0610 | 0.0091 [0.0089, 0.0092] [0.0089, 0.0093] g3/g8 |
| 64,000 | still | unlit | Elapsed through readback | 8.7612 / 0.9453 | 0.1079 [0.1075, 0.1087] [0.1057, 0.1087] g8/g5 | 8.7727 / 0.9463 | 0.1078 [0.1065, 0.1088] [0.1060, 0.1092] g3/g8 |
<!-- end reading table -->
