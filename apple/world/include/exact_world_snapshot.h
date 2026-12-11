/* Development probe-only world framebuffer snapshot C ABI (`LLP 1258.000` D3).
   Unioned into `world_audit` strictly when `--cfg exact_world_snapshot` is enabled;
   absent from shipping `--release` and iOS builds (`P9`). */
#ifndef EXACT_WORLD_SNAPSHOT_H
#define EXACT_WORLD_SNAPSHOT_H

#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

typedef struct ExactWorldHandle ExactWorldHandle;

/* Enables present-time BGRA8 framebuffer capture on this mounted world handle.
   When `offscreen_probe` is true, renders into a session-owned offscreen BGRA8
   target (bypassing `CAMetalLayer.nextDrawable` for `--exact-background` probes). */
void exact_world_enable_snapshot(ExactWorldHandle *handle, bool offscreen_probe);

/* Copies the latest captured BGRA8 frame into `out_buf` on main (non-blocking).
   Writes `out_w`, `out_h`, and monotonically increasing `out_gen`. Returns the
   byte count written (`width * height * 4`), or `0` if no frame has completed
   yet or if `out_cap` is smaller than required. */
size_t exact_world_take_snapshot(
    ExactWorldHandle *handle,
    uint32_t *out_w,
    uint32_t *out_h,
    uint64_t *out_gen,
    uint8_t *out_buf,
    size_t out_cap);

#ifdef __cplusplus
}
#endif

#endif
