#ifndef DRIFT_PREVIEW_H
#define DRIFT_PREVIEW_H
#include <stdbool.h>
#include <stdint.h>

typedef void (*DriftDraw)(void *, float x, float y, uint16_t cell);
/* The drawing calls copy sprites synchronously. The scene owns context until the call returns. */
void drift_preview(uint8_t level, void *context, DriftDraw draw);
typedef struct DriftRun DriftRun;
DriftRun *drift_open(uint8_t level);
/* Use the handle serially on the scene's main thread. Release it once. */
uint64_t drift_step(DriftRun *run, uint64_t time_ns);
void drift_picture(const DriftRun *run, void *context, DriftDraw draw);
void drift_right(DriftRun *run, bool down);
void drift_pause(DriftRun *run);
void drift_close(DriftRun *run);
#endif
