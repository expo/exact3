#!/bin/sh
# Builds j2x against one engine. $1: output name; $2: include flags; $3: library
# directories (-L ...); $4: extra defines.
set -eu
c++ -std=c++20 -O3 -DNDEBUG $4 $2 "$(dirname "$0")/j2x.cc" $3 \
  -Wl,-Bstatic,--start-group -lhermesvm_a -ljsi -lboost_context -licui18n -licuuc -licudata -ltinfo \
  -Wl,--end-group,-Bdynamic -ldl -pthread -lm -o "$1"
