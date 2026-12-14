#pragma once
#include "Session.h"

// The caller owns the attempt on main. The carrier owns the callback context until it calls release.
typedef void (*ExactOriginSignal)(void *, intptr_t);
typedef void (*ExactOriginRelease)(void *);
typedef struct ExactOriginAttempt ExactOriginAttempt;
typedef enum { ExactOriginWaiting, ExactOriginReady, ExactOriginRefused } ExactOriginProgress;
typedef enum { ExactOriginNever, ExactOriginLater, ExactOriginBusy } ExactOriginRetry;

ExactOriginAttempt *exact_origin_begin(const char *, const char *, float, float, float, ExactStyledMeasure, intptr_t, void *, ExactOriginSignal, ExactOriginRelease);
// Ready transfers one session to the ordinary applier. Drop the attempt separately.
ExactOriginProgress exact_origin_pump(ExactOriginAttempt *, void **);
uint64_t exact_origin_deadline_ns(const ExactOriginAttempt *);
const char *exact_origin_message(const ExactOriginAttempt *);
ExactOriginRetry exact_origin_retry(const ExactOriginAttempt *);
void exact_origin_drop(ExactOriginAttempt *);

// A live session has the same boundary shape as the ordinary applier's session.
void exact_origin_session_pump(void *);
void exact_origin_post_released(void *);

bool exact_origin_view_open(void *, const uint8_t *, size_t);
bool exact_origin_view_resize(void *, float, float, float);
bool exact_origin_view_run(void *);
void *exact_origin_view_take(void *);
void exact_origin_view_free(void *);
const uint8_t *exact_origin_view_error(void *, size_t *);
bool exact_origin_view_acknowledge(void *, const ExactSceneAcknowledgement *);
bool exact_origin_view_refuse(void *, const ExactSceneAcknowledgement *);
bool exact_origin_view_scroll_quiet(void *, uint32_t, double *, double *);
void exact_origin_view_scroll_interactive(void *, bool);
void exact_origin_view_take_renewed(void *, void *, void (*)(void *, uint32_t));
bool exact_origin_view_scrolled(void *, uint64_t, uint32_t, const ExactSceneTarget *, double, double, bool);
bool exact_origin_view_press(void *, const ExactSceneTarget *);
bool exact_origin_view_text(void *, const ExactSceneTarget *, const uint8_t *, size_t);
