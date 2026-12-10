# Kernel oracles

LLP 1177 §3 and LLP 1172.004 E1 govern these reference copies from
exact2 commit `9d95ed765`. The commands in `copied/kernel.toml` run each
crate’s own suite, including the recorded browser comparisons.

## Recorded Chrome layout

`tests/it/browser_cases.rs` describes the capture method: literal HTML/CSS,
measured with `getBoundingClientRect` relative to the outer box, using
content-box sizing and a 16px font with 18px line height. The literal cases
and `tests/it/fixtures/browser_*.tsv` cover block, flex, grid, replaced sizes,
ratios, containing blocks, absolute and sticky positioning, columns, scroll
padding, zoom, controls and paint order. `tests/it/reader.rs` also checks the
literal `tests/it/fixtures/reader.html` geometry. These run without a browser
as part of `cargo test -p exact-kernel`.

`tests/it/layout_equality.rs` compares incremental, fresh, replayed and
rehydrated layouts using raw float bits. Its `size_cache` module compares
cache policies and baseline behavior. The default suite runs the bounded
seed sets; tests marked `async lane:` retain the full seed sets for the
hourly lane. Run the ignored correctness checks and the multicolumn
probe (including the full size-cache comparison and seeded differential) with:

```sh
cargo test -p exact-kernel --no-fail-fast -- --ignored --skip table_publication_cost --skip layout_cost_by_shape_and_size --skip measure_calls_by_depth --skip feed_layout_heap
```

This selects ten tests in total, including the diagnostic multicolumn probe.
The four excluded tests are measurements, not correctness checks. The hourly
registration in `copied/kernel.toml` has `gate = false`. The ordinary crate
commands do not run ignored tests. The loop lane must schedule these commands;
no scheduler is provided by this crate.

`tests/it/fixtures/browser_paint_order.mjs` recaptures paint-order probes
through Chrome DevTools Protocol. It requires Bun, Chrome, and the browser
shared `cdpBrowser` driver at `tools/browser/launch.mjs`, supplied by the
web lane. Its protocol client lives under `tools/browser/` too. Run the hourly recapture
with `bun kernel/tests/it/fixtures/browser_paint_order.mjs`, then compare
`tests/it/fixtures/browser_paint_order.tsv` with the committed fixture.
These drivers come from exact2’s `scripts/agent-launch.mjs` and
`scripts/agent.mjs`; they are outside this lane and are not copied here.
The other geometry fixtures document their browser versions and capture
methods in the associated Rust tests; there is no general geometry recorder
in the pinned kernel copy.

## Text line breaks and balance

`textflow/tests/corpus/breaks.txt` records browser line starts at width zero
and dictionary-script word boundaries from `Intl.Segmenter`. The textflow
suite compares the walker against the stored Chrome, WebKit and Firefox
answers. Third-party corpus and code copyright notices remain intact.
`textflow/tests/it/balance.rs` checks balanced line walking; it is not a live
Chrome balance generator.

To recapture the existing paragraphs, run
`CHROME=<browser-executable> bun textflow/tests/corpus/record.mjs chrome`.
The recorder uses the shared `cdpBrowser` driver from `tools/browser/launch.mjs`.
Only Chrome is recaptured here. The stored WebKit and Firefox answers remain
in the corpus and in the Rust comparisons; their live recapture returns with
platform measurement tooling. Recapture rewrites the corpus and records
browser versions, so review that diff before accepting it.

## Native motion and leaf values

The motion suite checks recorded UIKit/Core Animation spring responses from
`motion/tests/fixtures/uikit-springs/ios-27.0.txt`. Its probe requires Xcode
and an iOS simulator; `fit.mjs` inspects the recorded parameter fits. The
numeric and color suites check parsing, printing and CSS arithmetic. The SVG
filter crate has no standalone tests; kernel SVG tests exercise its chain
and wire types. All build output stays in this worktree’s `target/`.

## Limits of the inherited oracle

The pinned copy contains no kernel layout/text web-platform-tests runner.
That integration and live generated Chrome balance/flex corpus execution
remain work for the shared test lane. A green recorded suite does not claim
full web-platform-tests coverage.

The line-break scorecard retains five extra Chrome opportunities across its
Thai and Myanmar paragraphs. The ignored full size-cache generator test
retains multicolumn differences at seeds 138 and 291, in geometry and baseline
modes. These are inherited expectations, not zero-difference E1 qualification.

## External oracle inputs and handoff

The default Rust suites read only files owned by this lane. Build scripts
read the schema, local codec sources, and `tables/scale-measured.md`; runtime
tests use retained local fixtures.
The following exact2 paths are needed to reproduce or schedule the broader
oracles. They are provenance and handoff requirements, not hidden inputs to
`cargo test`:

| exact2 path | Purpose and owner of the next step |
| --- | --- |
| `scripts/async.mjs` | Discovers ignored `async lane:` tests and schedules qualification. The loop lane schedules the explicit hourly command above; the old scheduler is not a build dependency. |
| `scripts/agent-launch.mjs` | Browser discovery and launch; the web lane provides `tools/browser/launch.mjs`. |
| `scripts/agent.mjs` | `Cdp` protocol client; the web lane provides `tools/browser/agent.mjs`. |
| `scripts/measure-scale.mjs` | Reproduces base-scale provenance; native measurement tooling returns with native hosts. |
| `scripts/measure-scale/ios.swift` | UIKit scale probe, requiring Xcode and an iOS simulator. |
| `scripts/measure-scale/mac.swift` | AppKit scale probe, requiring macOS. |
| `scripts/measure-controls.mjs` | Captures and judges control-role pixels; returns with native control measurement. |
| `scripts/measure-controls.test.mjs` | Checks control-role provenance cells and the pixel judge. Its table check needs the provenance page below. |
| `scripts/fixtures/control-roles/` | Control measurement app, its authored and plain variants, and platform build inputs. Returns with the control measurement driver. |
| `docs/control-roles-measured.md` | Control-role measurements and per-cell provenance; the schema’s retained fidelity cells refer to these measurements. |
| `scripts/position-reads.test.mjs` | Audits position reads in native hosts. Returns with those hosts and their source paths. Kernel top-layer behavior remains tested locally. |
| `scripts/fixtures/gradients.web.png` | Chrome gradient reference image. The local gradient test retains the sampled color assertions; pixel recapture returns with the painted host. |
| `host/android/reference/rows.json` | Traces Android metrics to platform toolkit symbols at the pinned version. Returns with the Android host. |
| `host/android/reference/tokens.mjs` | Verifies those metric values against the pinned platform source; requires the reference Gradle project and dependencies. |

There is no kernel web-platform-tests runner in the pinned source to copy.
Adding that coverage and a generated live Chrome balance/flex corpus remains
a shared layout/text testing requirement (LLP 1172.004 E1).

The deferred multi-engine text recapture comes from exact2’s
`textflow/tests/corpus/record.mjs` (Firefox HTTP driver) and
`textflow/tests/corpus/webkit.swift` (system WebKit probe). The WebKit helper
is not kept without its driver. These return with platform measurement
tooling through the shared browser entry point.
