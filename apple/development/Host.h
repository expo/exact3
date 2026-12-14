#include <stdint.h>
#include <stddef.h>
#include <stdbool.h>
void *exact_host_create(void);
void exact_host_free(void *);
bool exact_host_routes(const uint8_t *, size_t);
uint32_t exact_session_plan_flags(const uint8_t *, size_t);
bool exact_host_scrolled(void *, uint64_t, uint32_t, const ExactSceneTarget *, double, double, bool);
const uint8_t *exact_host_begin(void *, void *, const uint8_t *, size_t, size_t *);
void exact_host_abort(void *);
bool exact_host_alert_action(void *, void *, const ExactSceneTarget *, const ExactShownIdentity *);
const uint8_t *exact_host_end(void *, void *, const uint8_t *, size_t, bool, size_t *);
void *exact_host_session(const uint8_t *, size_t, uint64_t, float, float, float, ExactMeasure, void *);
void *exact_host_styled_session(const uint8_t *, size_t, uint64_t, float, float, float, ExactStyledMeasure, void *);
