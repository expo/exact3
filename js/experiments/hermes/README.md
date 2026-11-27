# Moving records between Rust and Hermes: measurements and engine patches

An exploration, not a product path. Nothing here is built by the workspace or
the gate, and the engine itself is not vendored: the patches apply to a
fetched source tree.

## The engine

The product links the prebuilt bundle `hermes-lean-sys` pins
(`RELEASE_TAG = "hermes-vanilla-d412d3bd8512-v6"`). Its receipt names the
upstream source: `facebook/hermes` commit
`d412d3bd851278712c20cca25d094e32641a0465` (tag `hermes-v260318099.0.4`,
HBC 99, release 1.0.0), built with:

```text
-DHERMESVM_EXCEPTION_ON_OOM=true -DHERMES_ENABLE_RTTI=true
-DHERMES_ENABLE_DEBUGGER=false -DHERMES_BUILD_SHARED_JSI=false
-DHERMES_ENABLE_TEST_SUITE=false -DHERMES_ENABLE_INTL=false
-DHERMES_UNICODE_LITE=false -DHERMES_USE_STATIC_ICU=true
-DCMAKE_BUILD_TYPE=Release -DHERMES_BUILD_APPLE_FRAMEWORK=false
-DCMAKE_POSITION_INDEPENDENT_CODE=ON
```

Build it from source the same way (x86-64 Linux, CMake 3.28, Ninja, GCC 13,
static ICU 74):

```sh
src=$TMPDIR/hermes-src
git init -q "$src" && cd "$src"
git remote add origin https://github.com/facebook/hermes.git
git fetch --filter=blob:none origin d412d3bd851278712c20cca25d094e32641a0465
git checkout -q FETCH_HEAD
mkdir ../build && cd ../build
cmake -G Ninja "$src" <the flags above>
ninja lib/libhermesvm_a.a jsi/libjsi.a bin/hermesc \
  external/boost/boost_1_86_0/libs/context/libboost_context.a
```

What differs from the bundle: the bundle's objects say GCC 12.2 (Debian 12);
this build used GCC 13.3. The bundle ships its own filtered ICU 74 archives;
this build linked the system's static ICU 74 (same version, unfiltered data),
so a linked binary is larger unless it is linked against the bundle's ICU
archives, as `bench/sizeprobe.cc` is. `hermesc` from both emits identical
bytecode for the J2 scripts.

## The patches

Apply in order to the tree above, then build as above.

- `patches/0001-columns-create-and-read.patch` (a, b): `hermes_columns.h`
  declares `createObjects` (host columns to an array of ordinary objects in one
  call) and `readObjects` (an array of objects to host columns in one call,
  by slot when an object has the shape's hidden class, by ordinary lookup when
  not, a `TypeError` naming row and field on a wrong kind).
  `hermes_columns.inc` implements them inside `hermes.cpp`'s translation unit,
  which the patch includes at its end.
- `patches/0002-shared-strings.patch` (c): `shareEqualStrings` makes a string
  equal to the previous row's in its column the same string value, and a
  `StringSink` with `rows` returns a run of identical strings as one value and
  a row index per row.
- `patches/seed-reverse-order.patch`: a seeded mutation, applied on top of
  0001 only to see the check fail: the shape's properties are defined in
  reverse order. `j2x verify` refuses it (9 of its 20 checks fail; `results/verify-seeded.txt`).

## The harness

`bench/j2x.cc` runs J2 (LLP 1189) over every scheme: host columns in, rows
the module built out, and the full transform, at 512 and 4,096 rows, for J2's
six-field record and a wide record of 26 leaves with two nested records.
Each sample is the eleventh call in a fresh runtime, after a full collection,
and every result is compared with the expected columns outside the timer.

```sh
bench/build-all.sh <out> <bundle dir> <source> <its build> <patched source> <its build>
python3 bench/run.py <cpu> 11 <out> > matrix.txt
<out>/j2x-cols verify   # the patched engine beside script; exits 1 on a failure
```

`bench/build-all.sh` builds `j2x-pre` (the prebuilt bundle), `j2x-base`
(the source build, to separate compiler from patch), `j2x-cols` (patched,
`-DHERMES_COLUMNS`) and `j2x-abi` (the C interface, `-DHERMES_ABI`, which
needs `ninja API/hermes_abi/libhermesabi.a` in the unpatched build), and the
two scripts compiled with `hermesc -O`, as the product ships them.

## The Rust driver

`rust/j2rs.rs` runs the same legs with the columns in Rust memory: Rust owns
every column (`Vec<f64>`, and `Vec<u8>` with `Vec<u32>` offsets), hands
`rust/shim.cc` pointers, and receives rows back into its own vectors. Buffers
the engine holds over Rust memory keep an `Arc` alive and release it from the
`MutableBuffer` destructor; the driver asserts the count returns to one when
the runtime closes. `rust/build.sh` compiles the shim and links the driver
with `rustc` alone (no Cargo package).

```sh
rust/build.sh <out>/j2rs-pre "-I <bundle>/include" "<bundle>/lib/libhermesvm_a.a <bundle>/lib/libjsi.a ..." ""
<out>/j2rs-pre <out>/j2x-j2.hbc j2 4096 3 jsi
```
