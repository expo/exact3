// Included by native.c only in the suite runner.
typedef struct Child {
    struct Child *next;
    JSContext *ctx;
} Child;

typedef struct Test {
    JSValue program, promise, error;
    char *log;
    size_t used, capacity;
    Child *children;
    const char *(*read)(void *, const char *, size_t *);
    void *opaque;
} Test;

static void test_free(Engine *e) {
    Test *t = e->test;
    if (!t) return;
    JS_FreeValue(e->ctx, t->program);
    JS_FreeValue(e->ctx, t->promise);
    JS_FreeValue(e->ctx, t->error);
    js_free(e->ctx, t->log);
    while (t->children) {
        Child *child = t->children;
        t->children = child->next;
        JS_FreeContext(child->ctx);
        js_free(e->ctx, child);
    }
    js_free(e->ctx, t);
}

static JSValue test_print(JSContext *c, JSValueConst self, int argc, JSValueConst *argv) {
    Engine *e = JS_GetRuntimeOpaque(JS_GetRuntime(c));
    Test *t = e->test;
    for (int i = 0; i < argc || i == 0; i++) {
        size_t len = 0;
        const char *s = argc ? JS_ToCStringLen(c, &len, argv[i]) : "";
        if (!s) return JS_EXCEPTION;
        if (t->used + len + 1 > t->capacity) {
            size_t capacity = (t->used + len + 1) * 2;
            char *log = js_realloc(c, t->log, capacity);
            if (!log) {
                if (argc) JS_FreeCString(c, s);
                return JS_EXCEPTION;
            }
            t->log = log;
            t->capacity = capacity;
        }
        memcpy(t->log + t->used, s, len);
        t->used += len;
        t->log[t->used++] = i + 1 < argc ? ' ' : '\n';
        if (argc) JS_FreeCString(c, s);
    }
    return JS_UNDEFINED;
}

static JSValue test_eval(JSContext *c, JSValueConst self, int argc, JSValueConst *argv) {
    if (!argc) return JS_UNDEFINED;
    size_t len;
    const char *s = JS_ToCStringLen(c, &len, argv[0]);
    if (!s) return JS_EXCEPTION;
    JSValue result = JS_Eval(c, s, len, "<evalScript>", JS_EVAL_TYPE_GLOBAL);
    JS_FreeCString(c, s);
    return result;
}

static JSValue test_detach(JSContext *c, JSValueConst self, int argc, JSValueConst *argv) {
    size_t len;
    if (!argc) return JS_ThrowTypeError(c, "expected an ArrayBuffer");
    // GetArrayBuffer distinguishes a bad receiver from a valid empty buffer.
    if (!JS_GetArrayBuffer(c, &len, argv[0]) && JS_HasException(c))
        return JS_EXCEPTION;
    JS_DetachArrayBuffer(c, argv[0]);
    return JS_NULL;
}

static JSValue test_gc(JSContext *c, JSValueConst self, int argc, JSValueConst *argv) {
    JS_RunGC(JS_GetRuntime(c));
    return JS_UNDEFINED;
}

static JSValue test_htmldda(JSContext *c, JSValueConst self, int argc, JSValueConst *argv) {
    if (!argc) return JS_NULL;
    size_t len;
    if (JS_IsString(argv[0])) {
        const char *s = JS_ToCStringLen(c, &len, argv[0]);
        if (!s) return JS_EXCEPTION;
        JS_FreeCString(c, s);
        if (!len) return JS_NULL;
    }
    return JS_UNDEFINED;
}

static JSValue test_harness(JSContext *c);

static JSValue test_create_realm(JSContext *c, JSValueConst self, int argc, JSValueConst *argv) {
    JSRuntime *rt = JS_GetRuntime(c);
    Engine *e = JS_GetRuntimeOpaque(rt);
    Child *child = js_malloc(c, sizeof(*child));
    if (!child) return JS_EXCEPTION;
    child->ctx = JS_NewContext(rt);
    if (!child->ctx) {
        js_free(c, child);
        return JS_ThrowOutOfMemory(c);
    }
    child->next = e->test->children;
    e->test->children = child;
    return test_harness(child->ctx);
}

static JSValue test_harness(JSContext *c) {
    JSValue global = JS_GetGlobalObject(c);
    JSValue self = JS_NewObject(c);
    if (JS_IsException(self)) goto fail;
    JSValue html = JS_NewCFunction(c, test_htmldda, "IsHTMLDDA", 0);
    if (JS_IsException(html)) goto fail;
    JS_SetIsHTMLDDA(c, html);
    if (JS_SetPropertyStr(c, self, "IsHTMLDDA", html) < 0 ||
        JS_SetPropertyStr(c, self, "global", JS_DupValue(c, global)) < 0 ||
        JS_SetPropertyStr(c, self, "evalScript", JS_NewCFunction(c, test_eval, "evalScript", 1)) < 0 ||
        JS_SetPropertyStr(c, self, "createRealm", JS_NewCFunction(c, test_create_realm, "createRealm", 0)) < 0 ||
        JS_SetPropertyStr(c, self, "detachArrayBuffer", JS_NewCFunction(c, test_detach, "detachArrayBuffer", 1)) < 0 ||
        JS_SetPropertyStr(c, self, "gc", JS_NewCFunction(c, test_gc, "gc", 0)) < 0 ||
        JS_SetPropertyStr(c, global, "print", JS_NewCFunction(c, test_print, "print", 1)) < 0 ||
        JS_SetPropertyStr(c, global, "$262", JS_DupValue(c, self)) < 0)
        goto fail;
    JS_FreeValue(c, global);
    return self;
fail:
    JS_FreeValue(c, global);
    JS_FreeValue(c, self);
    return JS_EXCEPTION;
}

static JSModuleDef *test_fixture(JSContext *c, const char *name, void *opaque) {
    Test *t = opaque;
    size_t len;
    const char *src = t->read(t->opaque, name, &len);
    if (!src) {
        JS_ThrowReferenceError(c, "cannot open module '%s'", name);
        return NULL;
    }
    // The loader may re-enter during resolution and replace the Rust buffer.
    char *copy = js_malloc(c, len + 1);
    if (!copy) return NULL;
    memcpy(copy, src, len + 1);
    JSValue code = JS_Eval(c, copy, len, name, JS_EVAL_TYPE_MODULE | JS_EVAL_FLAG_COMPILE_ONLY);
    js_free(c, copy);
    if (JS_IsException(code)) return NULL;
    JSModuleDef *m = JS_VALUE_GET_PTR(code);
    JSValue meta = JS_GetImportMeta(c, m);
    JS_SetPropertyStr(c, meta, "url", JS_NewString(c, name));
    JS_FreeValue(c, meta);
    JS_FreeValue(c, code);
    return m;
}

static int test_error(Engine *e) {
    if (e->interrupted) return -1;
    if (heap_limit(e)) return -2;
    JS_FreeValue(e->ctx, e->test->error);
    e->test->error = JS_GetException(e->ctx);
    return -3;
}

int eq_test_compile(Engine *e, const char *src, size_t len, const char *name, int module,
                    const char *(*read)(void *, const char *, size_t *), void *opaque) {
    JSContext *c = e->ctx;
    Test *t = js_mallocz(c, sizeof(*t));
    if (!t) return -2;
    t->program = t->promise = t->error = JS_UNDEFINED;
    t->read = read;
    t->opaque = opaque;
    e->test = t;
    JS_SetRuntimeOpaque(e->rt, e);
    JS_SetCanBlock(e->rt, false);
    JS_AddIntrinsicEval(c);
    JS_AddIntrinsicWeakRef(c);
    JSValue harness = test_harness(c);
    if (JS_IsException(harness)) return test_error(e);
    JS_FreeValue(c, harness);
    JS_SetModuleLoaderFunc(e->rt, NULL, test_fixture, t);
    int flags = JS_EVAL_FLAG_COMPILE_ONLY;
    if (module) flags |= JS_EVAL_TYPE_MODULE | JS_EVAL_FLAG_DEFER_RESOLUTION;
    t->program = JS_Eval(c, src, len, name, flags);
    if (JS_IsException(t->program)) return test_error(e);
    if (module) {
        if (JS_Test262LinkModule(c, t->program) < 0) {
            int error = test_error(e);
            return error == -3 ? -4 : error;
        }
        JSValue meta = JS_GetImportMeta(c, JS_VALUE_GET_PTR(t->program));
        JS_SetPropertyStr(c, meta, "url", JS_NewString(c, name));
        JS_FreeValue(c, meta);
    }
    return 0;
}

const char *eq_test_log(Engine *e, size_t *len) {
    *len = e->test->used;
    return e->test->used ? e->test->log : "";
}

// A static or runtime throw may be a primitive. Only objects have a named
// error constructor for Test262's negative tests.
int eq_test_error_field(Engine *e, int field) {
    JSContext *c = e->ctx;
    JSValue err = e->test->error;
    JSValue value = JS_UNDEFINED;
    if (field == 0 && JS_IsObject(err)) {
        JSValue ctor = JS_GetPropertyStr(c, err, "constructor");
        if (JS_IsObject(ctor)) value = JS_GetPropertyStr(c, ctor, "name");
        JS_FreeValue(c, ctor);
    } else if (field == 1) {
        value = JS_DupValue(c, err);
    } else if (field == 2 && JS_IsObject(err)) {
        value = JS_GetPropertyStr(c, err, "stack");
    }
    if (JS_IsUndefined(value)) value = JS_NewString(c, "");
    return capture(e, value);
}

int eq_test_run(Engine *e) {
    Test *t = e->test;
    t->promise = JS_EvalFunction(e->ctx, t->program);
    t->program = JS_UNDEFINED;
    if (JS_IsException(t->promise)) return test_error(e);
    return 0;
}

int eq_test_step(Engine *e) {
    int job;
    while ((job = eq_job(e)) > 0) {}
    if (job < 0) return test_error(e);
    Test *t = e->test;
    switch (JS_PromiseState(e->ctx, t->promise)) {
    case JS_PROMISE_REJECTED:
        JS_Throw(e->ctx, JS_PromiseResult(e->ctx, t->promise));
        return test_error(e);
    case JS_PROMISE_PENDING:
        return -5;
    default:
        return 0;
    }
}

void eq_test_reader(Engine *e, void *opaque) {
    e->test->opaque = opaque;
}
