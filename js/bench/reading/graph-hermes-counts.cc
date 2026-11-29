// The opcode profiler counts in the interpreter. The linker wraps its existing
// GC allocation notification for the duration of one checked call.
#include <hermes/hermes.h>
#include <jsi/instrumentation.h>
#include <jsi/jsi.h>
#include <cstdint>
#include <fstream>
#include <iostream>
#include <map>
#include <sstream>
#include <stdexcept>

namespace jsi = facebook::jsi;
struct Allocations { uint64_t cells = 0, bytes = 0; };
static thread_local Allocations* window = nullptr;
extern "C" void __real__ZN6hermes2vm6GCBase8newAllocEPKNS0_6GCCellEj(void*, const void*, uint32_t);
extern "C" void __wrap__ZN6hermes2vm6GCBase8newAllocEPKNS0_6GCCellEj(
    void* heap, const void* cell, uint32_t bytes) {
    if (window) {
        ++window->cells;
        window->bytes += bytes;
    }
    __real__ZN6hermes2vm6GCBase8newAllocEPKNS0_6GCCellEj(heap, cell, bytes);
}

std::map<std::string, uint64_t> opcodes(jsi::Runtime& r) {
    std::ostringstream dump;
    r.instrumentation().dumpOpcodeStats(dump);
    std::istringstream lines(dump.str());
    std::map<std::string, uint64_t> out;
    for (std::string line; std::getline(lines, line);) {
        if (line == "Opcodes sorted by frequency:") break;
        std::string opcode;
        uint64_t cycles, count;
        if (std::istringstream(line) >> opcode >> cycles >> count) out[opcode] = count;
    }
    if (out.empty()) throw std::runtime_error("no opcode counts");
    return out;
}

int main(int argc, char** argv) {
    if (argc != 3) throw std::runtime_error("expected HBC file and numeric answer");
    std::ifstream file(argv[1], std::ios::binary);
    if (!file) throw std::runtime_error("missing bytecode");
    std::string bytes{std::istreambuf_iterator<char>(file), std::istreambuf_iterator<char>()};
    auto r = facebook::hermes::makeHermesRuntime();
    r->evaluateJavaScript(std::make_shared<jsi::StringBuffer>(std::move(bytes)), "input.js");
    auto f = r->global().getPropertyAsFunction(*r, "main");
    const double expected = std::stod(argv[2]);
    auto run = [&] {
        if (f.call(*r).getNumber() != expected) throw std::runtime_error("wrong answer");
    };
    for (int i = 0; i < 10; ++i) run();
    auto before = opcodes(*r);
    Allocations counted;
    window = &counted;
    run();
    window = nullptr;
    if (!counted.cells) throw std::runtime_error("allocation hook was not reached");
    for (const auto& [op, count] : opcodes(*r)) {
        if (count != before[op]) std::cout << "op," << op << ',' << count - before[op] << '\n';
    }
    std::cout << "count,allocations," << counted.cells << "\ncount,bytes," << counted.bytes << '\n';
}
