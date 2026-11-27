#include <stddef.h>

typedef union Block Block;
union Block {
    max_align_t align;
    struct {
        size_t size;
        Block *next;
    } header;
};

typedef struct {
    size_t limit, live, peak, used;
    JSRuntime *rt;
    unsigned char *arena;
    Block *free;
    int refused;
} Allocator;

static size_t aligned_size(size_t size) {
    size_t align = _Alignof(Block);
    if (size > SIZE_MAX - sizeof(Block) - align) return 0;
    return (size + align - 1) & ~(align - 1);
}

static void refuse(Allocator *a) {
    a->refused = 1;
    if (a->rt) JS_MarkMemoryLimit(a->rt);
}

static void *allocate(void *opaque, size_t size) {
    Allocator *a = opaque;
    size_t rounded = aligned_size(size);
    if (!rounded || sizeof(Block) + rounded > a->limit - a->live) goto refuse;
    Block *b;
    if (!a->arena) {
        b = malloc(sizeof(Block) + rounded);
        if (!b) goto refuse;
        b->header.size = rounded;
    } else {
        Block **link = &a->free;
        while (*link && (*link)->header.size < rounded) link = &(*link)->header.next;
        if (*link) {
            b = *link;
            if (b->header.size > rounded + sizeof(Block)) {
                Block *rest = (Block *)((unsigned char *)(b + 1) + rounded);
                rest->header.size = b->header.size - rounded - sizeof(Block);
                rest->header.next = b->header.next;
                *link = rest;
                b->header.size = rounded;
            } else {
                *link = b->header.next;
            }
        } else {
            size_t total = sizeof(Block) + rounded;
            if (total > a->limit - a->used) goto refuse;
            b = (Block *)(a->arena + a->used);
            b->header.size = rounded;
            a->used += total;
        }
        b->header.next = NULL;
    }
    a->live += sizeof(Block) + b->header.size;
    if (a->live > a->peak) a->peak = a->live;
    return b + 1;
refuse:
    refuse(a);
    return NULL;
}

static void deallocate(void *opaque, void *p) {
    if (!p) return;
    Allocator *a = opaque;
    Block *b = (Block *)p - 1;
    a->live -= sizeof(Block) + b->header.size;
    if (!a->arena) {
        free(b);
        return;
    }
    Block **link = &a->free;
    Block *prev = NULL;
    while (*link && (uintptr_t)*link < (uintptr_t)b) {
        prev = *link;
        link = &prev->header.next;
    }
    b->header.next = *link;
    *link = b;
    Block *next = b->header.next;
    if (next && (unsigned char *)(b + 1) + b->header.size == (unsigned char *)next) {
        b->header.size += sizeof(Block) + next->header.size;
        b->header.next = next->header.next;
    }
    if (prev && (unsigned char *)(prev + 1) + prev->header.size == (unsigned char *)b) {
        prev->header.size += sizeof(Block) + b->header.size;
        prev->header.next = b->header.next;
    }
}

static size_t allocation_size(const void *p) {
    return ((const Block *)p - 1)->header.size;
}

static void *allocate_zeroed(void *opaque, size_t count, size_t size) {
    if (size && count > SIZE_MAX / size) {
        refuse(opaque);
        return NULL;
    }
    size_t total = count * size;
    void *p = allocate(opaque, total);
    if (p) memset(p, 0, total);
    return p;
}

static void *reallocate(void *opaque, void *p, size_t size) {
    if (!p) return allocate(opaque, size);
    if (!size) {
        deallocate(opaque, p);
        return NULL;
    }
    size_t previous = allocation_size(p);
    if (size <= previous) return p;
    void *new = allocate(opaque, size);
    if (new) {
        memcpy(new, p, previous);
        deallocate(opaque, p);
    }
    return new;
}

static const JSMallocFunctions allocator = {
    allocate_zeroed, allocate, deallocate, reallocate, allocation_size
};
