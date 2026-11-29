#!/usr/bin/env bash
# Take CPU-timer samples independently of the timed rotation. The input
# directory must have both the source modules and the measuring compiler's
# bytecode when the main form is requested.
set -euo pipefail
work=$(realpath "$1")
label=$2
binary=$(realpath "$3")
revision=$4
here=$(realpath "$(dirname "$0")")
helpers=${SAMPLE_HELPERS:-$TMPDIR/js-g1}
df -h /var/cache/expose-build
test "$(df --output=avail -B1 /var/cache/expose-build | tail -1)" -ge 20000000000
cc -O2 -shared -fPIC "$helpers/sample.c" -o "$work/sample.so" -lrt -pthread
for job in j4 j5; do
    engine=exact
    case "$label" in
        main) args=(14 1 bytecode);;
        pgo) args=(18);;
        hermes) engine=hermes; args=(320 bytecode .hbc);;
        *) exit 2;;
    esac
    trace="$work/symbols-$label-$job"
    (cd "$work" && taskset -c "$BENCH_CPU" env G1_SAMPLE_OUT="$trace" LD_PRELOAD="$work/sample.so" "$binary" "$job" "${args[@]}")
    python3 "$helpers/symbols.py" "$trace" >"$trace.log"
    python3 "$here/profile.py" "$engine" "$trace.json" "$revision" >"$work/cpu-$label-$job.tsv"
done
