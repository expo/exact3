J4 took 500.56 → 440.98 ms (1.000 → 0.881× main, 18.62 → 16.40× Hermes), and J5 took 622.10 → 599.74 ms (1.000 → 0.964× main, 22.29 → 21.49× Hermes).

Eleven fresh processes per engine and workload rotated on CPU 70. The eleventh checked call in each process was timed. Hermes took 26.88 and 27.91 ms. Paired median graph/main ratios were 0.959 and 0.952. J4's 12% ratio-of-medians improvement overstates the consistency of the gain.

At verification, each original PC gets a Rust function pointer, five decoded operands and a span. Branch operands are verified node indices. Numeric constants, helper identities and literal widths bind once. Repeated sequences share precompiled handlers. A linked helper still checks the live callee. Dynamic closures, allocation and suspension use the existing VM.

Every original PC remains enterable. A fuel cut shortens a slice, and a guard exit identifies the first unexecuted operation. The graph borrows a frame across branches and commits the original fuel before an effect. The VM retains safe Rust, portable bytecode updates, wasm32 and deterministic fuel. An in-memory fork shares the immutable program. An encoded image holds bytecode and original PCs and rebuilds the graph at restore.

| Per record or step | Instructions | Calls | Allocations | Handle lookups |
|---|---:|---:|---:|---:|
| J4 main → graph | 1,535.01 | 20.00 | 55.00 | 1,156.15 → 1,150.15 |
| J4 Hermes | 544.00 | 24.00 | 20.00 | n/a |
| J5 main → graph | 1,800.77 | 60.71 | 65.83 | 2,292.31 → 2,290.30 |
| J5 Hermes | 609.49 | 54.56 | 27.33 | n/a |

Exact calls count entries by callee kind. Hermes calls count explicit call and construct opcodes, allocations count GC cells, and its references have no corresponding Exact handle-table lookup. J4/J5 averaged 975/1,125 graph entries per record/step. Guarded helper links ran 2.0/48.5 times. Both implementations still entered the effectful interpreter path 220/284 times per record/step.

The bare loop took 92.44 → 41.11 ns per iteration (Hermes 6.30). A one-argument closure after subtracting each engine's loop took 88.60 → 90.31 ns (Hermes 9.98). A one-layout read took 109.73 → 72.20 ns gross and 17.29 → 31.09 ns after loop subtraction (Hermes 8.26 net). A scalar handler per packed word regressed the loop 90.11 → 98.26 ns in its own interleaved series. Fusing packed words reached 61.34 ns and decoding their operands reached 55.17 ns.

In 13,559 J4 and 18,348 J5 thread-CPU samples, storage/charge/collection took 28.5%/31.8%, object/property code 27.9%/20.2%, graph/dispatch 15.7%/13.8% and call/frame/suspension code 2.2%/5.4%. These are exclusive source locations. Inlined semantics count at their source site. The graph retired 2.82×/2.95× as many original words as Hermes.

Node storage is 32 bytes per instruction on x86-64 and 28 on wasm32. Main uses 8 bytes plus a 24-byte spill for a wide word. J4/J5 decoded instruction storage grows from 0.51/0.93 MB to 1.87/3.34 MB natively. This is shared verified-program memory outside the realm's logical charge. Verify-and-link took 7.52 → 8.98 ms for J4 and 11.60 → 14.90 ms for J5. Restoring the initialized package image took 14.63 → 15.89 ms and 15.78 → 17.44 ms, respectively.

On wasm32 the stable graph moved J4 from 554.15 to 568.30 ms and J5 from 785.15 to 812.50 ms. Each added predictable empty word cost 3.41 → 5.63 ns (4.67 ns with explicit tail calls). Native LLVM inlined the specialized operation and emitted indirect sibling jumps in 68 of 70 scalar/fused functions. Forcing sibling calls gave paired ratios of 0.998/0.995 on native J4/J5 and 1.001/1.000 on wasm. The explicit trial needs an experimental Rust feature and wasm tail-call support. The stable graph bounds native call depth at 32 original words.

All 52,314 Test262 file records matched main byte for byte in both ordinary and image runs, including 38,065 passes and 14,249 existing non-passes. Both changed crates passed their release suites. J4/J5 returned 49,995,000/10,000 through eleven turns from live, forked and decoded realms. Fuel and charge matched each turn and snapshot bytes matched at turns 0 and 11.

[Commands, measurements and counter definitions](js/bench/reading/graph-results/README.md). Measured VM revision `8dd9b45e1`. The report revision is `git rev-parse HEAD`.
