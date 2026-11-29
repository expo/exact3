#!/usr/bin/env bash
# Rebuild a counting or symbolized adapter from the supplied source. The timed
# control in compare.py always uses the reading's original g1-hermes binary.
set -euo pipefail
mode=$1
work=$(realpath "$2")
src="$TMPDIR/hermes-src"
build="$PWD/target/hermes-$mode"
config=(-DHERMES_ENABLE_TEST_SUITE=OFF -DHERMES_ENABLE_INTL=ON -DCMAKE_BUILD_TYPE=Release)
flags=(-std=c++20 -O3 -DNDEBUG -ffunction-sections -fdata-sections -Wl,--gc-sections)
case "$mode" in
    counts|coverage)
        config+=(-DHERMESVM_PROFILER_OPCODE=ON -DHERMES_MEMORY_INSTRUMENTATION=ON)
        flags+=(-Wl,--wrap=_ZN6hermes2vm6GCBase8newAllocEPKNS0_6GCCellEj)
        source=js/bench/reading/captures/opcounts.cc
        if [[ "$mode" == coverage ]]; then
            config+=("-DCMAKE_CXX_FLAGS=-fprofile-instr-generate -fcoverage-mapping")
            flags+=(-DCAPTURE_COVERAGE -fprofile-instr-generate -fcoverage-mapping)
        fi
        ;;
    symbols)
        config+=("-DCMAKE_CXX_FLAGS=-gline-tables-only -fno-omit-frame-pointer")
        flags+=(-DHERMES -gline-tables-only -fno-omit-frame-pointer)
        source=js/bench/reading/native.cc
        ;;
    *) exit 2;;
esac
df -h /var/cache/expose-build
test "$(df --output=avail -B1 /var/cache/expose-build | tail -1)" -ge 20000000000
export LLVM_PROFILE_FILE="$build/config-%m.profraw"
mkdir -p "$build"
cmake -S "$src" -B "$build" -G Ninja -DCMAKE_CXX_COMPILER=clang++ -DCMAKE_C_COMPILER=clang "${config[@]}"
cmake --build "$build" --target hermesvm_a jsi -j"${CARGO_BUILD_JOBS:-8}"
clang++ "${flags[@]}" -I "$src/API" -I "$src/API/jsi" -I "$src/public" -I "$build/include" "$source" \
    "$build/lib/libhermesvm_a.a" "$build/jsi/libjsi.a" \
    "$build/external/boost/boost_1_86_0/libs/context/libboost_context.a" \
    -ltinfo -licuuc -licui18n -licudata -ldl -pthread -o "$work/hermes-$mode"
if [[ "$mode" != symbols ]]; then
    cd "$work"
    for job in j4 j5; do
        LLVM_PROFILE_FILE="$PWD/coverage-$job.profraw" taskset -c "${COUNT_CPU:-$BENCH_CPU}" "./hermes-$mode" "$job" >"$mode-$job.txt"
        if [[ "$mode" == coverage ]]; then
            llvm-profdata merge -sparse "coverage-$job.profraw" -o "coverage-$job.profdata"
            llvm-cov export "./hermes-$mode" -instr-profile="coverage-$job.profdata" -skip-functions -skip-expansions \
                "$src/lib/VM/Interpreter.cpp" "$src/lib/VM/Callable.cpp" "$src/include/hermes/VM/Callable.h" \
                "$src/lib/VM/JSLib/GeneratorPrototype.cpp" "$src/lib/VM/Interpreter-slowpaths.cpp" \
                "$src/include/hermes/VM/CompressedPointer.h" "$src/include/hermes/VM/HermesValue.h" \
                >"coverage-$job.json"
        fi
    done
fi
