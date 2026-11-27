// Keep JSValue's target-specific representation on the C side of the ABI.
#include "quickjs.h"
#include <stdint.h>
#include <stdlib.h>
#include <string.h>

#include "allocator.c"

typedef struct Post {
    struct Post *next;
    uint64_t id;
    uint32_t op;
    const char *args;
    size_t size;
} Post;

typedef struct {
    JSRuntime *rt;
    Allocator alloc;
    JSContext *ctx;
    JSValue door, exports;
    const char *result;
    size_t size;
    uint64_t remaining, spent, next, random_position;
    uint8_t seed[32];
    int interrupted, loading, launch_effect;
    Post *head, *tail;
#ifdef EXACT_TEST262
    struct Test *test;
#endif
} Engine;

static int heap_limit(Engine *e) {
    return e->alloc.refused || JS_HasHitMemoryLimit(e->rt);
}

static int interrupt(JSRuntime *rt, void *opaque) {
    Engine *e = opaque;
    if (heap_limit(e)) return 1;
    if (!e->remaining) {
        e->interrupted = 1;
        return 1;
    }
    uint64_t charge = e->remaining < 10000 ? e->remaining : 10000;
    e->remaining -= charge;
    e->spent += charge;
    return 0;
}

void eq_begin(Engine *e, uint64_t fuel) {
    JS_UpdateStackTop(e->rt);
    e->remaining = fuel;
    e->interrupted = 0;
}

extern double eq_random_at(const uint8_t *, uint64_t);
void eq_inputs(Engine *e, const uint8_t *seed, int64_t clock_ms, int zone_minutes) {
    memcpy(e->seed, seed, 32);
    JS_SetSessionClock(e->rt, clock_ms, zone_minutes);
}
static JSValue random_number(JSContext *ctx, JSValueConst receiver, int argc, JSValueConst *argv) {
    Engine *e = JS_GetContextOpaque(ctx);
    return JS_NewFloat64(ctx, eq_random_at(e->seed, e->random_position++));
}

static JSValue post(JSContext *ctx, JSValueConst receiver, int argc, JSValueConst *argv) {
    Engine *e = JS_GetContextOpaque(ctx);
    if (heap_limit(e) || e->interrupted) return JS_ThrowOutOfMemory(ctx);
    if (e->loading) {
        e->launch_effect = 1;
        return JS_ThrowTypeError(ctx, "initialization cannot post");
    }
    uint32_t op;
    if (argc != 2 || JS_ToUint32(ctx, &op, argv[0]) < 0 || !JS_IsString(argv[1]))
        return JS_ThrowTypeError(ctx, "expected operation and argument record");
    if (e->next == 9007199254740991ULL)
        return JS_ThrowRangeError(ctx, "request identities exhausted");
    Post *p = js_mallocz(ctx, sizeof(*p));
    if (!p) return JS_EXCEPTION;
    p->args = JS_ToCStringLen(ctx, &p->size, argv[1]);
    if (!p->args) {
        js_free(ctx, p);
        return JS_EXCEPTION;
    }
    p->id = ++e->next;
    p->op = op;
    if (e->tail) e->tail->next = p;
    else e->head = p;
    e->tail = p;
    return JS_NewInt64(ctx, p->id);
}

const char *eq_front(Engine *e, uint64_t *id, uint32_t *op, size_t *size) {
    Post *p = e->head;
    if (!p) return NULL;
    *id = p->id;
    *op = p->op;
    *size = p->size;
    return p->args;
}

void eq_pop(Engine *e) {
    Post *p = e->head;
    e->head = p->next;
    if (!e->head) e->tail = NULL;
    JS_FreeCString(e->ctx, p->args);
    js_free(e->ctx, p);
}

#ifdef EXACT_TEST262
static void test_free(Engine *e);
#endif

void eq_free(Engine *e) {
#ifdef EXACT_TEST262
    test_free(e);
#endif
    while (e->head) eq_pop(e);
    if (e->ctx) {
        JS_FreeCString(e->ctx, e->result);
        JS_FreeValue(e->ctx, e->door);
        JS_FreeValue(e->ctx, e->exports);
        JS_FreeContext(e->ctx);
    }
    if (e->rt) JS_FreeRuntime(e->rt);
    free(e->alloc.arena);
    free(e);
}

size_t eq_charge(Engine *e) { return e->alloc.live; }
size_t eq_peak(Engine *e) { return e->alloc.peak; }

static Engine *new_engine(size_t limit, size_t stack, int arena) {
    // Reserve enough room for the context's infallible intrinsic setup.
    if (limit < (256u << 10)) return NULL;
    Engine *e = calloc(1, sizeof(*e));
    if (!e) return NULL;
    e->alloc.limit = limit;
    if (arena && !(e->alloc.arena = malloc(limit))) goto fail;
    e->door = e->exports = JS_UNDEFINED;
    if (!(e->rt = JS_NewRuntime2(&allocator, &e->alloc))) goto fail;
    e->alloc.rt = e->rt;
    JS_SetMaxStackSize(e->rt, stack);
    if (!(e->ctx = JS_NewContextRaw(e->rt))) goto fail;
    JSContext *c = e->ctx;
    JS_AddIntrinsicBaseObjects(c);
    JS_AddIntrinsicDate(c);
    JS_AddIntrinsicJSON(c);
    JS_AddIntrinsicMapSet(c);
    JS_AddIntrinsicPromise(c);
#ifndef EXACT_SMALL_RUNTIME
    JS_AddIntrinsicRegExp(c);
    JS_AddIntrinsicProxy(c);
    JS_AddIntrinsicTypedArrays(c);
    JS_AddIntrinsicBigInt(c);
#endif
    JS_SetCanBlock(e->rt, false);
    if (heap_limit(e)) goto fail;
    JS_SetInterruptHandler(e->rt, interrupt, e);
    JS_SetContextOpaque(c, e);
    return e;
fail:
    eq_free(e);
    return NULL;
}

Engine *eq_new(size_t limit, size_t stack) { return new_engine(limit, stack, 0); }
Engine *eq_new_arena(size_t limit, size_t stack) { return new_engine(limit, stack, 1); }

#include "checkpoint.c"

// Only the build-side entry point makes the source compiler reachable.
void eq_compiler(Engine *e) { JS_AddIntrinsicEval(e->ctx); }

uint8_t *eq_compile(Engine *e, const char *source, size_t size, int module, size_t *len) {
    int flags = JS_EVAL_FLAG_COMPILE_ONLY | (module ? JS_EVAL_TYPE_MODULE : JS_EVAL_TYPE_GLOBAL);
    JSValue code = JS_Eval(e->ctx, source, size, module ? "data.mjs" : "door.js", flags);
    if (JS_IsException(code)) return NULL;
    uint8_t *buf = JS_WriteObject(e->ctx, len, code, JS_WRITE_OBJ_BYTECODE);
    JS_FreeValue(e->ctx, code);
    return buf;
}

void eq_release(Engine *e, void *bytes) { js_free(e->ctx, bytes); }

static int capture(Engine *e, JSValue value) {
    if (JS_IsException(value)) return -1;
    JS_FreeCString(e->ctx, e->result);
    e->result = JS_ToCStringLen(e->ctx, &e->size, value);
    JS_FreeValue(e->ctx, value);
    return e->result ? 0 : -1;
}

void eq_clear_result(Engine *e) {
    JS_FreeCString(e->ctx, e->result);
    e->result = NULL;
    e->size = 0;
}

const char *eq_result(Engine *e, size_t *size) {
    *size = e->size;
    return e->result;
}

int eq_error(Engine *e) {
    JSValue err = JS_GetException(e->ctx);
    if (heap_limit(e) || e->interrupted) {
        JS_FreeValue(e->ctx, err);
        return heap_limit(e) ? 2 : 1;
    }
    int failed = capture(e, err);
    if (heap_limit(e)) return 2;
    if (e->interrupted) return 1;
    return failed ? 3 : 0;
}

int eq_job(Engine *e) {
    JSContext *ctx;
    int result = JS_ExecutePendingJob(e->rt, &ctx);
    return heap_limit(e) || e->interrupted ? -1 : result;
}

int eq_load(Engine *e, const uint8_t *bytes, size_t size, int module) {
    JSContext *c = e->ctx;
    JSValue code = JS_ReadObject(c, bytes, size, JS_READ_OBJ_BYTECODE);
    if (JS_IsException(code)) return -1;
    JSModuleDef *def = module ? JS_VALUE_GET_PTR(code) : NULL;
    e->loading = 1;
    JSValue v = JS_EvalFunction(c, code);
    if (JS_IsException(v)) return -1;
    if (!module) {
        JSValue args[] = {JS_NewCFunction(c, post, "post", 2),
                          JS_NewCFunction(c, random_number, "random", 0)};
        if (!JS_IsException(args[0]) && !JS_IsException(args[1]))
            e->door = JS_Call(c, v, JS_UNDEFINED, 2, args);
        else e->door = JS_EXCEPTION;
        JS_FreeValue(c, args[0]);
        JS_FreeValue(c, args[1]);
        JS_FreeValue(c, v);
        return JS_IsException(e->door) ? -1 : 0;
    }
    int job;
    while ((job = eq_job(e)) > 0) {}
    int state = JS_PromiseState(c, v);
    if (job >= 0 && state == JS_PROMISE_REJECTED)
        JS_Throw(c, JS_PromiseResult(c, v));
    JS_FreeValue(c, v);
    if (job < 0 || state == JS_PROMISE_REJECTED) return -1;
    if (e->launch_effect || state == JS_PROMISE_PENDING) return -2;
    e->exports = JS_GetModuleNamespace(c, def);
    e->loading = 0;
    return JS_IsException(e->exports) ? -1 : 0;
}

int eq_dispatch(Engine *e, const char *wire, size_t size) {
    JSContext *c = e->ctx;
    JSValue arg = JS_NewStringLen(c, wire, size);
    if (JS_IsException(arg)) return -1;
    JSValue args[] = {e->exports, arg};
    JSValue v = JS_Call(c, e->door, JS_UNDEFINED, 2, args);
    JS_FreeValue(c, arg);
    int result = capture(e, v);
    return heap_limit(e) || e->interrupted ? -1 : result;
}

uint64_t eq_spent(Engine *e) { return e->spent; }

#include "bridge.c"

#ifdef EXACT_TEST262
#include "test262.c"
#endif
