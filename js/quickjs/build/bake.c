// Build-host helper for the linked-size fixture.
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

typedef struct Engine Engine;
extern Engine *eq_new(size_t, size_t);
extern void eq_begin(Engine *, uint64_t);
extern void eq_compiler(Engine *);
extern uint8_t *eq_compile(Engine *, const char *, size_t, int, size_t *);
extern void eq_release(Engine *, void *);
extern void eq_free(Engine *);
double eq_random_at(const uint8_t *seed, uint64_t position) { abort(); }

int main(int argc, char **argv) {
    if (argc != 4) return 1;
    FILE *input = fopen(argv[1], "rb");
    if (!input || fseek(input, 0, SEEK_END)) return 1;
    long size = ftell(input);
    if (size < 0 || fseek(input, 0, SEEK_SET)) return 1;
    char *src = calloc((size_t)size + 1, 1);
    if (!src || fread(src, 1, size, input) != (size_t)size || fclose(input)) return 1;
    Engine *e = eq_new(64u << 20, 256u << 10);
    if (!e) return 1;
    eq_begin(e, 1000000);
    eq_compiler(e);
    size_t len;
    uint8_t *code = eq_compile(e, src, size, strcmp(argv[3],"module") == 0, &len);
    if (!code) return 1;
    FILE *out = fopen(argv[2], "wb");
    if (!out || fwrite(code, 1, len, out) != len || fclose(out)) return 1;
    eq_release(e, code);
    eq_free(e);
    free(src);
    return 0;
}
