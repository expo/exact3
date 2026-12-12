# A game in a canvas

LLP 1183 D9 to D13 and LLP 1183.000 F3, F5, F8 govern this host.
Acceptance: `bun game/web/check.mjs`. Each name in `tests/browser.mjs` is a
retained mutation, run with `--seed NAME`; that command must fail its behaviour.
Rust has a ceiling of 880 non-test lines; JavaScript has 760.

The delivery build compiles the wasm with the pinned nightly named once in
`build.mjs` (`NIGHTLY`; a test holds the Miri unit and the root web build to it):
`-Zbuild-std=std,panic_abort -Zbuild-std-features=optimize_for_size` and
`-Zunstable-options -Cpanic=immediate-abort -Zlocation-detail=none`, into
`game/target/web-<toolchain>`. `--toolchain <name>` or `EXACT_GAME_WEB_TOOLCHAIN`
(the flag wins) names another nightly, built the same way, or `stable`: the pin in
`rust-toolchain.toml`, with no rebuilt library, into `game/web/target`. Development
builds, tests and native builds use stable. On a nightly a panic is a trap: the
page reports `E0003` once and the loop stops. A refusal a capability raises keeps
its sentence there: the capability writes its receipt before the trap.

Delivery builds run the pinned optimizer, the release's own `wasm-opt` 133, from
`.cache/exact3/binaryen/version_133` under the home directory (or the directory
`EXACT3_BINARYEN` names):
`bun game/scripts/optimizer.mjs --install` fetches the release's archive, holds it
to its SHA-256 and unpacks it there. A build reads each file the optimizer runs
from, holds it to its hash before anything is compiled, and records the version in
`bytes.json`; a binary on `PATH` is never used. Link refusals and tier checks read the
compiler's named module before optimization. The byte ledger counts the optimized
module; its surviving names cannot identify all merged or inlined origins.
Names are then removed from the shipped module. The helper refuses a changed
export name or kind. Architecture and layered-frame checks run both modules;
`bun game/scripts/digests.mjs` also compares nine pins with the native suites.
The same path optimizes the game's module, its mixer and its check modules.
Development builds keep the compiler's bytes.

`--check` holds the total under brotli to `bytes-recorded.json`, one row a toolchain
kind: more than 512 over it fails (remove the bytes or add a grow entry; the 512
are for where the tree is checked out, which moves the bytes by about a hundred), more than 1,024 under
it fails with the number to write, and once a row's total is at or under 163,840
the ceiling itself holds. Brotli, because its bytes are the same on every Bun;
gzip's depend on the zlib a Bun is built with, so gzip is printed and not held.
Rest costs zero callbacks, submissions and polls at 64 and 512 retained bodies.
Live catch-up is capped at four ticks per callback; suspension discards time.
Stopping at rest marks the clock idle. The first wake callback resets its origin
and remainder, running zero ticks; active callbacks keep their elapsed time.
Recovery waits for a wanted frame: a visible live page, or an explicit held draw.
Suspension defers recovery and submission; an owed frame is paid once on resume.
Five losses without a presentation fail the page once, including on a resume or
request. Only a presented frame resets the count; idle held losses cost nothing.
The recovery model checks every event continuation through length seven and
fixed-seed sequences of two hundred events against the worker and its assets.

The ABI uses an opaque session pointer and one session-owned input allocation.
`session_new(generation, identity)` allocates it; `allocate(session, length)`
reserves input. `make` reads canonical arguments followed by eight seed bytes.
`input` reads exactly one canonical core `InputEvent`. `attach` and `resize`
take view id, integer pixel width and height, and pixels per point.
The page validates and rounds the dimensions before either side changes. `detach`
releases the view. `advance` takes a tick count. `frame(view, phase)` encodes
one frame; `output`, `output_len`, `output_arena_len`, `output_staged` describe
its memory. The binding calls this ABI and consumes or owns the frame before
`draw(submission, view, phase)` returns; it exposes no encoder token. `report`, `hash`,
`save` and `load` read or replace state. `rebuild` installs a new GPU generation.
Status zero means success; a refusal is nonzero and names its fix in `message`.
A delivery's refusal is a code; the worker fetches `refusals.json` at the first
refusal that needs it, once, and shows the code with "the refusal table could not
be fetched" when it cannot. The first delivery does not count or request it.
After a panic, `panicked` remains set and the session cannot resume.
The instance admits only one session, including after freeing it. Its panic hook
writes the message and location into a fixed 1024-byte UTF-8 buffer, read through
`panic_message` and `panic_len`; the worker reports it once after a trap.
Every pointer belongs to one wasm instance and is invalid after `session_free`.

The game supplies producers through `WebGame` and invokes
`exact_game_web::export!(GameType)`. The renderer and host are not generic.
The fixture wraps drift to add held movement and a saved pointer receipt;
its native hash pin is specific to this script.

Run `bun game/web/build.mjs --game drift --serve` and open the printed loopback URL. A page is described beside its game (`page.mjs`, read by `pages.mjs`).
The normal page runs live; `?held` exposes explicit control through `window.game`.
`advance(n)`, `draw(phase)`, `save()`, `load(bytes)` and `clock('live'|'held')`
return promises. `?rest` starts still bodies. `?allow-fallback` explicitly allows
a fallback adapter. Without WebGPU, the page displays the refusal and remains usable.
Core input schemas are generated by the fixture's native `schema` example.
Page and worker envelopes are constructed from `messages.json` through the
generated `protocol.mjs`; unknown fields and invalid types are refused.
`next_tick` reads the core's admission index: the number of completed ticks,
before the next tick increments it. The host keeps no duplicate tick counter.

`bun game/web/tests/seeds.mjs` runs the retained browser mutations.
`--record` on the acceptance command records bytes and timings in
`measurements.json`. `seeds.json` records which mutations were refused by their
own acceptance assertion. Counters, mutation hooks and the timing loop exist only
in the build's `check/` copy. Production does not import that copy.

The ring instantiates a compiled module and calls its own session constructor;
foreign pointers and caller-written export objects are refused. It captures the
exports it calls. An immediate frame reads in place. Staged uploads own one
arena copy; a queued encoder frame owns one full command-and-arena copy before
returning, with no second copy if it later stages. Loss invalidates fixture
tokens and refuses staged and queued work. Resizing retains the view's camera
and overlay, retiring only the target.

The clock check injects timestamps into the worker's live loop: 240 callbacks
at 120 Hz with input span two seconds at 60 ticks a second. A separate browser
without an automation focus override checks a real hidden interval and the first
resumed callback. A three-second live stall checks the four-tick cap. First-frame
timing ends at worker readiness after submission; presentation and input-to-frame
latency are not measured.

The loss check compares the first explicit fractional-phase picture and subsequent
encoded-frame digests against an uninterrupted run. Handle generations are
normalized for the digests; the first recovered frame includes resource creation.
The picture mutation runs inside the binding before its synchronous consume.

The browser check logs each step, its wait and elapsed milliseconds to stderr.
Launch, debugger connection, page creation, navigation and page scripts each have
15 seconds; an acceptance group has 60 seconds; close and cleanup each have
5 seconds; a build command has 120 seconds. A missed deadline fails the run and
blocks further test work. Cleanup still runs, terminating only owned children.
The final stdout line reports the verdict, cleanup and total elapsed milliseconds.

The check owns Chromium through Bun and connects Playwright over a native
WebSocket transport. Browser process exit, debugger disconnect and profile removal
are separate bounded steps. Each group ends before the next browser starts.
The visibility check uses its own browser without automation focus emulation.
Each invocation serves a private build directory on an assigned loopback port, so
concurrent development and delivery builds cannot replace a page's files.
`GAME_WEB_DIST` selects the build output directory; its default is `game/web/dist`.

`bun game/web/tests/deadlines.test.mjs` runs four retained nonsettling steps through
`check.mjs`: launch, page navigation, acceptance and close. Each has a one-second
seeded deadline; the close seed withholds completion after the child has exited.
The parent gives each invocation 15 seconds and verifies its
nonzero exit, named refusal, dead browser PID, closed port and removed directory.

## Simultaneous touch controls

On a `devices: true` page, add `exact_game_web::export_virtual_controls!();` beside
`export_devices!(bindings(), motion)` or `export_devices!(bindings(), pointer)`.
Bind `PointerMotion` to your look axis. Set `touch-action: none` on the canvas so
the browser leaves drags to the game. Pass a synchronous `touch` function to
`open`. This example keeps Grey Box's stick on the left, turns in the middle
and puts two buttons on the right.

```js
const game = await open(canvas, {
  touch({ startX, startY, width, height, dx, dy }) {
    if (startX < width * 0.4) return null
    if (startX < width * 0.8) return { motion: [dx, dy] }
    return { actions: [startY < height / 2 ? 'jump' : 'act'] }
  },
})
```

The page calls `touch` on down and move with the pointer `id`, canvas-local
`x` and `y`, the start point, canvas size and displacement since the previous
sample, all in CSS pixels. A null result on down leaves that finger to the
game's single pointer. Every other finger owns its controls until up, cancel
or lost capture. Return its complete list of held actions on each sample.
For a directional pad, choose names from the signs of `x - startX` and
`y - startY`. A bridge page declares those names in its `actions` schema.
An action stays down while another finger, a page button or a bound device
holds it.

`motion` adds rightward and downward travel to the same tick sum as captured
mouse motion. It needs no mouse grant. The binding applies its scale and
reverses Y once. Ending a finger keeps its submitted displacement. Losing
focus, suspending or replacing the world forgets all fingers and pending
motion. A fresh down starts a new contact.

## Sound

A game that makes sound invokes `exact_game_web_sound::export!` beside `export!`.
The build is one path for every game (`--game drift`, `lantern-field`, `sounding`),
and checks each where its wasm is packaged: a game whose sidecar names the audio
list (`exact_game_audio::list()`) and whose wasm exports no `sound_new` is refused,
naming the line to add. The page's and the worker's sound glue is written under
`SOUND`, which the build sets for a game that sounds; a silent game's bundles must
equal those of its sources with each gate deleted and the sound files absent
(`withoutSound`), and its wasm must link no delivery queue, so its rows in
`bytes-recorded.json` do not move. A message a capability owns says so in
`messages.json` (`"@capability": "sound"`): a page carries it only with that
capability, and the check runs it on that capability's page. A game that
sounds fetches, beside its page, `sound.mjs` (the page's part), `sound-worker.mjs`
(the worker's), `worklet.mjs` (the audio thread's, a bundle of its own) and
`mixer.wasm` (the mixer module, `game/audio/web`, built with the delivery's
toolchain and flags); they count in its first delivery, under its own rows
(`sounding-nightly`, `sounding-stable`). A test's rollback (`sound_hold`,
`sound_rewind`, `sound_confirm`, and the `rollback` message) is a check build's
alone (`sounding/examples/rollback.rs`); the build refuses a delivery that holds it.

The session is the host and delivers after each advance, load and confirmation,
to the readers made of it (`Session::reader`), a plain function that making a
reader installs, so a session no reader is made for delivers nothing and links none
of it. A reader is its session's: another session's `take` refuses it (`E0117`).
Each delivery is kept until every reader has read it (`Session::take`), at most
`KEPT` (64) behind; a reader past that reads, in one read, how many deliveries it
lost and everything kept. A reader reads entries in order, each tagged with its
history (the world made is history 0, each load begins the next), and one
`Replaced` entry for every load, a load that delivers nothing included. Sound is
one reader: it takes its plays by key, drops and counts the plays of a replaced
history, and begins its stream again at a new history or a loss.
Its ledger and the player's (`exact_game_audio::Ledger`) hold the least 4,096 cue
keys of one history and count the rest, so two of one history agree whatever order
they saw it in; each cue once is claimed for the keys they hold. The worker posts
each batch (`wire::encode`, a tick's commands) to the worklet through a
`MessagePort`, transferred, in order, each once. The page's `sound.mjs` is the one
owner of the `AudioContext`: it runs only after the first `pointerdown` or
`keydown`, while the page shows and the session is not suspended, and is closed
with the game; a context the browser closes is opened again with the same sounds,
and once gestured each opening begins the stream's history whether or not the page
shows. Each opening's `baseLatency` and `outputLatency` are kept in `openings`.
Before the gesture a cue is delivered and dropped, and counted. A world's pause
silences the output and resumes each sound from where it was. A refusal on the
audio thread is the audio crate's (`game/audio/src/refusal.rs`): its arguments are
of fixed size (a sound or a bus is its id), and the player writes its code and
arguments through the shared encoder into a receipt reserved at start, which the
worklet copies into a buffer it reserved and transfers. The page reads the
sentence from the sidecar, once a page session, and names each id from the
sounding game's `refusals.json` (`sounding/examples/sounds.rs`).

The audio thread's clock is the player's (`game/audio/web/src/lib.rs`): two ticks
behind the newest tick it holds, measured as the smallest delay that covers the
worker's jitter (one tick of lead) wherever in the worker's period the audio
thread decides. A tick stretches or shrinks by a millisecond while the lead is
within four ticks of the delay; past that it holds a whole tick, or renders the
excess unheard at most eight ticks a render quantum, keeping its progress, fading
the last millisecond heard and the first after. It never waits for a tick: one
rendered before it arrives is starved, and its batch is late. The held clock
renders only the ticks a test or an agent advances. Starts past the mixer's 256
voices are counted as dropped, by key.

`bun game/web/check.mjs` builds the sounding page on each delivery toolchain and
runs `tests/heard.mjs` on it: under the held clock (an `OfflineAudioContext`, the
same processor and module as the live path) the buffer the worklet wrote, every
frame of both channels with its padding of silence, hashes to the digest pinned in
`sounding/tests/heard.txt`, which the native test derives from `Mixer::render`
(`pin.txt`); live output captured through a `MediaStreamAudioDestinationNode` has
no gap or step over 0.25 through a worker stall; each cue starts once by key
through a rollback and a load; a 200 ms stall, on an offline context rendered a
frame at a time while the worker's clock is stepped as the live one would be, makes
late batches and resynchronizes within 32 frames; nothing renders before a
gesture, while hidden or paused; the session's suspension and closing reach the
context, and an opening while hidden plays when the page shows; a silent game
fetches no sound; the sound message survives the delivery's bundles; a refusal of
bytes, of a render and of a command reaches the page once, named, while the game
ticks and draws. The audio thread allocates nothing in a steady ten seconds, nor
on the live clock through shifts, a skip and a refusal of bytes, of a render and
of a command: `sounding/tests/alloc.rs` counts it natively, with a counting
allocator, since the mixer module holds no unsafe code. Each `sound-*` seed in
`tests/heard.mjs` is a failure one of them, or the build, refuses; `tests/seeds.mjs`
holds every declared seed with the failure it must produce. Which of the two mixer
modules a page loads (`game/audio/web`) is `tests/banks.mjs`'s: it builds the
sounding page with its sounds registered and decoded from bytes that set a filter
or a distance model, and runs each with no browser to its pinned digest.
