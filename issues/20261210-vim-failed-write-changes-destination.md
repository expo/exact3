# A failed alternate write redirects later Vim saves

**Open · P2 · terminal Vim**

Reviewed at `c8fd61b7eb`. LLP 1184 covers halfway failure and the second call.

**Verification** Ran two saves through the editor buffer.

Open an existing file, edit it and run `:w missing-directory/out`. After that write fails, run `:w` with no argument. Both writes returned the same missing-directory error. The buffer now names `missing-directory/out`, and the edit is still absent from the original file.

`Buffer::save` assigns the alternate path before performing file I/O. Preserve the current path when the write fails. A regression should assert the original buffer name and verify the bytes subsequently written by an ordinary `:w`. [Write command](../apps/vim/src/lib.rs#L393) · [Destination assignment and write](../apps/vim/src/buffer.rs#L82)
