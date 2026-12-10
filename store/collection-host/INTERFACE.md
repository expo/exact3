# Collection worker

LLP 1172.026.005 §6 defines the queue and handover. Supply the module worker to
`store/web-host/owner.mjs` as its start callback. Publish
`collection-worker.mjs` and `view-frame.mjs` next to `collection.wasm` and include
`../web-host/file-layer.mjs`. For projected views, publish
`projected-view.mjs` and `viewport-slab.mjs` beside the frame, plus
`typed-slab.js` at the adapter's configured import path
(`store/collection-host/typed-slab.js` by default).

`collection.wasm` is one of two builds. A publication with no viewport
projection serves the library's cdylib, the canonical build, which refuses the
projected open and the correlated cancel at its queue. A publication that
declares a projection serves the `projected-collection` example's cdylib
(`src/slab.rs`). Build both as link-time-optimized cdylibs with the web link
arguments, as the browser unit's preparation does.

For release publications, build each shared script with
`bun build --no-bundle --minify --outfile=<published-file> <source-file>`.
Keep the original file names and relative paths so the worker can load the
file layer when a store opens and the projection modules when a view selects them.

The page owner has four requests.

| Owner request | Value on success |
|---|---|
| `open` with `name`, `epoch` and optional store options | Store open information |
| `commit` with `strict: true` and four zero bytes | Null, the strict barrier |
| `close` | Null |
| `destroy` with `name` | Null |

The worker refuses every other owner operation before queueing it, with the
operation's name and a direction to use the source port.

On each grant, send `{op: 'grant', key, port}` with a fresh unsigned 64-bit
key and transferred port. The key also identifies the engine's grant.
`sourceGrant(worker)` connects it and returns a caller with `call` and `end`.
Calling `end` sends `{op: 'grant-end', key}` and closes the page endpoint.
Worker termination, a worker error, a worker close, or an uncertain source
commit ends the grant. Pending calls settle as `{unknown: true}`, and the
worker retires the grant's tickets.
Start each grant with an acknowledged `resume`.

| Source request | Value on success |
|---|---|
| `resume` with `source` | Binary `Resume` record |
| `lookup` with `collection` and wire `key` | Wire optional `Row` |
| `coverage` with `collection` and wire `bytes` | Wire `Coverage` immediately beside the cut |
| `begin_page` with `collection` and wire `span` | Binary `Ticket` record |
| `cancel_page` with binary `ticket` | Null |
| `apply` with wire `bytes` | Binary `ApplyReply` record |

Coverage input is the wire tuple `(Key, Cut, bool)`. True selects the side
before the cut. The page calls `begin_page` before asking its server for a
complete span and carries the returned ticket in its `Replace` delta.
Capture, cancel and coverage use the read queue. `Replace` and `Mark` use
the ordinary apply queue and are re-prepared on a retry.

IDs are local to the port. The source can transfer the request buffer.
This slice uses the fixture descriptor in `src/schema.rs`.

The page sends `{op: 'view-grant', key, port}` with a fresh view endpoint
under the source grant's key. It owns one channel and one lease per grant.
The worker ends both channels with the grant. View requests use their own
local IDs and the read queue.

| View request | Value on success |
|---|---|
| `open` with binary `demand` | Binary `Receipt` |
| `move_to` with `lease` and binary `demand` | Binary `Receipt`, or null while credit is spent or the run is current |
| `close` with `lease` | Null |
| `return_credit` with `lease` and `base` | Binary `Receipt` if a run is ready, otherwise null |

Lease and base are unsigned 64-bit integers. A source change may send a
binary receipt on the view channel without a request ID. The worker asks
the engine for a receipt after an accepted apply, capture or cancellation
while a view is open. The engine owns the credit and demand generation.
No worker message is sent to the view for an off-window change.
An oversize demand returns the engine's binary `Refusal` with the measured
size, limit and smaller visible demand.

`viewFrame(sourceGrant)` in `view-frame.mjs` exposes `open(demand)`,
`moveTo(demand)`, `close()`, `current()` and `returnCredit(base)`.
`current()` synchronously borrows the most recent applicable receipt and
run. Its rows carry wire identity, location and body. The frame returns
the revision it actually showed, which can be the prior presented revision
if it skipped a pending receipt after moving its demand. With no outstanding
receipt the helper posts no message. A grant end clears the borrowed run.

A page-side view operation sends one request at most and takes one reply.
A damaged successful update reply retires the active lease, including a push
for the current grant with lease zero, a lease newer than the active one or
no receipt. Only a move or credit reply may answer null. A refused push
retires the active lease and surfaces the refusal. A canonical frame accepts
only a bare reply, with no slab, lease or projection refusal, and refuses a row
body of zero length, the form projected metadata takes.
The canonical Wasm open carries only its demand. The projected Wasm open
also carries the port request ID and returns the confirmed lease separately
from its receipt. The frame checks
that the receipt and any slab prefix agree with that lease.
To retire a damaged projected open, the frame closes with lease zero and
the correlated open's request ID. The Wasm session resolves that ID on the
same view port to the lease it opened, even if the worker did not receive
the confirmation. When the worker refuses a projected open, including one
whose reply it could not build after Wasm confirmed the lease, it queues the
same cancellation before posting the refusal, so a retry finds no lease. A
cancellation the queue cannot take stays pending on the grant and is queued
before the grant's next view open; the store keeps serving. A successful cancellation replies with the retired lease
when it closed one. A `Full` retirement refusal can be retried by a close or
before an open requests a fresh lease.
A source call that changes an open run can post at most one receipt
before the next credit. An off-window change, a current read and a quiet
frame post zero view messages. The receipt consumer copies at most one
256-row reference array and processes each encoded edit once, shifting at
most 256 row references per edit. It copies only new or changed wire rows.

Each read dispatch takes one queue removal and one engine call, regardless of
pending writes. At most eight reads pass a held reply or waiting retry
before the queue gives that work one service step.
A barrier passes waiting writes and held replies. Its first `Busy` with
debt owing gives maintenance one step, then the same packet is tried once.
The second answer is final. Each accepted barrier attempt takes one pool step.
A refused barrier attempt takes none. Accepted maintenance between attempts
takes its own pool step. The barrier's reply is posted without waiting
for debt. Per apply, at most one light sizing
pass and two fresh attempts visit the input's edited keys. Each point attempt
reads one head, at most one token, and at most one primary per distinct point.
A probe reads no further primary groups after the packet exceeds 4,096 bytes.
Each apply commits at most once, with at most one pool step. Maintenance is
charged by the shared debt law. No operation scans retained rows or queues to
decide which request can run next. Open loads reclaim jobs into the engine
once. After serving waiting requests and paid replies, the queue gives
reclaim one bulk slice if no write waits for debt. Its commit uses the
same charge and pool step as an apply. A slice makes no source reply.
An idle settle begins after 250 ms.
A refused maintenance call or pool step refreshes the allowance and schedules
one retry after 5 seconds. A second refusal waits for the next request.

If an internal call throws, the worker posts a held acknowledgement as it
stood and refuses the requests still unexecuted with a standing failure.
It skips closed endpoints and releases the file handles on close without
entering the module again. Close is terminal for its open store. It drains
the requests already queued and delivers held replies, ends the source grant
with any still-outstanding calls unknown, then closes the store.

A view can pass a declared projection to `viewFrame(sourceGrant, projection)`.
The frame snapshots the declaration before opening the channel, reading
each field and each nullable pair's entries once. The declaration
names the collection, row shape and version by number, and
lists the fields as `{slot, name, type}` in projection order. Slots are
zero-based collection field indices. Scalar types are `n`, `b`, `s`,
`i64`, `u32` and `u` (Unit). A nullable scalar is written as `['?', type]`.
Unit projects as null and occupies no cell. An empty field list projects empty
records. A missing field list, nested types and nullable Unit open the
canonical view directly. Open and move snapshot shared demand bytes.
An open also snapshots any demand that waits for a module or lease retirement.
An open with ordinary memory uses the
port's copy. Closing hides the current run at once and cancels an open that is
queued behind retirement. Calls to close share pending retirement. If the
worker returns `Full`, the next close can retry the same lease.

For a scalar projection the worker sends the receipt metadata and one
Transferable TypedSlab for the rows introduced by the receipt, in edit order.
The transfer starts with two big-endian u64 values, the grant and lease.
Its IBSL payload's slab ID is the receipt revision. The frame checks all
three values before publishing rows. A projected open must advance the most
recent lease. A push for a retired slab lease leaves the active lease alone.
Lease zero is reserved and never identifies a retired lease.
A move or credit reply whose binding differs from its request retires the
request's lease. A correlated move or credit receipt must advance the revision
unless another receipt superseded it. A repair reset echoes the submitted
base and advances the accepted revision. An advancing receipt must preserve or advance
the source head. A quiet reply carries no slab. An oversize refusal carries the
complete demand-size record. If worker codec setup fails, its refusal settles
the pending open and releases the view channel. After page or worker codec
setup fails, a subsequent open loads the assets with a retry query. Page and
worker use the same bare codec URLs on initial load.
The metadata keeps shape and version and has a zero-length body for those
rows. Projected rows in `current()` expose `value`. A move retains the
previous row's contents. A view declaring a nested type or a receipt with
an unsupported row shape uses the canonical receipt and exposes `body`.
An `i64` outside the JavaScript safe integer range or an integer outside
the declared `u32` range refuses projection.
If the frame rejects a projected receipt, it retires the lease and surfaces
the cause. A later `open` waits for the lease to close before asking for a
fresh view.
