# The feedback CLI reports a queued retry after the outbox write fails

**Open · P2 · CLI**

Reviewed at `c8fd61b7eb`. LLP 1184 covers swallowed errors and halfway failure.

**Verification** Ran the exact CLI against a local collector returning HTTP 503.

Place an ordinary file at `.exact3/feedback/outbox`, then send a staged diary named `review` to a local collector that returns 503. `exact feedback send --staged review --json` exited zero with `verdict: pass`, `queued: true`, and a path ending in `outbox/review.json`. That file did not exist. An application relying on the result has no queued copy to retry.

The 429/5xx path discards errors from directory creation and the subsequent write. Acknowledge the queued retry only after it has been written. Return the filesystem error and preserve the original staged diary when persistence fails. [Retry path](../cli/src/ops/feedback/mod.rs#L945) · [Error propagation in the ordinary staging path](../cli/src/ops/feedback/mod.rs#L680)
