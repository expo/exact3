# QuickJS-NG 0.10.1

The embedding uses the following files from the v0.10.1 tag archive.
Its SHA-256 is `4e917eea3bb6051a0551fdd3aac45199ff705fa08920c15b824a08c5fbb032e4`. The allocator observation below is the sole patch.

- `LICENSE`
- `builtin-array-fromasync.h`
- `cutils.c`
- `cutils.h`
- `libregexp-opcode.h`
- `libregexp.c`
- `libregexp.h`
- `libunicode-table.h`
- `libunicode.c`
- `libunicode.h`
- `list.h`
- `quickjs-atom.h`
- `quickjs-c-atomics.h`
- `quickjs-opcode.h`
- `quickjs.c`
- `quickjs.h`
- `xsum.c`
- `xsum.h`

`quickjs.c` sets a runtime-owned bit when its existing memory-limit check
refuses calloc, malloc or realloc. `quickjs.h` exposes
`JS_HasHitMemoryLimit`. This lets the host retire the realm even if a
module catches the exception or insufficient memory remains to construct
the error object. Allocation decisions and limits use the upstream code.
