# LLP 1218: Declarative UI language paradigms for efficient authoring and AI agents

**Type:** Research
**Status:** Recorded, 2026-12-06
**Systems:** `contract/`, `plan/`, `semantics/`, `engine/core/`, `web/`, `cli/`, `studio/`, `forma/`, `session/verify/`, `motion/`
**Related:** LLP 0000, LLP 1115, LLP 1116.015, LLP 1116.016, LLP 1172 (P1, P9, P10, P11, P12, P13, P15, P17, P18, P19), LLP 1172.002, LLP 1172.005, LLP 1172.007, LLP 1172.011, LLP 1172.012, LLP 1172.013, LLP 1172.015, LLP 1172.020, LLP 1172.021, LLP 1172.024, LLP 1172.025, LLP 1177.004, LLP 1177.015, LLP 1177.020, LLP 1191, LLP 1196, LLP 1206, LLP 1209.008, LLP 1209.009, LLP 1210, LLP 1212, LLP 1213, LLP 1215, LLP 1217, LLP 1217.000

## Summary

[LLP 1217](1217-contract-language-pre-release-evolution.research.md) audited Contract from the inside out — compiler footprint, corpus census, and 172 authoring diaries — and [LLP 1217.000](1217.000-contract-vnext-core-consolidation-and-syntax.rfc.md) consolidated the core pre-1.0 fixes. This companion research record approaches the same question from the outside in: **what language mechanisms across declarative UI DSLs, reactive compilers, pure functional state-machine languages, document/configuration languages, and native platform UI models come closest to ideal for describing user interfaces efficiently and for autonomous coding agents to author, edit, refactor, and verify?**

Judging languages by greenfield brevity misleads. Across multi-turn agent workflows, four empirical axes dominate: (1) **spatial locality and context density**, (2) **vocabulary prior alignment without semantic false friends**, (3) **diff and patch geometry under line-oriented edits**, and (4) **zero escaped silent semantic defects** (code that compiles cleanly yet misbehaves at runtime).

Synthesizing across twelve orthogonal language paradigms yields a clear architectural conclusion: **no single existing language unifies all of the winning properties simultaneously**, because mainstream web surfaces sacrifice boundedness and determinism, pure functional systems pay root-plumbing or syntax-prior costs, compiled UI DSLs fight web-vocabulary priors, native mobile toolkits sacrifice cross-platform parity or fast deterministic diagnostics, and document/config languages stop before interactive state machines. Exact 3's bounded Plan IR, mechanized Lean semantics (`P11`), static-first web lowering (`P9`), and native-by-default projection (`LLP 1115`) occupy a uniquely favorable intersection — and can absorb high-leverage mechanisms from each paradigm without surrendering boundedness.

---

## 1. Evaluation criteria: efficient UI authoring vs. agent-loop reality

A language optimized only for a human typing a small screen from scratch differs sharply from a language optimized for agents maintaining 50-screen applications over hundreds of turns (`LLP 1206` Values #2, #3, #10; `LLP 1172.013` E8):

| Axis | What makes a language excel | What silently degrades agent loops |
|---|---|---|
| **Spatial locality & contract visibility** | Structure, bindings, styling, and closed component signatures live in one bounded screen slice; reading 30–50 lines exposes the full causal surface. | Cross-file symbol chasing, global mutable cascades, hidden ancestor scope lookups, or boilerplate message-forwarding chains across 4+ files. |
| **Prior alignment vs. semantic honesty** | Standard web/CSS/ARIA/TypeScript vocabulary wherever semantics genuinely agree; visually distinct syntax where semantics diverge (`LLP 1206` §3). | Gratuitous renaming of HTML/CSS concepts (refusal tax) OR familiar imperative syntax hiding non-imperative semantics (escaped silent defects, `LLP 1177.015`), OR terse proprietary shorthands that trigger hallucination. |
| **Edit, diff & patch geometry** | Wrapping, moving, or commenting out a 30-line subtree touches only boundary lines; delimiter errors fail loudly at compile time with exact spans. | Whitespace-reparenting mistakes that remain syntactically valid (silent tree corruption), whole-subtree re-indentation diffs, or trailing closing-delimiter towers (`))))))`) that create non-unique patch anchors. |
| **Static verification & diagnostic convergence** | Closed nominal domains, exhaustive matching, acyclic pure dataflow, exact-span prescriptive diagnostics, and non-cascading error recovery (typed holes). | Imperative side-effect hooks, stale closures, stringly-typed selectors/targets, open polymorphic unions that absorb typos and fail remotely, or cascading whole-file type-checker timeouts. |
| **Static-to-dynamic & visual-tool fidelity** | Pure static subgraphs erase to 0 B runtime cost (`P9`), components isolate cleanly for standalone previews, and text source round-trips losslessly with visual editors (`E13`). | Mandatory client runtimes for static views, manual client/server boundary annotations, opaque binary UI/motion artifacts, or one-way visual codegen disconnected from real data states. |

---

## 2. Twelve exemplary declarative UI and bounded-language paradigms

Each archetype below captures a proven language-design mechanism, its canonical syntactic shape, its observed strengths and failure modes for agents, and the transferable invariant that preserves Exact 3's bounded core.

### 2.1 Directional, unit-typed compiled UI interfaces
- **Core superpower:** Compiles a dedicated declarative UI language directly to compact native code (`P9`) using **explicit directional component ports** (`in`, `out`, private state), **compile-time physical unit checking** (`px`, `ms`, `deg`), statically cycle-checked pure property bindings, explicit child-slot anchors, and live bi-directional AST round-tripping.
- **Canonical idiom:**
  ```
  component Stepper
    in  step: number = 1
    out positive: bool = count > 0
    state count: number = 0
    action inc() { count = count + step }
    view { button(label: `+${step}`, press: inc) }
  ```
- **Agent strengths:** Reading a 4–6 line component header reveals the entire causal interface (inputs, exported observations, events) without scanning the body; physical unit checking converts silent CSS/geometry unit mistakes into instant pinpoint compile errors; compile-time cycle rejection eliminates reactive infinite loops.
- **Agent failure modes:** Bespoke widget/layout vocabularies fight HTML/CSS training priors and cause multi-turn vocabulary refusals (`LLP 1172.013` §2.3); two-way `in-out` property aliasing introduces multi-writer ambiguity across edits (violating `P12`).
- **Transferable invariant:** Explicit directional (`in`/`out`/action) component headers + compile-time unit safety + statically acyclic pure bindings, while rejecting two-way multi-writer aliasing (`P12`) and keeping standard CSS/HTML vocabulary.

### 2.2 Zero-VDOM reactive compilers with local parameterized view fragments
- **Core superpower:** Compiles declarative templates directly into fine-grained reactive updates without a virtual-tree diff, pairing standard HTML/CSS/expression priors with **lexically scoped, typed, compiled-once view fragments** (parameterized snippets passed locally or into slots), **built-in empty branches on keyed iteration**, and compile-time accessibility checks.
- **Canonical idiom:**
  ```
  fragment emptyRow(q: string) {
    text(`No matches for "${q}"`)
  }
  for item in shown key=item.id {
    row(item)
  } empty {
    emptyRow(query)
  }
  ```
- **Agent strengths:** Local typed view fragments let agents factor repeated subtrees or custom row renderers in a single local diff without creating new top-level components or files; inline `empty` clauses on `for` eliminate outer `if xs.length == 0` duplication and off-by-one empty-state omissions; compile-time a11y checks catch missing labels/roles at build time.
- **Agent failure modes:** **Reactive side-effect escape hatches** (imperative effects triggered by arbitrary state reads) are the #1 defect magnet — agents reflexively put derived synchronization into effects, creating cascading update loops and race conditions; **dialect bifurcation** (shipping overlapping legacy and modern reactive spellings in the same language) poisons training priors and produces hybrid syntax bounces.
- **Transferable invariant:** Compiled-once parameterized local view fragments + first-class `empty` clause on keyed `for`, strictly paired with **zero effects-on-change** (`LLP 1172.013` E12) and one canonical non-overlapping grammar (`P17`).

### 2.3 Dataflow-inferred static erasure and typed named child sections
- **Core superpower:** Builds a sub-component static dataflow graph at compile time to **automatically erase static state, expressions, and subtrees** (shipping 0 B of client script for static regions without manual client/server boundary annotations), alongside **typed named child sections** (`@header`, `@row`, `@footer`, `@empty`) for composite controls and virtualized lists.
- **Canonical idiom:**
  ```
  list(virtualized: true) {
    @header { h2(`Results (${count})`) }
    @rows for item in items key=item.id { ResultRow(item) }
    @loading { Spinner() }
    @empty { text("Nothing yet.") }
  }
  ```
- **Agent strengths:** Named child sections make composite native controls (headers, toolbars, swipe actions, multi-region virtualized lists, sheets) structurally explicit and locally patchable — eliminating sentinel dummy records (`apps/shop/app.contract:398, 501`) and awkward wrapper props; automatic static erasure eliminates manual hydration/island boundary mistakes.
- **Agent failure modes:** Dual surface modes (concise vs. verbose syntax for the same construct) and uncommon sigil punctuation degrade first-try generation on low-frequency grammars.
- **Transferable invariant:** Sub-route dataflow-driven static erasure (strengthening `P9` below whole-route granularity) + typed named child sections for composite controls and virtualized containers (`LLP 1172.002` E6).

### 2.4 Component-scoped parameterized CSS style blocks and atomic state commits
- **Core superpower:** Elevates **real CSS syntax** (pseudo-classes `&:hover`, `@media`, `@container`, transitions, and typed dynamic expressions) into first-class, component-scoped, compile-time-checked `style` declarations paired with explicit **atomic next-state commits** and exhaustive async-outcome matching.
- **Canonical idiom:**
  ```
  style pill(active: bool) {
    padding: 8px 16px;
    border-radius: 12px;
    border: active ? "2px solid #1C1B19" : "1px solid #E6E1D9";
    &:hover { opacity: 0.9; }
    @media (prefers-reduced-motion: reduce) { transition: none; }
  }
  ```
- **Agent strengths:** Scoped CSS blocks with native pseudo-classes and media queries eliminate repetitive 10-attribute inline runs across buttons while compiling constant rules to static CSS classes (0 B JS) and keeping edits diff-local. Conversely, **terse custom CSS shorthand micro-languages** (inventing 2–3 character property abbreviations) save human keystrokes at the cost of frequent agent hallucinations and refusal turns.
- **Agent failure modes:** Niche host-language expression keywords outside standard TypeScript/JS priors introduce unnecessary lexical bounce turns.
- **Transferable invariant:** Component-scoped, parameterized, compile-checked CSS `style` blocks supporting pseudo-states and `@media` (rejecting invented shorthand alphabets) + explicit atomic state commits.

### 2.5 Declarative finite visual-state tables and frame-thread motion machines
- **Core superpower:** Represents interruptible animations, gesture-coupled progress, and retargetable transitions as **bounded, finite-state motion machines and property transition tables** (`states`, `transitions`, spring/easing `behavior` attachments, 1D/2D continuous blend spaces driven by typed scalar/bool/trigger inputs) evaluated purely on the compositor/frame thread (`P2`), paired with strictly lexically bound component scoping.
- **Canonical idiom:**
  ```
  motion PullRefresh(pull: 0..1, loading: bool) {
    state idle    -> pulling  when pull > 0          { blend(pull, pullTrack) }
    state pulling -> spinning when released && pull >= 1 { emit refresh }
    state spinning -> idle    when !loading          { spring(stiffness: 300, damping: 28) }
  }
  ```
- **Agent strengths:** Finite named visual states and declarative spring attachments give agents a deterministic, inspectable, diff-local, and model-checkable representation for 120 Hz interruptible UI — matching `LLP 1172.012`, `LLP 1172.021` named states, and `LLP 1215` bounded gesture programs without imperative frame callbacks.
- **Agent failure modes:** Two major traps appear in existing systems: (1) **legacy dynamic ancestor scope lookup** silently aliases names across component boundaries, breaking refactoring and AOT compilation; (2) **opaque binary motion files** prevent agents from reading, diffing, patching, or statically verifying input contracts.
- **Transferable invariant:** Strictly lexically bound components (`Bound` by construction) + text-serializable, typed, finite visual-state and gesture-blend motion tables editable both visually and as reviewable source diffs.

### 2.6 Pure unidirectional architecture, effects-as-data, and prescriptive diagnostics
- **Core superpower:** Guarantees zero unhandled runtime exceptions by restricting views to pure projections, modeling every asynchronous request and outcome as closed algebraic data (`Idle | Pending | Ok(T) | Failed(E)`), returning effects as inert inspectable values to one runtime loop, and authoring compiler errors as **human- and agent-readable repair prescriptions**.
- **Canonical idiom:**
  ```
  match user {
    Idle      => button("Load", press: fetchUser)
    Pending   => Spinner()
    Failed(e) => ErrorBanner(e.message, retry: fetchUser)
    Ok(u)     => Profile(u)
  }
  ```
- **Agent strengths:** Exhaustive sum matching makes forgotten loading/error/empty states a compile error rather than an escaped defect; expected-vs-actual diagnostics with concrete edit suggestions converge repair loops in 1 turn; inert effects-as-data make hostless exploration and deterministic replay trivial (`LLP 1172.024`).
- **Agent failure modes:** Rejecting component-owned local state/effects forces mechanical multi-file message/wrapper plumbing on every feature addition — the exact god-root bottleneck observed in `apps/shop` and `apps/caltrain` (`LLP 1217` §1.3); general recursion violates bounded termination.
- **Transferable invariant:** Closed algebraic effect outcomes + exhaustive matching + prescriptive single-turn repair diagnostics, combined with **encapsulated, keyed component-owned effects** (never root-monolith message plumbing).

### 2.7 Orthogonal braced uniformity and capability-closed platform seams
- **Core superpower:** Combines **near-zero syntactic special cases** (one branching form, one error carrier, no null, no exceptions, brace-delimited blocks) with a **hard capability boundary between a pure host-agnostic App and a capability-granting Platform** where host IO, links, and permissions derive exclusively from declared application signatures (`P9`, `P12`, `P14`).
- **Agent strengths:** Radical orthogonality (`P17`) slashes hallucinated forms and syntax-refusal turns; explicit braces keep multi-turn patches whitespace-invariant; capability-closed App/Platform seams prevent agents from smuggling ambient singletons or unlinked subsystems.
- **Agent failure modes:** Two subtle agent traps emerge: (1) **open polymorphic structural tag unions** silently absorb variant typos (`NotFoud` infers a new tag instead of failing locally, detonating three callers away with an opaque unification error); (2) **inverted continuation-flattening keywords** that visually mimic import/bind keywords act as syntactic false friends and trip agents in nested flows.
- **Transferable invariant:** Orthogonal single-form control flow + capability-closed App/Platform boundaries + **closed nominal sum types** (rejecting open unannotated tag unions so typos fail locally with exact spans).

### 2.8 Total normalization, same-grammar invariants, and dev-time typed holes
- **Core superpower:** Unifies three formal-methods breakthroughs rarely seen in UI languages:
  1. **Total normalizing sublanguage:** Non-Turing-complete pure functions and expressions that normalize completely at build time (`P18`), enabling zero-overhead static evaluation (`P9`) and millisecond compile-time judgmental assertions (`assert expr === expected`).
  2. **Explicit snapshot transitions + same-grammar invariants:** Pre-state vs. post-state atomic actions paired with model-checked invariants written in the **exact same expression grammar** (`LLP 1172.013` E10).
  3. **Live non-cascading typed holes (dev/tooling IR):** Isolating incomplete or broken subexpressions inside typed holes (`?`) that report expected type and in-scope bindings without collapsing downstream typechecking, LSP completions, or Studio previews.
- **Canonical idiom:**
  ```
  // Compile-time normalized pure assertion (0 B runtime):
  assert formatPrice(1999) === "$19.99"

  // Dev-time typed hole: reports `expected: View, in scope: { note: Note, save: action }`
  match draft {
    Clean        => text(note.title)
    Editing(txt) => ?
  }
  ```
- **Agent strengths:** Compile-time normalizing assertions check pure helpers and route tables inside the ≤ 100 ms compile loop with zero test harness; explicit snapshot-vs-commit visibility prevents imperative read-after-write confusion; dev-time typed holes turn broken intermediate edit states into structured completion prompts instead of 40 cascading phantom errors.
- **Agent failure modes:** Enforcing totality via Church-encoded folds instead of bounded structural combinators (`map`/`filter`/`reduce` + `T[N]`) causes high token waste and hallucinated recursion; requiring manual `unchanged` frame clauses on every untouched state field creates severe action boilerplate; projectional-only editors break text-diff agent workflows; typed holes must never ship in release Plans (`P13` fail-closed).
- **Transferable invariant:** Bounded structural totality with compile-time normalizing `assert` + same-grammar invariants + implicit-frame atomic actions + **dev-only non-cascading typed holes** in the compiler/LSP/Studio CST.

### 2.9 Spatial co-location, standard web priors, and header-co-located closed schemas
- **Core superpower:** Maximizes first-turn agent accuracy by combining **standard HTML/CSS/ARIA vocabulary priors** with **radical spatial locality** (structure, bindings, styling, and closed typed `prop`/`slot` contracts co-located in one compact slice so a 40-line context window is self-contained).
- **Agent strengths:** Standard HTML semantics (`a`, `img`, `label`, `h1`–`h6`, landmarks, ARIA) are the deepest UI structural prior in language models — yielding near-instant first-pass correctness and minimal surgical diffs; closed prop/slot declarations immediately above the view eliminate cross-file schema chasing and catch typos and out-of-domain enum values locally.
- **Agent failure modes:** Imperative render-hook ecosystems breed silent stale-closure and effect-ordering bugs that pass static types; untyped flat style-class strings invite silent cascade conflicts and hallucinated utility names; stringly-typed DOM selectors (`target="#list"`) and string-embedded scripts silently rot on rename.
- **Transferable invariant:** Honor standard HTML/CSS/ARIA vocabulary wherever no structural gain justifies diverging (`LLP 1206` §3, `LLP 1172.013` E4) + co-locate closed prop/slot contracts right beside the view + forbid stringly-typed selectors, untyped style-string bags, and render-phase side-effect hooks.

### 2.10 Uniform delimited tree grammars vs. indentation and closing-tower geometry
- **Core superpower:** Demonstrates that declarative tree syntax can stay concise without verbose HTML closing-tag repetition *or* whitespace-reparenting fragility by using **one uniform delimited production** (`tag(pos?, attrs...) { children }`), paired with single-token subtree commenting (e.g., `/- node { ... }` disabling an entire node or attribute without re-indenting or deleting lines).
- **Canonical idiom:**
  ```
  section(gap: 12) {
    match status {
      Ok(rows) => for r in rows key=r.id { RowCard(item: r) }
      Empty    => p("Nothing yet")
    }
    /- banner("Temporary notice", tone: "warn")
  }
  ```
- **Agent strengths:** Explicit `{ ... }` block delimiters make wrapping a 30-line subtree in `if ready { ... }` a 2-line boundary edit instead of a 30-line re-indentation patch; mis-nesting becomes a hard compile error instead of a **silent tree reparenting** (the classic failure mode of indentation-only markup templates where dedenting a sibling or `else` by 2 spaces stays syntactically valid and ships an escaped defect). Uniform node syntax removes special cases between elements and components (`P17`).
- **Agent failure modes:** Unlabeled closing-delimiter towers (`])))])` or `}}}}}`) in deep 15–22-level trees reduce patch-anchor uniqueness during line-based search/replace edits; systems-language memory/borrow annotations leaking into UI trees burn multi-turn repair loops unrelated to UI intent.
- **Transferable invariant:** Radical AST regularity (`tag(attrs...)` unified across elements and components) + lossless CST-backed structural editing — with an explicit empirical trade-off between repaired indentation (minimal vertical noise, relies on CST/formatter) and explicit braces/tagged closers (whitespace-invariant diffs, zero silent reparenting).

### 2.11 Lexically scoped styling, constraint lattices, and structural refinement
- **Core superpower:** Separates three styling/configuration jobs that CSS conflates into one fragile global cascade:
  1. **Lexically scoped default frames (`set`):** Bind typography, color, density, or fixed-brand defaults over a lexical subtree with deterministic lookup and zero global specificity leaks (eliminating cascade-clearing bugs and simplifying `P19` provenance).
  2. **Monotonic value/type lattice unification (`&`):** Join schemas, list bounds (`T[N]`), accessibility invariants, and host-admission tables order-independently so conflicting constraints fail cleanly at compile time instead of silently overriding.
  3. **Closed structural refinement (`preset with { ... }`) + inline type predicates (`number where 0..32`):** Express deliberate, type-safe preset specialization without lattice-conflict friction while keeping invariants unbreakable.
- **Canonical idiom:**
  ```
  style cardBase = { padding: 16, border-radius: 8, background: "surface" }
  style heroCard = cardBase with { padding: 24, background: "elevated" }

  // Lexically scoped defaults (disappear at block end; zero cascade leak):
  with style(color: "ink.muted", font-size: 13) {
    text("Subtotal calculated at checkout.")
    text("Free returns within 30 days.")
  }
  ```
- **Agent strengths:** Moving or deleting a lexically scoped style subtree never orphans classes or alters sibling specificity; `preset with { ... }` matches strong LLM priors for specializing a design preset in minimal diffs; inline predicates reject invalid ranges locally at compile time.
- **Agent failure modes:** Mode-switching sigils between prose and code confuse tokenization; pure monotonic unification frustrates intentional overrides when used for concrete style values instead of schemas; open-vs-closed struct defaults can swallow field typos unless closed by default.
- **Transferable invariant:** Keep CSS's *property vocabulary*, replace global specificity with **lexically scoped style frames + explicit `with` preset refinement**, and use **monotonic closed-record constraints** for schemas, bounds, and `P15` host admission.

### 2.12 Relational reactive projections, acyclic formula DAGs, and native bidirectional projection
- **Core superpower:** Unifies data reactivity with native platform fidelity and visual tooling:
  1. **Stratified relational queries (`bind`) vs. atomic transitions (`commit`):** Guarantees finite PTIME fixed-point derivation and `O(Δ)` incremental updates over local-first collections (`LLP 1172.026`), strictly separated from ordered UI trees.
  2. **Named acyclic formula DAGs:** Every intermediate `derive` is inspectable by name, static subgraphs partially evaluate to 0 B (`P9`), and precedent/dependent chains answer causal `why` queries directly (`P19`).
  3. **Silence-as-native projection + bidirectional tree dataflow + composable scroll sections:** Omitting chrome selects the platform's own control (`LLP 1115`); downward scoped context pairs with **upward pure preference reductions** (child screens declaring toolbar titles, scroll-edge facts, or header heights up to native navigation chrome without imperative callbacks); **two-pass lookahead layout transitions** animate bounds without per-frame reflow; **atomic a11y descendant merging** prevents fragmented screen-reader focus; **composable heterogeneous scroll sections** unify pinned headers, grids, and virtualized lists under one physics/windowing owner; **first-class named `#Preview` states** live directly in source; and **closed variant matrices + explicit styleable `part` hooks** connect design-system tokens (`Forma`) cleanly to components.
- **Agent strengths:** Agents reason accurately over named relational queries, single-pass constraint contracts (`LLP 1177.020` Track B), explicit `part` boundaries, and source-resident named preview states — without fighting global CSS specificity, fragmented screen-reader trees, or one-way design-tool exports.
- **Agent failure modes:** Forcing ordered UI trees into unordered relational tuples breaks layout/motion authoring; positional spreadsheet coordinates breed off-by-one hallucinations; opaque type-inference timeouts and silent modifier-order interactions (`.padding().background()` vs. `.background().padding()`) cause blind multi-turn visual guesswork; painted-everything cross-platform stacks leak native tells (`LLP 1115`).
- **Transferable invariant:** Keep **trees for views** and **stratified relational queries for collections**; add **upward pure preference reductions** alongside downward context, **merged-descendant a11y semantics**, **first-class named preview/fixture states**, **composable scroll sections**, **explicit component `part` hooks**, and **single-source bi-directional provenance** (`Forma` / Exact Studio).

---

## 3. Six recurring anti-patterns that reliably break AI agents

Across all twelve paradigms, six design mistakes appear repeatedly as primary drivers of multi-turn repair churn or escaped silent defects:

| Anti-pattern | Mechanism of failure | Exact 3 alignment |
|---|---|---|
| **1. Imperative reactive side-effect hooks** | Effects triggered on arbitrary state reads invite stale closures, missing dependencies, cascading render-loop synchronization, and race conditions that typecheck cleanly. | Already banned (`LLP 1172.013` E12). Must never be introduced. |
| **2. Gratuitous vocabulary renaming & dialect bifurcation** | Renaming standard HTML/CSS/ARIA terms or carrying two generations of syntax simultaneously burns refusal turns and causes cross-dialect hybrids. | Core focus of `LLP 1172.013` E4 and `LLP 1217.000` D2 (`P17`). |
| **3. Implicit dynamic scope, global CSS cascade, & stringly-typed targets** | Ancestor name lookup, global selector specificity, and raw `#id` targets break local reasoning, silently rot on rename, and defeat AOT static analysis. | Enforced by lexical binding, composable non-cascading `style`, and typed references. |
| **4. Ambiguous or fragile block geometry** | Whitespace collisions (attributes vs. children) or silent indentation reparenting corrupt ASTs across line-based agent patches; deep unlabeled closing towers degrade patch anchors. | Partially fixed by `LLP 1217.000` D1 (`tag(attrs...)`); block delimiter trade-off remains empirically active (`F1`). |
| **5. Open polymorphic unions absorbing typos** | Inferring unknown variants silently shifts errors to distant callers, multiplying diagnostic repair turns. | Refused by closed nominal `enum` and `shape` declarations (`P13`). |
| **6. Opaque binary UI/motion artifacts & one-way codegen** | Binary graphs or exported design blobs prevent agents from reading, diffing, patching, or verifying state transitions and drift immediately from real data states. | Prevented by text-canonical Contract source + lossless CST provenance (`E13`). |

---

## 4. Initial invariant transfer matrix against Contract & LLP 1217.000

Mapping the twelve paradigms' transferable invariants onto Exact 3's current state (including accepted directions in [LLP 1217.000](1217.000-contract-vnext-core-consolidation-and-syntax.rfc.md)) separates what Contract already gets right, what `LLP 1217.000` already schedules, and **high-leverage gaps still open**:

| Transferable invariant | Preserves Exact 3 core? | Status in Contract / `LLP 1217.000` |
|---|---|---|
| Bounded non-Turing-complete Plan IR, pure views/derives, atomic commits, zero effects-on-change | Core foundation | **Already strong** (`LLP 1172.013` E12). |
| Closed algebraic async outcomes + explicit cancel + owner-gen fencing | Yes (`P14`, `P11`) | **Scheduled** in `LLP 1217.000` D4. |
| Compiled-once encapsulated components owning effects + keyed reset | Yes (`P12`, `P9`) | **Scheduled** in `LLP 1217.000` D3 (`LLP 1191`). |
| Parenthesized unified `tag(attrs...)` + lossless CST + composable `style` | Yes (`P17`, `E13`) | **Scheduled** in `LLP 1217.000` D1, D5. |
| Multi-section virtualized `list` (`@header`/`@rows`/`@empty`/`@loading`/`@error`) | Yes (`LLP 1172.002` E6) | **Partially scheduled** in `LLP 1217.000` D5 (list-specific; not yet generalized to typed `@section` slots across composite controls). |
| Parameterized local view fragments (`fragment` / local compiled-once subtrees) | Yes (0 new opcodes) | **Open gap** — not in `LLP 1217.000`. |
| Directional component headers (`in`/`out`/events) & explicit styleable `part` hooks | Yes (`P12`, `Forma`) | **Open gap** — `props` lacks explicit read-only vs. callback/out clarity and `part` hooks. |
| Lexically scoped style frames (`with style(...)`) & `style with { ... }` refinement + `&:hover`/`@media` | Yes (`P9`, `P19`) | **Partially open** — `LLP 1217.000` D5 adds parameterized `style=[...]`, not lexical defaults, `with` refinement, or scoped pseudo/media blocks. |
| Upward pure preference reductions (child -> ancestor chrome/toolbar/title) | Yes (pure, `LLP 1115`, `P12`) | **Open gap** — child routes still struggle to declare native bar titles/actions cleanly without root plumbing. |
| First-class named `#Preview` / fixture states & compile-time normalizing `assert ===` | Yes (0 B release under `P9`, `P18`) | **Open gap** — `LLP 1172.021` has named states, not co-located pure `assert ===` or inline component previews. |
| Dev-only non-cascading typed holes (`?`) in compiler/LSP/Studio CST | Yes (dev-only, `P13` release) | **Open gap** — not in `LLP 1217.000`. |
| Atomic a11y descendant merging (`merge-accessibility`) & HTML-aligned core tag names | Yes (`LLP 1172.015`, E4) | **Open gap** — Contract still renames `a`→`link`, `img`→`image`, `div`→`view` and lacks declarative a11y merging. |
| Text-serializable finite visual-state & gesture-blend motion blocks | Yes (`P2`, `LLP 1215`) | **Partially open** — `LLP 1217.000` D2 evicted string `gesture="..."`, leaving typed motion/state-transition syntax to settle. |
| Stratified relational collection queries (`bind`) & inline bounded type predicates (`T where pred`) | Yes (bounded, `LLP 1172.026`) | **Open gap** — collections lack declarative query syntax and `shape` lacks bounded refinement predicates beyond `T[N]`. |
| Whitespace-invariant block delimiters (`{ ... }` vs. repaired indentation `F1`) | Yes (surface over CST) | **Active tension** — `LLP 1217.000` F1 chose Option A′ (repaired indentation), while multiple edit-geometry analyses warn indentation remains vulnerable to silent reparenting in line-based agent patches. |

---

## 5. Comparative audit: Contract's sharpest defects today

Auditing flagship applications (`apps/shop/app.contract`, `apps/shop/product.contract`, `apps/shop/parts.contract`, `apps/shop/helpers.contract`, `apps/notes/app.contract`, `apps/caltrain/app.contract`) alongside [LLP 1217.000](1217.000-contract-vnext-core-consolidation-and-syntax.rfc.md) through the twelve-paradigm lens surfaces seven structural weaknesses — including three concrete gaps and type-system defects that remain even after `LLP 1217.000`'s baseline proposals:

1. **Native-chrome bailout and inline styling sprawl (`apps/shop`, `apps/caltrain`):**
   - `apps/shop/app.contract` disables native navigation chrome on **all five routes** (`navigationBar="none"` at lines 292, 374, 445, 484, 536), hand-paints a `49px` tab bar (`255–275`), duplicates `padding-bottom="calc(49px + env(safe-area-inset-bottom))"` four times (`294, 376, 486, 538`), couples scroll edges via stringly-typed `navigationScroll=\`content-${visitId}\``, repeats `appearance="none"` 21+ times, hardcodes 60+ raw hex colors with zero dark mode, hover, or focus-visible states, and copy-pastes 10–14 inline CSS attributes across sibling buttons.
   - `apps/caltrain/app.contract` invents an `ArtworkScheme` wrapper component solely to scope `color-scheme` (`499–510`) and plumbs `hoverId`/`hoverOn` across three components (`89–90, 488–493`) solely to paint row hover fills.
   - `LLP 1217.000` D5 adds flat parameterized `style=[...]` records, but still omits scoped `&:hover`/`&:focus-visible`/`@media` rules, `style with { ... }` refinement, lexical subtree defaults, explicit component `part` hooks, and upward pure `chrome` preference reductions.

2. **Indentation-only child blocks remain vulnerable to silent reparenting and high-churn wrap diffs (`LLP 1217.000` F1 blind spot):**
   - `LLP 1217.000` D1's `tag(attrs...)` cleanly kills the `attributes_only` lexer hack and attribute-vs-child collision. However, keeping indentation-only nesting for children leaves two structural edit hazards visible in real screens:
     - *Silent reparenting:* In `apps/shop/product.contract:72–82`, the floating `Back` button and sticky `Add to cart` footer sit at 6-space indent immediately after a 42-line `scroll` body at 8–20-space indent (similarly `apps/shop/app.contract:463`). A 2-space slip during a line-based agent edit remains syntactically valid and silently moves the checkout footer *inside* the scroller with zero compile errors.
     - *Patch geometry and orthogonality tax:* Wrapping a 30-line subtree in `if` or `for` requires re-indenting all 30 untouched lines instead of editing 2 boundary lines; "0/172 diary indentation complaints" measures *loud parser refusals*, not silent layout reparenting or diff churn. Furthermore, F1 forces `LLP 1217.000` D1.4 to break `P17` uniformity by banning `match` inside `(...)`, `[...]`, and `${...}` and requiring a custom external Tree-sitter indent scanner.

3. **God-root plumbing, untyped `action` props, and stringly-typed element IDs:**
   - `apps/shop/app.contract:68–249` centralizes 13 states, 3 resources, 5 mutations, 16 derives, and 27 `provide` entries; `apps/caltrain/app.contract:262–309` passes 46 props to `Content`.
   - Even after `LLP 1191` fixes component-owned effects, component signatures remain unsoundly underspecified: `apps/notes/app.contract:65, 76`, `apps/shop/parts.contract:61, 73, 83`, and `apps/shop/product.contract:12–14` declare bare `open: action` / `add: action` with **zero parameter types or arity**, forcing agents to chase callers/bodies across files.
   - Cross-element wiring (`id="cart-alert"` / `commandfor="cart-alert"` in `apps/shop/app.contract:276–278`; `scrollId=\`content-${visitId}\`` at `445–449`) relies on unchecked strings that silently break on rename.

4. **Sentinel-zero fabrication, stringly-typed modes, and a dual-type pun in `LLP 1217.000` D4:**
   - Flagship apps routinely fake algebraic types with unchecked strings and dummy sentinel records: `sort = "featured"`, `material = "glass"`, `detail.status == "ok"`, and 7-field dummy `Card(id="", ...)` / `ResultRow(kind="loading", ...)` records (`apps/shop/app.contract:398, 501`; `apps/shop/helpers.contract:10–19`).
   - Crucially, `LLP 1217.000` D4's own `apps/notes` example (`1217.000:189–194`) retains `else empty() keep` while reading `note.title` (treating `note` as a fabricated zero-initialized `Note`) on line 193 and testing `note is Ok && note.value.id == id` (treating the *same* binding as an algebraic sum) on line 194. Dual-type punning breaks referential transparency, complicates Lean typing rules, and perpetuates sentinel fabrication.
   - Separately, `LLP 1217.000` F4's implicit `T -> T?` lifting with bare `none` risks silently collapsing nested `T??` (breaking `Map<K, V?>.get(k)` and `first((T?)[])`) unless nested lifting is explicitly prohibited.

5. **Scroll, grid, pagination, and motion boilerplate:**
   - `apps/shop/app.contract:72–206` spends ~115 lines on hand-rolled cursor pagination state (`extraCollection`, `collectionAfter`, `collectionMore`, `nextCollectionKey == collKey`), duplicated identically for search.
   - `CollectionRoute` (`396–406`) manually chunks products into 2-item `CardRow`s with odd-count spacer views; `HomeRoute` (`296–330`) cannot compose a virtualized 2-column grid inside the same scroll viewport as its hero and carousels.
   - `apps/shop/product.contract:34–44` round-trips carousel scroll offsets through an engine `action` (`scroll=paged`) merely to highlight an 8 px indicator dot, violating `LLP 1172.012` E5; after `LLP 1217.000` D2 evicted string `gesture="..."`, no typed motion/scroll-progress surface yet fills the gap.

6. **Remaining vocabulary friction, unit-mixing traps, and fragmented accessibility:**
   - While `LLP 1217.000` adopts `h1`–`h6`, Contract still pays avoidable HTML-prior refusal penalties by renaming `a` → `link` (an HTML `<head>` false friend), `img` → `image` (while keeping HTML `alt=""`), and `div` → `view` (which collides with the `view` component-section keyword).
   - Bare numbers (`font-size=22`, `after(300)`) sit beside unvalidated string dimensions (`line-height="28px"`, `padding-bottom="calc(49px + env(...))"`) in `apps/shop/product.contract:46` and `app.contract:136, 294`, inviting silent unit-mismatch bugs (`line-height=28` vs. `28px`).
   - Multi-node interactive cards (`apps/shop/app.contract:303, 308, 321, 504`) repeat `aria-label=c.title`, either masking price/discount text or fragmenting screen-reader focus instead of merging descendants atomically.

7. **Under-exploited totality and CST recovery in the ≤ 100 ms dev loop:**
   - Contract already has a non-Turing-complete normalizing pure sublanguage and (under D1) a lossless CST, yet offers no zero-harness compile-time `assert ===` for pure helpers (`apps/shop/helpers.contract`), no source-resident `preview` states for Exact Studio (`LLP 1172.020`), and no dev-only non-cascading typed holes (`?`) to keep incomplete edits inspectable without cascading phantom errors.

---

## 6. Contract's irreplaceable superpowers (invariants to protect)

Any evolution borrowed from other paradigms **must preserve** six architectural advantages where Contract already outperforms mainstream UI languages:

1. **Bounded, non-Turing-complete Plan IR with 3-way Rust / Web / Lean parity (`P11`, `P18`):** Finite traversal over finite data (`T[N]` static list-length propagation, no recursion, forward-only VM jumps) provides termination and cross-host equivalence guarantees no general-purpose UI language matches. Never introduce general recursion or unchecked host escape hatches.
2. **Zero reactive side-effect hooks + pure acyclic `derive` DAG + atomic commits (`E12`, `F2`):** Banning effects-on-change structurally eliminates the #1 category of escaped silent defects in mainstream UI stacks (stale closures, missing dependency arrays, cascading sync loops, and post-unmount mutations).
3. **Pay-for-what-you-use static-first compilation (`P9`):** 0 B script on static web routes, baked boot frames (`apps/caltrain`), and link-by-use native binaries fall out of static dataflow without split-brain client/server boundary annotations.
4. **Silence-as-native projection (`LLP 1115`) + one `P15` admission table (`E6`):** Authoring semantic structure yields genuine platform controls and accessibility semantics validated once upfront across every target host.
5. **URLs everywhere (`P10`), zero process-wide singletons (`P12`), and one capability door (`P14`):** Every navigable state is portable, embeddable across multiple independent sessions in one process/page, and structurally fenced against stale completions.
6. **Hostless deterministic exploration, replayable counterexamples, and `P19` causal provenance:** Inert effects-as-data allow sub-second hostless verification against delayed/reordered replies and power cuts, emitting minimal `.test.contract` counterexamples and exact causal blame with 0 B shipping overhead.

---

## 7. High-leverage improvements beyond `LLP 1217.000`

Twelve concrete upgrades import the highest-value invariants from §2 into Contract while keeping the Plan core small (most add **0 new Plan opcodes** and **0 B** to unused apps under `P9`):

### 7.1 Pre-RC1 surface & type-system locks (irreversible after 1.0)

1. **Pure algebraic `Outcome<T, E>` (delete the `else empty()` dual-type pun):**
   Every `resource` and `mutation` has one closed nominal sum type `Outcome<T, E>` (`Idle | Pending | Ok(T) | Failed(E) | Cancelled`) with pure `.ok: T?` and `.err: E?` projections, eliminating zero-initialized sentinel fabrication:
   ```contract
   resource note = notesApi.oneNote(id) keep
   derive title = draft ?? note.ok?.title ?? ""
   derive canSave = draft != none || note.ok?.id == id
   ```

2. **Closed directional component headers (`in`, typed `event`/`action(T...)`, optional `out`) + typed handles:**
   Require full parameter types on every callback prop (closing the untyped `open: action` hole), expose inputs/events/exported pure observations in one compact header (explicitly forbidding two-way `in-out` aliasing to preserve `P12`), and replace stringly-typed `id`/`commandfor`/`scrollId` wiring with typed local handles:
   ```contract
   component ProductScreen
     in    detail: ProductDetail
     in    busy: bool = false
     event add(variantId: string)
     event open(handle: string)
     event back()
     out   selectedPrice: string = selected.price
   ```

3. **Generalized typed `@section` slots + composable scroll sections (`@sticky`, `@grid`, `@rows`, `@loading`, `@error`, `@empty`):**
   Generalize `LLP 1217.000` D5's list-only regions into one uniform named-section mechanism usable across `list`, `dialog`, `sheet`, and custom components, adding `@sticky` and `@grid(columns=N)` sections under one windowing/physics coordinator (deleting `apps/shop`'s manual 2-item `CardRow` chunking and dummy sentinel records):
   ```contract
   list(virtualized=true, reachend=moreCollection, reach-margin="100%")
     @sticky
       SortChipBar(sort, onPick=pickSort)
     @grid(columns=2, column-gap=12px, row-gap=20px, padding-inline=16px) for p in coll.cards key=p.id
       ProductCard(card=p, onOpen=openProduct)
     @loading when collBusy
       Spinner()
     @error when collAnyFailed
       RetryRow(onRetry=retryCollection)
   ```

4. **Upgraded `style` system: physical unit literals, `&:hover`/`&:focus-visible`/`@media`, `with` refinement, and lexical `with style(...)` defaults:**
   Add compile-time physical units (`px`, `%`, `ms`, `deg`) to prevent silent `line-height=28` vs. `28px` and `after(300ms)` unit errors; allow scoped pseudo-classes and `@media` blocks plus `style b = a with { ... }` refinement; and add lexically scoped `with style(...)` defaults for deterministic subtree theming with zero global CSS cascade (deleting `apps/caltrain`'s `ArtworkScheme` wrapper and `hoverId` plumbing). Static rules compile to 0 B JS CSS classes (`P9`):
   ```contract
   style chipBase
     min-width = 56px
     height = 44px
     padding = 0px 16px
     border-radius = 12px
     border = 1px solid #E6E1D9
     &:hover { background-color = #F4F1EC }
     &:focus-visible { outline = 2px solid #1C1B19 }
     @media (prefers-reduced-motion: reduce) { transition = none }

   style chipActive = chipBase with { border = 2px solid #1C1B19 }
   ```

5. **Upward pure `chrome` preference reductions + atomic `a11y-merge=true`:**
   Allow any route screen to declare pure upward chrome facts (`title`, `tab-bar`, `toolbar`, `scroll-edge = primary`) reduced deterministically onto the enclosing native navigation/tab container (`LLP 1115`, `P12`), injecting safe-area insets automatically and eliminating `apps/shop`'s `navigationBar="none"` bailouts, fake `49px` tab bar, and stringly-typed `navigationScroll` IDs. Pair with `a11y-merge=true` on composite controls so VoiceOver/TalkBack focus lands on one atomic accessible node instead of fragmenting or hiding child labels.

6. **Local compiled-once `fragment`s, universal `for ... empty`, and `/-` single-token subtree disable:**
   Add strictly pure, non-recursive local `fragment` declarations (0 new Plan opcodes; eliminates copy-pasted tab buttons and headers in `apps/shop` without cross-file component churn), universal `for ... empty` outside `list` (eliminating outer `if xs.length == 0` wrappers), and slashdash (`/-`) single-token node/attribute disabling for zero-reindent debugging diffs.

7. **Audit core HTML tag renames (`a`, `img`, `div`) against `LLP 1172.013` E4:**
   Measure whether aligning `a` (for `link`), `img` (for `image`), and `div` (for `view`, eliminating the `view` section-keyword collision) alongside `LLP 1217.000`'s `h1`–`h6` cuts first-pass agent refusals while retaining `column`, `row`, and `text` where they carry real cross-platform layout/node meaning.

### 7.2 High-leverage verification, dataflow, and tooling upgrades (Wave 3B → 1.0 GA → Post-1.0)

8. **Compile-time normalizing `assert ===` (Wave 3B; 0 B shipped):**
   Evaluate `assert expr === expected` over pure `fn`s, `derive`s, and `routes` directly inside `exact check` in milliseconds, giving pure helpers (`apps/shop/helpers.contract`) and URL codecs instant compiler-enforced proofs with zero test harness.

9. **Capability-closed `app ... uses [...]` headers + explicit `old(x)` snapshot clarity (Wave 3B):**
   Elevate `LLP 1217.000` D2's explicit root into a capability declaration (`app Notes uses [http("https://notes.example"), routes]`) tied directly to `P9` linking and `D6` budgets. For `F2` snapshot reads, pair complete transitive-derive refusal with machine-applicable `let`-hoist fix-its and evaluate requiring explicit `old(x)` for any intentional post-assign pre-state read so imperative `=` never acts as a silent false friend.

10. **Dev-only non-cascading typed holes `?` + source-resident `preview` states + `exact why` provenance (1.0 GA; 0 B shipped):**
    Build non-cascading typed holes (`?`) directly into D1's lossless CST so incomplete agent edits and Studio drags report `{ expected_type, in_scope }` without cascading 30 phantom errors (strictly refused in release builds under `P13`). Add source-resident `preview "Cart · Empty · Dark" (scheme="dark", text-scale=1.5)` blocks so Exact Studio's visual board lives in source alongside components instead of drifting external TOML fixtures. Expose `exact why <node|prop|derive>` over the CST + acyclic derive DAG.

11. **Inline bounded scalar predicates (`T where pred`), default sum tags (`*"a" | "b"`), and stratified relational `query` + `paginate` (1.0 GA):**
    Extend `T[N]`'s static bound engine to bounded scalar refinements (`int where 100..60000`, `string where !isEmpty`) and default sum variants (`enum SortOrder = *"featured" | "best-selling" | ...`), turning ad-hoc timer/label lints and stringly-typed modes into ordinary checked types with finite domains for the explorer (`E14`). Add stratified PTIME `query` (`from ... where ... order by ... limit N`) over `LLP 1172.026` collections and declarative `paginate cursor=... hasNext=...` on `resource`, deleting ~115 lines of hand-rolled cursor/stale-key plumbing in `apps/shop`.

12. **Sub-component static erasure, explicit component `part` hooks, and text-canonical compositor motion (1.0 GA → Post-1.0):**
    Extend `web/`'s dataflow lowering to erase static subtrees *inside* interactive components automatically (strengthening `P9` below whole-route granularity with zero syntax change). Add explicit `part="label"` styling hooks wired to `Forma` variant axes (`LLP 1172.020`). Re-introduce typed compositor-thread motion (`behavior opacity = spring(...)`, scroll `progress=`, `blend()`, and two-pass `animate-bounds=`) over `LLP 1172.012` and `LLP 1215`, killing engine-round-tripped scroll indicators (`apps/shop/product.contract:34`).

### 7.3 Re-evaluating `LLP 1217.000`'s four directional forks (`F1`–`F4`)

| Fork | `LLP 1217.000` standing | Comparative research assessment |
|---|---|---|
| **F1. Block delimiters (Option A′ vs. Option B `{ ... }`)** | Settled as Option A′ (repaired indentation + `tag(attrs...)`) | **Reopen as a pre-RC1 empirical gate in Wave 3C.** "0/172 diary indentation complaints" suffers survivor bias (silent reparenting compiles cleanly, as in `product.contract:72–82`), Option A′ causes 30-line wrap-diff churn, forces a bracket-depth-0 ban on `match` (`D1.4`), and complicates Tree-sitter recovery. Benchmark Option A′ vs. Option B (`tag(attrs...) { children }`) specifically on **multi-turn subtree wraps, moves, and `else`-branch edits** measuring **escaped silent reparenting defects** over the shared CST before RC1 freezes syntax. |
| **F2. Action snapshot reads** | Settled: snapshot reads + close transitive-derive holes | **Strong keep, with ergonomics hardening.** Simultaneous snapshot commits are a major strength for Lean parity and order-independence; pair complete transitive-derive refusal with machine-applicable `let`-hoist fix-its and consider explicit `old(x)` (or visual `commit` framing) to neutralize imperative false-friend assumptions. |
| **F3. Boolean operators (`&&`/`||`/`!`)** | Settled | **Unanimous keep.** Pure web/TS prior win with zero semantic downside. |
| **F4. `T?` + `none` & unified `operation`** | Provisional | **Keep with two soundness guardrails.** (1) Forbid implicit lifting into nested `T??` (preserving `Option<Option<T>>` soundness for `Map<K, V?>.get` and `first((T?)[])`) and emit 1-turn fix-its when agents write `null`/`undefined`; (2) keep `operation` unified on the expression parser, and do **not** block declarative read `query` syntax behind `operation` adoption. |

---

## 8. Prioritized convergence plan and falsification measures

Sequencing these upgrades onto `LLP 1217.000`'s existing waves preserves RC1 stability while capturing irreversible syntax/type decisions before freeze:

| Phase | Additions layered onto `LLP 1217.000` | Opcode / `P9` cost | Falsification measure |
|---|---|---|---|
| **Wave 3A (Semantics & ownership foundation)** | Require typed `action(T...)` signatures in headers/`inject`; replace `else empty()` dual-type pun with pure `Outcome<T, E>` + `.ok`/`.err`; enforce `T??` non-collapse guardrail; build the lossless CST spike with a toggleable Option A′ vs. Option B parser. | 0 new opcodes; 0 B | Zero untyped `action` props and zero dual-typed resource bindings across `apps/`; `T??` regression tests pass across Rust/Web/Lean. |
| **Wave 3B (Pre-RC1 irreversible surface locks)** | Physical unit literals (`px`/`%`/`ms`/`deg`); generalized `@section` slots + `@sticky`/`@grid` on `list`; upgraded `style` (`&:hover`/`&:focus-visible`/`@media`, `with` refinement, lexical `with style(...)`); upward pure `chrome` preferences + `a11y-merge=true`; `for ... empty`, local `fragment`s, `/-` disable; `assert ===` and `app uses [...]`; evaluate `a`/`img`/`div` alignment. | 0 new opcodes (`@grid` lowers to existing layout/window primitives); 0 B unused | `apps/shop` drops all 5 `navigationBar="none"`, 21+ `appearance="none"`, manual `CardRow` chunking, dummy sentinel `Card`s, and duplicated tab buttons; `apps/caltrain` drops `ArtworkScheme` and `hoverId` plumbing; `hello` byte ratchets unchanged. |
| **Wave 3C (Empirical syntax gate before RC1)** | Run the multi-turn maintenance edit study (**Option A′ vs. Option B `{ ... }`**, plus the scheduled `LLP 1172.013` step 13 bounded-TSX comparison) measuring **escaped silent reparenting defects**, wrap/move diff lines, and repair turns on 12–20-level screens. | 0 B (trial) | Statistically clear winner on escaped silent defects + multi-turn repair turns locks F1 before RC1 freeze. |
| **1.0 GA (CST tooling, dataflow, verification)** | Dev-only non-cascading typed holes (`?`); source-resident `preview` states wired to Exact Studio; `exact why` causal provenance; bounded scalar refinements (`T where pred`) + default sum tags (`*"a" \| "b"`); stratified `query` + declarative `paginate` resources; sub-component static erasure in `web/`. | 0 B shipped for holes/previews/`why`; `query`/`paginate` link by use | `apps/shop` drops ~115 lines of manual pagination boilerplate; 1-turn error convergence improves on incomplete-edit fixtures; web interactive routes shrink further under sub-component static erasure. |
| **Post-1.0 (Additive capabilities)** | Explicit `part` hooks wired to `Forma` variant axes; text-canonical compositor `behavior` / `progress=` / `blend()` / `animate-bounds=` motion blocks over `LLP 1172.012` + `LLP 1215`. | 0 B when unused (`P9`) | `apps/shop/product.contract` carousel indicator runs 100% on the compositor thread with zero engine `scroll=` actions. |
