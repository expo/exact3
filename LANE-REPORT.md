J4 fell from **475.3 ms** (1.00× main, 16.40× Hermes) to **361.7 ms** (0.76× main, 12.25× Hermes), and J5 from **941.7 ms** (1.00× main, 20.98× Hermes) to **519.5 ms** (0.79× main, 16.75× Hermes).

Times are medians. Ratios pair engines within each of eleven rotating rounds on CPU 68, each in a fresh process after ten warm-ups. Hermes took 28.0 and 45.3 ms. The middle half of prototype/main ratios was 0.72–0.81 on J4 and 0.66–0.85 on J5. Dividing J5's separate medians gives 0.55× main and 11.46× Hermes on this loaded host. An independent standard-harness run gave 407.95→316.44 ms against 26.73 ms and 566.29→455.64 ms against 26.05 ms. [All samples](js/bench/reading/captures/results/primary.csv) · [Replication](js/bench/reading/captures/results/replications.csv)

Before the change, J4 allocated 26 binding cells per record although the entire checked call created one closure. The compiler now leaves captured locals in registers until a closure takes a reference, then shares one mutable cell. J4 cells fell from 26 to zero per record, J5 from 10.14 to 7.07 per step. I also trained LLVM's ahead-of-time interpreter build on J1, J6 and five microbenchmarks, holding out J4 and J5. Seven production files grew from 3,560 to 3,594 lines.

The prototype keeps safe Rust, bounded deterministic fuel, image restore and fork, wasm32 and updatable bytecode without runtime code generation. Old readers reject three added opcodes. A landing needs a bytecode version and a revised replay ledger. Recompilation changes resource use. J4's final heap charge rose from 30.42 to 31.88 MB despite allocating fewer cells.

| Count per unit, main / prototype / Hermes | J4 record | J5 step |
|---|---:|---:|
| Executed bytecodes | 1,535 / 1,535 / 544 | 1,801 / 1,801 / 622 |
| Calls (Exact callee entries, Hermes call/construct opcodes) | 20 / 20 / 24 | 60.71 / 60.71 / 54.56 |
| JS return opcodes | 19 / 19 / 17 | 59.66 / 59.66 / 44.46 |
| Fresh heap identities | 52 / 26 / 20 | 43.57 / 40.49 / 27.33 |
| Stable handle-table lookups | 1,156 / 1,073 / 0 | 2,292 / 2,279 / 0 |

Hermes made 970/749 value-pointer extractions and 336/254 compressed-pointer decodes per record/step. Exact also rewrote 3.00/22.26 existing heap records. Named/computed reads were 114/10 against 100/8 on J4 and 89.97/9.14 against 97.03/10.09 on J5. Named/computed stores were 14/4 against 3/4 and 17.19/0.01 against 13.17/3.05, excluding Hermes's separate slot stores. Exact core built-ins ran 17.00/45.60 times against 7.00/11.10 Hermes native entries. Both engines resumed one generator per J5 step. [Counts by opcode, allocation kind and call route](js/bench/reading/captures/results/events.csv)

| Estimated µs per unit, main / prototype / Hermes | J4 record | J5 step |
|---|---:|---:|
| Property reads, writes and shared helpers | 14.45 / 12.15 / 1.10 | 25.18 / 13.46 / 1.16 |
| Decode, dispatch and unresolved inline work | 8.57 / 7.36 / 0.38 | 15.26 / 9.25 / 0.71 |
| Handle, page and pointer access | 8.12 / 5.52 / 0.20 | 19.55 / 10.28 / 0.28 |
| Registers and frames | 1.24 / 0.79 / 0.10 | 2.92 / 1.59 / 0.16 |
| Calls and returns | 0.45 / 0.52 / 0.19 | 2.73 / 1.87 / 0.74 |
| Allocation and rooting | 3.58 / 2.23 / 0.12 | 9.08 / 4.58 / 0.37 |
| Collection | 4.86 / 1.76 / 0.01 | 4.24 / 2.21 / 0.03 |
| Closures, environments and generators | 0.16 / 0.37 / 0.10 | 1.11 / 0.73 / 0.31 |
| Fuel, work and heap charge | 1.81 / 1.29 / 0 | 4.03 / 2.26 / 0 |
| Explicit type and range tests | 2.64 / 2.83 / 0.43 | 5.49 / 3.36 / 0.53 |
| Keys and strings | 0.32 / 0.28 / 0.11 | 0.49 / 0.22 / 0.19 |
| Native built-ins | 0.99 / 1.05 / 0.06 | 3.58 / 2.11 / 0.06 |
| Other | 0.34 / 0.01 / <0.01 | 0.52 / 0.02 / <0.01 |

The table scales exclusive main-thread CPU samples by each release median. Fused bounds checks and background collector work limit attribution. Properties, dispatch and reference access account for 69%/64% of prototype CPU. Exact executes 2.82×/2.90× as many bytecodes and still takes about 4.34×/5.78× as long per bytecode. Fuel and work account for 3.6%/4.4%. The measurements identify no single rule that prevents parity. [CPU samples](js/bench/reading/captures/results/cpu.csv)

In the six-engine rotation, cells alone took 0.93×/1.01× main on J4/J5. Training alone kept the old bytecode and metering and took 0.86×/0.82×, both together 0.74×/0.81×. Training directly on J4/J5 gave 354.05/496.68 ms against 347.21/497.79 ms for held-out training. [All six engines](js/bench/reading/captures/results/rotation.csv)

Every timed call checked its answer (49,995,000 and 10,000). All 179 release tests passed. All 52,314 Test262 file states matched main, including snapshot/restore mode and 9,890 existing failures. The 498 x86-64 and wasm32 replay rows matched each other. Against the tracked ledger, 15 digests, 11 charges and 3 fuel counts changed, with identical answers. Arm64 cross-compiled and awaits execution.

Both changes go on top of temporaries, frames, heap, site caches and generators. Register liveness must preserve a promotion's source and destination and a write's old destination. Frames and suspension carry the same tagged word. Retrain each target after the conversion.

My two-day estimate for this route alone is **11× Hermes on J4 and 15× on J5, with 55% confidence**. I would prove which branches can ever expose a mutable binding, emit direct register accesses on the rest, then retrain and check new held-out modules and arm64.

Reproduce with `D=$PWD/js/bench/reading/captures W=$PWD/target/explore`, then `BENCH_CPU=68 python3 "$D/compare.py" "$W" "$W/new.csv" "$W/main" "$W/trained-cells"`. The [recipe](js/bench/reading/captures/README.md) gives the exact commands for training, both timing replications, the Hermes census, CPU profiles and replay. Main was `4019c5fb5`, the measured VM was `e333e44dc`, and the evidence commit was `8266efc12`. Resolve the report head with `git log -1 --format=%H -- LANE-REPORT.md`.
