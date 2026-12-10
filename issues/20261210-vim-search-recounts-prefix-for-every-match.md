# Searching a Vim line with many matches takes quadratic time

**Open · P2 · terminal Vim**

Reviewed at `c8fd61b7eb`. LLP 1184 covers quadratic work and boundaries.

**Verification** Timed the optimized buffer search on increasing single-line inputs.

Search for `a` on one line consisting entirely of `a`. Inputs of 20,000, 40,000 and 80,000 characters produced the expected hit counts and took about 8, 30 and 116 ms respectively on the same host. Typing with an active search repeats this work.

Finding advances through the remaining bytes, but translating each match to a character column counts the entire preceding prefix again. For N matching characters this revisits N(N−1)/2 prefix bytes. Carry the character offset alongside the byte offset and advance it through each skipped or matched span once. Include multibyte input in the regression. [Match offsets](../apps/vim/src/buffer.rs#L419) · [Refresh after typing](../apps/vim/src/buffer.rs#L156)
