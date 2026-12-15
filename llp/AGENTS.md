# The design record

- Each file is one LLP: `NNNN[.NNN…]-slug.type.md`, where the type is `rfc`, `spec`, `research`, `plan`, `principle` or `explainer`. Each keeps the number it was first written under, so a citation in copied code resolves here.
- `0000-exact3.explainer.md` is the map, and every file here has a row in it. Add a row with each new file, and move it to the published table when a full text replaces a stub.
- Every number that code or an LLP cites has a file here, in full or as a stub. A stub has a title, a sentence or two on what the number names, and the status "Stub; public text pending". Cite it by number; do not rely on content it does not have. Code under `vendor/` is another project's and may cite that project's own record; those numbers need no file here.
- Properties keep their ids (E1, P9, A4, V3) and steps keep their numbers, because code and siblings cite them. Withdraw a property in place; never renumber.
- A design states what holds and why, and the measure that settles it, with a number and its method. It names no people, records no history and no reviews, compares with no other framework and links to nothing private.
- Change an LLP in the same change as the code it governs.

## The header

`exact governs <path>` reads it (LLP 1172.025 B3), without a Markdown library, so keep to this form; a test refuses any other.

- The header is the bold-label lines between the title (`# LLP <number>: <title>`) and the first `## ` heading. The labels are `Type`, `Status`, `Systems`, `Related`, `Scope`, `Source`, `Governs`, `Supersedes` and `Superseded by`, each at most once. A header line that begins `**` is a label line: `**Label:** value`, the colon inside the bold. A stub's status begins `Stub`.
- `**Governs:**` lists the paths the document decides, from the repository's root, each in backticks, separated by commas: a file (`Cargo.toml`), or a directory and everything under it (`kernel/`). No globs. Each must match a tracked file. The nearest pattern governs first; several documents may govern one path.
- `**Supersedes:** LLP <number>` and `**Superseded by:** LLP <number>`: both documents state it, each naming the other.
- Properties, when the document states any, are its first section, directly after the header, and hold only this table:

  ```
  ## Properties

  | Id | Statement | Check | Status |
  |---|---|---|---|
  | `1172.005/retired-owner` | Retirement is final … (E11). | `cargo test -p exact-model retirement_survives_ancestor_lifecycle` | holds |
  ```

  - The id is `<number>/<slug>`, the slug in lowercase, digits and `-`. The number makes it unique in the record and finds its document; the slug says what it is and never changes. An id is never reused.
  - The statement is the document's own, one sentence naming the property it comes from (E11, §3); add no property the text does not state. No `|` in a cell.
  - Put the check in one pair of backticks. Join required commands with ` && ` inside that span. Keep measurements and qualifications in the body. A `cargo test` must run at least one `#[test]` function of the targets it builds, read as the harness reads it: a test's name is its module path and function (`trial::comparison`), a filter before or after `--` selects the names that contain it, and under `--exact` only the name it equals. `—` only while the status is `unmeasured`.
  - The status is `holds` (the check passes), `fails` (it does not, and the document says so) or `unmeasured`.
  - A stub states no properties.

Run `cargo test -p exact-governs --test record` to check the record, ownership
and Cargo selectors. This checks that a test exists. Run the named check to
establish its result. A partial result leaves the full claim `unmeasured`.
