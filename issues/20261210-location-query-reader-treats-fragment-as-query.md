# The public URL query helper reads parameters from a fragment

**Open · P3 · location**

Reviewed at `c8fd61b7eb`. LLP 1184 covers boundaries and asymmetric parsing.

**Verification** Ran the public query helper on a fragment with a question mark.

Call `search_param_url("/doc#tab?sort=recent", "sort")`. It returns `recent`. The URL has no query string, so the helper’s documented result for `sort` is the empty string. The normal router stores the canonical path and query separately from the fragment, but direct callers of the exported URL helper can supply a complete URL.

The helper searches for the first `?` before cutting at `#`. Strip the fragment before identifying the query, as the same crate already does in its redirect resolver. Cover both a question mark inside a fragment and a genuine query followed by a fragment. [Public export](../location/src/lib.rs#L26) · [Query reader](../location/src/url.rs#L132) · [Redirect component order](../location/src/redirect.rs#L113)
