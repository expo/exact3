// The spike's mount, as its Swift half calls it (see ../src/c.rs).
#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

void *exact_spike_mount(void *layer, uint32_t width, uint32_t height, uint32_t frames,
                        void (*wake)(void *), void *context);
void exact_spike_input(const void *mount, double stamp, uint32_t kind);
size_t exact_spike_record(const void *mount, uint8_t *out, size_t capacity);
bool exact_spike_measuring(const void *mount);
bool exact_spike_finished(const void *mount);
size_t exact_spike_end(void *mount, uint8_t *out, size_t capacity);
double exact_spike_thread_cpu(void);
