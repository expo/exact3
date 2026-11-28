This format 2 partition holds a relaxed row followed by a strict row. Each file's
path follows `@`. The hexadecimal byte tokens use `x` for a repeated byte.
These bytes may change until a platform enters stage 2 under LLP 1172.026.004.002 P2.

The identities come from the test's stated sequence (`with_draws(0x5eed)`), so the
bytes repeat. Slice 2 of LLP 1172.026.004.002.001 regenerated the fixture once. Against
the fixture it replaced, byte by byte:

- Names. The directory is the random store identity's 32 hex digits, not the incarnation
  `…0b`. The live log is `l2`, not `l2-1`: no version serial. The manifest is `m2`,
  numbered by the generation of the root that first names it, not `m3`.
- `selector`, 64 bytes. 32..48 hold the store identity in place of the incarnation; the
  epoch at 48..56 is gone; the backend moves from 56 to 48; 52..60 are zero; 60..64 are a
  CRC-32, not a CRC-32C.
- `0`, five units in place of four: three roots, then two heads, no slot tied to a
  generation's parity. Every unit ends in a CRC-32 in place of a CRC-32C. A root holds the store identity at 16..32, its generation
  at 32..40, then the epoch (40..48), a 4-byte manifest number (48..52) and flags (52..56)
  in place of an 8-byte manifest number, the manifest's identity (56..64), the two log
  numbers (64..72), the two logs' identities (72..88) in place of their versions, and the
  commit (88..96); the synced ends leave the root. A head repeats the root's 96 bytes under
  its own generation, then the root's generation (96..104) and each log's synced end
  (104..120). The layout follows at 96 in a root, as before, and at 120 in a head.
- `m2`, 212 bytes in place of 184: the engine's slot, then the store identity (184..200),
  the manifest's own identity (200..208) and a CRC-32 of the rest (208..212).
- `l2`, allocated to 1 MiB. Its first unit holds the store identity at 36..52 and the
  file's identity at 52..60 in place of incarnation, number and version (36..64), is zero
  to 4092, and ends in a CRC-32. Each frame header is 64 bytes in place of 32: its tag
  (0..8), the store (8..24), the file (24..32), the session (32..40), the origin (40..48),
  the logical offset (48..56), the data's length (56..60) and a CRC-32 over the header's
  first 60 bytes and the data (60..64); the identity is written, not only summed.

Slice 3 of the same document regenerated it once more. Creation's last step writes a root
recording that the selector is durable, at generation 2, with its first head: `0` holds
that root and head beside creation's. Nothing else is renamed or staged, so no name
changes; the logs, the manifest and the selector are as before.

Slice 4 regenerated it once more: creation runs in the steps of §5. The first log is made
before the manifest, so the identities are drawn in another order and the log's file
identity, and with it every frame, differs. The manifest is `m1`, numbered by the root of
generation 1 that creation writes, without `selected`, beside its first head; the root
recording the selector is generation 2. `0` holds those two roots in slots 0 and 1, and
in its head slots the later head the strict commit wrote and the first head of
generation 2. The selector is unchanged.

A run file's identity in its header and in the root's 28-byte run-file entries, and a
part's leaf entries with their blocks' CRC-32C (LLP 1172.026.004.002.001 §5), leave these
bytes unchanged: the partition holds no run file, and the root's run-file list is empty.

Slice 3 of LLP 1172.026.004.002.003 regenerated it once more: the root carries the next file
number and no manifest file exists. Against the fixture it replaced, byte by byte:

- `m1` is gone, and no other name changes.
- `selector` is unchanged.
- `l2`: its header states version 3 at byte 8, so its header checksum (12..16) and the
  unit's CRC-32 (4092..4096) change. Every frame is as before: the identities are drawn in
  the same order up to the log's.
- `0`: each unit's header states version 3 at byte 8, with its checksum at 12..16. A root
  holds, after the epoch (40..48), the next file number (48..52, here 3) where the
  manifest's number was, then the flags (52..56); the manifest's 8-byte identity is gone,
  so the two log numbers move to 56..64, their identities to 64..80 and the commit to
  80..88. A head puts the root's generation at 88..96 and each log's synced end at
  96..112. The layout follows at 88 in a root and at 112 in a head, eight bytes earlier;
  each unit's CRC-32 (its last four bytes) changes.

`version-2.txt` keeps the bytes this fixture held before, written by the code of header
version 2 with its manifest file: an open refuses it as `UnsupportedFormat { version: 2 }`
and writes nothing.
