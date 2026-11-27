#!/usr/bin/env bash
set -eu
cd "$(dirname "$0")"
for variant in quick hbc; do
  printf '.section .rodata\n.balign 16\n.globl aot_start, aot_end\naot_start:\n.incbin "input/j8.bundle.%s"\naot_end:\n.section .note.GNU-stack,"",%%progbits\n' "$variant" >"j8.$variant.S"
  cc -c "j8.$variant.S" -o "j8.$variant.o"
done
c++ -std=c++20 -O3 -DNDEBUG -s -DQUICK -I quickjs-0.10.1 native-aot.cc quick-lean-build/libqjs.a -lm -pthread -ldl -o aot-quick-lean
c++ -std=c++20 -O3 -DNDEBUG -s -DQUICK -DAOT_EMBEDDED -I quickjs-0.10.1 native-aot.cc j8.quick.o quick-lean-build/libqjs.a -lm -pthread -ldl -o aot-quick-embedded
AOT_HERMES_ARCHIVE=hermes-build/lib/libhermesvmlean_a.a bash build-native.sh -o aot-hermes-lean
AOT_HERMES_ARCHIVE=hermes-build/lib/libhermesvmlean_a.a bash build-native.sh -DAOT_EMBEDDED j8.hbc.o -o aot-hermes-embedded
