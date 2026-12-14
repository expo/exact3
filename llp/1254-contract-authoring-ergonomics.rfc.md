# LLP 1254: Contract Authoring Ergonomics — Expression `if`, Lexer Line Continuations, and Termination Remedies

**Type:** RFC
**Status:** Revised after Panel Pass 1, 2026-12-11
**Scope:** Address the authoring-ergonomics friction points surfaced by `apps/fieldbook/app.contract` (`LLP 1248`) while preserving Contract's single-spelling discipline (`LLP 1172.013` E2), Chrome CSS parity (`LLP 1177.020`), and zero-runtime-cost lowering (`P18`).
**Systems:** `contract/syntax/`, `contract/lower/`, `apps/fieldbook/`
**Governs:** `apps/fieldbook/`, `host/macos/tests/fieldbook.rs`
**Related:** LLP 0000, LLP 1172 (P11, P13, P15, P17, P18), LLP 1172.013, LLP 1177.020, LLP 1217.000, LLP 1234, LLP 1248, LLP 1249, LLP 1254.000, LLP 1254.001

## Summary

Panel review of the six `apps/fieldbook` authoring papercuts separated real language/tooling gaps from existing features that only lacked discoverability:

| Papercut | Panel Verdict | Resolution |
|---|---|---|
| 1. No `if`/`elif`/`else` in `fn` bodies | **Real gap (5/5 agreed)** | Implement in `LLP 1254.000` D1: indented `if`/`elif`/`else` in `fn` bodies desugaring to `Expr::Ternary` + `Expr::Let`. |
| 2. Line-continuation after binary ops | **Real gap — fix in lexer (4/5 agreed)** | Implement in `LLP 1254.000` D2: lexer-level trailing-operator continuation (`||`, `&&`, `??`, `+`, `-`, `*`, `/`, `==`, `!=`, `<=`, `>=`) amending `LLP 1217.000` D1. |
| 3. Top-level `const` | **Unify with `data` (`LLP 1234`)** | Defer to `LLP 1254.001` D1: inline initializer on `data` (`data NAME: T = expr`) using `static_data`'s single root derive rather than duplicating zero-arg `fn`s. |
| 4. Inline style verbosity & `border-box` | **Already solved (`style`, `theme:`); `LLP 1177.020` owns reset** | Drop language change. Refactor `apps/fieldbook` with `style` and `theme:` tokens. |
| 5. Dynamic SVG icon selection | **Hoist `if`/`elif` outside `<svg>` (no enum gate)** | Scope in `LLP 1254.001` D2: distribute `<svg>` over non-constant conditional children in `contract/lower/src/svg.rs` with bounded arm expansion and zero host/baker changes. |
| 6. Noisy `lower-termination-bound` on `state` arrays | **`T[N]` already exists!** | Implement in `LLP 1254.000` D3: update `termination/warnings.rs` to recommend `state name: T[N] = …` when the unbounded input is a state slot. Fieldbook uses a paged resource for the library and a single optional draft for edits. |

## Fieldbook on macOS

Fieldbook uses the macOS worker in LLP 1252. Each window owns a draft, a
query and a selected note ID. The worker answers `listNotes` with at most 40
summaries and one full note. Pinned notes come first, then the most recently
saved notes. Search includes the full title, body and tags, including text
outside the 85-character summary. A page bounds scene work independently of
how many notes are saved. A worker keeps a per-window index in memory.
The lock file carries the last changed ID and its generation. A worker
one change behind can read just that file. It rebuilds the index on first
read, after a gap or when the hint is missing. A writer checks the actual
note on disk before every update or deletion.

The selected note feeds the TypeScript `writingStats` resource. It counts
characters and whitespace-delimited words in the full body and estimates
reading time at 200 words per minute, rounded up to a minute. Search, row
summaries and writing counts use the caption for inline PNG and JPEG data
URLs. The saved note keeps the original Markdown. Preview uses the same
text area read-only, so it can display the entire note with its pictures
(LLP 1253.000 D6). A stats failure leaves the editor and native storage
available.

New Note creates a saved note. Each edit checkpoints the draft on the
window's worker. Once per second the existing timer saves dirty notes or
checks the generation for changes in another window. Save (⌘S) requests
an immediate write. A save receipt carries the ID and revision. It clears
only the submitted edits. Later typing remains in the editor for the next
save. Keeping the editor keyed to the same ID across live reads preserves
its native undo history.

On a conflict, automatic writes stop. Duplicate (⌘D) saves a fresh copy.
Revert discards the local checkpoint and reloads the saved note unless
typing continued while the discard was pending. Delete captures the ID and
revision at confirmation prompt time, so a refresh cannot redirect it to
another note. Selection changes are disabled while an edit is pending.
New Window (⇧⌘N) opens the same library with an independent selection. Reload (⌘R) refreshes it.

Each window holds an exclusive lock on a separate draft slot. A new worker
checks unlocked slots and recovers abandoned drafts into the inbox under
fresh IDs. It never overwrites existing notes during recovery. Publication
renames the prepared draft into the note file in one step. If a newer
checkpoint exists, publication uses a separate staging file and leaves
that checkpoint intact. A failed checkpoint stays in the window worker
until a retry succeeds, another edit replaces it or the user discards it.
Save retries that checkpoint before comparing the draft to the submitted
text. If the journal remains unwritable, Save fails and the draft stays
in the editor.

The app's Application Support directory contains a `library` folder. Each
`<id>.note` file encodes the Contract `Note` record in plan value format.
A writer locks the directory's `library.lock`, checks the note revision and
reserves the next generation before publishing a replacement file or
deleting a note. The generation is also the ID for a newly created note.
A stale save or delete fails, so another window cannot overwrite a newer
edit or resurrect a deleted note. A malformed library fails to load and
stays on disk for recovery.

`cargo test -p exact-macos --test fieldbook` runs the compiled Contract
through two engine sessions and exercises a 1,000-note library. Add
`-- --include-ignored` to exercise 10,000 files, page in both directions,
search the end of a long note, edit it and check the full saved body.
