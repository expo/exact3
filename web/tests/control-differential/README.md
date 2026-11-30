# Native control differential

Run from the repository root after installing the browser used by the web
checks.

```sh
CARGO_INCREMENTAL=0 bun test web/tests/control-differential-browser.test.mjs
```

The check prints its report path. `EXACT_CONTROL_DIFFERENTIAL_REPORT` selects
another destination. `EXACT_CONTROL_DIFFERENTIAL_SEEDS` selects the number of
pseudorandom schedules per fixture and publication, with the first six fixed.
Singles, ordered pairs and interruption families are generated separately.
The report keeps the shortest failing prefix for each fixture, publication
and observation. `awaited.json` groups those signatures by classified cause.
An added, missing or moved prefix fails the check. The default signatures stay
pinned in the expanded run. Newly covered observations enter the ledger at
their shortest prefix in the expanded run.

The publisher builds the fixtures from generated Contract sources. The browser
records native events in capture phase before Exact's handlers can change the
observations. The Rust replay dispatches those payloads through the runner
and reads accepted slots, bound text and control properties from its kernel.
The generated text editors use the admitted plain and list placements. The
publisher refuses the generated repeated-view and mutable conditional editor
shapes.
For authored buttons and routes, the replay dispatches the operation from the
schedule. A missing DOM handler can therefore disagree with the oracle.
The accepted slot on the web is read through its authored text projection.
The windowed fixtures record whether their first keyed slot intersects its
port before scrolling or focusing it. The synthetic input step records a
readonly refusal without assigning a value or dispatching a notification.
Singles and the selected interruption and reconciliation schedules also
check the DOM without test counters. Settled state changes are published
again from the runner's accepted slot values and checked before and after
activation. Each schedule starts in a fresh document. The browser distributes
jobs by schedule length over up to 16 pages, capped by available parallelism.
Rust publishes and replays in bounded batches and keeps the report order.

## Browser-owned steps

| Step | Rule |
| --- | --- |
| Pointer and keyboard gestures, including select type-ahead | Chromium chooses the native events and payloads. Replay uses the observed events in order. The standard defines checkbox activation, range sanitization and select notifications, while the control's UI chooses its gestures. [Checkbox](https://html.spec.whatwg.org/multipage/input.html#checkbox-state-(type=checkbox)), [range](https://html.spec.whatwg.org/multipage/input.html#range-state-(type=range)), [select](https://html.spec.whatwg.org/multipage/form-elements.html#the-select-element) |
| Unsolicited input and change | Assign a proposed value before an `input` or an authored `change` delivery. Without a change reader, dispatch the notification without making a second property assignment. HTML's user update algorithms notify with input before change. Making a different assignment and sending only a notification that Exact does not read invents a platform edit with no input for Exact to observe. [Input events](https://html.spec.whatwg.org/multipage/input.html#common-input-element-events), [select updates](https://html.spec.whatwg.org/multipage/form-elements.html#send-select-update-notifications) |
| Pointer cancellation and Escape | Chromium owns the popup and drag. A cancelled pending observation is discarded. A gesture-free change is fresh after Escape on a closed select with no pending observation. After cancellation of a pending gesture, a bare change without another input or gesture has ambiguous provenance. LLP 1172.011 E16 specifies the observation boundary. [Select updates](https://html.spec.whatwg.org/multipage/form-elements.html#send-select-update-notifications) |
| Focus and blur | Chromium owns the focus target. Blur retires the pending observation without reading a value. [Focus](https://html.spec.whatwg.org/multipage/interaction.html#focus) |
| Disabled and inert controls | Real gestures follow the browser's gates. Synthetic discrete-control deliveries exercise Exact's mounted and enabled door. The same rule for synthetic text deliveries remains a design question. Contract refuses fieldsets, so the fixture adopts a real disabled fieldset at the HTML boundary. [Disabled controls](https://html.spec.whatwg.org/multipage/form-control-infrastructure.html#enabling-and-disabling-form-controls:-the-disabled-attribute), [inert](https://html.spec.whatwg.org/multipage/interaction.html#the-inert-attribute) |
| Route and Back | Check the runner's accepted location and projection. Chromium owns its history and the browser carrier may enter a turn for a repeated navigation attempt that creates no runner delivery. The control-turn count excludes navigation steps. The read count still includes them. [History](https://html.spec.whatwg.org/multipage/nav-history-apis.html#the-history-interface) |
| Range projection | Replay validates accepted numbers through the runner. The displayed number comes from assigning the runner's bound value to a separate native range with the fixture's authored attributes. The range-state algorithm constrains the native property to its bounds and step. The runner's nine-decimal calculation and the browser's property can differ even when the native element is correct. [Range state](https://html.spec.whatwg.org/dev/input.html#range-state-(type=range)) |

The hook writer settles an unread discrete edit at its input notification.
Its change reader keeps an offer across unrelated turns and retires it when
the platform cancels the edit. The differential records those decisions
where the runner's observation differs (LLP 1172.011.000 D5 and D7).
The rebuilt comparison covers settled projections and skips temporary
browser state.
Values sent by a reader pass through the runner's control validation and the
kernel's range or select rules.

## Causes in the ledger

Counts are shortest observation prefixes. A fixture can contribute several
observations and can contribute to more than one cause. ORACLE counts refer
to the untriaged merged run.

| Class | Cause | Shortest prefix | Fixtures × modes | Prefixes | Rule and likely repair |
| --- | --- | --- | --- | --- | --- |
| PRODUCT | An authored write leaves a native text draft in an unwindowed list | g, write | 4 release, 1 development | 15 | The runner's bound text value is `Write`. Release can leave `gBeta` visible. Development also leaves a draft on some repeated equal writes. LLP 1172.011 E16 governs text drafts. |
| PRODUCT | An unrelated accepted action leaves an unread text draft visible | input, bump | 3 × 1 | 9 | The runner commits the count and keeps the bound value. The release flat editor keeps the offered value. Track the edited controlled field for reconciliation after the accepted action. LLP 1172.011 E16. |
| PRODUCT | Retiring a range reads the same observation twice | down, toggle | 1 × 2 | 2 | Chromium emits a change during removal after the input was read. The runtime clears the observation before DOM removal and reads again. Keep the observation through synchronous removal and clear it at retirement. LLP 1172.011 E16 counts one read for the pair. |
| UNDECIDED | Bare change follows a cancelled observation | input, cancel, change | 15 × 2 | 136 | A fresh external change could be accepted without a preceding input. A late notification from the cancelled gesture should be suppressed. The identical payload carries no identity. Specify the boundary for a fresh change after cancellation. |
| UNDECIDED | Synthetic text input reaches a closed gate | input | 5 × 2 | 20 | Exact could apply the discrete control gate to text. It could also accept text notifications explicitly dispatched by script. HTML gates user interaction. Specify the synthetic text policy, then share the door if required. [HTML disabled controls](https://html.spec.whatwg.org/multipage/form-control-infrastructure.html#enabling-and-disabling-form-controls:-the-disabled-attribute) |
| ORACLE | The driver invents a property edit on an unread change | change, bump | 30 × 2 | 150 | Use the notification alone when there is no change reader. The input leg still makes the edit. [HTML input events](https://html.spec.whatwg.org/multipage/input.html#common-input-element-events) |
| ORACLE | Native range property is compared to the runner number | Initial document | 8 × 2 | 16 | Use native range sanitization for the displayed property and retain exact runner equality for the accepted slot. [HTML range state](https://html.spec.whatwg.org/dev/input.html#range-state-(type=range)) |
| ORACLE | Repeated navigation attempt counts as a runner control turn | away, away | 5 × 2 | 10 | Compare the accepted URL and state. Leave navigation attempt counts to the history matrix. [HTML history](https://html.spec.whatwg.org/multipage/nav-history-apis.html#the-history-interface) |

## Fixed regressions

The fixed cases run through the same driver and runner replay. Each requires
the clean publication to agree and the seed to fail on the named observation
at the last step.

| Case | Prefix | Clean → seeded |
| --- | --- | --- |
| Range final clamp | Home | Accepted number `1e-10` → `0` |
| Cancellation mark on a fresh gesture | input, Escape, Home | Seen choice `a` → `b` |
| Unread checkbox repair | input, bump | Checked `false` → `true` |
| Range with hexadecimal step | ArrowRight | Accepted number `1` → `0` |
| Closed select Escape | Escape, change | Accepted choice `c` → `b` |
| Count directly in an unvirtualized list | bump | Count text `1` → `0` |

The six cases use unprobed release and development publications. The
paired-select excess-read seed also runs at both retained sizes and changes
the count from one read to two. All seed anchors check their match counts
before the browser runs. A loading error or incomplete trace fails the test.

## Count law

Let *I* be captured observations of input and unpaired change that require a
control read. Let *H* be reader and action deliveries that enter
a turn, including refused actions. Measured reads equal *I* and turns equal
*H*, independent of retained siblings. Cancellation itself contributes zero.
A paired select key update contributes two turns and one read. Counting an
unread edit and an unrelated accepted action contributes one turn and zero
reads. A range endpoint with one reader contributes one turn and one read.
The check runs these three legs at 8 and 64 constant siblings and repeats the
select leg with a seeded second platform read.

Publisher seeds and measurement substitutions affect served test responses.

## Editor gestures and publication

The named editor sequences hold activation or an HTTP answer open while Chromium
delivers keyboard, pointer and composition events. The activation leg reads the
first animation frame after the published script runs. The resource legs count
one HTTP request. The change fixtures cover acceptance, an equal-model rewrite
and a refusal after a draft write. The held range checks the thumb before release
and the model after release. The checkbox case counts writes to its checked
property. The seeded legs suppress a real change delivery and add a redundant
checked write, and the same assertions identify each difference.

The editor ledger records the exact observed value at each awaited step.
The check refuses changed observations and entries whose discrepancy disappears.
Release still awaits repaint of an activated unread draft and repair after a
cancelled composition with a pending accepted turn. Development still awaits
preserving early drafts and active composition across activation and delivery.

The publication ledger pins the complete artifact set of each generated fixture
without an unread text binding. It also pins the text, select and checkbox
input-only pages and the direct cold route, with raw and quality-11 Brotli
measurements. The app census check compares every artifact in both publication
modes with its recorded publication. The slots fixture records the keyed
non-routed lowering in both modes. The fixture and app census checks use the
same publisher as the CLI.

The dialog pages in the release archive and the two app census pins include the
action buffer that prevents a refused dialog turn from delivering focus actions.
Routed pages that stage early control observations discard the batch in turn
rollback. The app census records this code in both modes.
