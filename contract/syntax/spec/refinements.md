# Contract Slate v1 Normative Monotonic Refinement Specification

**Governs:** `contract/types/src/refinements/`, `contract/slate/src/hir.rs`
**Related:** `LLP 1229.001` D4.2, `LLP 1223.002` D3, `P11`, `P13`

## 1. Abstract Domain

Every refined expression is analyzed over the product domain `(Interval, SeqFact)`:

- **`Interval` over checked `i53` (`[-9007199254740991, +9007199254740991]`) and finite binary64:**
  - `Bottom` (unreachable path)
  - `Range { lo: f64, hi: f64 }` where `lo <= hi`, both finite, with outward IEEE-754 rounding (`round_down` / `round_up`) for `float` operations and exact checked `i53` bounds for `int` operations (`-0.0` canonicalized to `+0.0`).
  - `Top` (`Unproved` — unknown or potentially non-finite).
- **`SeqFact` for `list` and `string` values:**
  - `Empty` (`len == 0`)
  - `NonEmpty` (`len >= 1`)
  - `Bounded(u32)` (`0 <= len <= N`)
  - `NonEmptyBounded(u32)` (`1 <= len <= N`)
  - `Unknown` (`len >= 0`).
- **Verdicts:** Three-valued (`Proved`, `Refuted`, `Unproved`). Any `Refuted` or `Unproved` verdict at a refined sink fails compilation with a diagnostic.

## 2. Normative Transfer Rules (`slate-1`)

1. **Literals:**
   - `Int(n)` -> `Range(n, n)`; `Float(f)` (finite) -> `Range(f, f)`.
   - `Str(s)` -> `Empty` iff `s.is_empty()` else `NonEmpty`; `.scalars` -> `Range(s.chars().count(), s.chars().count())`; `.utf16Length` -> `Range(s.encode_utf16().count(), s.encode_utf16().count())`; `.utf8Bytes` -> `Range(s.len(), s.len())`.
   - `List(xs)` -> `Empty` iff `xs.is_empty()` else `NonEmptyBounded(xs.len())`; `.length` -> `Range(xs.len(), xs.len())`.
2. **Typed `.length` and `.scalars` Dispatch (Never Structural Field Matching):**
   - `x.length` produces non-negative `[0, max_len]` (or `[1, max_len]` when `NonEmpty`) **if and only if** `x` has resolved type `list<T>` or bounded list `T[N]` (`max_len = N`). On any record shape with a field named `length`, `x.length` reads that field's declared refinement/type and NEVER assumes `>= 0`.
   - `x.scalars`, `x.utf16Length`, and `x.utf8Bytes` produce non-negative `[0, I53_MAX]` (or `[1, I53_MAX]` when `NonEmpty`) **if and only if** `x` has resolved type `string`.
3. **Bounded Lists (`T[N]` and `T[] where length <= N`):**
   - Both lower to `TypeKind::List` plus `plan.list_maxima` (`max = N`).
   - Nested ingress (`source`, `load`, `send`, `collection`, `persist`, `export component`) validates list length `<= N` fail-closed at every boundary (e.g., a 65-element payload targeting `ActivityFact[64]` fails loudly).
4. **Sound `clamp(x, lo, hi)` Rule:**
   - Runtime semantics: `max(lo, min(hi, x))`.
   - Given `lo ∈ [lo_min, lo_max]` and `hi ∈ [hi_min, hi_max]` (both finite intervals):
     - **If and only if `lo_max <= hi_min`:** certify `[max(lo_min, min(hi_min, x_min)), max(lo_max, min(hi_max, x_max))] ⊆ [lo_min, hi_max]`.
     - **Otherwise (`lo_max > hi_min` or either bound is `Top`):** return `Interval::Top` (`Unproved`).
     - Counterexample motivating the side condition: `lo = 15 ∈ [5, 20]`, `hi = 2 ∈ [0, 10]`, `x = 0` yields `clamp(0, 15, 2) = max(15, min(2, 0)) = 15 ∉ [5, 10]`.
5. **Arithmetic, `min`, `max`, `floor`, `ceil`, `round`:**
   - Outward-rounded interval arithmetic for `+`, `-`, `*`, `/`, `%` (returning `Top` when divisor interval contains `0` or operands are `Top`).
   - `min(a, b)` -> `[min(a.lo, b.lo), min(a.hi, b.hi)]`; `max(a, b)` -> `[max(a.lo, b.lo), max(a.hi, b.hi)]` (plus `max(x, -x)` -> `[0, max(|x.lo|, |x.hi|)]`).
   - `floor`, `ceil`, `round` apply exact monotone bounds (`round` half-away-from-zero).
6. **1-Level Guard Narrowing & Join-Safe `narrowed_mutable`:**
   - `if x >= k`, `if x <= k`, `if x > k`, `if x < k`, `if x == k`, `if x != null`, `if let v = opt`, `if !isEmpty(xs)`, `if xs.length > 0`, `if s.scalars > 0` narrow the true and false branches by 1 level (conjunctions `&&` in true branch, disjunctions `||` in false branch).
   - Mutable locals or cells reassigned inside a branch are tracked in `narrowed_mutable` and joined across all exits so post-branch facts remain sound.
7. **Topological Derive Transfer & Fixed-Point Convergence:**
   - Pure `fn` summaries and component `derive`s iterate in topological order up to a bounded fixed-point pass cap; any cycle or non-converging abstract fact widens to `Top` (`Unproved`).
8. **Uniform Sink & Untrusted Ingress Coverage:**
   - Refinements are checked at every sink: `view:` bindings, component props & defaults, record literals, `named_args`, `def`/`on` assignments and calls, and `assert` scenarios.
   - Untrusted external ingress (`load`, `source`, `send`, `url`, `entry`, `persist`, `routes`, `collection`, `export component`) refuses unvalidated refined types at the boundary (`type-refinement-untrusted-ingress`).

## 3. Monotonicity & Soundness-Correction Policy (`LLP 1229.001` D4.2)

- **Monotonicity Guarantee:** Every valid `Proved` judgement in the normative `slate-1` corpus MUST remain `Proved` across all `v1.x` minor releases.
- **Soundness-Correction Exception:** The sole permitted exception is closing an **unsound** proof rule that admits a concrete runtime counterexample (e.g., `clamp` without `lo_max <= hi_min`, or structural `.length` on records). Every such correction MUST ship with:
  1. An explicit release note naming the closed soundness gap;
  2. A permanent regression counterexample test proving the unsound case is now refused (`Unproved`);
  3. A diagnostic migration hint showing the author how to re-establish the proof (`clamp`, guard, or explicit annotation).
