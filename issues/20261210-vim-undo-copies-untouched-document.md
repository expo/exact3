# Each Vim edit retains a copy of the entire document

**Open · P2 · terminal Vim**

Reviewed at `c8fd61b7eb`. LLP 1184 covers allocation and unbounded growth with input size.

**Verification** Ran 128 one-byte edits on a two-line document.

Create a buffer with a 1 MiB first line and a one-character second line. Insert 128 single characters into the second line. The optimized Linux probe used 135,388 KiB of resident memory. Each undo entry owns a separate copy of the untouched 1 MiB line, giving at least 128 MiB of duplicated text before counting the buffer and allocations.

The 256-entry ceiling bounds the number of snapshots. Its byte cost still scales with document size times edit count, and each keystroke copies the document synchronously. Share unchanged lines or store edit deltas. A regression can count copied bytes while editing a short line next to a large untouched one. [Snapshot construction](../apps/vim/src/buffer.rs#L131) · [Insert path](../apps/vim/src/buffer.rs#L150)
