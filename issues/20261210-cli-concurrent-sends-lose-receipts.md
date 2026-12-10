# Concurrent feedback sends can lose receipts or leave unreadable JSON

**Open · P2 · CLI**

Reviewed at `c8fd61b7eb`. LLP 1184 covers check then act and halfway failure.

**Verification** Ran two exact CLI processes against a local collector with synchronized responses.

Start with 12,000 valid records in `.exact3/feedback/sent.json`. Send two distinct staged diaries from separate CLI processes and have the local collector acknowledge both together. Both commands reported `sent: true`. With equal-length IDs `left` and `east`, the file contained only 12,001 records and the `east` receipt was missing. With `left` and `right`, the resulting file failed JSON decoding with trailing data.

Each process reads the old array, appends in memory and truncates and rewrites the same file. A later receipt lookup can no longer find an acknowledged send. Serialize the update or use independent per-receipt records, and publish each completed write atomically. Exercise concurrent sends and read the complete ledger afterward. [Read and append](../cli/src/ops/feedback/mod.rs#L972) · [Overwrite](../cli/src/ops/feedback/mod.rs#L987) · [Receipt lookup](../cli/src/ops/feedback/mod.rs#L1001)
