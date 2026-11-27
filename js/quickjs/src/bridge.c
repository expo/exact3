// Rust holds owned values in aligned slots. The native representation never
// crosses the ABI by value and every slot is released by its Rust owner.
typedef struct {
    _Alignas(16) unsigned char bytes[16];
} Slot;

_Static_assert(sizeof(JSValue) <= sizeof(Slot), "JSValue must fit in a slot");
_Static_assert(_Alignof(JSValue) <= _Alignof(Slot), "JSValue slot alignment");

static JSValue read_slot(const Slot *slot) {
    JSValue value;
    memcpy(&value, slot->bytes, sizeof(value));
    return value;
}

static int put_slot(Engine *e, Slot *slot, JSValue value) {
    if (heap_limit(e) || e->interrupted || JS_IsException(value)) {
        JS_FreeValue(e->ctx, value);
        return -1;
    }
    memcpy(slot->bytes, &value, sizeof(value));
    return 0;
}

void eq_value_free(Engine *e, const Slot *slot) {
    JS_FreeValue(e->ctx, read_slot(slot));
}

int eq_value_new(Engine *e, Slot *slot, int kind, double number, const char *str, size_t len) {
    JSContext *c = e->ctx;
    JSValue v;
    switch (kind) {
        case 0: v = JS_UNDEFINED; break;
        case 1: v = JS_NULL; break;
        case 2: v = JS_NewBool(c, number != 0); break;
        case 3: v = JS_NewFloat64(c, number); break;
        case 4: v = JS_NewStringLen(c, str, len); break;
        case 5: v = JS_NewArray(c); break;
        case 6: v = JS_NewObject(c); break;
        default: abort();
    }
    return put_slot(e, slot, v);
}

int eq_value_kind(Engine *e, const Slot *slot) {
    JSContext *c = e->ctx;
    JSValue v = read_slot(slot);
    if (JS_IsUndefined(v)) return 0;
    if (JS_IsNull(v)) return 1;
    if (JS_IsBool(v)) return 2;
    if (JS_IsNumber(v)) return 3;
    if (JS_IsString(v)) return 4;
    if (JS_IsArray(v)) return 5;
    if (JS_IsObject(v) && !JS_IsProxy(v) && !JS_IsFunction(c, v)) return 6;
    return 7;
}

int eq_value_put(Engine *e, const Slot *parent, const Slot *value,
                 uint32_t index, const char *key, size_t len) {
    JSContext *c = e->ctx;
    JSAtom atom = key ? JS_NewAtomLen(c, key, len) : JS_NewAtomUInt32(c, index);
    if (atom == JS_ATOM_NULL) return -1;
    int rc = JS_DefinePropertyValue(c, read_slot(parent), atom,
                                  JS_DupValue(c, read_slot(value)), JS_PROP_C_W_E | JS_PROP_THROW);
    JS_FreeAtom(c, atom);
    return rc;
}

int eq_value_get(Engine *e, const Slot *parent, Slot *value,
                 uint32_t index, const char *key, size_t len) {
    JSContext *c = e->ctx;
    JSAtom atom = key ? JS_NewAtomLen(c, key, len) : JS_NewAtomUInt32(c, index);
    if (atom == JS_ATOM_NULL) return -1;
    JSPropertyDescriptor desc;
    int rc = JS_GetOwnProperty(c, &desc, read_slot(parent), atom);
    JS_FreeAtom(c, atom);
    if (rc <= 0) return rc;
    JS_FreeValue(c, desc.getter);
    JS_FreeValue(c, desc.setter);
    if (desc.flags & JS_PROP_GETSET) {
        JS_FreeValue(c, desc.value);
        return 0;
    }
    return put_slot(e, value, desc.value) < 0 ? -1 : 1;
}

int eq_value_len(Engine *e, const Slot *slot, uint32_t *len) {
    JSContext *c = e->ctx;
    JSValue v = read_slot(slot);
    if (JS_IsArray(v)) {
        int64_t n;
        if (JS_GetLength(c, v, &n) < 0) return -1;
        *len = n;
        return 0;
    }
    JSPropertyEnum *names;
    int rc = JS_GetOwnPropertyNames(c, &names, len, v, JS_GPN_STRING_MASK | JS_GPN_SYMBOL_MASK);
    if (rc >= 0) JS_FreePropertyEnum(c, names, *len);
    return rc;
}

double eq_value_number(Engine *e, const Slot *slot) {
    JSValue v = read_slot(slot);
    double n;
    if (JS_IsBool(v)) return JS_ToBool(e->ctx, v);
    if (JS_ToFloat64(e->ctx, &n, v) < 0) abort();
    return n;
}

const char *eq_value_text(Engine *e, const Slot *slot, size_t *len) {
    return JS_ToCStringLen(e->ctx, len, read_slot(slot));
}

void eq_value_text_free(Engine *e, const char *str) {
    JS_FreeCString(e->ctx, str);
}

int eq_value_dispatch(Engine *e, const Slot *message, Slot *answer) {
    JSValue args[] = {e->exports, read_slot(message)};
    return put_slot(e, answer, JS_Call(e->ctx, e->door, JS_UNDEFINED, 2, args));
}
