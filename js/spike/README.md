# JavaScript core spike

This nested workspace answers one performance question. It is not the VM and
shares no code with it. Every program is assembled by hand in `src/kernels.rs`;
the matching JavaScript body in `kernels/` is what the three baseline runners
execute. A result counts only when the numeric answer agrees.

The retained design uses a boxed 64-bit value word. Integers, booleans and
32-bit heap indices occupy tagged quiet-NaN space; other bits are an IEEE-754
double. The `two-word` feature substitutes the measured two-word enum. The heap
is one bump-allocated `Vec<Cell>` under 32-bit indices. Four-word objects,
arrays and closure environments are inline in a cell; a suspended generator
owns its variable register vector. Collection marks from registers and frames,
copies live cells in index order, rewrites every index, and clears caches. The
default interval is every 4,096 allocations and admission also collects when a
requested record would cross the byte budget.

A frame is a window on one register vector. Calls copy at most eight arguments
from a fixed stack array into a new window and allocate no heap record. An
instruction is eight bytes: opcode and three register bytes plus one signed
32-bit operand. The verifier checks opcodes, tables and control-flow targets.
Dispatch alternatives are a direct opcode match, a table of safe Rust function
handlers, and a direct match with a fused loop tail. A property cache is a side
table by bytecode site; an entry holds receiver shape, prototype depth, slot and
getter bit. It is absent from images.

Fuel has three measured rules. Instruction fuel charges one before every
decoded instruction. Block fuel charges the block's instruction count before
entry. Edge fuel charges realm entry, calls, generator steps and backward
edges. Insufficient fuel changes nothing at the next charge point. The final
reading uses the fastest rule. A native call records cumulative fuel after its
call charge and before host code runs.

Images start with `X3JSSP01` and encode configuration, program counter, frame
windows, register words, heap records and suspended generator frames in fixed
little-endian fields. They contain no address or `usize`. Program bytecode and
inline caches are outside the image. Restore verifies lengths, indices and the
memory budget, starts with empty caches, and can be performed twice to fork.

Every fast path has a checked general path:

| Kernel family | Guard and slow path |
|---|---|
| call, method, getter, `new` | The value must name a closure or native cell; otherwise `Type("callable")`. Method lookup walks the prototype and a getter performs a real call. |
| property read/write | Cache entries guard receiver shape. A miss walks shapes and prototypes and installs at most the configured width. |
| array read/write | The value must be an array; the integer index is checked against length and a hole is refused separately. |
| number operation | An integer tag takes the fast path; otherwise both operands must be IEEE doubles. |
| allocation | The exact record charge is admitted before mutation; a fixed-point collection may make room, otherwise the same allocation is refused. |
| generator | The value must be a generator. Its suspended register frame is restored before any result record is allocated. |

Build and acceptance:

```sh
cargo test --manifest-path js/spike/Cargo.toml
cargo build --manifest-path js/spike/Cargo.toml --release
cargo build --manifest-path js/spike/Cargo.toml --release --features two-word \
  --target-dir js/spike/target-two
```

The four-engine reading expects the repository's existing release runners in a
prepared reading directory. It rotates engine order for every kernel and sample
and pins every child to `BENCH_CPU`:

```sh
BENCH_CPU=74 BENCH_SAMPLES=11 python3 js/spike/bench/measure.py \
  target/js-reading target/release/exact-js-bench \
  js/spike/target/release/exact-js-core-spike js/spike/target/reading
```
