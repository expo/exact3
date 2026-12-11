# Mutable-state `markup="markdown"` passes `exact check --strict` then fails static-web build with opaque emitter jargon

**Status:** Closed
**Systems:** Static web emitter (`web/src/markup-row.rs`)
**Author:** dogfood
**Date:** 2026-12-10
**Resolution:** Replaced opaque `"Row Markdown text is not a row field path..."` jargon for non-loop mutable `markup="markdown"` bindings with plain authoring guidance (`"`markup=\"markdown\"` on static web renders at build time from constant text or a static `data`/baked resource field; it cannot read mutable state"`), covered by `seeded_mutable_markdown_refuses_before_publication`.
**Severity:** P3

### Summary
Reported in `07-markdown-notes.md`:
`text edBody markup="markdown"` (where `edBody` is derived from mutable state) passes `exact check --strict` with zero warnings, then fails `exact --static-web build` with `web.static-required`:
```
Row Markdown text is not a row field path; read an ungated baked resource's list field directly or use constant Markdown
```

### Expected behavior
Rewrite the refusal message in plain authoring terms (for example: "`markup=\"markdown\"` on static web is rendered at build time from constant text or a static `data` field; it cannot read mutable state.") and consider warning in `exact check` when `markup="markdown"` reads mutable state.
