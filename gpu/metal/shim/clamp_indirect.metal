#include <metal_stdlib>
using namespace metal;

struct IndirectArgs {
    uint indexCount;
    uint instanceCount;
    uint firstIndex;
    int baseVertex;
    uint firstInstance;
};

struct ClampParams {
    uint dstIndex;
    uint maxIndices;
};

kernel void exact_clamp_indexed_indirect(
    device const IndirectArgs* src [[buffer(0)]],
    device IndirectArgs* dst [[buffer(1)]],
    constant ClampParams& params [[buffer(2)]]
) {
    IndirectArgs a = src[0];
    ulong end = ulong(a.firstIndex) + ulong(a.indexCount);
    if (end > ulong(params.maxIndices)) {
        a.indexCount = 0u;
        a.instanceCount = 0u;
        a.firstIndex = 0u;
    }
    dst[params.dstIndex] = a;
}
