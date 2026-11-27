// An image is valid only while its exact owner holds the same arena address.
// It contains live pointers and may only be restored by that owner.
typedef struct {
    Engine state;
    unsigned char bytes[];
} Image;

size_t eq_checkpoint_size(Engine *e) {
    if (!e->alloc.arena || e->head || e->result || e->loading || JS_IsJobPending(e->rt))
        return 0;
    return sizeof(Image) + e->alloc.used;
}

Image *eq_checkpoint(Engine *e) {
    size_t size = eq_checkpoint_size(e);
    if (!size) return NULL;
    Image *i = malloc(size);
    if (!i) return NULL;
    i->state = *e;
    memcpy(i->bytes, e->alloc.arena, e->alloc.used);
    return i;
}

void eq_checkpoint_free(Image *i) { free(i); }

void eq_checkpoint_restore(Engine *e, const Image *i) {
    if (i->state.alloc.arena != e->alloc.arena) abort();
    memcpy(e->alloc.arena, i->bytes, i->state.alloc.used);
    *e = i->state;
    JS_UpdateStackTop(e->rt);
}
