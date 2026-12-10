# Read a game page on a phone

Run these commands from the repository root on the serving Mac. Set `PAGES` to the directory of built delivery pages. Use a dedicated reading origin and an unused port (default 8765). Connect one authorized Android phone by USB, or select an attached phone with `ANDROID_SERIAL`.

```sh
export PATH="$HOME/.bun-1.4.5/bin:$PATH"
bun game/trials/phone/android.mjs --page "$PAGES/drift" --out android.jsonl
bun game/trials/phone/report.mjs android.jsonl
```

For a three-round sitting, run the following from the same shell.

```sh
bun game/trials/phone/android.mjs --pages "$PAGES/drift,$PAGES/greybox,$PAGES/plant-life" --rounds 3 --out sitting.jsonl
bun game/trials/phone/report.mjs sitting.jsonl
```

Each round starts one place farther along the page list. Between pages the driver waits for the battery to return within 1 °C of the sitting's start or for three minutes to pass. The next row records which condition ended the wait, its duration and the temperature. The final `PHONE` line gives the number of saved runs and start, peak and end temperatures. Use `--dry` to print the commands with redacted selectors. To measure Watchfire, select its page and pass `--trees 10000` or `--trees 64000`.

## Device safety and receipts

Android reads battery temperature and thermal status before launch and on monotonic targets 2,000 ms apart throughout launch, play, cleanup and cooldown. Each pair of read-only commands runs concurrently with a 1,500 ms bound per command. The dispatch deadline is 50 ms after each target to allow for host timer scheduling. A status that rises and clears between two polls is unseen. Each row carries this limitation and the samples from the sitting's start, including poll targets, start and end times, values and failures.

A battery rise of at least 5 °C from the sitting's first sample exits 75. Any nonzero thermal status exits 76. A failed read or missed poll deadline exits 77. An interrupt or a missing receipt also ends the sitting. A stop ends further launches.

The launched URL carries a fresh secret in its fragment. The reading, displayed result and departure receipts require the secret. The server accepts one reading and one displayed result per page. On a device run it checks the compiled Wasm response's SHA-256 against the file, requires a 60–62 s window and ordered worker tick and build samples inside it with both ends within 2 s of the boundaries. A final frame that reports a rest can precede the end by more than 2 s. A tick stream that ends early must also report rest on its last turn. The page's positive animation intervals must sum to its window within 1 ms. A hidden transition from page startup through posting voids the reading.

The measured tab navigates to a quiet page on the same origin. That page checks the tab's identity, deletes the garden's private database when applicable, acknowledges departure and navigates to a blank page. On interruption the driver requests that quiet page explicitly. Android removes its reverse mapping and checks the selected device's mapping list. If Chrome started stopped, it stops Chrome and verifies its process is gone. Each outstanding cleanup action gets one retry. The first stop reason and exit status survive subsequent failures. Outstanding cleanup is named in the output.

The device reading stays staged on the Mac through cleanup and the final thermal check. The Mac then appends the row with its outcome and complete thermal history. An interrupt or thermal stop during that append gets its own sitting row and ends further launches. Stops before a page posts produce a diagnostic row. The reporter refuses a stopped page and shows a later sitting stop after the saved page tables. Original single-run files without an outcome remain readable.

This instrument does not yet read an iPhone. A cabled iPhone needs a verified route to a secure page and a launch that preserves the owner's open browser session.

## What a minute measures

- The instrument serves the release page with cross-origin isolation and `no-store` headers, a parser-blocking page driver and a worker prelude. It adds page animation callbacks, timer reads and one retained sample allocation per sampled module call. Hashing, serialization and posting follow sampling. The delivered Wasm stays byte-identical.
- The exact tick mean divides the sum of advancing-call durations by the sum of their tick counts. For a call taking d ms for k ticks, the amortised percentiles charge d/k to each tick and the conservative percentiles charge d to each. Both use tick-weighted nearest ranks. The report also gives the unweighted advancing-call p95, the longest of all tick calls and the count of calls over the bar. The p95 verdict is **under** if the conservative p95 is strictly under the bar, **over by the batch rule** if the amortised p95 is strictly over, and **not established** otherwise. The comparison uses the measured values before display rounding. The batch rule can read over even when the individual tick p95 is under. Bars are 4 ms for Drift and 12 ms for spatial games.
- Module frame call time brackets the Wasm export. The second frame duration runs from entry to the first returning queue submit. Both are elapsed times on the worker. GPU completion and screen presentation occur later.
- The pacing table measures the gaps between successive worker frame build starts. Screen presentation is unobserved. The modal gap is the centre of the most populated bin, with a width of 0.25 ms or one worker clock step, whichever is larger. Gaps round to the nearest centre, halfway up. A tie goes to the shorter period. The median, nearest-rank p95, counts strictly over 100 and 250 ms, and longest gap cover every gap.
- The garden can rest between actions. Those rests appear as gaps. A live turn can request a final frame before resting or rest after its previous frame. The instrument marks that frame with `restAfter`. The late shares count gaps strictly over 1.5 and 2.5 modal periods, excluding marked gaps from both numerators and the denominator. Each marked gap counts as one rest. Earlier phone readings lack the rest answer. For them the table prints both shares over all gaps and over gaps of at most 250 ms, using the same modal period. A long gap alone cannot identify a rest.
- Each one-second route slot (200 ms for Watchfire) records `run` after its input changes finish within the slot, or `missed`. Incomplete routes retain their samples and appear in a separate list of missed slots. Historical readings have a separate table for unrecorded coverage. A window closing in a module-reported rest shows the time from the last build to the window end.
- The JSONL retains the page animation intervals in `intervals`, labelled **driver's clock**. Their sum gives the driver's sampling window.
- The host start-up stamp is the host's `firstFrame` when it returns the session. The navigation timeline records document response end, worker prelude entry, module fetch start/end and transferred bytes, adapter and device request spans, first tick call and first returning submit. Worker marks use the page's time origin. Overlapping observed spans share one interval. Time outside the measured spans is unattributed. A first tick after the host stamp still appears as a mark. Earlier files have only the host stamp.
- Means retain sub-quantum precision. Displayed call-duration percentiles round to the clock quantum with a floor of one quantum. The JSONL retains the raw calls, inputs, intervals, counts and sums, adapter and canvas details, initial and final Wasm linear memory and delivery sizes. Desktop runs also record host load.

`bun game/trials/phone/serve.mjs --page <dir> --out <file>` prints the launch URL for a standalone browser run. Keep that URL with the operator. GET `/state` reports how many readings have been staged. Use `bun game/trials/phone/desktop.mjs --page "$PAGES/drift" --out desktop.jsonl` for the repository browser acceptance, optionally with `--engine webkit`, `--seed no-wrap` or `--seed no-move`. Give seeded runs separate output files.
