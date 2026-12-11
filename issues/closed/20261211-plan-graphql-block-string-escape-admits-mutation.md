# `is_readonly_graphql_document` misparses `\\"""` in block strings, admitting `mutation` operations

**Status:** Closed
**Systems:** Plan launch set and GraphQL read-only gate (`plan/src/launch_set.rs`, `engine/core-data/src/lib.rs`, `contract/lower/src/resource_args.rs`)
**Author:** audit
**Date:** 2026-12-11
**Resolution:** Updated block-string scanning in `is_readonly_graphql_document` to follow GraphQL Spec (October 2021 §2.9.4): treat `\"""` as the sole escape sequence without backslash-parity counting, so `\\"""` stays inside the block string and cannot hide a top-level `mutation` or `subscription`.
**Severity:** P1
**Related:** LLP 1184 (Trust boundaries, Escaping, Spec mismatch), LLP 1240.002 D2

Verification: verified by running at `72b1785593` (audited at `6de1dc0c0c`).

`plan::launch_set::is_readonly_graphql_document` (`plan/src/launch_set.rs:633-658`), called by `LaunchSet::derive`, `engine/core-data/src/lib.rs:326,332`, and `contract/lower/src/resource_args.rs:122,129`, counts consecutive preceding backslashes (`bs % 2 == 1` at line 645) to decide whether `"""` closes a GraphQL block string.

Per the GraphQL Spec (October 2021 §2.9.4), `\"""` is the only escape sequence in a block string and `\` does not escape `\`. A compliant server parses `\\"""` as a literal `\` followed by an escaped `\"""` (remaining inside the block string), whereas `is_readonly_graphql_document` closes the block string prematurely and mis-synchronizes the rest of the document.

### Reachable trigger
Pass the spec-valid GraphQL document below to `is_readonly_graphql_document` (or through a Contract resource query lowered via `LaunchSet::derive`):

```graphql
query Q { f(a: """\\""" ) } """ ) }
mutation M { deleteAll }
# """
```

### Actual vs. expected
- **Actual:** `is_readonly_graphql_document` closes the block string at `\\"""`, opens a bogus block string at the real closing `"""`, skips `mutation M { deleteAll }` up to `# """`, and returns `true`, admitting a document containing a top-level `mutation`.
- **Expected:** Treat `"""` inside a block string as escaped whenever immediately preceded by `\` (regardless of preceding backslash parity) and never allow `#` comments to close block strings, or parse with a spec-compliant GraphQL lexer so any top-level `mutation` or `subscription` is rejected.
