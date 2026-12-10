#pragma once
#include "Session.h"
// These calls borrow Work<Exchange> and construct Reply; they define no second record vocabulary.
void exact_carrier_poll(void *, void *, void (*)(void *, void *), void (*)(void *, uint64_t));
void exact_carrier_release(void *);
uint64_t exact_carrier_ticket(const void *);
size_t exact_carrier_body_ceiling(void);
const uint8_t *exact_carrier_url(const void *, size_t *);
const uint8_t *exact_carrier_method(const void *, size_t *);
const uint8_t *exact_carrier_request_body(const void *, size_t *);
size_t exact_carrier_header_count(const void *);
const uint8_t *exact_carrier_header_name(const void *, size_t, size_t *);
const uint8_t *exact_carrier_header_value(const void *, size_t, size_t *);
void *exact_carrier_response(uint16_t);
void exact_carrier_header(void *, const char *, const char *);
void exact_carrier_body(void *, const uint8_t *, size_t);
void *exact_carrier_failure(const char *, uint32_t);
const uint8_t *exact_carrier_deliver(void *, const void *, void *, size_t *);
const uint8_t *exact_carrier_request_debug(const void *, size_t *);
const uint8_t *exact_carrier_state(void *, size_t *);
void *exact_links_create(void);
void exact_links_router(void *);
void exact_carrier_debug_free(uint8_t *, size_t);
void exact_carrier_launch_requests(
    const uint8_t *, size_t, const uint8_t *, size_t, void *,
    void (*)(void *, const uint8_t *, size_t, const uint8_t *, size_t, const uint8_t *, size_t,
             const uint8_t *, size_t));
bool exact_carrier_open_kept(void *, const uint8_t *, size_t, const uint8_t *, size_t);
const uint8_t *exact_carrier_take_kept(void *, size_t *);
void exact_carrier_free_bytes(uint8_t *, size_t);
