# Find the first tick where two Drift runs differ

Record the expected turn and a run that steers the wrong way. From the repository
root, use [the pinned Bun](../GUIDE.md#pinned-bun) and `jq` to keep each capsule
from the last JSONL reply.

```sh
cargo build --manifest-path game/Cargo.toml -p exact-game-drift --example playtest
drift=game/target/debug/examples/playtest
record_drift() {
  bun game/dev/playtest.mjs --bin "$drift" --script - <<EOF | jq -ser '.[-1].data.capsule_b64'
{"op":"step","ticks":4}
{"op":"input","kind":"press","action":"$1"}
{"op":"step","ticks":6}
{"op":"export_capsule"}
EOF
}
baseline=$(record_drift right)
buggy=$(record_drift left)
bun game/dev/playtest.mjs --bin "$drift" replay-capsule "$buggy"
bun game/dev/playtest.mjs --bin "$drift" replay-capsule "$buggy" "$baseline"
```

The first replay checks that the wrong turn reproduces. The second compares it
with the reference. Read `data.matched` for the verdict. A successful comparison
returns `ok: true` even when the recordings differ.

Export covers completed ticks. Step after queuing the last input to include it.
If the recorder refuses an input, export fails and leaves the session unchanged.

At `first_divergence_tick: "4"`, entity `0v0` moved in opposite directions.
`detail` names its `Transform` field `0.translation.x` and gives the baseline
value first. For a difference confined to inputs it shows the first changed
frame and event, both numbered from zero. Even if a later turn corrects the
position and the final hashes agree, the recorded prefixes still locate the
first difference.

For JSONL, send the run in `capsule_b64` and the optional reference in
`baseline_capsule_b64` to `replay_capsule`. Both runs must replay on this build
over the same tick range and hash interval. Each must fit the comparison step
budget (6,000 ticks by default). The request line must fit in 64 KiB. For larger
payloads, pass the decoded bytes to
`PlaytestSession::compare_capsule_bytes(&baseline, &candidate)`.
