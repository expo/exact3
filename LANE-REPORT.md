On x86-64, **J4 fell from 575.5 to 353.6 ms** (1.00→0.61× main, 18.11→11.13× Hermes) and **J5 from 645.0 to 593.9 ms** (1.00→0.92× main, 20.10→18.51× Hermes) with unchecked register/page access and raw page addresses.

**Keep `#![forbid(unsafe_code)]` in production.** In 33 adjacent pairs with identical layout, removing bounds checks saved 2.73% of checked J4 time and 1.81% of J5 time, about **2.4% / 1.8% of the native gap to Hermes** for those checks. Unchecked/checked median ratios were 0.973 / 0.982. The 96.5% intervals were 0.958–1.009 / 0.965–0.998 under independent pairs. The safe design alone closed **16–22% / 4–13%** of the gap across two eleven-round series.

| Warm median | Main | Checked | Unchecked + raw pages |
|---|---:|---:|---:|
| J4, ms | 575.5 | 425.5 | 353.6 |
| J5, ms | 645.0 | 631.7 | 593.9 |
| Wasm32 J4, ms | 601.7 | 518.1 | 491.7 |
| Wasm32 J5, ms | 841.6 | 778.8 | 817.8 |
| Bare loop, ns/iteration | 87.3 | 74.2 | 70.7 |
| Closure, 0 / 1 / 3 / 8 args | 60 / 94 / 110 / 203 | 54.5 / 84 / 112 / 192 | 56 / 82 / 114 / 188 |
| Method call | 84 | 77 | 80 |
| Named read, 1 / 3 shapes | 33 / 27 | 40 / 39 | 36 / 40 |
| Named write, 1 / 3 shapes | 200 / 195 | 110 / 108 | 105 / 105 |
| Bound / native / getter | 189 / 97 / 165 | 182 / 110 / 165 | 202 / 93 / 156 |
| Constructor / generator next / argument count | 1343 / 1021 / 192 | 1175 / 960 / 193 | 1086 / 975 / 184 |
| Apply / spread | 1151 / 3153 | 1107 / 3428 | 1188 / 3455 |
| Symbol read / computed store / instanceof | 59 / 141 / 273 | 62 / 99 / 261 | 63 / 108 / 250 |

Kernels after the bare loop are ns/operation above the same build’s loop in the same series. The bound-call through instanceof rows used loop medians of 88.4 / 79.3 / 72.6 ns. Each cell is the median of eleven interleaved runs on CPU 72, timing the complete eleventh call. Hermes took 31.8 / 32.1 ms on J4 / J5. A second series gave main 435.2 / 604.1 ms, checked 380.6 / 564.1, raw pages 332.8 / 531.7 and Hermes 27.6 / 27.8. Raw pages remained 12.07× / 19.14× Hermes.

| Work per J4 record / J5 step | Main | Every trial VM | Hermes |
|---|---:|---:|---:|
| Executed bytecodes | 1,535 / 1,801 | 1,535 / 1,801 | 544 / 622 |
| Calls | 20.00 / 60.71 | 20.00 / 60.71 | 24.00 / 54.56 call or construct opcodes |
| New allocations | 52.00 / 43.57 records | 52.00 / 43.57 records | 20.00 / 27.33 GC cells |
| Handle-table probes | 1,156 / 2,292 | 1,075 / 2,167 | Direct object references |

Exact also rewrote 3.00 / 22.26 live records per unit.

**Interpreter changes.** Main already uses 64-bit values. The checked core unboxes all numbers, caches the first record word in the handle row, copies ordinary arguments between contiguous windows, returns through dispatch, and updates four cache entries per site. Objects retain 32-bit handles. A native handle-table row stayed 32 bytes. On wasm32, its width grew from 20 to 28 bytes checked or 24 bytes with the pointer. Stable Rust emits dispatch jump tables. The raw version replaces the cached word with a transient page address. This cut page probes from 517 / 1,220 to 158 / 254 per unit. Raw/word elapsed was 0.996 / 0.963 in 22 adjacent pairs (98.3% intervals 0.923–1.045 / 0.878–1.033). Raw pages had cost 1–2% / 2–4% in the two wider rotations. The timings give no consistent raw-pointer advantage.

**CPU costs.** Before changes, dispatch and backing-byte lookup held 21% / 17% and 8% / 10% of sampled CPU. In the checked VM, samples were 32% / 27% dispatch, decode and general execution, 20% / 22% properties, 18% / 22% heap records, and 12% / 8% roots, charge and GC. Leaf samples include inlined work and initialization. Moves consumed 30% / 32% of Exact bytecodes. Exact dispatched 2.82× / 2.90× as many instructions as Hermes. Including all runtime work, checked took 27.7 / 35.1 ns per instruction and Hermes took 5.8 / 5.2 ns.

**Unsafe invariants.** Register reads and writes use verifier-bounded operands in an initialized frame borrowed for the span. Page slice reads and writes use a private extent checked against 16 KiB. The raw owner’s shared and exclusive references borrow one stable allocation, recovered as a box exactly once on drop. A live row pins its page, removal unpublishes the pointer before release, and forks rebuild addresses. Logical field offsets and handle kinds retain their guards. A verifier-backed register window and two private page modules confine the eight unsafe operations. The wasm timing reader imports one integer-only clock marker. Its host implementation touches no guest memory.

**Compatibility.** All seven native release readers and six wasm32 builds returned 49,995,000 / 10,000 and spent exactly 37,000,846 / 69,285,224 fuel. The VM generates no machine code at runtime. Wasm retains linear-memory bounds, handle validation, fuel and GC. Images restore and fork. Unboxing changes the digest of a schedule-5 continuation. Keeping the original integer tag passes that test. In 33 matched pairs, tagged/unboxed was 1.002 / 1.009, with 96.5% intervals of 0.984–1.015 / 0.988–1.023. Keep the tag for existing images. On wasm32 the matched unchecked/checked ratios were 0.949 / 0.999. Both intervals included one. Native Hermes in that series took 25.9 / 27.6 ms. ARM64 execution, wasm Test262 and the full SDK replay were unmeasured.

The safe 4,096-word tail took 439.5 / 556.5 ms and failed the fork timing probe five times at 112–118 µs. A power-of-two register file removed that fixed 32 KiB cost, passed five repeats and took 354.4 / 547.7 ms. Its paired ratios to ordinary checked slices were 1.013 / 1.003, and its one-argument closure kernel was 1.27× checked including the loop. Both changed-crate release suites passed for all six variants. Ordinary and image Test262 matched main file by file on all 52,314 files, including 9,890 failures, 691 refusals, 499 traps and 3,169 unsupported. Miri exercised both aliasing models. Native fuzz cases covered 352 register programs with rejected mutations and 8,000 page operations.

**Two-day estimate.** I expect this route alone can reach **10× / 16× Hermes elapsed, 60% subjective confidence**, if it removes another quarter of dispatch and heap CPU. I would measure the register proof and return path atop temporaries and F1, then test shape-verified slots against H1/I1 on native and wasm. F1 supersedes the argument-copy shortcut. H1’s moving heap supersedes page pointers. The site cache overlaps I1, and G1 can replace generator-frame copying independently.

Measured VM commits `76fbead79` and `23278d190`, base `4019c5fb5`. `git rev-parse HEAD` identifies the report revision. Run `r=js/bench/reading/core_trial.sh`, then `"$r" prepare`. Timing subcommands are `library`, `masked`, `pairs`, `number-pairs`, `page-pairs`, `kernels`, `extra`, `masked-kernels` and `wasm-library` after `wasm-prepare`. Use `counts`, `fresh-counts`, `kernel-counts`, `layout`, `hermes-profile`, `replay`, `test262` and `wasm` for the supporting readings. [Inputs, raw samples, commands and qualification](js/bench/reading/core-evidence/README.md)
