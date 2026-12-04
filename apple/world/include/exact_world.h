/* iOS UIKit World Host C ABI (LLP 1187.000 U1-U3). */
#ifndef EXACT_WORLD_H
#define EXACT_WORLD_H

#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

typedef struct ExactWorldHandle ExactWorldHandle;
typedef void (*ExactWorldWakeFn)(uintptr_t context);

ExactWorldHandle *exact_world_mount(
    const uint8_t *surface_name,
    size_t surface_name_len,
    void *metal_layer,
    uint32_t width_px,
    uint32_t height_px,
    float scale,
    uintptr_t wake_context,
    ExactWorldWakeFn wake_signal,
    ExactWorldWakeFn wake_release);

void exact_world_resize(
    ExactWorldHandle *handle,
    uint32_t width_px,
    uint32_t height_px,
    float scale);

void exact_world_pointer(
    ExactWorldHandle *handle,
    uint8_t phase,
    double x,
    double y,
    double timestamp_s);

void exact_world_key(
    ExactWorldHandle *handle,
    const uint8_t *code,
    size_t code_len,
    bool down,
    double timestamp_s);

void exact_world_focus(
    ExactWorldHandle *handle,
    bool focused,
    double timestamp_s);

void exact_world_pressure(
    ExactWorldHandle *handle,
    uint8_t memory_level,
    uint8_t thermal_level);

bool exact_world_post_message(
    ExactWorldHandle *handle,
    const uint8_t *text,
    size_t text_len);

size_t exact_world_take_record(
    ExactWorldHandle *handle,
    uint8_t *out_buf,
    size_t out_cap);

void exact_world_set_visible(ExactWorldHandle *handle, bool visible);
void exact_world_set_suspended(ExactWorldHandle *handle, bool suspended);
void exact_world_close(ExactWorldHandle *handle);

/* Session surface record ingress and postMessage egress (LLP 1187.000 U3). */
bool exact_session_set_surface_record(
    void *session,
    const uint8_t *name,
    size_t name_len,
    const uint8_t *json,
    size_t json_len);

const uint8_t *exact_session_take_surface_posts(
    void *session,
    size_t *len);

#ifdef __cplusplus
}
#endif

#endif
