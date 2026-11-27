#!/usr/bin/env bash
set -eu
cd "$(dirname "$0")"
if [[ $# == 0 ]]; then
  c++ -std=c++20 -O3 -DNDEBUG -s -DQUICK -I quickjs-0.10.1 native-aot.cc quick-build/libqjs.a -lm -pthread -ldl -o aot-quick
fi
c++ -std=c++20 -O3 -DNDEBUG -s -ffunction-sections -fdata-sections -Wl,--gc-sections \
  -I hermes/API -I hermes/API/jsi -I hermes/public -I hermes/include \
  -I hermes-build/include -I hermes/external/llvh/include -I hermes-build/external/llvh/include \
  native-aot.cc "$@" \
  -Wl,-Bstatic,--start-group "${AOT_HERMES_ARCHIVE:-hermes-build/lib/libhermesvm_a.a}" hermes-build/jsi/libjsi.a \
  hermes-build/external/boost/boost_1_86_0/libs/context/libboost_context.a \
  -licui18n -licuuc -licudata -ltinfo -Wl,--end-group,-Bdynamic -ldl -pthread -lm
