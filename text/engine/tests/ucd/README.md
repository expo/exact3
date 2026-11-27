# Unicode 18.0.0 fixtures

Each subset keeps the first eight data rows and every 500th data row,
numbered from one. BidiTest keeps every 1,000th row instead and retains
the active `@Levels` and `@Reorder` directives. Blank lines, comments and
directives do not count as rows. Data rows omit their explanatory
comments.

The grapheme subset also keeps `÷ 0061 × 0308 ÷`, the line-break subset
keeps `× 000D × 000A ÷`, and the bidi class subset keeps `R EN; 7`.
The bidi character subset begins with paired-bracket cases.

The default tests read only these fixtures. For the `text-unicode-full`
hourly row, set `EXACT_UCD_DIR` to the directory containing the 16 files
listed in [ucd.sha256](../ucd.sha256), using the listed basenames. The
row verifies their SHA-256 digests before running all four conformance
files and the property-table roundtrip.
