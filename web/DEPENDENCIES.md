# Emitter dependency closure

Measured with `cargo tree -p exact-static-web --edges normal,build --prefix none`.
These are build-tool dependencies. None of them is delivered to the browser.
No `exact-web`, `exact-web-js` or scene crate occurs in the closure.

## Repository crates

| Crate | Why it is present |
|---|---|
| `contract` | Compiler pipeline and source maps. |
| `contract-analyze` | Compiler admission and analysis. |
| `contract-lower` | Checked source lowered to plan rows. |
| `contract-syntax` | Compiler parser and source identities. |
| `contract-types` | Compiler type checking. |
| `exact-canvas` | Runner canvas value vocabulary, carried by the copied runner. |
| `exact-color` | Kernel colour vocabulary. |
| `exact-diag` | Shared findings and source ranges. |
| `exact-forma` | Compiler design-token lowering. |
| `exact-grants` | Runner admission and source declarations. |
| `exact-js-value` | Runner value seam. |
| `exact-kernel` | Settled node/style/prop vocabulary; no layout is exported. |
| `exact-motion` | Kernel and runner motion values. |
| `exact-num` | Shared numeric formatting and parsing. |
| `exact-op` | Shared operation envelope. |
| `exact-plan` | Typed plan rows and encoding for the receipt. |
| `exact-route` | Runner URL matching. |
| `exact-core-engine` (`ssr`) | Build-time settlement and instantiated node identity. |
| `exact-svg-file` | Compiler SVG asset parsing. |
| `exact-svg-filter` | Kernel filter vocabulary. |
| `exact-textflow` | Kernel text-flow vocabulary. |
| `taffy` | Copied kernel layout solver; emitter never calls layout. |

Direct dependencies are `contract`, `exact-diag`, `exact-op`, `exact-kernel`,
`exact-plan`, `exact-route` (canonical URLs), `exact-core-engine`, `serde` (provenance records), `serde_json`
(manifest and envelope data), and `sha2` (input and artifact identities).
The copied compiler and runner account for the remaining repository crates.
`exact-engine-api`, `exact-core-engine` and `exact-engine-slice` are test-only dependencies: they
run the shared counter steps against the engine definition. They add nothing
to the build tool's normal dependency closure or the delivered page.

## Registry crates

The compiler and kernel use CSS parsing and numeric formatting (`cssparser`,
`dtoa`, `dtoa-short`, `libm`, `unicode-linebreak`), retained value storage
(`arcstr`, `triomphe`, `arrayvec`, `smallvec`, `smol_str`, `slotmap`), URL and
locale handling (`url`, `form_urlencoded`, `percent-encoding`, `idna`,
`idna_adapter`, and the ICU crates and their zero-copy storage), serialization
(`serde`, `serde_core`, `serde_derive`, `serde_json`, `itoa`, `memchr`, `zmij`),
and hashing (`sha2`, `digest`, `block-buffer`, `crypto-common`, `generic-array`,
`typenum`, `cpufeatures`, `cfg-if`, `libc`). Build-time schema printers use
`toml`, `toml_datetime`, `toml_parser`, `toml_writer`, `serde_spanned`,
`winnow`, `equivalent` and `indexmap`. Proc macros and their support crates
implement derives and generated typed data. The complete resolved set,
including the platform/ICU support crates, follows:

```text
arcstr v1.2.0
arrayvec v0.7.9
block-buffer v0.10.4
cfg-if v1.0.5
cpufeatures v0.2.17
crypto-common v0.1.7
cssparser v0.37.0
digest v0.10.7
displaydoc v0.2.7
dtoa v1.0.11
dtoa-short v0.3.5
form_urlencoded v1.2.3
generic-array v0.14.7
icu_collections v2.4.0
icu_locale v2.4.0
icu_locale_core v2.4.0
icu_locale_data v2.4.0
icu_locale_fallback v2.4.0
icu_locale_fallback_data v2.4.0
icu_normalizer v2.4.0
icu_normalizer_data v2.4.0
icu_properties v2.4.0
icu_properties_data v2.4.0
icu_provider v2.4.0
idna v1.1.0
idna_adapter v1.2.2
itoa v1.0.19
libc v0.2.191
libm v0.2.16
litemap v0.8.3
memchr v2.8.4
percent-encoding v2.3.2
potential_utf v0.1.6
proc-macro2 v1.0.107
quote v1.0.47
serde v1.0.230
serde_core v1.0.230
serde_derive v1.0.230
serde_json v1.0.157
serde_spanned v1.1.3
sha2 v0.10.9
slotmap v1.1.1
smallvec v1.16.6
smol_str v0.3.7
stable_deref_trait v1.2.1
syn v2.0.119
syn v3.0.10
synstructure v0.14.0
tinystr v0.8.5
toml v1.2.3+spec-1.1.0
toml_datetime v1.1.3+spec-1.1.0
toml_parser v1.1.7+spec-1.1.0
toml_writer v1.2.0+spec-1.1.0
triomphe v0.1.17
typenum v1.20.1
unicode-ident v1.0.27
unicode-linebreak v0.1.5
url v2.5.9
utf8_iter v1.1.0
version_check v0.9.5
winnow v1.0.5
writeable v0.6.4
yoke v0.8.4
yoke-derive v0.8.4
zerofrom v0.1.8
zerofrom-derive v0.1.8
zerotrie v0.2.5
zerovec v0.11.9
zerovec-derive v0.11.7
zmij v1.0.23
```

`brotli`, its allocator/decompressor closure, `tempfile`, and `toml` are also
used as test dependencies. Brotli and tempfile are absent from the emitter's
normal/build closure. Bun supplies the build-time compressor process.
