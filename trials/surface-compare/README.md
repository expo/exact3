# Contract against a bounded TSX-like surface: the trial front end and its tasks

LLP 1172.013 step 13 compares Contract with a deliberately small TSX-like
surface that lowers to the same structured representation, with the same
transaction and effect semantics. This directory is that second surface and
the six whole-feature tasks the comparison round runs. It is built for the
experiment and not maintained; nothing outside `trials/` links it.

- `src/` reads the trial surface (`lexer`, `parser`, `expr`, `jsx`,
  `component`) and lowers it to `contract_syntax::File` with its spans
  (`lower_ast`). From there it shares the compiler's passes (`compile`), the
  plan and the runner. `diag_map` words its refusals and translates the
  compiler's diagnostics into its spelling.
- `src/grade.rs` is the hidden grader: a task's `accept.test.contract`, run
  on the runner with the server's `answers.json`, call failures of the kind
  each test declares (each landed as its own typed error, as Contract's call
  carrier lands it), Back and cold-opened locations, and the requests (some
  marked optional), platform commands, final location and accessible labels
  `effects.json` declares. An armed fault that never fires, a run or a cold
  open that does not settle and an answer the program's sources cannot take
  each fail the test. `src/structure.rs` reads the reuse a task requires
  from the syntax tree; `grade::grade_candidate` grades a candidate's
  behaviour and structure in one outcome.
  `src/compile.rs` runs the compiler's passes, with the text profile's
  admission, as `contract::compile` does.
- `tasks/NN-name/`: `spec.md` (what the author is given), `reference.contract`
  and `reference.tsx`, `seed_broken.contract` and `seed_broken.tsx` with the
  reason `seed.json` names. `04-reuse/seed_inline.tsx` passes every
  behaviour check with nothing reused, and fails the structure.
- `guides/`: the starter guide in each spelling, the same prose.

Run every check:

```sh
cargo test --locked --manifest-path trials/surface-compare/Cargo.toml
```

The two references of every task lower to byte-identical plans, pass every
hidden check and run identically; every seeded program is refused for its
reason; a fault seeded in the lowering's output fails the equivalence check.
