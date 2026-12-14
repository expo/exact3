/* iOS UIKit World Host C ABI (LLP 1187.000 U1-U3, LLP 1225.004 D2-D3). */
#ifndef EXACT_WORLD_H
#define EXACT_WORLD_H

#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

typedef struct ExactWorldHandle ExactWorldHandle;
typedef struct ExactWorldAudioHandle ExactWorldAudioHandle;
typedef void (*ExactWorldWakeFn)(uintptr_t context);

typedef struct ExactWorldAnchor {
    uint32_t id;
    float screen_x;
    float screen_y;
    float depth;
    bool visible;
} ExactWorldAnchor;

typedef struct ExactWorldHaptic {
    uint8_t kind;
    float intensity;
    float sharpness;
} ExactWorldHaptic;

/* Mounts the world the app's world table names for surface_name. On any
   synchronous mount refusal, returns a non-null ended handle carrying the exact
   refusal message readable via exact_world_ended + exact_world_take_refusal and
   freed via exact_world_close. save_dir, if not null, is a directory of the
   app's: the world's save is read from it on the world's thread and each new
   save is written there whole, beside one refused save kept aside (A14). */
ExactWorldHandle *exact_world_mount(
    const uint8_t *surface_name,
    size_t surface_name_len,
    const uint8_t *save_dir,
    size_t save_dir_len,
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

void exact_world_set_safe_area(
    ExactWorldHandle *handle,
    float top,
    float right,
    float bottom,
    float left);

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

/* Forwards a hardware key press/release by USB HID usage code (UIKeyboardHIDUsage),
   mapping to canonical W3C key codes in Rust; returns false if unmapped or closed. */
bool exact_world_key_usage(
    ExactWorldHandle *handle,
    uint32_t usage,
    bool down,
    double timestamp_s);

/* When the input queue is ready, write whether player zero binds a controller
   and return true. A mount that requests controllers wakes the view at readiness. */
bool exact_world_gamepad_ready(ExactWorldHandle *handle, bool *enabled);

/* Gamepad calls return false when disabled, closed or full. Retry a full
   queue after a tick. Leave releases only the named pad's buttons and axes. */
bool exact_world_gamepad_left(ExactWorldHandle *handle, uint32_t pad, double timestamp_s);

/* Forwards a gamepad button press/release (`button` in 0..=16 matching
   canonical GamepadButton order); returns false if out of range or closed. */
bool exact_world_gamepad_button(
    ExactWorldHandle *handle,
    uint32_t pad,
    uint8_t button,
    bool down,
    double timestamp_s);

/* Forwards a gamepad axis sample (`axis` in 0..=5 matching canonical
   GamepadAxis order, finite value); returns false if out of range, non-finite,
   or closed. */
bool exact_world_gamepad_axis(
    ExactWorldHandle *handle,
    uint32_t pad,
    uint8_t axis,
    float value,
    double timestamp_s);

bool exact_world_post_message(
    ExactWorldHandle *handle,
    const uint8_t *text,
    size_t text_len);

/* Copies the newest coalesced exactSurface JSON record into out_buf and returns
   the UTF-8 byte length written. Returns 0 when none waits or when out_cap is
   too small, without consuming an unread record on short buffer. */
size_t exact_world_take_record(
    ExactWorldHandle *handle,
    uint8_t *out_buf,
    size_t out_cap);

size_t exact_world_take_anchors(
    ExactWorldHandle *handle,
    ExactWorldAnchor *out_buf,
    size_t out_cap);

size_t exact_world_take_haptics(
    ExactWorldHandle *handle,
    ExactWorldHaptic *out_buf,
    size_t out_cap);

/* Copies the oldest refusal not yet taken into out_buf and returns its UTF-8
   length, cut to whole characters that fit; 0 when none waits. */
size_t exact_world_take_refusal(
    ExactWorldHandle *handle,
    uint8_t *out_buf,
    size_t out_cap);

/* Whether the world has ended, its mount refused or retired: the handle then
   only closes. */
bool exact_world_ended(ExactWorldHandle *handle);

uint64_t exact_world_frame_count(ExactWorldHandle *handle);

void exact_world_set_visible(ExactWorldHandle *handle, bool visible);
void exact_world_set_suspended(ExactWorldHandle *handle, bool suspended);
/* A focus gain needs an input slot. Retry a refused gain before fresh presses. */
bool exact_world_set_focus(ExactWorldHandle *handle, bool focused);

/* Reports host memory and thermal pressure levels (0..=3: Nominal..Critical)
   to the world's rate governor; returns false on out-of-range level or closed handle. */
bool exact_world_set_pressure(
    ExactWorldHandle *handle,
    uint8_t memory,
    uint8_t thermal);

/* Retains an independent ref-counted handle to the world's real-time audio
   render node (LLP 1227 D2). Returns NULL for silent worlds, ended worlds, or
   before the world constructor finishes attaching audio. Caller must release
   with exact_world_audio_release. */
ExactWorldAudioHandle *exact_world_audio_retain(ExactWorldHandle *handle);

/* Configures or reconfigures the audio mixer off the real-time thread for
   sample_rate_hz (8000..=192000 Hz). Returns false on null handle or
   unsupported sample rate. */
bool exact_world_audio_configure(
    ExactWorldAudioHandle *audio,
    uint32_t sample_rate_hz);

/* Real-time-safe planar stereo f32 render callback (zero allocations, zero
   blocking locks). Writes frames samples into left and right and returns 0 on
   success, or the mismatched sample_rate_hz when the host must reconfigure off
   the real-time thread. */
uint32_t exact_world_audio_render_planar(
    ExactWorldAudioHandle *audio,
    float *left,
    float *right,
    uint32_t frames,
    uint32_t sample_rate_hz);

/* Toggles the OS audio interruption pause bit (1 ms anti-click fade). Safe on
   any thread; ignores null. */
void exact_world_audio_set_interrupted(
    ExactWorldAudioHandle *audio,
    bool interrupted);

/* Releases a handle previously returned by exact_world_audio_retain. Safe on
   null. */
void exact_world_audio_release(ExactWorldAudioHandle *audio);

void exact_world_close(ExactWorldHandle *handle);

#ifdef __cplusplus
}
#endif

#endif
