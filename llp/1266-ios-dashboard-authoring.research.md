# LLP 1266: What an iOS dashboard port exposed

**Type:** Research
**Status:** Field report
**Systems:** Apple product builder, UIKit, native modules, TypeScript, store, verification
**Related:** LLP 1208, LLP 1209.003, LLP 1245.000, LLP 1258.004, LLP 1264.000

## Corpus and limits

The production collector held one Exact3 submission at 05:59:54 UTC on 15 December 2026. A second count at 07:13:54 UTC still found one submission and 111 items. The collector received the submission at 02:23 UTC. The submission payload and the item table both contain 111 entries in the same order. The opening scope note and 110 numbered observations account for 98 rough spots, four workarounds and nine wins. The author described one dashboard port from an earlier implementation to signed iOS products. The reported CLI version is 0.1.0. There is no source revision on the submission and there are no command events, receipts or acknowledgments. The submission time is distinct from the time spent making the port. Frequencies across apps, failure rates and user prevalence cannot be estimated from this sample.

The port used synthetic service responses, simulator input and recordings, and inspection of signed products. The submission describes local repairs. A successful comparison in the port establishes neither a property of the upstream host nor physical-device behavior. The repository comparisons below use revision `720b8a8b2`. Numbers in the table are the author's entry numbers, so a maintainer with collector access can recover each observation without publishing the source.

## Findings and disposition

| Entries | What failed, what worked and who can act |
|---|---|
| 1–5, 16, 94–97 | Admission, signed metadata, launch, stdout and optional hooks are independent contracts. An open accent passed a checker and failed on launch. Transparent roles left text present in the accessibility tree. A system-directory alias and IPv6 spelling need narrow, platform-specific controls. Reuse product admission, link and packaging checks. An installed URL must both navigate and durably perform the requested action. Reproduce each mismatch with the shipping links before changing shared admission or widening a URL grant. |
| 6–14, 75–77, 80–81 | The first saved dashboard arrived in pieces. A future status record should leave compatible climate data usable. Preserve the original observation time for each retained field. Publish the first usable local snapshot before unrelated reads or image decoding. Distinguish no data, stale data, failed refresh and confirmed empty. Share control slots and title geometry between loading and live screens. These choices belong to the app's source and presentation. |
| 15, 17–29, 78–79, 91–93, 101 | Shared screen Contracts survived the port. Ownership of requests, credentials, pending intent and commits needed more work. A delayed write recreated a row after sign-out. A delayed read overwrote a successful preference edit on disk. Recheck account, key and generation inside the writer. Test by reading the store after releasing a held reply. A successful request cannot confirm a physical action. Case-insensitive HTTP field names affect read reuse; credential, account and value differences must still separate requests. Preserve the retry, challenge and reconciliation rules in the service that owns them. See LLP 1264.000 for the existing per-visit and single-save design. |
| 30–43, 58–60, 73–74, 88, 100, 102 | Settled screenshots missed empty tabs, late bar actions, clipped disclosures, scroll-owner errors and a sheet footer moving out of reach during reversal. Pull state leaked between tabs. On seven simulated switches, 12 of 382 sampled frames were empty before a port repair and zero of 437 afterward. A rapid-switch sample had zero of 209. A paint-only check could still accept the previous destination. Extend the navigation check in LLP 1266.001. |
| 44–55, 61–66, 68–72, 82–87, 89–90, 103–104 | A highlighted row did not prove activation. Fitting labels did not prove a reachable target. Warning text in one earlier light-mode capture measured 1.71:1 against its background; the revised screen needs a new measurement. Two timestamp actions had 15-point text-height regions and a two-point gap. Recheck actual hits, live text sizing, contrast, clipped edges and selected versus disabled states at the mounted scale. Keep the semantic color, hit-slop, measurement and event owners. Sample the action during a hold or reversal; use a bare system control to check the gesture itself. |
| 56–57, 62–65 | A fixed window size did not imply a fixed posture. A keyboard beginning at 640 points covered a field starting at 650. Keep route, focus and draft through posture changes and test the action as well as the field. Keep the existing local-region owner in LLP 1245.000. Design form-specific breakpoints in the app. |
| 67–68 | A native inset-grouped table made its own pressed separators, corners and accessories agree with the OS. The Exact list serves virtual or customized rows. The first useful shared work is an executable selection example across the native-view boundary (LLP 1266.002). |
| 98–100, 105–106 | Foreground polling ran during a background wake. OS registration must occur before the first scene exists. An independent headless carrier raced a mounted scene and lost pending writes during teardown. Qualify the existing durable writer before selecting an installed pre-scene registration. Separate foreground policy from ownership of durable work (LLP 1266.003). |
| 107–110 | The port reported a cold archive saving of more than 12 seconds on a ten-core worker, and warm CI setup falling from over 3½ minutes to under a minute after multiple changes. The compiler thread count, cached Rust archive and CI scheduling have different invalidation and measurement requirements. An iOS build independently depended on a previously produced bytecode file. Fix the build input first (LLP 1266.000). Evaluate compile parallelism independently (LLP 1266.004). |

Entry 59 measured a reduction in maximum horizontal title drift across four simulated folds from 7.21 points to less than 0.03. Entry 60 measured ten warmed folds per run. Median dashboard process CPU rose from 44.0 to 48.4 ms while the Specs screen went from 22.4 to 21.6 ms. The intervals included 650 ms of settling and excluded the render server. Keep the alignment result separate from build speed, CPU cost and hardware presentation.

## Qualification

Use a synthetic service to hold an answer across a commit, sign-out, route change or retry. Inspect persisted values and operation identity as well as visible text. Use a distinct route, label and paint target for a visual transition. Inspect a signed artifact's metadata independently of launching it. Physical touch, real authentication, vehicle commands, background scheduling frequency and update delivery remain unmeasured by this corpus.

## Upstream comparison

| Observation | Status at the comparison revision | Owner and deciding evidence |
|---|---|---|
| App-source bytecode | Reproduced on the device builder. A Contract call with an exported TypeScript function and an imported value was refused until a sibling bytecode file existed. | The Apple builder owns source selection and delivery. Execute the installed bytes after an import edit and compare their digest with the delivery record (LLP 1266.000). |
| Expiration during an outbox claim | Reproduced with the Swift file store and an injected scheduler. Expiration between the owner's budget check and its next claim still removed a row. | The background package owns claim admission. Compare the persisted registration and outstanding rows after expiration before and after a claim (LLP 1266.003). |
| Empty tabs and stale destinations | Observed in the port. The submitted frame counts describe its own changes. | The UIKit walk can qualify an independently driven route, held screenshot and arrived screenshot (LLP 1266.001). |
| A highlighted settings row without a route change | Observed in the port. The presentation choice belongs to the app. | The native-view bridge owns event delivery. Tap the same row again after Back, check the route-derived destination and count activations (LLP 1266.002). |
| Dynamic accent, transparent accessibility roles, signed metadata, URL side effects | Observed in the port. The submission lacks its source, signed artifacts and runtime revision. | A surrogate with a dynamically bound accent on a named text field passed iOS admission and produced a device binary. Reproducing the reported launch failure still requires an installed run with the same authored inputs. For URLs, the app readback must show the expected durable effect. Check the packaged metadata against the manifest on the signed product. |
| Request reuse with HTTP field-name case changes | Observed in the port's service. The submission does not identify a shared implementation responsible for the cache key. | The shared loader already lowercases field names and retains their values in its canonical key. Its independent-lease test expects one wire request for 16 identical reads and a seventeenth with different field-name case. Check the external request owner for comparable behavior before changing a shared key (LLP 1240.001). |
| Writes racing sign-out or edits | Observed in the external app. The port's store and payload were unavailable for replay. | The SQLite stale-handle test, the partition-writer supersession test and the Apple account-origin sign-out test passed on this tree. Each covers its own boundary. The external app still needs a held reply released across a committed edit, followed by reopening and reading the account’s rows. |
| Swift compilation cost | The single-object invocation succeeded with its existing flags. Both explicit thread counts failed on that same invocation. | The Apple release builder keeps its current compiler command. The diary provides no isolated Notes link measurement (LLP 1266.004). |


## Follow-up measurements

A signed release fixture on an iPhone SE reproduced the open-accent failure. The iOS check and release builder accepted a mutable string bound to the root accent. The installed app displayed `style-binding.computed` in place of its status label. The specialized product now refuses a computed paint binding when it can neither bake the possible values nor supply a runtime reader. The repaired fixture chose between two literal colors. Its native switch rendered green and purple on the phone. A simulator test edited the named field and checked the switch pixels for both colors. Keep the shared admission fix and the installed control (LLP 1266.005).

On the same phone, the disable URL reached its Contract route even when the SQLite preference write failed. Foundation's symlink-resolved URL retained a system alias that SQLite refused with `SQLITE_OPEN_NOFOLLOW`. The fixture now calls `realpath` on the trusted Application Support directory, adds only its fixed filename and keeps the no-follow flag. Independent copies of the on-device database contained zero after disable and after a fresh process launch, then one after enable and after another fresh launch. Keep this installed regression and the app-owned example.

The partition writer's SQLite test held two replies for the same preference. After a newer edit, the first reply was refused and the reopened row contained the saved value. After eviction, the second reply was refused and the row remained absent after another reopen. In the release Notes account test, a successful profile reply for the signed-out account arrived after the second account's profile. The second profile survived and both accounts reopened with their own saved edits. Keep both checks. The dashboard's original store and service payload were unavailable for a direct replay.

## Replaying a diary entry

Run `exact feedback audit --json` to find a command in the current session. An author can attach its ID and a small input to one entry:

```sh
exact feedback note --kind rough --summary "Preference lost on relaunch" \
  --receipt "$receipt" --repro-input '/settings/enable'
exact feedback preview --json
```

The receipt records the verb, target, outcome, diagnostic codes, elapsed time and the Exact build revision when available. A note can also carry a sanitized HTTPS fixture URL through `--repro-url`. The CLI redacts the literal sample input and limits it to 4096 bytes. The preview shows the payload before submission. Old sessions can supply receipts that predate revision recording.

## Decisions

Keep source-built iOS bytecode, the expiration fence, the sampled navigation check and the native-row example. The first two correct failures reproduced on the comparison revision. The navigation check retained a covered frame after a correct arrival. The settings test exercised three real row activations. Their checks and limits are recorded in LLP 1266.000 through LLP 1266.003.

Keep the current Swift compiler flags. Both explicit thread counts broke the compile-only product. Installed background registration still needs a shipping writer and a cold-launch handoff. Device-link threading still needs matched Notes measurements. The service-specific freshness, polling, retry and presentation decisions stay with the dashboard.
