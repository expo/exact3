# `check_shape_cycles` runs before `tagged_enums::declare`, breaking `type`/`shape` fields referencing declared enums

**Status:** Closed
**Systems:** Contract type checker (`contract/types/src/lib.rs`, `contract/types/src/checks.rs`, `contract/types/src/bounds.rs`)
**Author:** audit
**Date:** 2026-12-11
**Resolution:** Pre-registered declared `enum` names via `tagged_enums::register_names` before `check_shape_cycles` in `contract/types/src/lib.rs` and `contract/types/src/tagged_enums.rs` so `type`/`shape` fields can reference declared enums while retaining mutual cycle checks, covered by `type_record_fields_can_reference_declared_enums`.
**Severity:** P1
**Related:** LLP 1184 (Pass ordering, Closed vocabularies), LLP 1196 D2b, LLP 1248 D1

Verification: verified by running at `72b1785593` (audited at `6de1dc0c0c`).

`check_declarations` in `contract/types/src/lib.rs:1197-1198` invokes `check_shape_cycles(file, &shapes)?` (line 1197) before `tagged_enums::declare` (line 1198). Inside `check_shape_cycles` (`contract/types/src/checks.rs:317`, `contract/types/src/bounds.rs:52-60`), `shapes.resolve(leaf)?` runs while `shapes.tagged_enums` is still empty. (`tagged_enums::check_cycles` at `tagged_enums.rs:65-72` already handles mutual `Shape <-> Enum` cycles.)

### Reachable trigger
Run `contract check` or `exact check` on a file declaring an `enum` used in a `type` record field:

```contract
enum Status = Ready | Failed(msg: string)
type Job = { id: string, status: Status }
component App:
  state j = Job(id="1", status=Status.Ready)
  view:
    text j.id
```

### Actual vs. expected
- **Actual:** Fails with `[type-unknown] unknown type \`Status\``.
- **Expected:** Pre-register declared enum names (or run `tagged_enums::declare` / non-resolving cycle checks before resolution) so `type` and `shape` records can contain declared `enum` fields.
