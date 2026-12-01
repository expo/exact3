# Browser frame readings

`bun game/trials/compare/browser/check.mjs` builds a check-only page and runs
cubes and sprites at 8,000 and 64,000 instances, with all, one percent and no
instances turning, plus four stationary cells. The camera moves in the first
twelve cells. Nothing here is a delivery
game. It uses the delivery compiler, flags and pinned optimizer, the ordinary session exports,
the ring, a worker and the repository's browser launcher.

Each of five fresh browser processes runs every cell, rotating their order.
Each cell warms 60 frames and measures 120. The output gives medians of the
five run medians, in microseconds: advance, the wasm frame call, the remaining
ring call and their whole. GPU completion and reply draining are outside those
timings. Isolation headers enable the browser's finer timer. Load accompanies
each run. Timings are readings, never pass/fail assertions.

`--against <built page>` interleaves an earlier page with this one, reversing
their order on alternate runs. `--reuse <built page>` measures without building.
The JSON report names the page directory and keeps every sample. `--output`
sets its destination; `--cell 3` selects 64,000 moving cubes. `--idle` keeps the
warm-up and then calls the live clock with no tick due, while still requesting
frames, so it is distinct from the camera-moving still cell.

The stationary cells (12 to 15: cubes then sprites, each at both sizes) keep
the camera fixed. They run the ordinary worker's turn, draw and scheduling
decisions, read from its source, over 120 turns after warmup. The report gives
submitted frames, scheduled callbacks and turn time; at rest both counts must
be zero. The 120 µs frame bar applies only when a frame is drawn. Their camera
bytes must stay identical. The turn time is one block of 120 turns divided by
120: individual resting turns fall below the browser timer's resolution.
`--seed force-draw --cell 12 --runs 1` must fail
the submission count, through this same browser acceptance.

`--seed skip-advance --runs 1 --frames 1 --warm 1 --cell 0` must fail the tick
count check. Every GPU refusal or fault also fails the reading. The frame timer
is inserted only in the check's copy of the ring; no timer enters a delivery.

`bun game/trials/compare/browser/profiles.mjs <output directory>` measures the
eight deliveries and 64,000 moving cubes with each hot package at level 3,
alone and in every combination. Each setting's five runs are interleaved with
the retained z page. Additional arguments select settings, such as
`render-core:s` or `render-core:3,store:3`. The build uses the same settings via
`EXACT_GAME_WEB_SPEED`. A setting is diagnostic until its bytes and time justify
making it the delivery default. Each build retains its log, refusal and byte
reading; a failed page is never reported as qualified.

`sample.mjs <built page> <named wasm> <output profile> [cell] [frames] [interval-us]` samples the
worker after warmup. The defaults are cell 5, 600 frames and a requested
100 µs interval. The profile identifies the synchronous submission as
`sampleFrame` and its timer reads as `readFrameClock`. The raw profile keeps
each sample and its observed interval. The output gives the frame count and load. The profiler changes timings; use the main
reading for costs. Remove this directory's `target` and `dist` after measuring.

`--floor --cell 3` also records the lengths and CPU time of the ring's buffer
writes, followed by one bare write of the largest upload into a retained buffer.
The bare write is outside the frame timing. Its final bytes are read back from
the GPU and compared with the source. Cell 0 supplies the 8,000-instance reading.
`--floor --seed skip-floor --cell 3 --runs 1 --warm 1 --frames 1` must fail that
same byte comparison. Floor readings include the upload timer's overhead; use
ordinary paired readings for the frame bars.

`bun test game/trials/compare/browser/pass.test.mjs` holds pass descriptors to
one per retained command plan at eight and sixty-four submissions, and refuses
the mutation that builds them again on every submission.

`bun game/trials/compare/browser/upload-check.mjs --output <readings.json>`
compares direct writes from non-shared Wasm memory and reused ordinary buffers,
byte and float views, explicit ranges and subarrays, split writes, three mapped
staging buffers and buffers mapped at creation. It runs five fresh browsers,
including main-thread controls. Every variant changes a sentinel and reads all
its destination bytes back. `--seed skip-write --runs 1` refuses the missing
upload. Pool timing separates copying, unmapping, encoding, submission, asking
for a map and asynchronous remap completion. Exhaustion uses a verified direct
write. The pool's iterations are paced by animation frames; direct-write
iterations await queue completion outside the measured call.

`check.mjs --uploads --cell 0` and `--cell 3` count actual GPU buffer creations
and large direct-write fallbacks over 120 frames after 60 warm frames. Both
counts must be zero. The last frame's upload ranges and bytes are compared
with its recorded commands and GPU readback. Only this diagnostic adds the
copy-source usage needed to read the destination; ordinary timing does not.
`bun test gpu/ring/tests/uploads.test.mjs` checks the same allocation and fallback
bounds at 8,000 and 64,000 poses, pool exhaustion, holding, loss and range refusal.

The upload oracle records the handle-to-buffer association from each creation,
compares observed write destinations, and reads the expected destination. Its
retained wrong-destination seed uses two equally sized buffers. The diagnostic
`--uploads` build also instruments ring-owned allocations: a warmed moving frame
has at most eleven explicit allocations during submission at both instance counts.
A camera-only submission has at most ten.
Remapping a large upload allocates one ring-owned byte view asynchronously. The
browser also allocates a mapped ArrayBuffer and mapAsync Promise. The single-upload
law includes that remap and reads eight. `--seed ring-allocation --uploads`
adds one allocation in the submission path and must fail the same bound.

`upload-check.mjs --middle` checks a 1 MiB write at offset 4 MiB in a 10 MiB
destination, including every unchanged byte outside the range. Direct and pooled
variants use the same device and payload; their timings remain diagnostic.

`upload-check.mjs --sprite-poses` reads 20-, 24- and 40-byte payloads at 8,000
and 64,000 instances, plus the unchanged camera pose. It measures bytes and
upload time only: no pose format and no shader changes.

The trial's development tests count whole-page derivation, order evaluations and
mirror copies for the cube and the sprite scenes turning, sliding along x and
sliding along y.

`--draw-floor --cell 5` captures a warmed camera submission, checks its device-call sequence
and both upload lengths, then times only those calls with the same
resources at animation-frame intervals. GPU error checks and comparison with
the ordinary frame's pixels run outside the timer. The per-frame microseconds
are in `readings[].drawFloor`. The other camera cells work the same way.
`--draw-floor --cell 5 --seed skip-draws` must refuse the picture.

`processor/check.mjs counts <new.ndjson> <main page> <candidate page>` measures the renderer
and GPU processes with macOS lifetime counters. The page directories need distinct names.
Five fresh browsers alternate the two pages. Each cell draws 600 frames, then receives
animation callbacks at rest for the same duration. Both windows finish queued GPU work.
Each output row contains both snapshots, the resting rate subtracted per drawn frame,
the dedicated worker's CPU time and the host load. The reading estimates the processor
work this comparison page adds by drawing in the renderer and GPU processes, including
the comparison harness, reply polling and compositor. The delivery worker has a different
loop. GPU execution time is outside these macOS counters.

With `burst` in place of `counts`, the worker advances and draws twice in each of 120
animation callbacks. Before timing, two draws must send distinct camera matrices to the GPU
queue, submit a command buffer each and receive both commit replies without a device fault. Consecutive rows give the first and second tick, module frame, ring
and whole times in microseconds. Both modes accept optional frame count, browser count
and comma-separated cell indices, in that order. A shorter run checks the instrument.
