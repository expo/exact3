#include <stdint.h>

int tracking_window(void *context,
                    void (*attach)(void *context, void *view),
                    void (*record)(void *context, const char *counts),
                    void (*detach)(void *context));
