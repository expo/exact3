# LLP 1229: Contract Slate v1 design audit: grammar consistency, evidence, surface size, and amendments before the `slate-1` freeze

**Type:** Research
**Status:** Recorded, 2026-12-08
**Systems:** `contract/`, `plan/`, `web/`
**Related:** LLP 0000, LLP 1172 (P9, P15, P17), LLP 1172.013, LLP 1177.010, LLP 1223, LLP 1223.000, LLP 1225, LLP 1225.000, LLP 1225.001, LLP 1225.002, LLP 1227.000, LLP 1227.001, LLP 1227.002, LLP 1227.003, LLP 1228.001, LLP 1228.002, LLP 1228.003

## Summary

This record audits the Contract Slate v1 design ([LLP 1225.000](1225.000-contract-slate-v1-language-design.rfc.md)), its principles ([LLP 1225.001](1225.001-the-design-of-contract-slate.principle.md)), its evidence ([LLP 1225](1225-contract-slate-empirical-and-cross-stack-audit.research.md)) and its cutover plan ([LLP 1228.003](1228.003-clean-format7-slate-middle-end-cutover-and-legacy-deletion.rfc.md)) against each other, against the normative grammar and flagship translations they cite, and against the raw benchmark results. Each finding states its measure; §4 gives the method.

The semantic core holds (§1). The findings fall in three groups:

- **The grammar is not yet checkable (F1, F2).** The normative spec is outside this tree, the prototype checker parses none of the four flagship translations, and the record spells the edition marker four ways.
- **The evidence is stated more strongly than it measures (F3, F4).** Several figures in LLP 1225 §1 do not reproduce from the raw results, Slate's reference programs are the same size as Contract's, and the strongest measured alternative (Contract vNext with transplants, LLP 1223) is absent from the rejected alternatives.
- **Some v1 choices are hard to undo once frozen (F5–F10).** The core surface is as large as the one it replaces, string length has no named unit, four constructs have two spellings, hand-written admission guards defeat `queue` and `latest`, analyzer precision is bound into the edition, and the grammar cannot freeze before the VM does.

§3 lists ten amendments. Six change what `slate-1` code means or whether it compiles, so they land before LLP 1228.003 S4 freezes the edition: A1, A2, A5, A6, A7 and A9. A4 is a decision the record owes before the app rewrites of LLP 1228.003 S1–S3 begin.

Audited text: LLP 1225–1228 at `84ddcc109`. The spec, flagship translations, prototype compiler and benchmark results are under `trials/lang-rethink/` at `8086bbbb8` (branch `lane/contract-clean-slate`), which is not in this tree.

## 1. What holds

These decisions stand as designed. Nothing below proposes to change them.

- **Parenthesized props and the trailing colon (D1).** `tag#id(props):` puts every prop inside delimiters and every child under a colon. Moving or wrapping a prop never turns it into a child, and a formatter can reflow props without a catalog of attribute names.
- **Guard-derived control state (D3).** A `when` guard on the handler sets `disabled`, `readOnly` and Enter-submit admission, and is checked again at dispatch. One rule in one place, so no control can disagree with its handler.
- **`load` as `(current, phase)` with exhaustive `match` (D5).** Loading, stale, failed-refresh and empty are distinct states the view must handle, and a changed argument drops the previous answer.
- **`optimistic:` folded over the confirmed base (D2, LLP 1227.002 D4).** A rejected send removes only its own contribution; confirmed updates from elsewhere survive.
- **Compositor-pure `motion:` (D4).** It cannot write state or send, so honouring reduced motion is deletion.
- **Named state lifetimes (D5); nominal `id`, checked `i53` and finite `float` (D7).**
- **Sequential reads in handlers (D2).** Migrating the tree's own code cannot change its meaning. The legacy checker makes a read after an assignment in the same action a compile error, directly or through derives and calls (`analyze-read-after-assign`, `contract/analyze/src/rereads.rs`, LLP 1172.013). On every in-tree action that compiles, snapshot and sequential reads therefore give the same result. Only source compiled without that check needs a `let` to keep its old reads.

## 2. Findings

### F1. The normative grammar is outside the tree, and none of its flagship examples parse

LLP 1225.000 places the normative grammar in `trials/lang-rethink/specs/slate.spec.md`; this tree has no `trials/lang-rethink/`. The spec's header names it LLP 1222.000.

The prototype checker (`rethink-cli check`) parses 0 of the 4 flagship translations in `specs/flagship-translations.md`. The first error in each:

| Translation | First error | Cause |
|---|---|---|
| `apps/notes` | 2:10 `S007` | The indented record `type Note:`, which spec §1.2 refuses. The example breaks the spec. |
| `apps/shop` parts | 4:1 `S000` | `export style`. The prototype's top-level forms omit `export`, `api`, `source`, `operation`, `query`, `tool`, `context` and `timeline`. |
| `apps/shop` product | 41:51 `S000` | `def valueOf(...) -> string =` with its expression on the next line (translations line 230). |
| `apps/shop` collection | 8:47 `S000` | `def sortLabel(...) -> string = match s:` (translations line 306). |

The last two are gaps in the rule itself, not slips. The spec's organizing rule (§1) admits a mid-line `:` only in type annotations, ternaries and record fields, and allows no continuation outside brackets. Yet:

- **Expression `match` has no legal spelling.** D5 requires `match` over a `load` in `derive`, `def` and `fill`, but the EBNF admits `match` only as a view node. A one-line arm (`"featured": t(...)`, `ok note: draft ?? note.title`, translations lines 307 and 388) puts a fourth kind of mid-line `:` on the line.
- **A value cannot continue after `=`.** The translations do this three times (lines 230, 238 and 289).
- **The spec's own payload union does not parse.** `type Draft =` followed by indented variants (§2.2) fails at 1:13. Flat enums use `"a" | "b"`, so the two kinds of sum type also have two syntaxes.

Two more examples use spellings the spec refuses: `detail.isOk` (line 69; D5 retires `.isOk`) and `json { id, title }` (line 26; `S039` refuses field punning).

### F2. The record describes a superseded cutover and spells the edition four ways

LLP 1228.003 supersedes LLP 1225.002 and builds no Format-6 path for Slate: no `exact migrate`, no Format-6 flattener, no `slate-preview` refusal matrix. LLP 1225.000 D1.4, D7.2 and D10.7 still describe Slate on Format 6 under a preview edition.

The edition marker is the one thing the design promises will never change meaning, and it has four spellings:

| Spelling | Where |
|---|---|
| `slate = 1` in `app.json` | spec header; LLP 1225.000 D1.4; LLP 1225.001 CS8 |
| `slate = "preview"` | LLP 1225.000 D7.2, D10.7 |
| `[contract] edition = "slate-preview"` or `"slate-1"` in `exact.toml` | LLP 1225.002 D1; LLP 1225.000 D1.4 |
| `[contract] syntax = "slate"` during cutover, then `edition = "slate-1"` | LLP 1228.003 D1, D4 |

Two more pairs disagree:

- **File extension.** The translations name files `*.slate`; LLP 1228.003 D4 keeps `.contract`.
- **Bounded queues.** The spec writes `queue(4) key=expr`; LLP 1227.002 D3 writes `queue(cap = N, key = expr)`.

Material written from LLP 1225.002 that explains `exact migrate` or `slate-preview` describes a path that will not be built.

### F3. The evidence tables do not reproduce from the raw results

Each of the 352 benchmark cells is a single run (`rep = 1`). Slate's own headline figures reproduce: on the six core tasks it passed 43 of 48 cells on the first attempt and 48 of 48 in the end, with no escaped defects. The comparison figures in LLP 1225 §1 do not:

| Figure in LLP 1225 §1 | Raw result |
|---|---|
| Contract, core Pass@4: 77.1% | 46/48 (95.8%), `full-v1` |
| Contract, core escaped defects: 8.3% | 0 of the 46 that compiled |
| Pulse / Weft / Ply, core Pass@1: 87.5% / 85.4% / 58.3% | 35/48 (72.9%) / 39/48 (81.2%) / 33/48 (68.8%) |
| Slate, Task 09: 100.0% | compiled 8/8, passed 6/8, `stress-5arm` |
| Contract, Task 09: "—" | passed 8/8 |
| Contract, Task 07: 18.8% | passed 7/8; 18.8% is the first-attempt rate over Tasks 07 and 09 together (3/16) |
| Slate reference programs: 473 lines over 9 tasks; Contract: 644 | Tasks 01–06: Slate 491 lines (409 non-blank), Contract 428 (412 non-blank) |

LLP 1225.001 §1 says Slate "was 30–40% shorter". On the core reference programs it is the same size as Contract (409 against 412 non-blank lines), and about 31% shorter than Pulse (591) and Weft (589).

The raw results support three things:

- A large first-attempt advantage over legacy Contract on core tasks: 43 against 19 of 48.
- The same final pass rate on core tasks: 48 against 46 of 48.
- On stress Tasks 07 and 09, the lowest final pass rate of any arm: Slate 7/16, Contract 15/16, Pulse 14/16, Ply 13/16, Weft 12/16.

The benchmarked grammar is not the locked one. Task 08's failures came from `motion` being an inline style property, and the locked grammar makes it a block. These constructs appear in no Slate reference solution and no flagship translation: `fragment`, `extends`, `optimistic:`, `latest`, `where`, `on mount`, `context`, `operation`, `query`, `tool`, `secret`, `timeline` and `popover:`.

A 24-cell run on a later grammar (`slate-v1.1-gate`, Tasks 07–09) meets LLP 1225.000 §3's Task 07 and 08 targets (8/8 each). It passes Task 09 6 of 8 times with 2 escaped defects, one of them because the prototype checker does not resolve unbound identifiers. The record cites neither this run nor the one in F4.

### F4. The strongest measured alternative is absent from the rejected alternatives

`bench/results/HEAD-TO-HEAD-1223-VS-SLATE.md` compares Slate v1.1 with Contract vNext (LLP 1223 on the production compiler) on Tasks 07–09 with 8 models:

| Arm | First-attempt pass | Final pass | Escaped defects | Mean lines |
|---|---:|---:|---:|---:|
| Contract vNext | 18/24 | 24/24 | 0 | 135.8 |
| Slate v1.1 | 20/24 | 22/24 | 2 | 105.4 |

That record recommends transplanting Slate's semantic gains onto LLP 1223 instead of changing the syntax: guard-derived control state, `debounce` on reads, `motion:`, component-local reads and sends, typed route parameters, and the `i53` and `id` core. LLP 1225.000 §2 rejects only "Current Contract (as-is)", for reasons (a compiler without a CST, five sub-dialects) that LLP 1223.000–1223.003 already address in part.

Most of the Slate program does not depend on the syntax: Format 7, compiled-once components, two-phase settlements, checked `i53` and guard derivation. As measured, the syntax change adds about 22% fewer lines and 2 more first-attempt passes in 24 on stress tasks. It costs LLP 1228.003 S1–S3: every app, corpus fixture and triaged test rewritten. The record states neither the trade nor why the gain outweighs the cost.

### F5. v1's core surface is as large as the one it replaces

LLP 1225.001 §1 counts legacy Contract's 20 top-level forms (8 unused) and 17 component sections (7 unused) as bloat. The spec has 17 top-level forms (§3, `TopItem`), 16 component members (`CompMember`) and 103 keywords: 14 reserved and 89 contextual (§1.2).

The cause is the governance rule (D8; LLP 1225.001 CS8). A v1.x release may add no IR node, and a new IR node or parse change requires a new edition. Anything plausibly needed within the edition's lifetime must therefore enter v1.

The unexercised constructs of F3 are of two kinds, and the record does not separate them:

- **Some answer shipped subsystems:** `operation` (`store/operation/`), `tool` and `query` (LLP 1213, LLP 1216), and `secret` (the keychain broker).
- **Others answer none yet:** `timeline`, `Disclosed`/`withheld`/`apart`/`retired`, multi-window `window=`, and the SSR `render=` policies.

Every core form carries the cost CS7 names: parser, formatter, CST recovery, typechecker, Lean semantics, every host, the editor grammar and Studio.

### F6. Bare `string.length` names no unit

D7.2 makes `.length` and `text(max)` count Unicode scalar values. Scalars are the right stable unit for validation across the stack: they do not change with the Unicode version, and they match the server's character counts. As the unnamed default, though, they match neither the host nor the reader:

- **Hosts count UTF-16 code units.** DOM selection, caret and `maxlength`, and the platform text APIs, all count UTF-16, which is why D3.3 converts at every input boundary.
- **Readers count graphemes.** U+1F44D U+1F3FD is 2 scalars, a four-person family sequence is 7, and `e` followed by U+0301 is 2.
- **The Web pays at runtime.** Every string `.length`, `<` and `.slice` calls a helper (LLP 1227.001 D2).

If choosing the unit is part of writing the feature, the language should not choose it silently. String `<` has the same shape: scalar order is deterministic, but `sortBy` on display text puts "Zebra" before "apple" and "é" after "z".

### F7. Four constructs have two spellings, against one canonical way (P17)

- **`#word`.** Spec §1.2 gives it two positions: glued to a tag head it is an element id, in a value it is a hex colour, and anywhere else it is a syntax error. Handlers write `focus #id` (D2.1; spec §5.1), a third position the rule omits; the prototype accepts it. `#add` is also a valid hex colour.
- **Starting a send.** `start s(args)` and `s(args)` both do it (spec §5.1).
- **`def`.** It names both a pure function (`def f(...) -> T`) and an effectful, guardable handler (`def h(...) when G:`), told apart only by `->`. The two obey different rules about where they may be called.
- **`key`.** It is `key=expr` in `for` and `queue`, but `key "name"` in `device` and `url`.

### F8. Admission is guarded by hand, and the hand-written guard defeats `queue` and `latest`

LLP 1227.002 D3 derives `disabled` from `s.at_capacity`. A handler that starts an `exclusive` send therefore needs no `!s.busy`, and a `queue` or `latest` send stays enabled while it has room. The prototype and every example do otherwise:

- **The prototype does not withdraw admission.** Deleting `!save.busy` from `def add()` in Task 01's reference fails grading at step 19: `expected 'add' disabled=true, got false`. The benchmark measured the hand-written form.
- **Every reference writes the guard.** All 9 handlers that start an `exclusive` send in the nine reference solutions write `!s.busy` in their guard.
- **On `queue` it changes the policy.** The flagship `ProductPage` declares `send addCart … queue` and guards `addSelected` with `!addCart.busy` (translations lines 235 and 249), so the queue behaves as `exclusive`.
- **The field authors would read is missing.** LLP 1225.000 D5.2 fixes the status fields as `.idle`, `.busy`, `.ok`, `.failed`, `.current` and `.err`; `at_capacity` is not among them.

### F9. An `Unproved` verdict fails compilation, so analyzer precision is part of the edition

D7.4 fails compilation on `Refuted` and on `Unproved` at a refined sink, under an interval and `SeqFact` analysis with one level of guard narrowing. Whether a `slate-1` program compiles therefore depends on that analysis's precision. Any change to the analyzer that loses precision anywhere rejects code that compiled before, a change of meaning the edition promise (D1.4) rules out. The record does not specify the analysis normatively: its transfer functions, narrowing depth and joins.

### F10. The grammar cannot freeze before the VM does

Under LLP 1228.003, Slate lowers only to Format 7:

- **The tier-1 apps (S2)** wait on LLP 1227.001 S1–S3, LLP 1227.002 S0–S4, LLP 1227.003 S1–S4, LLP 1228.001 S1–S3 and LLP 1228.002 S2–S3.
- **The freeze (S4)** waits on all of those and on LLP 1227.000.

Until then the grammar has no frozen target. The formatter, the editor grammar, Studio provenance and the 12,288-byte agent vocabulary card (D10.6) all key on it, and the agents that rewrite each app in S1–S3 learn it from that card.

## 3. Amendments

| Id | For | Amendment | Lands in | Before the S4 freeze |
|---|---|---|---|---|
| A1 | F1 | Settle the three open cases: admit a one-line `pattern: expr` arm as a fourth, named mid-line `:` place; allow continuation after a trailing `=`, one level deeper, holding one expression; write payload unions with `\|`. Then bring the spec into the tree and make a parse corpus a gate unit: every Slate block in LLP 1225.000, the spec and the translations. Its W1 seeded failure is a rule breach that the corpus refuses. | LLP 1225.000 D1; spec | yes |
| A2 | F2 | One edition spelling, stated once (`[contract] edition` in `exact.toml`). Restate LLP 1225.000 D1.4, D7.2 and D10.7 for the Format-7-only cutover. Give `queue` one form. | LLP 1225.000; LLP 1228.003 D1 | yes |
| A3 | F3 | Correct LLP 1225 §1 and LLP 1225.001 §1 from `summary.json`. Report the final pass rate beside the first-attempt rate, and cite `slate-v1.1-gate` and the head-to-head. Re-run on the locked grammar with at least three runs per cell. | LLP 1225; LLP 1225.001 | before RC1 |
| A4 | F4 | Add Contract vNext with transplants to LLP 1225.000 §2, with its measured result. State what the syntax change buys beyond the syntax-independent work, and why that outweighs the rewrite in LLP 1228.003 S1–S3, or adopt the transplant path. | LLP 1225.000 §2 | before S1 |
| A5 | F5 | Replace "no new IR node in v1.x" with "no change of meaning in v1.x". An opt-in construct that costs 0 B unused may add IR in a minor version; a new edition is needed only when existing code would mean something else. Then cut v1 to the constructs a flagship app or a shipped subsystem uses. | LLP 1225.000 D8; LLP 1225.001 CS8 | yes |
| A6 | F6 | Remove unqualified string `.length`. Offer `.scalars`, `.utf16Length` and `.utf8Bytes`, with graphemes in a P15 package. `text(max)` names its unit, and sorting display text takes an explicit comparison: scalar order or locale collation. | LLP 1225.000 D7.2; LLP 1227.001 | yes |
| A7 | F7 | Add `focus #id` to the `#word` rule. Keep only `start s(args)`. Give pure functions their own keyword. Write `key=` everywhere. | LLP 1225.000 D1, D2; spec | yes |
| A8 | F8 | Implement `at_capacity` withdrawal in the prototype before the A3 re-run; its W1 is the Task 01 mutation of F8, which must then pass. Refuse `!s.busy` in the guard of a handler that starts `s`, with a machine-applicable fix that deletes it. Add `at_capacity` to the D5.2 status fields, or state that authors never read it. | LLP 1227.002 D3; LLP 1225.000 D5.2 | the refusal, yes |
| A9 | F9 | Either specify the refinement analysis normatively, with precision that may only grow (a W1 corpus of programs that must stay `Proved`), or make `Unproved` a development warning plus a checked runtime fault with a machine-applicable fix. | LLP 1225.000 D7.4 | yes |
| A10 | F10 | Freeze the grammar as its own step, before LLP 1228.003 S2: the A1 parse corpus plus golden `exact fmt` output. The edition stamp still owns semantics. | LLP 1228.003 | before S2 |

Under A5, a guard can also carry its reason (`def save() when ready else "Enter a title":`), reusing `operation`'s refusal syntax to give a disabled control an accessible description. That addition is opt-in and erases when unused, so it can follow v1.

## 4. Method

All paths below are under `trials/lang-rethink/` at `8086bbbb8`.

- **Prototype.** Build the checker with `CARGO_TARGET_DIR=<dir> cargo build -p rethink-cli`.
- **F1.** Write each ` ```slate ` block of `specs/flagship-translations.md` to its own file and run `rethink-cli check <file>`. Do the same for the §2.2 union example, placed beside a minimal component.
- **F3 and F4, pass rates.** Aggregate the `summary.json` files under `bench/results/` (`full-v1`, `stress-5arm`, `stress-optb`, `slate-v1.1-gate`, `contract-vnext-gate`, `contract-vnext-fair-07-08`) by arm and task, over `first_turn_passed`, `passed` and `escaped_silent_defect`. The vNext row takes Tasks 07–08 from `contract-vnext-fair-07-08` and Task 09 from `contract-vnext-gate`.
- **F3, program size.** Run `wc -l` and `grep -cv '^\s*$'` over `tasks/0[1-6]-*/ref.{contract,slate,ply,weft,pulse.tsx}`.
- **F5.** Count the `TopItem` and `CompMember` alternatives in spec §3 and the keywords listed in spec §1.2. Search for each construct in `tasks/*/ref.slate` and `specs/flagship-translations.md`.
- **F8, admission.** Copy `tasks/01-notes-async/ref.slate` and `seam.json`, delete `when !save.busy` from `def add()`, and run `rethink-cli grade ref.slate --spec tasks/01-notes-async/grade.json --seam seam.json`.
- **F8, guards.** For each `exclusive` send in `tasks/*/ref.slate`, read the guard of every handler whose body contains `start <send>(`.
