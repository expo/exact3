# Contract semantics

The Lean 4 semantics specifies the part of Contract that the copied runner
and compiler are checked against (LLP 1177 §2–3;
LLP 1172.024 Summary and §6.4). It is copied from exact2 at `9d95ed765`.
The definitions and proofs retain their meaning. The copy's checks, input
sets and measured wall times are recorded in `copied/semantics.toml`.

## Building and checking

Lean is pinned in `lean-toolchain`. With elan's `lake` on `PATH`:

```
cd semantics
lake build
```

The library has no external Lean packages. `Contract` is the default target;
its modules are compiled natively so generated differential-test programs
can call the interpreter as machine code. Build artifacts stay in `.lake/`.
The root Rust toolchain is pinned in `rust-toolchain.toml`.

From the repository root:

```
cargo test -p contract-difftest
cargo run -p contract-difftest -- gate
cargo run -p contract-difftest -- quick
sh semantics/vm-extract/check.sh
```

`quick` compares the affected corpus, 40 seeded random programs and the
lowering of 8 generated programs. Its default base is the merge base of
`HEAD` and local `main`; `--base <rev>` selects another revision. Changed
files include staged, unstaged and untracked paths. A file name without a
known area selects the whole corpus. Type-checker changes also select the
type comparison. The seed comes from the base revision, so reruns on one
branch use the same programs. Repositories without a shared ancestor with
`main` must supply `--base <rev>` explicitly.

The named `gate` selection compares its scripted cases with recorded Lean
expectations without invoking Lean. The hourly
`gate --record` command re-derives those observations without cache reuse;
it fails if the committed recording differs in any byte and never replaces it.
`gate --refresh` explicitly regenerates the recording and its SHA-256 digest;
commit both with intentional input changes. See `gate/README.md`.

Run `(cd semantics && bun install --frozen-lockfile)` before the complete suite
or corpus. The local `@fixture/location` and `@fixture/motion` interfaces
under `fixtures/` declare just the module behaviour these tests exercise;
they do not require the standard packages.

The extraction check re-extracts `runner/src/machine.rs` before checking its
proofs. It requires the pinned Charon and Aeneas installations described in
`vm-extract/README.md`. Exit 77 means unavailable and names the missing
configuration or tool. It is not a successful proof check.

`quick` compares the runner with Lean. Web differential parity for `exact-static-web`
runs against `CoreEngine` and real Chromium under `web/tests/` (LLP 1239 D5).

More focused commands:

```
cargo run -p contract-difftest -- corpus semantics/corpus/resources
cargo run -p contract-difftest -- random --seed 7 --count 500
cargo run -p contract-difftest -- types --seed 1 --count 200
cargo run -p contract-difftest -- lowering --seed 7 --count 500
cargo run -p contract-difftest -- lowering-corpus
cargo run -p contract-difftest -- expansion --seed 1 --count 500
cargo run -p contract-difftest -- numbers --seed 7 --count 1000
cargo run -p contract-difftest -- arith --seed 7 --count 1000
```

These commands use this worktree's `target/`. Failure artifacts include the
program, events and both observations under `target/difftest/`. Random
failures are shrunk without changing the comparison predicate. Known
unsupported module-effect examples stay in `pending/`, outside the corpus;
its README gives the command to run them explicitly.

## The development

| Modules | What they specify or prove |
|---|---|
| `Syntax`, `Components` | Expanded and unexpanded Contract syntax, declarations, types and views. |
| `Binary64`, `Trig`, `Number` | IEEE-754 binary64 over exact integers and rationals; the pinned libm trigonometric kernels; JavaScript number printing and numeric operations. |
| `Binary64Facts` | Correct rounding, ties to even, overflow, monotonicity and exactness of the arithmetic model. |
| `Value`, `Format`, `Route`, `Sort`, `Tabs` | Values and structural equality, UTF-16 string operations, formatting and localization, routing, stable sorting and navigation-tab selection. |
| `SortFacts` | Key ordering, permutation, sortedness and stability. Kept separate so the executable VM imports build under both pinned Lean versions. |
| `Eval`, `Runtime` | Expressions, transactional statements, settlement, keyed rows, timers, gated resources and tasks, queued sends and persisted slots. |
| `Big`, `Axiomatic`, `Invariant` | Equivalent deterministic big-step relations, sound Hoare rules and transaction laws, invariants over reachable configurations. |
| `Observe`, `OracleText` | Canonical observations and replay of scripted events with a recorded oracle. |
| `ValTy`, `Types`, `TypeCheck`, `Soundness` | Values as types, typing judgments, a sound checker, expression and statement type soundness. |
| `TypeInvariant`, `EnvSound`, `SettleSound`, `SettleComplete`, `RenderSound`, `StepSound`, `BootSound` | Slot and environment invariants, settlement and rendering, safety from boot through every reachable configuration. |
| `Vm`, `VmFacts`, `Lower`, `LowerTypes`, `LowerSim`, `LowerSpec`, `LowerProof`, `LowerLists`, `LowerCalls`, `LowerCorrect`, `LowerStmt` | Symbolic VM instructions, expression and statement compilation, and lowering correctness. |
| `VmRows`, `LowerCheck` | Shared executable rows, owner frames, local isolation, bounded call accounting, and translation validation of the real compiler's bytecode. |
| `CompSem`, `CompSemFacts`, `Expand`, `ExpandCheck`, `ExpandSubst`, `ExpandSubstRev`, `ExpandFrame`, `ExpandInstance`, `ExpandMap` | Component-instance semantics, capture-avoiding expansion, differential expansion checks and the expression correspondence proofs. |
| `vm-extract/` | The actual Rust machine translated to Lean and proved to refine `Vm`. |
| `difftest/`, `corpus/` | The Rust comparison harness and authored scripted cases with their property sidecars and assets. |

The core proofs use no `sorry` or axioms beyond Lean's own. In particular,
`dont_go_wrong` and `never_wrong` state that a program for which `check p =
true` boots and steps safely from reachable configurations: values retain
their types, and failures have a `Legitimate` reason rather than a type
error, an unbound name or a pending read. Boundary checks may refuse
non-finite numbers. `conforms` checks finiteness; `ValTy` does not.

The lowering theorems relate the modeled compiler to `eval` and `exec`
under their stated environment, scope, type and writable-slot conditions.
Translation validation separately decodes the real compiler's plan bodies,
runs them on the VM model in reached configurations, and compares their
values or effects with source evaluation. Undecodable bodies and semantic
disagreements fail; structural differences and unsupported source lowerings
are reported by category.

`VmRows` models shared row calls, owner-frame cuts, retained owned-slot
stores, caller restoration and shared work counters. It does not extend the
existing lowering theorems to the sharing transformation. General
correspondence with substitution, matcher scope and binder conditions,
contextual validation of arm-owned bodies and their readers, and refinement
to the runner's row-call implementation remain unproved. `LowerCheck`
validates root-owned rows, including transitive calls; arm-owned rows are
counted as needing an instance environment, not claimed as validated.

Expansion's proved correspondence stops at expressions in an instance's
frame and at the fragment its hypotheses admit. Derive sharing, view and
handler expansion, captured actions, tail calls and their composition into
whole runs are checked differentially. Status queries, `sortBy` and the
binder restrictions named by `Plain` are outside the substitution theorem.

## Differential observations

Each case compiles to a plan and boots the runner, then delivers its script.
The harness emits the same program through `contract lean`, supplies the
runner's oracle transcript, and runs a generated Lean module. It compares
observations line for line after each step:

- `== <step>` and `outcome ok|refused`;
- each attempted commit as `ran <kind> <action> <outcome>`;
- every root slot, derive and resource, queue counts and persisted values;
- host commands and the text of visible elements with `testId`.

The trace distinguishes handlers, tasks, mutation continuations and queue
drains. Diagnostic `#` reason lines are not compared; commit lines are.
`Observe.runScript` runs the traced and original event functions together
and fails with `trace disagrees` if their entire configurations or outcomes
differ, including hidden scheduling state and number bits.

An event first runs due work, then its handler even if the due work refused.
A target without a handler runs neither. `land` drains armed continuations
and queue sends at the current clock without firing timers. Authored inputs
land before expectations and automatic mutation-clock advances; every
advance is recorded and replayed on both evaluators. `clock settle` expands
to explicit advances on the runner before replay. Its sixteen-round bound,
the mutation-clock bound and partial or undeliverable scripts are counted.
`clock until` lands once and reads the result; it never waits for a late
reply in this synchronous world.

The observation detects successful runner commits that have no semantics
trace branch. It marks such steps, checks configuration movement and excludes
them from handler-only `after` property checks. An unsupported first
difference is reported as `OUTSIDE`; missing oracle replies before that
boundary still diverge. Properties expected to fail in dedicated corpus
fixtures must fail on both evaluators, while observations still agree.

The JS driver runs compiled modules under Bun against the web target's DOM
and runtime. It compares outcomes and configurations without commit traces.
For `sin` and `cos`, it supplies the runner's pinned libm bits and repeats
until no new input is requested, at most 32 drives. Only that completed
drive is compared; this does not check the browser's own trig bits.

`quick` and `verify` reuse Lean observations keyed by the embedding, oracle,
events, Lean sources, toolchain and Lake files, and the harness source
`leanrun.rs`. Other commands use this cache only with `DIFFTEST_CACHE=1`.
`DIFFTEST_CACHE=0` disables reuse. Build products, generated modules and
observations are outputs, not check inputs. The copied manifest records
additional Rust, JS, tool and environment inputs needed for check skipping.

## Boundaries and trusted base

The semantics' world answers synchronously and never fails. It does not
model late, failed or reordered replies, reloads, a moving native module,
layout or a device's presentation. Specifically:

- Geometry reads and transport or MIDI resources are unsupported. Module
  reads hold their boot answer as a host fact; a changed answer is outside
  the model. Declared HTTP sources are unsupported.
- Most presentation attributes and virtualized list contents are not
  observed. Tab-selection attributes are evaluated; unopened panels are
  absent until selected.
- A held input keeps the view site selected at arrival. If due work removes
  that view, the input refuses even when the site is later recreated. The
  differential adapter interrupts a case after 4,096 resumptions with the
  input still held and reports the interruption separately from a refusal.
- Resource gates keep a previous value or the type's zero before any answer.
  A runner placeholder, an in-flight request and its `current` flag are not
  modeled. A queued mutation's waiting sends do not make `pending` true here.
- Unicode case tables are absent. Lowercase and uppercase corpus fixtures
  check the runner against expected Bun results and the JS target instead.
- Runtime list, call, string and value-size bounds are refinements of the
  unbounded semantics. A bound refusal is reported as unsupported, not an
  agreement or divergence. The checker still enforces its type-depth bounds.
- Formatting follows the runner's fixed-offset calendar and locale data.
  Localized formatting or `t` inside a pure function is outside the model's
  closed-over-parameters function environment.
- Persisted state uses decoded oracle values of any type; the runtime's
  serialized store format and byte bound remain outside Lean.

The extraction proof's trusted base includes Charon and Aeneas, models of
external standard functions, and the relation between the runner's concrete
`Val`/`Host` instances and the model's instances. It proves soundness of
returning steps and runs, not panic freedom. See `vm-extract/README.md` for
the theorem statements, tool pins and external-function check.

Device-world and shell-protocol proofs are separate future work described
in LLP 1172.024 §6.4. These copied checks do not claim them.

## Verifying an app

```
cargo run -p contract-difftest -- verify <file.contract> --types
cargo run -p contract-difftest -- verify <file.contract> --prove <Module>
```

Verification runs delivered test prefixes, an explore script and adaptive
walks. It checks authored `always`, `after` and `never refuses` properties,
shrinks findings and confirms delivered scripts and a bounded number of
walks with Lean. The receipt gives digests, revision, seeds, denominators,
refusal classes, world boundaries and any unavailable check.

`--prove` regenerates `Apps/<Module>.lean` and builds
`Apps/Proofs/<Module>.lean` if present, otherwise only the embedding. Write
properties over `Reachable`, `Event.step` or an action transaction, and
re-run the command after changing the app. `Reachable.slotInvariant` carries
both slot values and waiting queue answers; `BodyKeeps.of_wp` supplies the
action-body obligation. Use `decide +kernel` for concrete calculations;
`native_decide` adds an axiom and is not used by the core proofs.

The four copied app embeddings and their proofs are omitted until their
source apps arrive at M4 (LLP 1172.024 §6.4). The optional `Apps` library is
available for newly authored proofs without making them a default build
input. No generated app embedding should be edited by hand.
