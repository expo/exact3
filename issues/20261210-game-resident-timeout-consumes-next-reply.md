# A timed-out game command can supply the next command’s reply

**Open · P1 · game dev**

Reviewed at `c8fd61b7eb`. LLP 1184 covers out-of-order completion and the second call.

**Verification** Ran the native JSONL client function with a delayed child process.

Have the child answer an `old` operation after 120 ms and give the caller a 30 ms deadline. Immediately after the timeout, issue `new` with a one-second deadline. The second call resolved with `{ok: true, operation: "old"}`. The child processed both requests in order.

The client deletes the expired waiter, then shifts the next waiter on any reply. A reload that times out waiting for `hold` uses the same connection for the recovery `resume`, so a delayed hold acknowledgement can report a successful recovery before `resume` answers. Correlate replies, preserve expired slots until their replies arrive, or invalidate the connection after a timeout. Test the actual recovery sequence with distinguishable replies. [Reply dispatch](../game/dev/loop.mjs#L76) · [Timeout](../game/dev/loop.mjs#L102) · [Recovery](../game/dev/loop.mjs#L491)
