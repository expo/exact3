# Effects and their hostless payloads

`effects! { pub SPARKS = Effect::burst(24).life(36); }` declares `SPARKS: Id`
and `EFFECTS: &[Named]`, compiled when installed at the supplied tick rate.
Stating the game's tick-rate constant in `effects! { hz: HZ; ... }` instead
makes `EFFECTS: &Constants<N>`: a checked table and 192-byte payload per effect,
constructed together with private caches. Invalid constant content is a compile
error with its remedy. The producer checks the installation rate and atlas bounds
without linking the runtime compiler or effect packer. `Content::compile` returns
one checked `Prepared` object. `Table::build(EFFECTS, hz, atlas_cells)` recompiles
named content when a dynamic table is wanted. `Table::effect` and
`Table::trail` refuse absent handles and handles of the other kind. Refusals
carry a code, effect name, field and static remedy; they format no delivery text.
`Table::build_with(..., Build { restore_depth })` sets the game's restore depth
in ticks (a `u16`); `build` uses 16. This is a table-build setting, not effect
content. `Table::ring` and `Table::trail_points` allocate with that setting.

`Emit::burst(SPARKS).at(Tick(40))` declares a burst. `Emit::stream(RAIN)` starts
at tick zero. Its builders set `since`, exclusive `until`, `phase` (a byte),
`seed`, `density`, `extent`, `scale`, `tint`, `layer`, `key` and `order_y`.
`earlier` retains the argument's current generation only. `Trail::of(SWISH)`
is a separate look. Register `exact_game_fx::list()` with the capability.
Deadlines need the compiled table: `Generation::deadline` returns `Tick(u64::MAX)`
for an endless stream. A producer combines both generations and its trail deadlines.

All payload words below are explicitly little endian. Float words are IEEE f32
bits, colours pack red in the low byte, booleans are zero or one, signed order
values retain their two's-complement bits. No Rust padding is transmitted.

| Effect byte offset | Field |
|---|---|
| 0, 4, 8, 12 | q steps, m births, slots, period steps |
| 16, 20, 24, 28 | hz, longest life rounded up, burst count (zero for stream), shape tag |
| 32..44 | shape x, y, z extents |
| 44, 48 | life, jitter in ticks |
| 52, 56, 60 | low speed, high speed, spread in radians |
| 64..76 | gravity x, y, z |
| 76, 80, 84, 88 | drag, size from, size to, size curve |
| 92, 96, 100 | colour from, colour to, colour curve |
| 104, 108 | spin radians per second, stretch along velocity |
| 112, 116 | first cell (0xffffffff means soft dot), frame count |
| 120, 124, 128 | additive, world space, drawn births per second |
| 132, 136 | 2D producer's atlas columns and rows; zero in the hostless payload |
| 140..192 | reserved zero words |

`Compiled::payload` is 192 bytes, four 48-byte producer records. Curves use the
core's tags: Linear 0, EaseIn 1, EaseOut 2, EaseInOut 3, Step 4. Shapes are point 0,
sphere 1, cone 2, box 3. In two dimensions these are a point, disc, wedge and box
in XY. In three dimensions velocity is around +Y, cone length is along +Y, and
box dimensions are half widths. Forces and speed use seconds. Extent scales
origins only. Scale scales particle size, while the owner's pose places motion.
The owner's pose scale multiplies position and velocity, never particle size.

`Compiled::reach` is the drag-free envelope for culling, including size and
velocity stretch. It ignores drag's reduction in travel: at speed 1, drag 4,
life 3,600 ticks and 60 Hz, with zero gravity and size, its bound is 60 for
travel 0.25 (240 times loose). It is conservative, not a tight motion bound.

| Generation byte offset | Field |
|---|---|
| 0, 4 | effect index, burst flag |
| 8, 12, 16 | since tick low, high, phase byte |
| 20, 24, 28 | until tick low, high, has-until flag |
| 32, 36 | resolved seed, integer density 0..65536 |
| 40, 44, 48 | extent, size scale, packed tint |
| 52, 56, 60 | layer, key, order-by-owner-y flag |
| 64, 68 | ring base, ring length (zero means no ring) |
| 72..96 | reserved zero words |

`Generation::payload(owner, ring)` is 96 bytes. An earlier generation has its
own payload and ring. The caller chooses the effect's payload base from its id.
A `Trail::payload` is one 48-byte record: effect id, layer and key at offsets
0, 4 and 8, followed by 36 zero bytes. The producer keeps point-run metadata
beside it. Its content is `TrailEffect`: points, life, width and colour
keys with a curve, cell, repeat/stretch choice, spacing and blend.

| Ring or trail-point byte offset | Field |
|---|---|
| 0, 4 | entry tick low, high |
| 8, 12 | later sample's tick low, high (own tick for a sample) |
| 16, 20, 24 | translation x, y, z |
| 28, 32, 36, 40 | quaternion x, y, z, w |
| 44, 48, 52 | scale x, y, z |
| 56, 60 | density, flags (bit 0 sample, bit 1 broken pose, bit 2 valid) |

An `Entry::payload` is a logical 64 bytes. The only transport packing concatenates
these logical entries: three entries in four 48-byte records. An incomplete last
record is padded with zeros. Entry i begins at byte `64*i` of the run, hence at
record `floor(64*i/48)` and offset `64*i % 48`. An update rewrites both records
the entry crosses, preserving the neighbouring entries' bytes; the Rust encoders
return the whole authoritative record sequence. There is no per-entry padding.
Invalid entries are 64 zero bytes. Bit 2 distinguishes absence from a valid tick
zero; a reader must also match both tick words before using a ring slot.

`Ring::payload` puts the base entry first, then every ring slot in index order.
The generation's ring base points to this run's first record; its ring length
counts slots, excluding the base. Slot i is logical entry i+1. The base's tick,
pose and density fix all births before that tick, without interpolating them
toward later samples. Keep it through those births' lives and possible restores.
For a birth `(b, p)` read at `(r, q)`, it is alive exactly while
`0 <= (r + q/256) - (b + p/256) < life`. A restore to H first displays
`(H-1, 0)`. The latest birth before base B is `(B-1, 255)`, so the base
is needed while `H-1 < B-1+255/256+longest`, equivalently `H <= B+longest`.
Expire it only at `H = B+longest+1`: zero its reserved 64 payload bytes.
For B=50 and life=36, horizon 86 still needs the base for a birth at
(49,128), read at (85,0); horizon 87 does not. Initialization is separate
from base presence: expiry never establishes another base or moves the horizon.
Only a reset permits another initial sample.

A new history has an invalid base until its first sample. For life 36 and depth 16
the ring has 64 slots: 4,096 logical slot bytes. With its base the transport is
65 entries in 87 records, 4,176 bytes. Expiry keeps those offsets and that length.
Two records per entry would cost 6,240 bytes; dense packing saves 2,064.

An entry is a sample or a fill, and says which. A sample is what a presentation
read. A fill is always the line between the two samples that bracket it, and
is never the source of anything. Its density is the later sample's density;
its source tick is that sample's tick. A broken later pose places the gap at
the later pose and forbids a fractional join across the break.
After a restore to T, samples after T go, and fills whose later sample is gone
go. Nothing about the discarded gap is remembered. The next sample fills from
the latest retained sample at or before it, found in the ring. Replacing a
sample at the same tick rebuilds its line from the preceding sample.

An unchanged sample is still a sample. Each slot has a CPU-only optional tick
marker (16 bytes) recording that fact; its value is shared with the preceding
materialized sample. This writes no payload entry bytes. On a later change,
the ring materializes those samples and their constant fills before filling the
new line. Their kind and source then occupy the ordinary entry fields. A marker
is not a fill boundary and remembers no discarded endpoint. The ring retains
one additional predecessor sample when slots wrap, so a gap longer than capacity
still has its actual earlier sample after a restore. This is a sample with its
value, not a cached choice of the latest sample; each lookup searches retained
sample entries and tick markers. Fills never supply a sample value.

The slot count is `next_power_of_two(longest + 2 + restore_depth)`.
The horizon is the first sample tick or newest sample minus depth, whichever
is later, and never moves backward in a history. Unchanged samples also advance
it; base expiry can therefore invalidate the reserved base bytes on such a call.
Rounding slack does not promise more restore depth. The tick's low bits select
its slot. A sample inspects at most `7*capacity+3` entry/marker candidates,
changes one tick marker, may retain a displaced predecessor, and writes at most
capacity payload entries. An unchanged sample writes zero payload entries.
The development counters count scans, metadata updates and materialized entries;
there are no counters in a delivery build. Restore scans both bounded arrays.

`Ring::restore(Some(T))` returns `Restored::Retained` within the horizon.
Deeper restores and `restore(None)` for a load or another history clear the ring
and base and return `Restored::Reset`. The next sample establishes the fixed
base for older births. Several restores before presentation apply the least
tick: a later restore cannot recover discarded samples.
`Ring::sample` retains its `previously_read` argument for interface compatibility;
only the samples actually read by the ring define a line. The argument is ignored.

Trails keep their visible point count plus `restore_depth` historical points;
at most one point per tick makes that sufficient across the same horizon.
`TrailPoints::restore` returns the same two cases. A reset clears every point
and fixes a new base at its next sample; no pre-load trail shape is promised.
`TrailPoints::payload` uses the same packing: the base then the visible points
in chronological order, with zero tail padding. Historical points stay on the CPU.
The trail base uses the same inclusive retention inequality with its rounded-up
life. Expiry zeroes its reserved 64 bytes without changing point offsets or
reinitializing the trail. Breaks mark disconnected segments; older points remain
available to restores.

The test model keeps every sample forever in a vector, marking abandoned samples
inactive, and directly evaluates the two bracketing samples. Its trail model
keeps every accepted point and selects the last visible points after restore.
The exhaustive test uses life 2, depth 2 and phases 0, 1, 128 and 255. Its event
alphabet is moved or unchanged samples after 0, 1, 3 or 11 ticks, a pose break
after 3 ticks, a restore to every tick from the horizon to the highest tick read
(including forward restores after earlier ones), a restore just below the horizon,
and a load. Every prefix through six events is checked. Materialized entries
and every live birth are compared, including births that density refuses.
`every_host_history_through_six_events` is ignored in ordinary suites because
its full enumeration can exceed one second; `ring_and_trail_model_smoke` runs
through two events on every check.

Motion uses ten terms of each integral's series in Horner form for
`drag * age < 1`, and the exponential forms from 1 onward. At the longest life
of 3,600 ticks at 60 Hz, midpoint integration immediately around both 1/16 and 1
holds position and gravity's contribution within 0.0002. Consecutive phase
readings around the switches must not move backward.

`WGSL` includes the shared colour and curve definitions once, followed by:

- `fx_sub`, `fx_mul`, `fx_mix`, `fx_draw`, `fx_fraction`, `fx_admit`;
- `fx_div`, `fx_offset`, `fx_slot` (age or low birth-count word);
- `fx_a`, `fx_b`, `fx_motion`, `fx_velocity`, `fx_life`;
- `fx_origin`, `fx_direction`, `fx_initial`, `fx_place`, `fx_frame`, `fx_tint`.

The shader supplies validated payload fields and dimensions 2 or 3. `fx_slot`
receives the displayed tick as low/high words, its phase byte, start low/high and
phase, end low/high and presence, slot offset, period, burst flag, and whether
the result is the birth count. Query age first: 0xffffffff means no birth. A valid
birth count may itself equal 0xffffffff. Life and density can then refuse the
birth. `Particles::at` composes these functions for the hostless report. The
renderer supplies displayed time, already accounting for presentation's lag.
Math primitives are the pinned math crate on CPU and WGSL builtins on a device;
only device tests can qualify their floating-point tolerance.

For rates, the table chooses the first m in 1..256 whose rounded q gives relative
error below 0.00001, otherwise the closest of those candidates. A period contains
`ceil(ceil(256 * (life + jitter)) / q)` groups of m slots, with each group's offsets
`floor(j * q / m)`. The five required rates are exact at 60 Hz: 40 uses (384,1),
200 (384,5), 520 (384,13), 3200 (24,5), 4800 (16,5). Multiple births may share a
step. A finer 16-bit step alone still rounds 4800 to 4801.17 at 60 Hz, and would
require eleven division bytes; the selected representation retains nine bytes.

`admit` sorts requests by owner and part, accepts whole generations, and rejects
the suffix after the first request that cannot fit either budget. It leaves every
rejected owner's request available for the producer's report.

The timing example derives all fields of a 3D burst report. Its hypothetical CPU
transport has 16 words (64 bytes): slot, birth tick low/high, birth phase,
generation, position xyz, velocity xyz, size, colour, picture frame, spin,
stretch. This is a stated transport size, not a measured device upload; the
hostless lane has no device producer. The timing includes table preparation.
