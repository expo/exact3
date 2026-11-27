# Unicode normalization data

`normalization.txt` retains the combining class and decomposition fields of
`UnicodeData.txt` with the full composition exclusions from
`DerivedNormalizationProps.txt`. Each row holds the hexadecimal code point,
decimal combining class, mapping kind and hexadecimal decomposition. The
mapping kinds are canonical (`C`), canonical and excluded from composition
(`X`), and compatibility (`K`). The build expands the decompositions and
indexes the composition pairs. Hangul uses the arithmetic specified in UAX #15.

Regenerate from [Unicode 18.0.0](https://www.unicode.org/Public/18.0.0/ucd/)
with `python3 data/extract.py <ucd directory> data/normalization.txt`.
The extractor checks the original input digests before using their rows.
