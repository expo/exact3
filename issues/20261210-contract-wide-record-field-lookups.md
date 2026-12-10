# Wide Contract record constructors and updates repeat quadratic field lookups

**Open · P2 · Contract compiler**

Reviewed at `c8fd61b7eb`. LLP 1184 covers quadratic work and allocation.

**Verification** Compiled records with 64, 128, 256 and 512 fields and traced the name comparisons.

Define a record with 512 numeric fields, construct it with every field named, then update all 512 fields in one `with` expression. The compiler accepted the program. For the update alone the lowerer walks the overrides from the beginning once per declared field. With each field named exactly once that requires 131,328 name comparisons to emit 512 values. The type checker separately searches the shape and the growing list of previously supplied names.

Build a field-to-position index and resolve supplied arguments once per record expression, retaining declaration-order bytecode and duplicate-field diagnostics. The existing linear-chain test varies update depth. Add a work-count assertion that varies field count with a single update. [Bytecode field lookup](../contract/lower/src/expr.rs#L982) · [Type-checker lookups](../contract/types/src/records.rs#L236) · [Shape lookup](../contract/types/src/lib.rs#L278)
