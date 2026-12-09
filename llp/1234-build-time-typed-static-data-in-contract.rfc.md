# LLP 1234: Build-time typed static data (`data`) in Contract

**Type:** RFC
**Status:** Implemented (owner waiver in `rules/DEFERRED.md`, 2026-12-09)
**Systems:** `contract/syntax/`, `contract/types/`, `contract/analyze/`, `contract/lower/`, `contract/cli/`, `web/`, `plan/`
**Governs:** `contract/syntax/src/ast/vnext.rs`, `contract/syntax/src/grammar_table.rs`, `contract/syntax/src/parser/vnext_decls.rs`, `contract/syntax/src/scope.rs`, `contract/types/src/static_data.rs`, `contract/cli/src/sources.rs`, `contract/cli/src/sources/static_data.rs`, `contract/lower/src/static_data.rs`, `contract/lower/src/expr.rs`, `contract/cli/src/vocab/card.md`
**Related:** LLP 0000, LLP 1172 (P1, P9, P11, P12, P13, P15, P17, P18, P19), LLP 1172.011, LLP 1172.013 (E1, E2, E15), LLP 1177.010, LLP 1177.023, LLP 1206, LLP 1207, LLP 1209.008, LLP 1209.009, LLP 1217.000, LLP 1218.000, LLP 1223, LLP 1223.000, LLP 1223.001, LLP 1223.002, LLP 1230, LLP 1235
**Scope:** Pre-RC1 Contract language and compiler-lane addition of build-time typed static JSON and UTF-8 text/Markdown data bindings (`data <name>: <Type> from "<relative-path>"`) validated against Contract `shape`/`enum`/refinement types at compile time and lowered with zero new Plan opcodes (`+0` opcodes, `0 B` on `apps/hello`, `P9`, `P11`, `P18`). Recorded owner waiver in `rules/DEFERRED.md` (2026-12-09). Implementer: `contract` compiler lane; in-tree verification: `contract/cli/tests/it/static_data_pages.rs` and `web/tests/static_data_pages.rs` (paired with `LLP 1235` static prerendering).

## Properties

| Id | Statement | Check | Status |
|---|---|---|---|
| `1234/typed-static-data-validation` | Top-level `data <name>: <Type> from "<path>"` binds JSON (`.json`) and UTF-8 text/Markdown (`.md`, `.txt`) files inside the file's authorized root, validating JSON strictly against Contract shapes (refusing unknown keys and duplicate keys), enums, options, bounded lists, and `where` refinements at compile time with exact JSON-pointer error paths (D1, D2, P13, P18). | `cargo test --locked -p contract --test it -- static_data_pages::seeded_static_data_validation` | holds |
| `1234/module-scope-and-inputs` | Static `data` bindings participate in `contract/cli` module scoping (`use { ... } from "./data.contract"`), `SourceGraph` input tracking (`inputs_sha256` and watchers), `contract fmt` lossless round-tripping, and path-boundary containment (rejecting escapes, symlinks outside root, and unsupported extensions) (D3, P13, P19). | `cargo test --locked -p contract --test it -- static_data_pages::seeded_static_data_` | holds |
| `1234/single-materialized-lowering` | Referenced static `data` lowers into zero new Plan opcodes via a shared root constant derive for derives/resources/actions/views/child-state and direct inline `Value` emission for early root `state` initializers (never promoting authored root slots to `slot.late`), bypassing `MAX_FN_STEPS`, emitting `0 B` for unreferenced or absent `data`, holding `apps/hello` at `442 B`, and executing identically across Rust, Web, and Lean (D4, P1, P9, P11). | `cargo test --locked -p contract --test it -- static_data_pages::seeded_static_data_root_state` | holds |

## Summary

Pure-Contract apps have no way to bundle static read-only data — product catalogs, menus, city tables, documentation articles, FAQs, or offline reference lists — outside `.contract` source files:

1. `use` strictly admits `.contract` modules and package manifests (`contract-no-imports` in `contract/syntax/src/parser.rs:778`).
2. `web.snapshots` + `web.url_states` (`web/src/snapshot.rs`) is a web-only `app.json` fixture mechanism for mocked HTTP `GET` responses, not a cross-platform language construct.
3. Reaching for `app.ts` + `import raw from './data.json'` forces a JavaScript carrier / `ibex3` runtime into apps that have no JavaScript logic — contradicting `LLP 1172.013` E15 (*"the common app's reads are declared, and a data module is for logic"*) and failing `--static-web` outside `LLP 1177.023`'s narrow pure-function specialization slice.

As a result, pure-Contract apps transcribe hundreds or thousands of record constructors and long Markdown prose directly into `.contract` source files, inflating authored source size, degrading human and agent readability, and risking `MAX_FN_STEPS` (`32_768`) or inline-duplication blowups when shared via `fn`.

This RFC adds one minimal, declarative, build-time form — **`data <name>: <Type> from "<path>"`** — that reads `.json`, `.md`, or `.txt` files at compile time inside the authorized app/package root, validates them strictly against Contract's closed type system (`shape`, `enum`, `T?`, `T[]`, `T[N]`, `where` refinements), integrates with module `use` and `SourceGraph` caching, and lowers with **zero new Plan opcodes** and **0 B cost when unused (`P9`)**.

## 1. Decisions (D1–D5)

### D1. Surface syntax: top-level `data <name>: <Type> from "<path>"` (`P17`, `P18`)

Introduce one contextual top-level declaration form (keeping `data` contextual — never reserved in `names::RESERVED`, so existing fields, props, states, and parameters named `data` stay valid):

```contract
shape Product {
  id: string
  name: string
  category: string
  price: number
  description: string
}

data products: Product[] from "./products.json"
data guide: string from "./guide.md"
```

- **Why `data` instead of overloading `use`:**
  - `use` imports named declarations exported by another `.contract` module or package (`use { Card } from "./ui.contract"`). A JSON or Markdown file has no Contract type signature or exported symbol table — it must be ascribed a Contract type at the import boundary (`: Product[]` or `: string`).
  - Keeping `use` exclusively for `.contract` / package graphs preserves `contract-no-imports` cleanly and prevents untyped JSON imports (`use items from "./items.json"` without a shape).
  - `data` sits at top level beside `shape`, `enum`, `fn`, `source`, `routes`, and `component`. A file may declare `data` and re-export it to other `.contract` files through ordinary `use { products } from "./catalog.contract"`.
- **Allowed file extensions (closed set):**
  - `.json` — parsed as strict RFC 8259 UTF-8 JSON and validated against `<Type>`.
  - `.md`, `.txt` — read as raw UTF-8 text; `<Type>` MUST resolve to `string` (or `string where !isEmpty`), otherwise refused at compile time (`data-text-type`).
  - Any other extension (including `.ts`, `.js`, `.contract`, binary assets) is refused loudly (`data-unsupported-format`), directing binary/media assets to `assets/` and logic to `.contract` / `app.ts`.
- **Relative paths only:** `<path>` must be a portable relative path (`./...` or `../...`) resolving inside the declaring file's authorized root (`Origin::App` or `Origin::Package`, reusing `contract/cli/src/resolve.rs`'s canonical containment and `read_under`). Paths escaping the root, absolute paths, backslashes, or symlinks pointing outside the root are refused (`data-path-invalid` / `data-path-outside-root`).
- **Single-file text compilation (`contract::compile`):** Just like `use ... from "./..."`, compiling an in-memory source string with no filesystem path refuses `data ... from "./..."` with `data-unresolved-path` directing callers to `compile_path` / `contract build <file>`.
- **CST, `fmt`, and slashdash (`LLP 1223.000`):** Record `SyntaxKind::DataDecl` in `CstSink`, register `data` in `TOP_LEVEL_KEYWORDS` (contextual), round-trip losslessly in `contract fmt` and `contract fmt --canonical`, and support `/- data ...`.

### D2. Strict build-time JSON decoding and type validation (`P13`, `P18`)

JSON files are decoded at compile time against the resolved Contract type `<Type>` using exact Contract value rules (strict author-owned build inputs fail loudly on schema drift, separate from HTTP `source` projection's open-object tolerance):

| Contract Type | Admitted JSON | Refusal Rules |
|---|---|---|
| `number` | Finite JSON number (`f64::is_finite()`) | Non-numbers, strings (`"42"`), booleans, `null`, overflow to `±Inf` (`data-type-mismatch`) |
| `string` | JSON string | Non-strings (`data-type-mismatch`) |
| `bool` | JSON `true` / `false` | Non-booleans (`data-type-mismatch`) |
| `enum` string vocabulary (`enum Sort = ...` / `enum<"a", "b">`) | JSON string matching one declared member | Non-member string (`data-enum-value`, listing allowed members) |
| `T?` / `option<T>` | JSON `null`, omitted object field, or valid `T` | Nested `option<option<T>>` refused (`data-nested-option`) |
| `T[]` / `T[N]` | JSON array whose items all match `T` (and `len <= N` for `T[N]`) | Non-array, item error with `[i]` pointer, or `len > N` (`data-list-maximum`) |
| `shape S` | JSON object with every required field present and matching its field type; optional (`T?`) fields default to `none` when absent | Missing required field (`data-missing-field`), unknown extra field refused by default (`data-unknown-field`, no open-object opt-in until a consumer needs it), duplicate object keys refused (`data-duplicate-key`) |
| Tagged `enum E` | JSON object `{ "$": "Variant", ...fields }` or bare `"UnitVariant"` string for 0-field variants | Unknown variant or mismatched payload fields (`data-enum-variant`) |
| `Id<T, carrier>` | Refused unless `Id` carrier matches (`string`/`number`) and explicitly written in `<Type>` | Mismatched carrier (`data-type-mismatch`) |
| `where lo..hi` / `where !isEmpty` | Every concrete scalar/list value in the JSON file is checked against the refinement predicate at compile time | Concrete violation fails build loudly with JSON pointer (`data-refinement-violated`), closing `LLP 1223.002` D3's untrusted-ingress gap cleanly for trusted build-time data |

- **Exact error reporting (`P13`, `P19`):** Diagnostics report the declaration span in the `.contract` file, the relative data file path, and the RFC 6901 JSON Pointer (e.g., `/14/price: expected number, got string`), capping at `MAX_REFUSALS` (`20`) per compile.
- **Deterministic bounds (`P18`):** Enforce compile-time limits matching VM runtime bounds before AST/bytecode construction:
  - Raw file size `<= 16 MiB` (`DATA_MAX_FILE_BYTES`, checked via `Read::take(LIMIT + 1)` before buffering).
  - Nesting depth `<= 64` (`MAX_VALUE_DEPTH`).
  - Expanded value node count `<= MAX_VALUE_NODES` (`1 << 24`) and string bytes `<= MAX_STRING`.
  - List length `<= u32::MAX` (and any `T[N]` bound).

### D3. Namespace, usage in expressions, module scoping, and `SourceGraph` (`P12`, `P19`)

- **Expression-level constant binding (not a function call):** A declared `data products: Product[] from "./products.json"` is referenced directly by identifier — `products`, `products.length`, `products.filter(...)`, `for p in products key=p.id`, `derive featured = products.slice(0, 6)`, and inside pure `fn`s, `assert ===`, `preview`, and `LLP 1235` `pages=` expressions.
  - Because `data` is immutable constant data, it is readable everywhere pure expressions are allowed (top-level `fn`, `assert`, `routes` `pages=`, component `state` init, `derive`, `query`, `action`, `view`, `preview`) without violating `P12` or `analyze-read-after-assign`.
  - Cannot be assigned (`products = ...` refused with `type-assign-const`), cannot be passed to `pending()`/`failed()`/`refresh`.
- **Module scoping (`contract/syntax/src/scope.rs` + `contract/cli/src/sources.rs`):**
  - `data` lives in the top-level value/call namespace (`Kind::Call`, sharing collision checks with `shape`, `enum`, `fn`, and module declarations so a file cannot declare both `shape products` and `data products`).
  - Re-exported and imported across `.contract` files via ordinary `use products from "./catalog.contract"` or `use { products as allProducts } from "./catalog.contract"`.
  - Shadowing rules match `fn`/component declarations (local component members/params shadow or refuse cleanly via existing `type-duplicate-name` / `scope.rs` checks).
- **Build inputs and incremental invalidation (`SourceGraph` + `web` `inputs_sha256`):**
  - Every resolved `.json`/`.md`/`.txt` file read by a `data` declaration is appended to `Sources` (`paths`, `origins`, `digests`, `texts`), automatically entering:
    - `contract::load_source_graph` (`SourceGraph.sources`), so dev watchers and `exact check` rebuild on data file edits.
    - `web/src/lib.rs`'s `inputs_sha256` publication fingerprint and `build_record::Receipt`.
    - `exact` capture/packaging source closures.

### D4. Zero-opcode lowering, total early-root `state` rule, and single-materialized derive sharing (`P1`, `P9`, `P11`)

- **Phase 1 (implemented with this RFC — `+0` Plan opcodes, `0` format-digest changes):**
  1. During `contract/cli` loading, resolve each `data` file inside its authorized root, record it in `Sources`, and validate/materialize its `exact_plan::Value` against the resolved Contract type (including `enum` vocabs, tagged `enum`s, shapes, `T[N]`, and `where` refinements) before lowering.
  2. **Dead-data elimination (`P9`):** If a `data` binding is never referenced by any reachable derive, resource, action, view, or child/owned state (e.g., used *only* in compile-time `assert ===`, `preview`, `LLP 1235` static `pages=`, or exclusively inside an early root `state` initializer), emit **zero** `@data_<name>` derive rows for it.
  3. **Single materialized root derive (`P1`):** For each `data` binding `d` referenced outside early root `state` initializers (in derives, resources, actions, views, `for` loops, `fn` bodies called there, or child/owned `state` initializers), `contract/lower` synthesizes **one** root constant `derive` row (`@data_<unique_name>`, `owner = None`, `unsettled = false`) whose bytecode constructs the constant value **once** directly from the validated `exact_plan::Value` + `TypesId` using a flat iterative value emitter (never recursively re-expanding AST `fn` bodies, bypassing `MAX_FN_STEPS` and `MAX_TREE_DEPTH`). Every such read emits a single `Opcode::LoadDerive(@data_<d>)` (5 bytes).
  4. **Total early root `state` initialization rule (zero `slot.late` promotion, 100% Lean/CoreEngine/Runner/Web parity):**
     - In `engine/core-plan/src/state/mount.rs`, `runner/src/runner/router.rs`, `web/src/mutation.rs`, and `semantics/Contract/Vm.lean`, early root `state` slots initialize **before** root derives settle, and promoting an authored root slot to `slot.late = true` would leave it as `Value::Unit` when root derives (such as `derive visible = items.filter(...)`), resources, or guards run — and is incompatible with `persist` and Lean (`Vm.lean` has no `late`).
     - Therefore, inside **every** early root `state` initializer (`owner == None && !late`, persisted or non-persisted), reading a `data` binding emits the validated `exact_plan::Value` **directly inline** in `slot.init` via the same iterative `Value` bytecode emitter (never emitting `LoadDerive`, never setting `slot.late = true`).
     - If every other expression reads the state slot (e.g., `state items = products; derive visible = items.filter(...)`), dead-data elimination drops the `@data_products` derive completely — so the dataset is still materialized only **once** in the Plan!
  5. **Web static/0-JS & interactive preservation:**
     - On a `render=build` static route with no mutable state, `web/` evaluates the constant derive at build time, projects settled HTML, and emits **0 B of JS** — the raw JSON never ships to the browser.
     - On interactive web routes, `LoadDerive` enables `derive_cache` (`web/src/bindings.rs`), emitting one `d{id}` function whose body runs once inside `derived(...)` with `[]` inputs (`web/src/derive.rs:97-115`).
     - Constant `text guide markup="markdown"` where `guide` is `data guide: string from "./guide.md"` folds at compile/web-build time through `web/src/markup.rs` because `web/src/lowering.rs` resolves constant `LoadDerive` bodies.

- **Phase 2 (deferred, measurement-gated — compact `Plan.data` constant pool):**
  - Measure Plan binary size and cold boot decode time on a 1,000-record dataset under Phase 1 bytecode vs. `Value::to_bytes()` in `Plan.data`.
  - Only if measured Plan bytes or mobile cold boot time exceed budgets will a follow-on RFC add `Opcode::LoadData(Bytes)` (gated by `P9`, `P11`, and hardware readings). Phase 1 does **not** touch `plan/tables/format.json` or any format digest.

### D5. Explicit exclusions

- **No runtime `parseJson<T>(str)`** in this RFC (separate runtime concern tracked in `LLP 1217.000` D5 / `LLP 1172.013` E3).
- **No wildcard/glob directory imports** (`"./posts/*.md"`) or implicit YAML frontmatter parsing (hidden filesystem ordering violates `P13`/`P18`; authors index collections in `.json` or declare explicit `data` bindings).
- **No `data` inside component bodies** (static files are module-level build inputs, not per-instance state).
- **No open-object unknown-key ignore flag** until a real consumer needs it (`P13`, `P17`).

## 2. W1 Seeded-Failure Gates

1. **Type & refinement validation seeds:** Missing required field, wrong scalar type, non-finite number, invalid enum member, duplicate JSON key, `T[N]` overflow, unknown field, and `where lo..hi` / `where !isEmpty` violation each fail compile with named `data-*` diagnostics carrying the exact JSON pointer.
2. **Path & format security seeds:** `../outside.json`, symlink pointing outside app root, absolute `/etc/passwd`, unsupported `.ts`/`.bin` extension, and `.md` bound to non-`string` type each fail closed.
3. **Root `state` + `derive` initialization seed:** `state items = products` followed by `derive count = items.length` and `state firstId = products.at(0)?.id ?? "" persist` compile and boot cleanly in `CoreEngine`, `Runner`, and `exact-static-web` with zero `slot.late` promotion and zero `LoadDerive` in `slot.init` (and dead-data elimination drops `@data_products` when only `state items` reads `products`).
4. **Multi-file & cache invalidation seeds:** Importing a `data` binding across `.contract` files via `use`, editing the underlying `.json` file and verifying `SourceGraph` contains it and `web` `inputs_sha256` changes.
5. **Scale & sharing seeds:** A 1,000-record JSON array referenced in 3 derives + a `for` loop compiles without hitting `MAX_FN_STEPS` or duplicating the 1,000-record bytecode (exactly 1 constant derive emitted), boots and filters identically in `CoreEngine` and `exact-static-web`, and an unused `data` declaration emits `0 B` into `Plan`.
6. **Zero-bloat & CST seeds:** `apps/hello` remains `442 B` (`+0 B`), `FORMAT_DIGEST` / `EXTENDED_FORMAT_DIGEST` / `COMPONENTS_FORMAT_DIGEST` remain bit-identical, and `contract fmt` + `parse_cst(src).text() == src` round-trip cleanly on `data` declarations.
