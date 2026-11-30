`strict.txt` holds a relaxed row followed by a strict row, with identities from
`with_draws(0x5eed)`. Each file starts with its path prefixed by `@`. Hexadecimal
tokens use `x` for a repeated byte.

These are the version 4 changes from `version-3.txt` (LLP 1172.026.004.002.003 §15).

- The selector, incarnation, and file names have identical bytes.
- File `0` grows from five to seven units. The root header states version 4 with its
  new header checksum. Bytes 16–56 still hold the store, generation, epoch, next
  number and flags. Bytes 56–136 hold the two 40-byte segment descriptors. Bytes
  136–144 hold the frozen file end, zero here. The run commit moves to bytes
  144–152 and the layout starts at 152. Each root ends in its unit checksum.
- The head adds root generation at 152, synced ends at 160 and 168, and the
  durable generation at 176. Bit 1 of the flags at byte 52 marks a head written
  for a slots barrier. The layout starts at 184. The four heads advertise the
  first root, its witness, the selected root, and the strict group's end at
  unit 7.
- File `l2` keeps its 1 MiB allocation. Its header states version 4, keeps the
  identities at 36 and 52, and moves the engine's epoch, first commit and checksum
  to the segment frame. The segment replicas occupy units 1 and 2, with logical
  offset all ones. Two records begin in unit 3, retaining their logical offsets.
  Units 4 and 5 are the copy's gaps for the segment pair. The record copy begins
  in unit 6. The version, segment fields, and relocated group frames change the
  corresponding header and frame checksums.

`version-3.txt` keeps the earlier fixture bytes. `version-2.txt` keeps the earlier
store with a manifest file. Both opens refuse each by its header version and the
writer leaves the partition untouched.
