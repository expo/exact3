# Unicode normalization data

`normalization.txt` retains the combining class and decomposition fields of
`UnicodeData.txt` with the full composition exclusions from
`DerivedNormalizationProps.txt`. Each row holds the hexadecimal code point,
decimal combining class, mapping kind and hexadecimal decomposition. The
mapping kinds are canonical (`C`), canonical and excluded from composition
(`X`), and compatibility (`K`). The build expands the decompositions, derives
each code point's quick-check answers, and writes a two-level trie, its rows,
a UTF-16 pool and the composition pairs, 80,936 bytes in all (`src/lib.rs`
states the layout). Hangul uses the arithmetic specified in UAX #15.

`NormalizationTest-part0.txt` is the first part of the conformance file, which
the default tests read. With `EXACT_UCD_DIR` naming the directory of the
Unicode 18.0.0 files, `cargo test --manifest-path js/Cargo.toml -p exact-js-normalize unicode_full --
--ignored` checks every line of `NormalizationTest.txt` in all four forms and
the derived quick-check answers against `DerivedNormalizationProps.txt`; the
conformance file's digest is in `pin.rs`.

Regenerate from [Unicode 18.0.0](https://www.unicode.org/Public/18.0.0/ucd/)
with `python3 data/extract.py <ucd directory> data/normalization.txt`.
The extractor checks the original input digests before using their rows.
