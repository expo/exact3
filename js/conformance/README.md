# Pinned package fixtures

Build the package graph and compare both ledgers from the repository root.

```sh
(cd js/conformance && bun install --frozen-lockfile --ignore-scripts --cache-dir ../../target/js-sdk-cache && bun bundle.mjs ../../target/js-sdk-bundles)
export S2_BUNDLES="$PWD/target/js-sdk-bundles"
cargo test -p exact-js-syntax --test bundles pinned_sdk_admission -- --ignored --exact
cargo test -p exact-js-conformance --test sdk_matrix pinned_sdk_operations -- --ignored --exact --nocapture
```

The matrix pins the namespace bundle digests, executable operations, expected
answers and the replies the host gives (`host_replies`). The operation ledger
holds the furthest completed stage, linked units, cumulative fuel, charged
bytes, the checkpoints taken and the first stop for each bundle. Set
`EXACT_JS_WRITE_SDK_LEDGER` to an absolute output path to record and review a
deliberate change.

Each fixture's trace in `traces/` is what the package sent when node ran its
bundle with a recording host fed the same replies: every fetch's method, URL,
header pairs and body, every socket frame, timer delay and cancellation and
console line, in order. The recording context has the language's globals and
the platform units the VM links for that fixture, the VM's clock and random
stream, and no code generation from strings. Record again after a change to a
bundle, an operation or a reply:

```sh
node --experimental-vm-modules js/conformance/trace.mjs target/js-sdk-bundles
node js/conformance/reference.mjs
```

To census internationalisation, run both instruments on the same pinned bundles.
The reference recorder compares every instrumented outcome and host trace with
an uninstrumented run, and reports property reads and calls by evaluation phase.
The syntax pass reports direct and constant-aliased references and names whose
receiver type is dynamic. A unit selected by a computed global key is recorded
in the unit mask even when the source contains no named reference to it.

```sh
node --test js/conformance/intl-census.test.mjs
node --experimental-vm-modules js/conformance/trace.mjs "$S2_BUNDLES" --intl-census
cargo test -p exact-js-syntax --test bundles pinned_sdk_intl_references -- --ignored --exact --nocapture
```

The VM's host compares each request with the trace's next line, field by
field, and releases the recorded reply only on an exact match. The runner
checkpoints at every turn boundary, and forks and restores at each one; every
continuation delivers each outstanding request once, refuses a second or
unknown completion as stale, and must reach the original's answer, fuel,
charged bytes, host records and final image. An operation that never suspends
is checked after it settles.

`family.mjs` draws 480 programs over the fetch family of globals from fixed
seeds (`family-programs.mjs`): event targets, abort signals, requests,
responses and their bodies, fetches and sockets, each a different order of
acts with its host replies at different turns of a virtual clock, and forty
over five things a data module relies on (a body read whole while a reader
holds it, a signal aborted in the reaction that receives the response, a
timeout due at the instant of a host reply, a socket listener added with a
signal, a close from inside a handler) and twenty-four over four more (a
listener that stops the abort event a fetch follows, a streamed request body
whose source fails after the head, a Request refused when made from another,
a listener refused for its signal). It runs each on node's own classes
with only the transport and the clock scripted, and writes the program, its
script, its log and what it sent the host to `traces/family.jsonl`.
`tests/fetch_family.rs` builds each program through the bridge, runs it
against the same script, and holds it to the log and the host record, live
and from a fork and a restore at every turn boundary. The differences that
are intended are named there. Each program links the adapters its own text
names, so the family runs both fetches (the text path, and the one that
holds a body in every form) and both sockets (the one of handler
attributes, and the one that is an event target). Record again with
`node js/conformance/family.mjs`.

`tests/family/hostile.rs` draws 704 more programs that no reference
records: their host completes each operation with any value, fails a write,
and queues a reply behind the turn that cancels it. Each is held to one law:
every promise the program holds settles and no turn fails.

`platform.toml` holds one recorded case per platform unit. `reference.mjs`
records node's own answers to generated URL, UTF-8, header, response and
timer cases; the VM answers each equally or refuses it by name. The fuel
check reads each unit at four sizes from 64 to 4,096 items and bounds the
per-item rate from below and above.

## Replay across targets

From the repository root with `S2_BUNDLES` set as above, run the native example.
Use the same command on an arm64 Mac with the pinned Rust toolchain and the
bundles prepared there.

```sh
cargo run --release -p exact-js-conformance --example sdk_replay
```

The example checks the runnable fixtures, the older checkpoint fixtures and
a generated table of generic array, typed-array and collection calls whose
lengths and indexes sit on both sides of 2^31, 2^32 and 2^53 against
`examples/sdk-replay.tsv`. Each line carries its answer, consumed fuel and
image digest.

```sh
RUSTFLAGS='-C link-arg=-zstack-size=67108864' cargo build --release -p exact-js-conformance --example sdk_replay --target wasm32-unknown-unknown
node js/conformance/examples/sdk-replay.mjs target/wasm32-unknown-unknown/release/examples/sdk_replay.wasm
```
