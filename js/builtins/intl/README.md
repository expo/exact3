# Internationalisation

The VM selects this provider with the bytecode's Intl unit bit. Link
`EN` for English or `EN_AND_GB` for English and British English.
The session supplies the default locale, time zone and clock.
An encoded image records the identity of the data the provider uses.

`data/sources.tsv` lists upstream versions, files and SHA-256 digests.
Place those files under one directory and run `python3 extract.py DIRECTORY`
from this crate to regenerate the slices; `--check` regenerates them in memory
and refuses any that differ from `data/slices.tsv`. Zones are compiled with
`zic` and kept in a normalised encoding: the offset from each instant where it
changes and the rule for later years, with the transitions that rule
reproduces dropped, so neither the compiler's type numbering nor how many
years it writes out (`-b slim` or `-b fat`) reaches the slice. A Link named in
`zone.tab` keeps its own name. The build checks every checked-in slice against
`data/slices.tsv` and reuses the existing pinned grapheme table.

The session's own zone is not limited to the slice: the host supplies its
rules in `SessionInputs::time_zone_rules`, in the zone encoding above
(`zone_rules` returns a slice zone's).

The size probes under `js/bench` run bytecode the build compiles, with the
unit mask the compiler selects: a program that reads `globalThis.Intl` with
English and with both locale slices, and one that reaches no unit. The
bytecode verifies and runs without a parser or compiler in the executable.

```sh
cargo build --manifest-path js/Cargo.toml --profile web -p exact-js-bench \
  --bin intl_core_probe --bin intl_en_probe --bin intl_gb_probe
js/target/web/intl_core_probe
js/target/web/intl_en_probe
js/target/web/intl_gb_probe
```

Use the same profile for the arm64 target. To attribute compiled bytes,
build with `CARGO_PROFILE_WEB_STRIP=false`, inspect symbols with
`llvm-nm --print-size --demangle`, and strip copies of the binaries to
measure the shipped size. Compare loadable segment lengths when the file
size includes alignment padding.
