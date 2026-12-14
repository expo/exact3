# LLP 1263: Landmarks and declarative host capabilities

**Type:** Research
**Status:** Complete
**Systems:** Contract, Core layout, Apple, web, Duo Lab
**Related:** LLP 1123, LLP 1172.007, LLP 1172.013, LLP 1245.000 S3, LLP 1248, LLP 1263.000, LLP 1263.001, LLP 1263.002, LLP 1263.003, LLP 1263.004
**Scope:** Which platform behaviors remain available when an app moves its screen definitions into Contract?

## Findings

Landmarks exercises capabilities in combination. A photo fills a moving header. A map extends behind a bar while the badges keep clear of that bar and the keyboard. A sidebar can retain search focus while the result list occupies the other pane. The distinction that matters for a port is who owns each fact and when it changes.

### R1. Three different pieces of evidence

| Evidence | Observation | Limit |
|---|---|---|
| Mechanically migrated Landmarks template at `51e32047c05ce77a530ec71136fa15f784523e82`, iOS compiler tree `59c8d5e8b6` | First 20 diagnostics include six unresolved reads of five names, thirteen attribute errors and one unknown function. | The list is capped. Repeated errors do not count independent capabilities. |
| Trial with a window environment length and a stationary padded map overlay | All six name errors disappear. The first 20 diagnostics now include nineteen attribute errors and the function error. | This is a diagnostic experiment. A clean build and matching frames are separate checks. |
| Standalone iOS port with five native view types | 13 checks on a 402 × 874 phone, seven on a small phone, six on folded Duo and two on open Duo. Native actions align at y = 66 points. Gallery image bottom and title top agree at 389 and 403. | Simulator observations of one implementation. The 31 general template scenarios and two open Duo scenarios have different assertions. Physical hardware, full frame parity and original-source compilation remain open. |

To repeat the compiler comparison, copy the template's app directory with its modules, migrate `app.contract` with `contract migrate`, then run `contract build app.contract --target ios --json` in that directory. Keep a fresh copy for the trial. Replace the window term with `env(safe-area-inset-top)`. Place a stationary absolute overlay over the map, pad its four edges with the corresponding local insets and position the badges relative to a child filling the inner box. Remove only the displaced declarations and reads. Compare diagnostic classes and locations. An image height containing `50cqh` needs a separate check of the container basis even if name resolution succeeds.

An uncapped rerun at `9a004608ae` raised the diagnostic limits in the CLI, lowerer, type checker and syntax parser from 20 to 10,000 in an isolated build. The migrated template produced 43 errors (36 unknown attributes, six unknown tokens and one unknown function). The trial produced 32 (31 attributes and one function). The difference comprises the five measurement declarations and their six reads. Production limits stay in place.

Of the remaining errors, 23 concern transfer, including previews. Four concern safe-area exclusion and image extension. The others each occur once, for `decoding`, `navigationInspector`, `keyboardgeometrychange`, `searchResultsPlacement` and `escapeHtml`. These are lower bounds on the work. An isolated literal `height="calc(50cqh - env(safe-area-inset-top) / 2)"` fails with `lower-attr-value`. Test the dynamic heights against the actual container before claiming photo equivalence. A viewport unit cannot stand in for a pane.

The diagnostic cap hides later lowering failures. Isolating transfer on a copy exposed five grouped lists with both `appearance="auto"` and `listStyle="inset-grouped"`. The migration in LLP 1172.013 §4 step 2 keeps the list style, ids and keyboard policies on all five. Compare the migrated and hand-written plans separately from checking transfer, app sources and host admission.

### R2. A moving reader changes the question

For a 62-point window top, a controller top of 106 and a child starting 80 points below that controller's top, a sufficiently tall child reads 26 locally. When the title collapses to 47 the child reads zero. The window still reads 62. Replacing every occurrence of `var(--map-top)` with a fresh local read would make the position of a badge an input to its own position.

The compiler treats arbitrary variable names in style rows as design tokens. The five template declarations store measurements. A design token cannot supply a mounted controller's current allocation. Core already measures overlap and stops ordinary local reads at a consuming scroll view. The measured compiler also borrows an unused local edge to identify a keyboard term. A formula mentioning all four edges leaves it no spare edge.

A 466 × 678 headless Chromium fixture with explicit local CSS variables exercises the overlay geometry. With 16-point clearance and a 74 × 46 badge, the badge starts at (292, 582) for an 84-point right strip and 34-point bottom band. Switching the strip to the left and setting a 280-point keyboard moves it to (376, 336). Hit testing selects the map at (32, 32) and the badge inside its rectangle across five states. This checks CSS box behavior with injected measurements. Native gestures and automatic browser measurements need independent evidence.

### R3. Which code still belongs to the app?

| Boundary | Platform responsibility | App responsibility | Design |
|---|---|---|---|
| Window, route, descendant | Measure safe bands, adjusted scroll insets, keyboard overlap | Choose which space to read, photo crop and badge margins | LLP 1263.000 |
| Info presentation and photos | Adapt a presentation, own Back, extend pixels | Select a landmark and tab, author actions and alternative text | LLP 1263.001 |
| Search | Focus, keyboard transitions, placement | Query, result identity, empty state | LLP 1263.002 |
| Transfer | Offer representations, target acceptance, lift and cancellation | Membership, order, duplicate policy | LLP 1263.003 |

### R4. The section and the visible edge

An open Duo search list can scroll its section while the header stays visible. The section’s committed frame and the header’s normal slot bound its travel. UIKit already has the adjusted edge and the active gesture. A lightweight header can have no view of its own, leaving its label in the section beside the rows. Mount the header when eligible so the hit target follows the drawing. LLP 1263.004 defines this case.

## Confidence and exit criteria

Confidence is high for the reported diagnostics and the measured frames. Other applications and host versions need independent checks. Track each original scenario as unchanged, migrated with a stated equivalence test, or pending. A native screen can serve as an oracle while a declaration is being implemented. Remove that screen only after the same inputs drive the same observable results through Contract. Keep compiler acceptance, emitted host behavior and device evidence separate.
