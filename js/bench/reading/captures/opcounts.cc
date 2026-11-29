// Census one checked call with the instrumented interpreter. The timing runner
// links neither the opcode timer nor the allocation hook.
#include <hermes/hermes.h>
#include <jsi/instrumentation.h>
#include <jsi/jsi.h>
#include <fstream>
#include <iostream>
#include <iterator>
#include <memory>
#include <string>

// The memory-instrumented collector calls newAlloc for each allocated cell,
// including both cells of a paired young-generation allocation.
static thread_local uint64_t cells;
#ifdef CAPTURE_COVERAGE
extern "C" void __llvm_profile_reset_counters();
extern "C" int __llvm_profile_dump();
#endif
extern "C" void __real__ZN6hermes2vm6GCBase8newAllocEPKNS0_6GCCellEj(
    void *, const void *, unsigned);
extern "C" void __wrap__ZN6hermes2vm6GCBase8newAllocEPKNS0_6GCCellEj(
    void *heap, const void *cell, unsigned bytes) {
    ++cells;
    __real__ZN6hermes2vm6GCBase8newAllocEPKNS0_6GCCellEj(heap, cell, bytes);
}

int main(int argc, char **argv) {
    if (argc != 2) return 2;
    const std::string job = argv[1];
    if (job != "j4" && job != "j5") return 2;
    const double answer = job == "j4" ? 49995000 : 10000;
    std::ifstream file("input/" + job + ".hbc", std::ios::binary);
    if (!file) return 2;
    std::string bytes{std::istreambuf_iterator<char>(file), {}};
    auto rt = facebook::hermes::makeHermesRuntime();
    rt->evaluateJavaScript(std::make_shared<facebook::jsi::StringBuffer>(std::move(bytes)), "input.js");
    auto call = [&] {
        auto main = rt->global().getPropertyAsFunction(*rt, "main");
        if (main.call(*rt).getNumber() != answer) throw std::runtime_error("wrong answer");
    };
    for (int i = 0; i < 10; ++i) call();
    rt->instrumentation().dumpOpcodeStats(std::cout);
    const auto before = cells;
#ifdef CAPTURE_COVERAGE
    __llvm_profile_reset_counters();
#endif
    call();
    const auto allocated = cells - before;
#ifdef CAPTURE_COVERAGE
    if (__llvm_profile_dump()) return 1;
#endif
    rt->instrumentation().dumpOpcodeStats(std::cout);
    std::cout << "Allocated cells " << allocated << '\n';
}
