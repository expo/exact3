# LLP 1217: Contract before 1.0: syntax, complexity, diary evidence, and novel directions

**Type:** Research
**Status:** Recorded, 2026-12-06
**Systems:** `contract/`, `plan/`, `semantics/`, `engine/core/`, `web/`, `cli/`, `studio/`, `forma/`, `session/verify/`, `store/operation/`
**Related:** LLP 0000, LLP 1035.005.002, LLP 1035.005.003, LLP 1115, LLP 1116.015, LLP 1116.016, LLP 1156.005, LLP 1156.006, LLP 1156.007, LLP 1172 (P1, P9, P10, P11, P12, P13, P15, P17, P18, P19), LLP 1172.005, LLP 1172.007, LLP 1172.008, LLP 1172.010, LLP 1172.011, LLP 1172.013, LLP 1172.014, LLP 1172.016, LLP 1172.020, LLP 1172.024, LLP 1172.025, LLP 1177.004, LLP 1177.014, LLP 1177.015, LLP 1177.020, LLP 1185.001, LLP 1191, LLP 1196, LLP 1203.002, LLP 1206, LLP 1207, LLP 1208, LLP 1209.008, LLP 1209.009, LLP 1212, LLP 1213, LLP 1215.002; sub-RFC LLP 1217.000

## Summary

Ahead of Exact 3's major public release and the 1.0 RC1 stability freeze ([LLP 1209.008](1209.008-stability-contract-upgrades-and-migration.rfc.md)), this research record audits Contract as built in `exact3` (`contract/`, `apps/`), synthesizes empirical observations from 172 authoring diaries, the agent pitfalls log, and the 1,172-build benchmark corpus ([LLP 1172.013](1172.013-the-contract-language-at-full-speed.rfc.md), [LLP 1177.004](1177.004-the-agent-benchmark-on-exact2.research.md), [LLP 1185.001](1185.001-compiler-web-and-layout-priorities.rfc.md)), and evaluates five directional questions:

1. What overall changes would make Contract materially stronger before 1.0 locks its surface?
2. Should Contract move away from whitespace-significant indentation?
3. What should be removed or evicted from the core language to cut complexity?
4. What recurring problems from real apps and diaries should be solved by adding or unblocking language capabilities?
5. What novel language and toolchain capabilities uniquely exploit Exact 3's architecture?

**Central finding:** Contract is inverted today. Underneath sits a tight, principled core (~54 Plan opcodes, mechanized Lean operational semantics, static-first web lowering, and ~12 authoring forms used in 90–100% of apps). Above it sits a ~291K-line compiler, a 3,396-line grammar, 591 diagnostic IDs, 20 top-level forms (8 unused in `apps/`), 17 component sections (7 unused in `apps/`), 100 view tags (64 unused in `apps/`), four drifting sub-dialects (app, test, `operation`, and string-embedded `gesture="..."`), and proprietary vocabulary that drives 8 of the top 11 benchmark refusals. Meanwhile, the constructs every real app needs — encapsulated components owning their own effects, complete async failure and cancellation lifecycles, everyday bounded expressions, composable styles, and a lossless concrete syntax tree (CST) — remain incomplete.

Because **removals and structural reshapes are only practical before 1.0** while additive conveniences remain compatible afterward, the pre-1.0 window is best spent on four irreversible moves: (1) shrinking the core grammar and moving domain vocabularies into `P15`-table packages, (2) fixing the real structural syntax collision (separating element attributes from children with parenthesized calls over a lossless CST, while deciding explicitly between repaired indentation and braces), (3) unifying fractured sub-dialects into one bounded expression language with capability tiers, and (4) closing component ownership and total effect lifecycles. [LLP 1217.000](1217.000-contract-vnext-core-consolidation-and-syntax.rfc.md) turns this research into a concrete, phased RFC proposal with explicit decision forks.

---

## 1. Empirical baseline: compiler audit, usage census, and diary evidence

### 1.1 Scale and structure of `contract/` today

Auditing `exact3/contract/` and the 117 `.contract` files under `apps/` (alongside 1,303 `.contract` files repository-wide) establishes the current footprint:

| Surface / artifact | Count | Empirical observation |
|---|---:|---|
| Compiler Rust code (`contract/`) | ~291,000 LOC | `contract/syntax/src` is 21,821 LOC across 62 files; `types`: ~14.7K; `analyze`: ~4.6K. |
| Plan core (`plan/tables/format.json`) | 54 opcodes, 45 tables, 61 functions | Lean semantics (`semantics/`) is ~26.8K LOC (`LLP 1172.013` §2.1). |
| Top-level declaration forms | 20 | 8 forms have **0 uses** across all 117 `apps/` files (`font`, `sound`, `decoration`, `atom`, `keyframes`, `timeline`, `color-profile`, `members`). |
| Component sections | 17 | 7 sections have **0 uses** in `apps/` (`sequence`, `tool`, `params`, `parts`, `requires`, `members`, component-local `always`/`after`/`never`); `provide`/`inject` (1 app), `slot` (2 apps). |
| View element tags | 100 | **64 tags have 0 uses** in `apps/` (24 SVG `fe*` filters, 14 other SVG tags, `audio`, `video`, `select`, `option`, prose tags, `h3`–`h6`). Top 10 tags account for 93%+ of nodes. |
| Attributes, events, commands, methods | 427 attrs (+121 aliases), 87 events, 60 commands, 19 methods | 147 Exact-owned attribute words against `LLP 1172.013` E4's 60-word target; 19 methods + `.length` are hardcoded in the parser. |
| Diagnostic IDs | 591 | `syntax`: 123, `types`: 195, `analyze`: 25, `lower`: 265 (247 refusal fixtures in `contract/corpus/rejects.txt`). |
| Authored test dialect (`*.test.contract`) | 42 step variants, 10 launch lines | 1,470-LOC parser (`parser/steps.rs`) plus bespoke JSON, MIDI hex, and clock sub-parsers; only **3 files (109 LOC)** in `apps/`. |
| Formatter (`exact fmt`) & editor grammar | 721 LOC; flat token bag | No CST: AST drops comments and literal spelling; `fmt.rs` reconstructs text from tokens + raw lines and **re-lexes and re-parses its output** (`fmt-token-change`, `fmt-tree-change`). Generated Tree-sitter grammar has no indent scanner and lists stale keywords (`null`, `type`). |

### 1.2 What real apps actually use vs. what sits idle

Across the 117 `apps/` files (and corroborated by `LLP 1172.013` §2.2's census of 60 apps and 1,172 benchmark builds):

- **Core (90–100% of apps):** `component`, `state`, `derive`, `action`, `view`, `resource`, `mutation`, `shape`, `fn`, `routes`, `task`, `props`.
- **Under-used because of self-inflicted limits (not lack of need):**
  - `style` (1 of 114 non-test app files: `apps/duo-lab/app.contract`): accepts only constant literals and cannot compose dynamically, so `apps/shop` and `apps/caltrain` copy-paste long inline CSS attribute runs across dozens of buttons.
  - `persist` (0 in `apps/`): forbidden on non-root components (`type-persist-child`) and on record/list-of-record types (`type-persist-type`).
  - Declarative `routes` extensions (`LLP 1212`: typed `:id: uint`, `?q: T`, `when ... else redirect`, `shell=`/`outlet`): 0 in-tree app migrations yet; flagship apps still hand-write `for e in stack(nav)` and `navigationKey`.
- **Zero-use capability creep in core grammar (~570+ lines of grammar, 5 plan tables):** Live Activities, MIDI (including a lexer special-case allowing leading-zero `00` only after `tap midi` / `expect midi`), sound/transport/`sequence`, textarea `decoration`, inline `atom`, `color-profile`, clock `timeline`, media session, picture-in-picture, wake lock, orientation lock, and 38 SVG tags.
- **Six in-flight extensions pulling Contract in divergent directions:** `LLP 1191` (compiled-once components), `LLP 1196` (`Id<T, carrier>`, payload `enum`, `always`/`after`/`requires`), `LLP 1203.002` (closed top-level `operation` trial with `?.`/`??` and `require ... else CODE`), `LLP 1212` (declarative `routes`), `LLP 1213` (`tool` manifest projections), and `LLP 1215.002` (string-embedded `gesture="..."` DSL parsed during lowering). Without a unifying convergence boundary, 1.0 risks freezing ~25 top-level forms, four block styles, two string-embedded DSLs, and incompatible expression subsets.

### 1.3 Empirical pain points from 172 diaries, benchmarks, and `apps/`

Mining 172 authoring diaries across 50+ real apps alongside `agent-pitfalls.md`, `LLP 1172.013` §2, `LLP 1177.015`, `LLP 1185.001`, and flagship `exact3/apps/` source ranks where authors and agents actually lose time and ship defects:

1. **Proprietary vocabulary disguised as CSS/HTML (8 of top 11 benchmark refusals across 1,029 builds):** unknown kernel values (327 builds), missing plural rules (140), grouped list attrs `appearance="auto" listStyle="inset-grouped"` (132 — overloading CSS `appearance`), `buttonStyle` (106), symbol aliases (69), header placement (54), unexpanded CSS shorthands (49), literal px width beside text (41).
2. **Component scoping walls and inline-expansion blowups (168 diary lines across 40 apps):** Non-root components cannot own `resource`, `mutation`, `task`, or `persist` (`type-child-resource`, forcing god-root `component App` in `apps/shop` and 46-prop drilling across a 997-character single line in `apps/caltrain/app.contract:236`); child derives re-run on every read without caching; components cannot reset local state on prop/key changes; child files cannot compile or test standalone; first component in a file is implicitly root (`analyze-root-props`). Text-level expansion produced 33–95 MB web bundles and 26–34 s V8 reparsing freezes (`LLP 1185.001` D1).
3. **Incomplete async and effect lifecycles (87 diary lines across 26 apps):**
   - `mutation ... then` runs only on success; no failure counterpart forced authors into undocumented `task ... change` workarounds gated on `failed(m)`.
   - No explicit `cancel m` statement: assigning a mutation slot (`shot = none`) silently forgets an in-flight request (`analyze-send-assigned`), and a late reply to a newest-wins mutation after user cancellation still ran `then` and popped the newly opened screen.
   - `task` bodies refuse direct `send` (`contract-task-body`), forcing dummy `after(1, action)` wrappers; `after` delays must be literals; `every(N, ...)` never fires at mount; `then` cannot re-send its own mutation (`analyze-then-self-send`).
   - `source` declares `as shape T` and `resource` repeats `as shape T`; `apps/shop/app.contract:16-63` duplicates 7 identical `url`/`method`/`header`/`body json` blocks; `empty("idle")` fails for scalars (`type-placeholder-fields`).
4. **Routing ceremony (80–89% of benchmark builds):** Hand-written `for e in stack(nav)`, `navigationKey`, `navigationBack`, untyped string params, and root-hoisted screen drafts (`enum Draft` in `apps/notes/app.contract:15-17`).
5. **Snapshot reads in actions (`LLP 1177.015`, 576 trials):** Actions read pre-commit state snapshots. Unguided agents produced 18 silent defects in 88 warning-arm trials and 24 refusals in 92 refusal-arm trials (20 repaired in one edit), while exposing 2 silent holes where a `derive` read in a called action returned stale pre-assignment state.
6. **Missing everyday bounded expressions and data forms:**
   - No `?.`, `??`, `if let`, `.find`, `.some`, `.every`, `.flatMap`, `reduce`, `abs`/`pow`/`sqrt`, typed JSON parse, or finite `Map<K, V>` (emulated via `.filter(...).concat([...])` in `apps/navigation-forms/app.contract:71-74`).
   - No `let` inside `view` or `fn`: `apps/shop/product.contract:58-62` repeats `valueOf(selected, o.name) == v` four times on one button; `apps/shop/helpers.contract:18` packs a 620-character function onto one line.
   - `match` refuses strings and numbers (producing a 22-level, 44-space `else`/`if` staircase in `apps/tui-git/terminal.contract:350-400`), and block `match` handles only `option<T>` (payload `enum` matching works only in braced inline expressions). `apps/studio/app.contract:100-131` writes two 16-line triple-nested `match` pyramids emitting dummy `text ""` placeholders in `case none` arms.
   - No multi-line strings (`apps/shop/operations.contract` stuffs GraphQL queries onto single lines with `\n`), no multi-line or namespace `use` imports (`apps/shop/app.contract:3` enumerates 56 shape names on one ~700-character line), no prop defaults or shorthand, no record field defaults or shape-inferred record literals `{ id: "ferry" }`.
   - Conditionals work for values, not handlers (`press=(c ? a : b)` refused), not optional-attribute omission, and not composable styles.
   - Split calling conventions: 19 parser-hardcoded `METHODS` + `.length` must use method syntax (`trim(s)` refused; parse-time desugaring collides with `canvas surface=allStations.map(...)` in `apps/caltrain/app.contract:397`), whereas `sortBy`, `first`, `sum`, and `floor` must be free calls (`xs.sortBy(...)` refused).
7. **Layout, list, and CSS traps:** Virtualized `list` accepts only one keyed `for` (forcing 7-field dummy `Card` sentinel records in `apps/shop/app.contract:381`); `link "Title" href=...` fails as zero-sized while `button "Title"` inserts a text child; CSS `content-box`, flex `min-width: auto`, silent `border-width` without `border-style`, `gap` refusing `calc()`/`env()`, `color-scheme="light dark"` refused, two-value `scale="0 1"` refused.
8. **Verification syntax leaking into flagship apps:** `Id<Note, number>`, `Id<Note, string>`, `parseId<Note, string>`, and `formatId` appear throughout `apps/notes/app.contract` even though `0/1` ID-bearing apps satisfied the four symmetry guards (`LLP 1196` D2a) and `rules/DEFERRED.md` keeps verification-only syntax opt-in.
9. **Test and property dialect split:** `expect state` accepts only literals; `expect text` refuses containment/predicates (forcing empty placeholder nodes with `testId`s); `always`/`after` properties forbid `.` and `[`.
10. **Whitespace and indentation:** **0 of 172 diaries** complained about whitespace-significant indentation — yet auditing `contract/syntax/` reveals genuine structural syntax bugs masked by lexer and formatter workarounds (§2).

---

## 2. Syntax and whitespace-significant indentation

### 2.1 Diagnosing the real structural defect

Contract's syntax pain is frequently blamed on indentation as a whole, but compiler inspection separates **two distinct issues**:

1. **The attribute-versus-child collision (unambiguously a defect):** Because UI elements carry many CSS, ARIA, and event attributes *and* nested children, wrapped attribute lines sit at the **exact same indentation level** as child nodes (`apps/shop/parts.contract:63-67`):

   ```contract
   button press=open(card.handle) testId=testId aria-label=card.title appearance="none"
     width="100%" display="flex" flex-direction="column" gap=8 text-align="start" color="#1C1B19"
     image card.image width="100%" aspect-ratio="3 / 4" object-fit="cover" border-radius=8 alt=""
     text card.title font-size=14 line-height="18px" line-clamp=2 overflow="hidden"
     Price(price=card.price, compare=card.compare, size=15)
   ```

   Only the `=` after the first token distinguishes `width="100%"` (an attribute) from `image` (a child). This forces:
   - a lexer-level `attributes_only` dedent-retraction hack (`contract/syntax/src/lexer.rs:84-102, 209-218`);
   - a ban on positional expressions and bare flags on continuation lines;
   - a full re-lex and re-parse guard inside `exact fmt` (`fmt-tree-change`, `contract/syntax/src/fmt.rs:58`) to prove wrapping never converted an attribute into a child;
   - an artificial punctuation split between space-separated lowercase elements (`row gap=8`) and comma-parenthesized uppercase components (`Price(price=..., size=15)`).

2. **Secondary lexical and block irregularities:**
   - **Two block styles already coexist:** statements, views, declarations, and option `match` use indentation, whereas expression `match` uses `{ case ... => ... }` — and payload `enum` matching works *only* in the braced inline form.
   - **Single-line prison:** unparenthesized multi-line expressions fail; `state`/`derive` cannot wrap onto the next line (unlike `fn`); strings and templates are strictly single-line; `use` cannot wrap.
   - **Ad-hoc lexical coupling:** `a-b` is an identifier while `a - b` is subtraction and `a-1` is three tokens; `-webkit-`/`-exact-`/`--exact-` rely on `=` lookahead; unclosed-bracket recovery hardcodes 11 of 20 top-level keywords; `exact check --grammar-treesitter` emits a flat token bag with no indent scanner.

### 2.2 Four concrete syntax options evaluated head-to-head

**Option A′ — Repaired indentation with unified parenthesized arguments (`tag(attrs...)` + indented children):**
Indentation delimits **blocks and child nesting only**; parentheses delimit **all** element and component arguments; newlines inside `()`, `[]`, and `{}` are insignificant (implicit line joining).

```contract
let chosen = valueOf(selected, o.name) == v
button(
  press=choose(o.name, v),
  testId=`option-${o.name}-${v}`,
  aria-pressed=chosen,
  style=[optionBase, chosen ? optionOn : optionOff],
)
  text(v, font-size=15, font-weight=(chosen ? 600 : 500), white-space="nowrap")
```

**Option B — Explicit block delimiters everywhere (`tag(attrs...) { children }` and `{ ... }` blocks):**
Parentheses delimit arguments and curly braces delimit every declaration, statement, style, and child block uniformly across the language.

```contract
component ProductCard(card: Card, testId: string, open: action) {
  view {
    button(
      press: open(card.handle),
      testId,
      aria-label: card.title,
      style: [cardButton],
    ) {
      image(card.image, alt: "", style: [cardImage])
      text(card.title, style: [cardTitle])
      Price(price: card.price, compare: card.compare, size: 15)
    }
  }
}
```

**Option C — Bounded TSX/JSX-like syntax lowering to Plan IR:**
Angle-bracket markup `<Button press={...}>...</Button>` embedded in a restricted TypeScript-like file grammar (`LLP 1172.013` step 13 / `LLP 1207` D6).

**Option D — Split multi-section files (template / logic / style):**
Separate markup, script, and style sections within one file.

| Criterion | **Option A′: Repaired indent + `tag(attrs)`** | **Option B: Braced `tag(attrs) { children }`** | **Option C: Bounded TSX** | **Option D: Split template/logic/style** |
|---|---|---|---|---|
| **Solves attribute/child collision & lexer hack** | **Yes**, structurally via `(...)`. | **Yes**, structurally via `(...)` + `{...}`. | **Yes**, via `<tag ...>...</tag>`. | **Yes**, via markup tags. |
| **AI agent priors** | Strong (indented blocks + keyword calls). | Strong (C-family blocks + declarative call-and-block UI DSLs). | Strongest raw token prior. | Medium; split across 3 sub-grammars. |
| **Semantic false-friend risk** | **Low:** pure expressions match TS; blocks look distinctly declarative. | **Low–medium:** visually distinct from JS/JSX, though C-family blocks can invite imperative/closure assumptions. | **Critical:** triggers hooks, closures, `async/await`, mutable refs, `.map()` callbacks, and imperative action assumptions (`LLP 1177.015`: 18/88 unguided silent defects). | High in script block; custom template directives (`if`/`for`). |
| **Deep-tree edit, paste & diff robustness** | **Weakest:** moving/wrapping a 40-line subtree across depths re-indents every line and can silently reparent on mis-indent; needs CST/formatter support. | **Strongest for anchors:** explicit `}` prevents silent reparenting and keeps `git diff -w` clean; *however*, closing-brace cascades (`}}}}}`) create non-unique patch anchors and brace-balance errors. | Good closing anchors, but verbose closing tags cost tokens and invite tag mismatches. | Same tag verbosity plus cross-section edits. |
| **CST, Tree-sitter, LSP & recovery** | Proven external indent scanner pattern; requires lossless CST. | **Simplest:** pure context-free grammar with local `{}` recovery; requires lossless CST. | Requires maintaining a restricted TS subset checker and fighting full-TS editor expectations. | Requires multi-language embedded grammars and cross-section LSP mapping. |
| **Visual density & human craft (`Forma`/Studio)** | Lowest noise on small/medium screens (`hello` stays ~6 lines). | Slightly taller with closing `}` lines; uniform block style across `view`, `action`, `style`, and `match`. | Highest closing-tag noise; lacks native `if`/`for`/`match` without nested ternaries. | Fragments component locality and provenance. |
| **Empirical backing & migration cost** | 0/172 diary indentation complaints; ~3% spelling token share (`LLP 1116.015`); smallest mechanical rewrite. | Directly addresses 18–22-level trees (`apps/shop`, `apps/tui-git`) and context-free tooling; larger mechanical rewrite. | Unmeasured against repaired Contract; highest risk of dual-surface churn. | No empirical demand; increases cross-boundary complexity. |

### 2.3 Synthesis of the syntax trade-off

- **Strong convergence against Option C (Bounded TSX) as primary surface:** Surface spelling accounts for ~3% of agent build tokens (`LLP 1116.015`), whereas Exact's architecture makes *unfamiliar syntax cheap* (loud compile error with a fix in a ≤ 100 ms loop) and *mispredicted semantics expensive* (silent escaped defects). Matching TypeScript closely **where semantics actually match** (pure bounded expressions: `&&`, `||`, `!`, `?.`, `??`, ternaries, templates, pure collection methods) while keeping state, actions, and effects visibly Contract-shaped follows `LLP 1206` §3 directly.
- **Unanimous structural fix:** Moving element attributes into `(...)` (unifying `button(...)` and `Price(...)`) is the single highest-leverage syntax fix regardless of block delimiters. It eliminates the `attributes_only` lexer hack, eliminates `fmt-tree-change`, enables multi-line wrapping via `()[]{}` implicit line joining, lets `button("Go")` and `link("Go", href=...)` share one content-slot rule, and turns extracting an element into a component into a rename.
- **The genuine remaining fork (Option A′ vs. Option B):** Once `tag(...)` isolates attributes and `()[]{}` suppresses newlines, indentation has only one role (child/block nesting). The choice between **A′** (repaired indentation) and **B** (explicit `{ ... }` blocks) comes down to **visual terseness + zero diary complaints + low migration churn (A′)** versus **explicit closing anchors on 15–22-level trees + pure context-free Tree-sitter/LSP recovery + uniform block syntax (B)**. Note that zero diary complaints measures *felt frustration*, not *silent mis-nesting defects*; auditing the benchmark corpus for mis-nested-node defects and testing commented-subtree moves provides a direct empirical tie-breaker.
- **Non-negotiable prerequisite under every option:** Build a **lossless CST** (`LLP 1172.013` step 16, `LLP 1209.009` D3) shared by the parser, `exact fmt`, Tree-sitter parity tests, `exact lsp`, `Forma`, Exact Studio, and the migration codemod.
- **Fair protocol for `LLP 1172.013` step 13:** Run the scheduled bounded-TSX comparison only against *repaired* Contract (A′ or B over normalized expressions and vocabulary) so the experiment measures the surface paradigm rather than known-fixable warts. Pre-register **escaped silent semantic defects** and **multi-turn maintenance edits** (including a commented subtree move and a late-reply race) as primary metrics above first-draft token count.

---

## 3. Simplifications and removals (what to take away)

Everything public at 1.0 becomes a permanent obligation across Lean semantics, Rust/Web/native executors, Exact Studio, LSP, and agent docs. Four categories of complexity earn removal before RC1:

### 3.1 Evict 0×-used domain vocabularies into typed `P15` packages

Leaving the core grammar does **not** discard runtime capability (`LLP 1206` Value #4). Instead, typed packages register tags, attributes, events, host commands, and plan tables through the single `P15` schema table so the core parser never mentions domain features and `P9` holds structurally:

- **Top-level forms (20 → ~9–10):** Keep `use`, `shape`, `enum`, `fn`, `style`, `source` (or `api`), `collection`, `operation` (if unified, §6), `routes`, `component`, `test`. Evict `sound`, `decoration`, `atom`, `timeline`, `color-profile`, `members` (all 0× in `apps/`); move `font` and `keyframes` into asset/style/motion declarations.
- **Component sections (17 → ~8):** Keep `props`, `state`, `derive`, `action`, `resource`, `mutation`, `task`, `view` (and evaluate `provide`/`inject` vs. props, §6). Evict `sequence`, `params` (superseded by typed route params in `LLP 1212`), `parts`, `requires`; fold `persist`/`transient` into modifiers on `state`/`resource`; fold `tool` into an explicit `expose` modifier on eligible actions/operations (§5.3); replace named `slot` with `children` + `outlet` (and view-typed props if needed).
- **Platform/media features (~570+ grammar lines, 5 plan tables):** Move MIDI (deleting the `tap midi 00 3c` lexer special-case), sound/transport, Live Activities, media session, picture-in-picture, wake lock, orientation lock, and the 64 unused view tags (including 38 SVG / `fe*` filter tags, `audio`, `video`) into versioned typed packages (`exact/svg`, `exact/media`, `exact/audio`, `exact/apple`).

### 3.2 Collapse fractured sub-dialects into one grammar with capability tiers

Today, Contract contains at least five incompatible expression/statement subsets: `fn` bodies, `action` bodies, the `operation` trial (`LLP 1203.002`, which admits `?.`/`??` and `require ... else CODE`), `*.test.contract` (`expect state` accepts literals only), `always`/`after` properties (forbid `.` and `[`), and string-embedded DSLs (`gesture="..."`, `during "clock +500"`, test JSON, MIDI hex).

- **One expression language, capability-tiered:** Define one bounded pure expression grammar reused everywhere, stratified purely by allowed effects: `pure` (`fn`, `derive`, `view`, `check`, test `expect`) → `action` (local state commit) → `effect` (`task`, `send`, `cancel`, host commands) → `replicated` (`operation` over collections).
- **Collapse `*.test.contract`:** Replace the 1,470-LOC / 42-step parser and ad-hoc JSON/MIDI/clock sub-parsers with ~8–10 typed driver steps (`at`, `tap`, `type`, `do`, `respond`, `advance`, `expect <expr>`, `world`) over Contract's unified expression grammar. Allow `expect text` containment and predicate assertions.
- **Retire string-embedded DSLs from 1.0 core:** Do not freeze string-parsed `gesture="..."` (`LLP 1215.002`, 0× in `apps/`) into 1.0 core; expose gestures as typed descriptors/records or a typed package checked by the typechecker and visible to LSP/`Forma`.
- **Unify verification assertions:** Fold component/file `always`, `after`, `never`, and `requires` into one `check` / `invariant` form over the unified pure expression grammar.

### 3.3 Eliminate duplicate spellings, parse-time hacks, and implicit magic (`P17`)

- **One boolean operator set:** Pick one canonical spelling (`&&`/`||`/`!` strongly favored to match pure TypeScript expression priors alongside `? :` and `` `${}` ``; `and`/`or`/`not` argued as the conservative non-JS alternative; §6).
- **Type-resolved methods (delete the 19-method parser table):** Resolve `.f(...)` during typechecking against the `P15` stdlib table rather than desugaring at parse time — eliminating the `canvas surface=allStations.map(...)` collision and unifying `sortBy`/`first`/`sum` with `.filter`/`.map`.
- **Single heading form:** Standardize on HTML `h1`–`h6` (retiring `text role="heading" aria-level=N` with `exact fix`).
- **Single absence model:** Evaluate `T?` + `none` + `?.` + `??` (retiring verbose `option<T>` / `some(...)` ceremony without introducing JavaScript's `undefined` split; §6).
- **Hyphenated identifiers only in key position:** Allow `font-size` / `aria-label` in attribute/style/record key position only; in expressions, `a-b` is always subtraction, removing `-webkit-`/`--exact-` lookahead hacks.
- **Explicit root entry point:** Retire the implicit "first component in file is root" rule (`analyze-root-props`).
- **Delete legacy routing once `LLP 1212` migrates the corpus:** Do not carry both declarative `routes` and hand-written `for e in stack(nav)` / `navigationKey` past 1.0.
- **Eliminate repeated declarations and rigid clause traps:** Infer `resource` types from `source` instead of repeating `as shape T`; allow unordered keyword clauses on `mutation`/`tool`/`test`; lift unnecessary exclusions (`resource ... for` with `when`/`else`).

### 3.4 Clean up proprietary vocabulary and verification leaks

- **Stop overloading standard CSS names:** Return `appearance` strictly to CSS; replace `appearance="auto" listStyle="inset-grouped"` (132 refusals) and `buttonStyle` (106 refusals) with structural projection (a `list` of `section`s receives platform grouped chrome under `LLP 1115`) and visibly distinct, `P15`-table-driven semantic attributes where needed.
- **Keep `Id<T, carrier>` / `parseId` / `formatId` out of default apps and templates:** Decode typed route IDs at the `LLP 1212` route boundary; keep nominal IDs carrier-free or inferred from `key=` / route params / shape `id` fields, removing the dual-carrier ritual from `apps/notes/app.contract` (`rules/DEFERRED.md`, `LLP 1207` D6).

---

## 4. Additions and lifted restrictions driven by diaries and real apps

Every addition below preserves Contract's core invariants (`LLP 1172.013` E12): bounded termination (finite traversal over finite data, no recursion, forward-only VM jumps), pure views and derives, Lean operational semantics parity (`P11`), and `P9` zero unused cost.

### 4.1 Encapsulated, compiled-once components (`LLP 1191`)

Addresses the #1 diary wall (168 lines across 40 apps; 33–95 MB web bundles; 26–34 s V8 freezes):
- Non-root components own `resource`, `mutation`, `task`, and `persist`, with lifetimes bound to `InstanceKey` (`LLP 1191` S0/S4b) and route-entry `VisitId` (`LLP 1212`).
- `ComponentDef` compiles once; child `derive`s cache demand-driven (`LLP 1172.005` E16).
- `key=` on a component call resets local state and cancels owned effects on key change.
- Every component file builds and tests standalone.
- Add **prop defaults** (`size: number = 15`) and **prop shorthand** (`testId` for `testId=testId`), cutting prop-drilling boilerplate.

### 4.2 Complete, closed async effect lifecycles

Addresses the #2 diary wall (87 lines across 26 apps) and real race bugs:
- **Closed effect outcomes:** Model each `resource`/`mutation` outcome as a closed sum (`Idle | Pending | Ok(T) | Failed(E) | Cancelled`, retaining `else empty() keep` sugar for simple reads) and provide explicit `on ok`, `on failed`, and `on cancelled` continuation arms (eliminating undocumented `task ... change` error workarounds).
- **Explicit cancellation and owner-generation fencing:** Add `cancel m` as a statement; tag every live attempt with `(owner_instance, attempt_generation)` so a late reply to a cancelled, superseded, or unmounted sender **cannot** execute its handler (making the late-reply wrong-screen-pop bug unrepresentable by construction).
- **Lift artificial task/timer limits:** Allow `send` directly inside `task`; allow bounded non-literal duration expressions in `after(expr)`; add `immediate=true` on `every(...)`; allow explicit bounded continuation re-send policy (`latest` | `queue` | `drop`).
- **Shared transport descriptors (`api` / `source` groups):** Factor common `url`, `method`, `header`, and `body json` across endpoints (collapsing `apps/shop`'s 7 copy-pasted `source` blocks to one shared descriptor plus 7 concise declarations) and support typed defaults in `empty()` for scalars.

### 4.3 Action read semantics: snapshot reads vs. atomic staged SSA

Two coherent designs exist for reading a state variable after assigning it inside an `action`:

- **Keep snapshot reads + complete transitive-derive refusal:** Retains the settled outcome of `LLP 1177.015` and `LLP 1172.013` §6 Q9. An action remains a set of equations over pre-commit state with zero runtime, Web, or Lean churn, provided the compiler closes the two remaining silent holes (derives read directly or via called actions after a dependency assignment).
- **Atomic staged SSA (read-your-writes inside an action, atomic commit at exit):** Statements within an action compose sequentially over staged locals while publishing atomically at action exit (views, resources, and other observers never see intermediate states). Eliminates the 24/92 first-attempt `analyze-read-after-assign` refusal rate and `let next = ...` ceremony, at the cost of defining staged derive evaluation during actions and updating Lean operational semantics and both executors.

### 4.4 Everyday bounded expressions, bindings, and module ergonomics

- **Local pure `let` in `view`, `fn`, and `derive`:** Eliminates 4× repeated inline comparisons (`apps/shop/product.contract:58-62`) and 620-character single-line `fn`s (`apps/shop/helpers.contract:18`).
- **Option & pattern ergonomics:** `?.`, `??`, `if let`, and **one unified `match`** across expressions, statements, and views supporting payload `enum`s, options, strings, and numbers (requiring `_` fallback on open scalar domains; eliminating the 22-level `else`/`if` staircase in `apps/tui-git`), plus an explicit `empty` view arm (eliminating dummy `text ""` placeholders in `apps/studio`).
- **Bounded collections & utilities:** Finite deterministic `Map<K, V>` (specified insertion/key order, ending `.filter().concat()` dictionary emulation), bounded `.find`, `.some`, `.every`, `.flatMap`, and `reduce` (via a dedicated bounded `Fold` opcode per `LLP 1191` D3), pure ES2023 collection names (`toSorted`, `toReversed`), basic math (`abs`, `pow`, `sqrt`, `clamp`), and typed `parseJson<T>()` returning `option<T>` or `Result<T, ParseError>` (never untyped `any`).
- **Records, strings, and imports:** Shape-inferred record literals `{ id: "ferry", lat: 37.8 }` and record field defaults (removing 7-field dummy sentinel constructors); multi-line string and template literals (`apps/shop/operations.contract`); multi-line grouped imports `use { A, B, ... } from "./shapes"` and namespace imports `use "./shapes" as Shapes` (deliberately **no** `*` wildcard imports so every symbol's origin remains locally findable for agents).
- **Uniform conditionals:** Admit conditionals in handler position (`press=(c ? a : b)`) and attribute omission via `none` (falling through to the platform default per `LLP 1115`).

### 4.5 Composable styles, multi-section virtualized lists, and CSS defaults

- **Composable, parameterized `style`:** Turn `style` into typed property records (optionally parameterized by pure inputs) composed in order (`style=[optionBase, chosen ? optionOn : optionOff]`) with zero CSS cascade ambiguity. On the web, constant parts lower to static CSS classes (0 B JS) and dynamic parts to inline bindings.
- **Multi-section virtualized `list`:** Admit `header`, `footer`, `empty`, `loading`, `error`, and multiple keyed `for` regions around the virtualized window, eliminating dummy sentinel records.
- **CSS vocabulary & safe defaults:** Expand standard CSS shorthands (`border`, `padding`, `margin`, `gap` with `calc()`/`env()`, `color-scheme`, two-value `scale`) from the single `P15` table; diagnose `border-width` without `border-style`; make `link("Title", href=...)` share `button("Title")`'s content-slot rule; evaluate `box-sizing: border-box` and flex `min-width: 0` defaults via `LLP 1177.020` Track A.

---

## 5. Novel ideas exploiting Exact 3's architecture

Beyond closing friction, six architectural capabilities become uniquely tractable because Contract compiles to a bounded, pure-view, statically analyzable Plan IR with mechanized Lean semantics, a deterministic hostless explorer, `P19` provenance, and `ibex3`/Rust seams:

### 5.1 Zero-annotation built-in UI verification + counterexamples as `.test.contract`

Run the deterministic hostless explorer incrementally on changed components (within a bounded time budget during `exact check` / background verification) against a **built-in universal UI property catalog** requiring zero user-written tests:
- no orphan or late-reply handlers firing after cancel or unmount;
- no stuck `Pending` state without a reachable error, timeout, or cancel exit;
- every route reachable and round-trippable through its URL (`P10`), with valid back navigation;
- no lost acknowledged local-first write across simulated crash cuts;
- accessible names and valid roles on every interactive control (`LLP 1172.024` V11).

Every failing trace is emitted directly as a **minimal, replayable `.test.contract` snippet** carrying its deterministic world seed (`replay <seed>`), turning production or explorer failures into executable regression tests agents can repair against immediately. Optional `check <expr> at least Exhaustive` declarations let authors enforce an evidence floor so builds fail loudly if coverage degrades (`LLP 1172.024` V13). *Cost:* zero shipping binary bytes (`P9`); fast static checks stay inside the ≤ 100 ms edit loop while deeper exploration runs on `exact check` / async.

### 5.2 Compile-time performance and capability budgets with `P19` causal blame

Because Contract is bounded and effect-stratified, worst-case asset and effect properties are statically decidable over the Plan IR. Routes and components can declare enforceable budgets:

```contract
routes nav
  marketing "/" MarketingPage budget(js=0, requests=0, timers=0)
  notes "/notes" NotesPage budget(offline=true)
```

- `js=0` proves (`Proved` receipt) that the route ships 0 B of web script (`LLP 1172.011` E1);
- `timers=0` / `requests<=N` proves bounded background wakeups and launch fetches;
- `frame-pure` on motion/scroll expressions proves zero allocations, zero `ibex3` hops, and zero layout thrash (120 Hz guarantee);
- `offline=true` proves all reads/writes resolve through local-first storage with defined offline handling.

When a nested edit breaks a budget, `P19` provenance emits the exact causal blame chain (`route "/" requires js=0, broken by state open in Header.contract:14 -> MenuButton:8`). `P9` becomes a composable language contract rather than a whole-app CI surprise.

### 5.3 Unified affordance projection (`when` + `expose`) and mode-scoped effects

Generalize [LLP 1213](1213-agent-native-apps-and-tool-projections.research.md) without violating its core safety boundary (`LLP 1213` §2.3 forbids auto-exposing screen-local UI choreography):
- Allow **eligible** `action`s (those passing `contract/lower/src/tools.rs`'s static check — no ephemeral UI/focus/view-only dependencies) and top-level `operation`s to declare explicit preconditions (`when <pred>`) and intent annotations (`expose reads|writes|destroys "<desc>"`).
- From that single declaration, the compiler derives: (1) UI disabled/accessibility state when bound to a control unless overridden, (2) typed test actions (`do saveNote(...)`), (3) deep links (`P10`), (4) OS assistant surfaces (App Intents, AppFunctions), (5) progressive MCP / WebMCP tools with **speculative snapshot dry-run** (`LLP 1213.000`), and (6) optional atomic undo/redo traces.
- Paired with **variant-scoped effects** (allowing an `enum` mode such as `Editing(noteId)` to scope its dependent `resource` and `action`s), invalid out-of-state actions and stale-ID guards (`detail.id == openId`) become unrepresentable by construction.

### 5.4 Plan-equivalence refactoring receipts and checked OTA schema evolution

Because compiled Plans are canonical, content-addressed binaries with stable declaration identities:
- **Refactoring receipts (`exact check --same-plan`):** Comparing old and new Plan fragments across named observations (visible tree, URLs, emitted requests) certifies that a `Forma` extraction or agent refactor preserved behavior — or returns a counterexample replay tied to both CST nodes.
- **Release-compatibility typing (`exact check --against <shipped-plan>`):** Diffs persisted `state`, `shape`, `collection`, `routes`, and exported tool manifests against a shipped release Plan (`LLP 1172.014`). Additive fields migrate automatically; breaking persisted changes require a pure, bounded `migrate` function checked by the explorer; removed routes without redirects fail the build (`P10`); rollback safety verifies whether the prior Plan can still read or isolate updated storage.

### 5.5 Evidence-typed and executable-modeled escape hatches (`ibex3` TS / Rust)

Keep Contract small while letting complex logic live in TypeScript (`ibex3`, `LLP 1208`) or Rust without silently eroding verifiability (`LLP 1206` Value #2 vs. #4):
- Foreign imports carry their verification tier in their contract (`Proved` pure/bounded → admissible in `derive`/`view`; `Checked` → admissible in `action`; `Tested`/`Unknown` → restricted to `task`/effects), and a component's receipt propagates the weakest evidence of its dependencies.
- Native and TS packages can supply a **bounded executable behavioral model** alongside a replay adapter (`LLP 1172.008` E12, `LLP 1196` D4), enabling the hostless explorer to interleave failure, cancellation, and reordering across the foreign seam and replay failing traces against the concrete implementation (`Tested` evidence, explicitly naming the model boundary).

### 5.6 CST-addressed structural editing, causal `why`, and hot-edit restart receipts

A lossless CST with stable node identities (`notes/Notes.view/main/button#press`) serves four consumers from one address space:
1. **`Forma` / Exact Studio** lossless visual edits (`LLP 1172.020`);
2. **Causal `why(node, prop)`** queries tracing resolved values back through pure derives and triggering actions (`P19`);
3. **Structural agent editing (`exact edit <addr> set|wrap|move|extract ...`)** that eliminates syntax errors, cuts prompt tokens, and neutralizes indentation or brace-balancing patch failures;
4. **Hot-edit restart classification:** Because effects and state dependencies are explicit in the Plan DAG, every dev save reports its exact restart set (view/style edit → 0 state reset; `source` edit → restart that resource only), giving the ≤ 100 ms kept-state edit loop formal semantics.

---

## 6. Unresolved directional forks carried into LLP 1217.000

Six decisions involve genuine trade-offs where empirical evidence or product preference settles the choice. [LLP 1217.000](1217.000-contract-vnext-core-consolidation-and-syntax.rfc.md) proposes a clear default for each while surfacing the four highest-impact forks (`F1`–`F4`) explicitly for owner decision:

| Fork | Options | Core trade-off |
|---|---|---|
| **Block delimiters (`F1`)** | **Option A′** (`tag(attrs)` + indented blocks) vs. **Option B** (`tag(attrs) { children }` braces everywhere) | Visual terseness, zero diary indentation complaints, and low churn (A′) vs. explicit closing anchors on 15–22-level trees and pure context-free CST/Tree-sitter recovery (B). |
| **Action reads (`F2`)** | **Snapshot reads + complete derive refusal** vs. **Atomic staged SSA (read-your-writes)** | Equation-set actions and zero Lean/executor churn (`LLP 1177.015`) vs. eliminating the 24/92 first-attempt refusal class and `let` ceremony. |
| **Boolean operators (`F3`)** | **`&&` / `||` / `!`** vs. **`and` / `or` / `not`** | Matching pure TypeScript expression priors alongside `? :` and templates vs. keeping keyword syntax visually separate from JavaScript. |
| **Absence & `operation` tier (`F4`)** | **`T?` + `none` and unified `operation` tier** vs. **`option<T>`/`some`/`none` and deferring `operation` syntax past 1.0** | One compact absence spelling and unified replicated-action tier vs. keeping existing `option<T>` syntax and avoiding new replicated-tier grammar before 1.0. |
| **Context & slots** | Keep scoped `provide`/`inject` (preventing 46-prop drilling under `P12`) and fold named `slot` into `children`/`outlet`/view props vs. removing `provide`/`inject` too | Local explicitness vs. prop-drilling ergonomics in deep screens. |
| **Heading spelling** | `h1`–`h6` (web prior) vs. `text` with heading level | Standard HTML vocabulary (`LLP 1172.013` E4) vs. one fewer tag family. |
