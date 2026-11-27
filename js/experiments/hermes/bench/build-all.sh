#!/bin/sh
# Builds the four j2x binaries into $1 from: the prebuilt bundle ($2), the
# unchanged source build ($3: source, $4: build dir) and the patched one
# ($5: source, $6: build dir).
set -eu
out=$1 pre=$2 base=$3 bbase=$4 cols=$5 bcols=$6
here=$(dirname "$0")
libs() { echo "-L $1/lib -L $1/jsi -L $1/API/hermes_abi -L $1/external/boost/boost_1_86_0/libs/context"; }
incs() { echo "-I $1/API -I $1/API/jsi -I $1/public"; }
"$here/build.sh" "$out/j2x-pre" "-I $pre/include" "-L $pre/lib" ""
"$here/build.sh" "$out/j2x-base" "$(incs "$base")" "$(libs "$bbase")" ""
"$here/build.sh" "$out/j2x-cols" "$(incs "$cols")" "$(libs "$bcols")" "-DHERMES_COLUMNS"
c++ -std=c++20 -O3 -DNDEBUG -DHERMES_ABI $(incs "$base") "$here/j2x.cc" $(libs "$bbase") \
  -Wl,-Bstatic,--start-group -lhermesabi -lhermesvm_a -ljsi -lboost_context -licui18n -licuuc -licudata -ltinfo \
  -Wl,--end-group,-Bdynamic -ldl -pthread -lm -o "$out/j2x-abi"
for shape in j2 wide; do
  "$out/j2x-pre" emit $shape > "$out/j2x-$shape.js"
  "$pre/bin/hermesc" -O -emit-binary -out "$out/j2x-$shape.hbc" "$out/j2x-$shape.js"
done
