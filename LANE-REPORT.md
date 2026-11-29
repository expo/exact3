J4 took 500.56 → 440.98 ms (1.000 → 0.881× main, 18.62 → 16.40× Hermes), and J5 took 622.10 → 599.74 ms (1.000 → 0.964× main, 22.29 → 21.49× Hermes).

Eleven interleaved warm samples per engine ran on CPU 70. Hermes took 26.88/27.91 ms. Paired graph/main medians were 0.959/0.952, with seven wins in eleven pairs for each. A second series gave 0.944/0.995. The thread-CPU repeat gave paired ratios of 0.946/1.017. J4 showed a modest repeatable gain. J5 varied across runs.

The verifier binds operands, constants, literal widths and guarded helper targets to Rust function pointers. Every PC remains enterable, including inside 32 fused sequences. Hot nodes call their successor. Fuel is exact at a guard, effect or limit. The portable version retains safe Rust, bytecode updates, wasm32 and images. All handlers ship ahead of time.

| Per record or step | Logical instructions | Calls | Allocations | Handle lookups |
|---|---:|---:|---:|---:|
| J4 main → graph | 1,535.01 | 20.00 | 55.00 | 1,156.15 → 1,150.15 |
| J4 Hermes | 544.00 | 24.00 | 20.00 | n/a |
| J5 main → graph | 1,800.77 | 60.71 | 65.83 | 2,292.31 → 2,290.30 |
| J5 Hermes | 609.49 | 54.56 | 27.33 | n/a |

Exact counts calls by callee kind. Hermes counts explicit call/construct opcodes and GC cells. Its references have no equivalent handle-table counter. The graph takes 975/1,125 handler entries and 220/284 general-path exits per record/step.

The bare loop fell from 92.44 to 41.11 ns (Hermes 6.30). After loop subtraction, one- and eight-argument calls took 88.60 → 90.31 and 369.47 → 151.82 ns. A one-layout read took 17.29 → 31.09 ns. Hermes took 9.98, 18.50 and 8.26 ns. A scalar pointer per packed word regressed the loop 90.11 → 98.26 ns. [All 20 kernels](js/bench/reading/graph-results/kernels.csv)

An added predictable empty word cost 2.59 → 0.95 ns on x86-64 and 3.41 → 5.63 ns on wasm32, including fetch and span overhead. LLVM inlines the operation and leaves the successor indirect. It emitted sibling jumps in 68 of 70 native scalar/fused handlers. Forcing tail calls with the 32-word bound intact gave paired ratios of 0.998/0.995 on native J4/J5 and 1.001/1.000 on wasm.

On wasm32 the portable graph took 554.15 → 568.30 ms on J4 and 785.15 → 812.50 ms on J5. A separate trial threaded branches directly between handlers. Removing its stack-depth bound needs experimental Rust tail calls and wasm tail-call support. Against bounded direct links, unbounded links took 0.811×/0.686× on the native/wasm bare loop and 1.003×/1.008× on native J4/J5, 1.005×/0.984× on wasm.

Nodes cost 32 bytes on x86-64 and 28 on wasm32, versus 8 plus a 24-byte wide spill. Native J4/J5 instruction storage grew from 0.51/0.93 to 1.87/3.34 MB outside the realm charge. A fork shares the graph. Encoded images retain bytecode and PCs. Verification took 7.52 → 8.98 / 11.60 → 14.90 ms. Whole-image restore, including relinking, took 14.63 → 15.89 / 15.78 → 17.44 ms.

Before implementation, dispatch held 84% of bare-loop samples and 20%/18% on J4/J5. In the graph, storage/charging/collection took 28.5%/31.8% and property/object code 27.9%/20.2%. Graph/dispatch accounted for 15.7%/13.8%, including inlined work. [All 13,559/18,348 samples by category](js/bench/reading/graph-results/profile-shares.csv)

Eliminating the entire sampled graph/dispatch share would leave about 13.8×/18.5× Hermes time. My dispatch-only estimate is **14× Hermes for J4 and 19× for J5**, with 75% confidence in ranges of 13–16× and 17–21× on this heap and calling convention. The graph replaces D1. C1/C2 erase some fused sequences, F1 supplies its register window, H1/I1 supply heap access and site guards, and G1 can resume at any original PC. I would spend day one selecting compact hot blocks on C1/F1 output and day two carrying I1 hits through them and remeasuring.

Both changed crates passed release suites. All 52,314 native Test262 records matched main in ordinary and image modes, including 14,249 existing non-passes. Live, forked and restored realms matched in answers, fuel and charge for eleven turns, with matching image digests at turns 0 and 11. Native and wasm spent 37,000,846/69,285,224 fuel for answers 49,995,000/10,000. Arm64 was unmeasured.

Measured VM `8dd9b45e1`. The report head is `git rev-parse HEAD`. With prepared runners, reproduce the primary reading using `BENCH_CPU=70 python3 js/bench/reading/graph.py target/explore/work target/explore/repeat.csv target/explore/main target/explore/fused target/explore/work/g1-hermes --jobs j4 j5`. [Builds and commands for every reading](js/bench/reading/graph-results/README.md)
