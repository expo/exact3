#!/bin/sh
# Builds the Rust driver against one engine. $1: output; $2: include flags;
# $3: the engine's static archives in link order; $4: extra defines.
set -eu
here=$(dirname "$0")
obj="$1.shim.o"
c++ -std=c++20 -O3 -DNDEBUG $4 $2 -c "$here/shim.cc" -o "$obj"
args=""
for a in $obj -Wl,--start-group $3 -Wl,--end-group -ldl -pthread -lm -lstdc++; do
  args="$args -C link-arg=$a"
done
rustc --edition 2021 -O "$here/j2rs.rs" -o "$1" $args
