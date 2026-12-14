// The account origin's C entries (LLP 1172.026.006 §8, LLP 1172.009 E5, E11, E15), linked only
// by an app whose plan declares an account partition and whose manifest signs in.
#pragma once
#include "Session.h"
#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

// The host's callbacks, each safe on any thread and returning at once. `authorize` shows the
// sign-in sheet for a URL returning to a callback and answers `done` through
// `exact_account_origin_authorized`; `send` sends the request numbered `id` (never 0, a
// token request's included), following no redirect, and answers `done` through
// `exact_account_origin_answered`, refused once the host has closed; `cancel` stops the
// request numbered `id` when it is still in flight, which then answers once, refused. Headers
// cross both ways as pairs: each name and each value as its length, four bytes little-endian,
// then its bytes. `release` is called once, after the origin and every wake it handed out
// have gone.
typedef struct ExactAccountHost {
  void *context;
  void (*wake)(void *context);
  void (*authorize)(void *context, const uint8_t *url, size_t url_len, const uint8_t *callback,
                    size_t callback_len, void *done);
  void (*send)(void *context, const uint8_t *method, size_t method_len, const uint8_t *url,
               size_t url_len, const uint8_t *headers, size_t headers_len, const uint8_t *body,
               size_t body_len, uint64_t id, void *done);
  void (*cancel)(void *context, uint64_t id);
  void (*release)(void *context);
} ExactAccountHost;

// Begins the origin of the envelope at `envelope` with the build's sign-in `record`, each
// account's partition under `support`, its credentials in the Keychain for `app_id`, once the
// app is active. Its own thread reads the envelope, opens the store and reads it, and the
// first pump after it wakes the host opens the door from that read and wakes it again; the
// pump after that reads the store itself. Nothing here waits.
void *exact_account_origin_begin(const char *envelope, const char *record, const char *support,
                                 const char *app_id, float width, float height, float font,
                                 ExactMeasure measure, ExactAccountHost host);
// Pumps on the main thread after a wake: whether the host mounts again.
bool exact_account_origin_pump(void *origin);
// The engine shown now, counted from 1; 0 while none is.
uint64_t exact_account_origin_mount(void *origin);
// A session view's handle for the mount shown now, freed by `exact_account_view_free`.
void *exact_account_origin_view(void *origin);
// Why the origin could not begin, lent until the next call; NULL while it began.
const uint8_t *exact_account_origin_refused(void *origin, size_t *len);
// Protected data became available: the origin reads the store again on its own thread and
// wakes the host, whose next pump reloads the door.
void exact_account_origin_protected_data(void *origin);
// Nanoseconds until the host pumps again with no wake, or UINT64_MAX while it waits for one.
uint64_t exact_account_origin_deadline_ns(void *origin);
// The most bytes of a response body the host buffers before it cancels the request.
size_t exact_account_origin_body_ceiling(void);
void exact_account_origin_free(void *origin);
// A sheet's end: 0 with the callback URL, 1 closed by the person, 2 any other end.
void exact_account_origin_authorized(void *done, int32_t end, const uint8_t *callback,
                                     size_t len);
// A request's answer: an HTTP status, its headers and its body, or -1 network, -2 timeout,
// -3 refused with the carrier's text as the body.
void exact_account_origin_answered(void *done, int32_t status, const uint8_t *headers,
                                   size_t headers_len, const uint8_t *body, size_t len);

// The session view's entries for the shown mount; a view of a retired mount refuses each.
bool exact_account_view_open(void *view, const uint8_t *url, size_t len);
bool exact_account_view_resize(void *view, float width, float height, float font);
bool exact_account_view_run(void *view);
bool exact_account_view_live_clock(void *view, double (*now)(void));
bool exact_account_view_deadline(void *view, double now, double *at, double *leeway);
bool exact_account_view_wake(void *view, double now);
void *exact_account_view_take(void *view);
const uint8_t *exact_account_view_error(void *view, size_t *len);
bool exact_account_view_acknowledge(void *view, const ExactSceneAcknowledgement *ack);
bool exact_account_view_refuse(void *view, const ExactSceneAcknowledgement *ack);
bool exact_account_view_scrolled(void *view, uint64_t session, uint32_t generation,
                                 const ExactSceneTarget *target, double offset, double maximum, bool completed);
bool exact_account_view_press(void *view, const ExactSceneTarget *target);
bool exact_account_view_text(void *view, const ExactSceneTarget *target, const uint8_t *bytes,
                             size_t len);
ExactIdentifierCursor *exact_account_view_identifiers(void *view, ExactIdentifierCursor *cursor,
                                                     void *context,
                                                     ExactIdentifierReceive receive);
bool exact_account_view_field_edit_queued(void *view, uint32_t node, uint32_t generation);
bool exact_account_view_scroll_quiet(void *view, uint32_t node, double *min, double *max);
void exact_account_view_scroll_interactive(void *view, bool active);
void exact_account_view_take_renewed(void *view, void *context, void (*emit)(void *, uint32_t));
void exact_account_view_free(void *view);
