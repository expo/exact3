# Declared operations

LLP 1203.002 §3 uses one closed form and one interpreter across hosts. The
core library has no runtime dependencies.

## Form

The compiler supplies parameter types and a refusal code count to
`form::Builder::new(params, codes)`, calls `push` for each postfix
instruction, and calls `finish` to validate and return the bytes.
`Form::decode(&bytes)` applies the same validation. A form exposes its
`params()`, `codes()` and `instructions()`. Literal text and field lists
borrow their backing storage. Construct a `Fields` view with
`Fields::new(&numbers)` and inspect it with `len()` or `iter()`. Two views
with the same numbers in the same order compare equal.

`Checked::new(bytes: Vec<u8>)` owns the bytes and caches the validated
instructions. It returns the same refusal as `Form::decode` for invalid
bytes. `checked.form()` borrows the cached form without validation or
allocation. Keep a `Checked` when evaluating one form against multiple
inputs.

The table defines the magic, header, tags, layouts and limits. Retired tags
stay reserved. The first eight bytes of the table's SHA-256, interpreted
little-endian, give `form::DIGEST`. Multi-byte scalars are little-endian,
Boolean bytes are zero or one, and text literals contain valid UTF-8. A Set
field list encodes a byte count followed by that many u32 words.
Re-encoding a decoded form reproduces its bytes.
[Operation table](tables/operation.json)

The instruction stack contains Text, Int and Bool values. `Param` fetches
a declared parameter, `Field` fetches a typed field from a bound slot, and
a literal pushes its value. `Bytes` gives the UTF-8 byte length of Text
as an Int. `Eq` and `Ne` compare two values of the same type. The other
comparisons take two Ints. Comparisons consume the left operand first in
stack order. `And` and `Or` consume two Bools and `Not` consumes one.
Comparisons and boolean operations produce a Bool. Both operands of a
binary instruction are evaluated in postfix order.

`Require` consumes a Bool. The first `Key` names slot 0, the next names
slot 1, and so on. Each `Key` consumes one to four key terms in stack
order. A `Set` names at least one field with strictly ascending field
numbers. Its slot must have been bound by a Key of its collection.
The interpreter evaluates every value of a Set, in list order, before it
checks any of the Set's fields against the stored row. It then checks the
fields in list order. All
Key and Field instructions precede the first Set. The stack is empty after
each Require, Key and Set and at the end. Every code is below the
declared code count.

## Form refusals

`Refusal` carries a `Kind` and an optional zero-based instruction index
in `at`. Header errors and trailing bytes have no index. The last
instruction gets the index for a nonempty final stack. Every `Limit`
refusal carries the limit name, observed count and bound. `Refusal`,
`Kind` and `Limit` are exhaustive and implement `Copy`, `Debug` and
`PartialEq`, as do `Instruction`, `Type` and `Compare`.

| Kind | Message |
|---|---|
| `Magic` | Supply an operation form with the expected signature. |
| `Digest` | Rebuild this operation against the current operation table. |
| `Header` | Supply a complete header with known parameter types. |
| `Encoding` | Supply an instruction with a known tag and complete, valid operands. |
| `TrailingBytes` | Remove the data after the declared instructions. |
| `Limit { what, found, bound }` | Reduce the count for `what` from `found` to at most `bound`. |
| `Param` | Declare this parameter before referring to it. |
| `Code` | Declare this refusal code before referring to it. |
| `UnboundSlot` | Read a row into this slot before using it. |
| `Collection` | Set a row through a slot bound to the same collection. |
| `Arity` | Supply at least one key term. |
| `EmptySet` | Name at least one field to set. |
| `FieldOrder` | Name Set fields in strictly ascending order and push their values in that order. |
| `SlotOrder` | Name the next slot in Key order, starting at zero. |
| `ReadAfterSet` | Move all Key and Field instructions before the first Set. |
| `StackUnderflow` | Supply all operands before this instruction. |
| `StackNotEmpty` | Consume every operand by the end of the statement. |
| `Operand { expected, found }` | Supply an operand of type `expected` in place of `found`. |

## Evaluation

`evaluate(form, arguments, reads, out)` returns `Result<Verdict, R::Error>`
and populates the caller-owned `Evaluation`. `Reads` supplies an immutable
snapshot. A row is answered only under its primary key in the terms the
collection declares. Two distinct keys never answer the same row. The same
collection and equal typed terms identify the same row across slots.

A snapshot that can lend text is a borrowed view such as
`impl<'a> Reads<'a> for &'a Store` or a struct of `&'a` references. Use a
small, copyable row handle. On x86-64, `Evaluation<u32>` takes 3,616
bytes and `Evaluation<u64>` takes 3,680 bytes. Make an Evaluation for
each decision or reuse it when the inputs share one lifetime.

Arguments must match the declared number and types. A mismatch returns
`Arguments` before using the snapshot. The first false Require returns
its code. An absent key returns its absent code, and a key outside the
snapshot returns `NotHeld`. Each completed Key call is recorded,
including absent and not-held answers. A Field returns `Stored { slot,
field }` if the snapshot lacks a representable value of the declared
type. A Set returns the same verdict for a destination lacking a
representable value of the proposed type, including an empty optional.
`Fault` means the interpreter met a state its validator excludes. A
caller refuses the operation and reports the fault. Unsuccessful verdicts keep their key reads and have
no changes, including when a Require fails after a Set.

A key read can return an error. On that path `evaluate` returns the
snapshot's error, `verdict()` gives `None`, and `reads()` and
`changes()` are empty. `Evaluation::new()` starts in that same empty
state. Each evaluation replaces prior results. An infallible snapshot
uses `core::convert::Infallible` as its error type.

A device fold can use the key error to request rows on demand. A borrowed
`Value<'a>` must refer to storage already loaded when evaluation starts.
The snapshot answers an unloaded key with an error carrying its collection
and terms. The caller loads and caches the answer with its mutable reader,
then evaluates against the extended snapshot. A form reads at most the
table's `reads` keys, so this takes at most `reads` retries.

A Set compares its proposals with the original snapshot, including
fields named by an earlier Set. The final value for each field wins
across slots for the same key. Changes omit values equal to the snapshot
and rows with no remaining changes. Row order is first Set, and field
order within a row is first naming. A successful evaluation returns
`Changed` for a nonempty change list and `Unchanged` for an empty one.
The caller commits the proposed changes.

`reads()` borrows the ordered records. Each read gives the collection,
key terms and `Held<Option<Row>>` answer. Each change gives the collection,
key and row handle and exposes changed fields in order (`fields()`) or
`(field, before, after)` pairs against the immutable snapshot (`diffs(reads)`).
Decoding, `Checked::form` and evaluation use fixed-capacity storage. The
builder and initial construction of a Checked may allocate.

## Agent footprints, dry-run receipts, probing and delegation (LLP 1213.000)

`Form::bytes()` borrows the validated packet bytes. `Form::footprint()`
returns a `Copy` static `Footprint` (`EffectClass::ReadOnly` or
`EffectClass::Mutating`, deduplicated ascending read and write collections,
key/set counts and domain-separated SHA-256 `form_digest`) with zero
allocations.

`dry_run(form, arguments, reads, out)` runs the interpreter without mutating
storage and streams key reads, field reads, `Set` pre-check old values,
verdict and net changes into a 32-byte `CommitReceipt` without growing
`Evaluation<Row>`. `verify_receipt(form, arguments, reads, expected, out)`
fails closed on TOCTOU drift and clears proposed changes while preserving
`reads()`. `dry_run_authorized` and `probe_affordances` enforce
`DelegationPolicy::allowed_collections` statically before calling `reads`.
`authorize_and_evaluate` enforces `EffectCeiling`, `allowed_collections`,
`CommitReceipt` verification and row/field mutation caps fail-closed before
commit. The `*_with_nonce` variants (`dry_run_with_nonce`,
`dry_run_authorized_with_nonce`, `verify_receipt_with_nonce`,
`probe_affordances_with_nonce`, `authorize_and_evaluate_with_nonce`, LLP
1216.000 D1) optionally mix a domain-separated 64-bit monotonic snapshot nonce
into `CommitReceipt` for O(1) unbounded A-B-A replay protection while
preserving identical `LLP 1213.000` digests when `snapshot_nonce` is `None`.

Evaluation reaches each instruction at most once and calls the snapshot
at most once per Key, Field and named Set field. The table bounds rows,
terms and proposals. Each Set compares its key against at most seven
earlier row groups, and each proposal checks at most 63 earlier candidate
positions. Text equality can inspect the bytes of its operands.

## Provisional web ABI

The standalone Wasm module exports memory and `operation_decide(session,
form_len, arg_count, text_len)`. Each decision decodes the supplied form.
The module has one 65,536-byte frame per instance. It reuses the frame
without clearing it. A decision entered from one of its imports answers
invalid without calling an import.

All imports are synchronous and use the `operation` namespace. The host
fills the supplied input prefix during `input(session, pointer, size)`.
The prefix contains the form, padding to eight bytes, the argument
records and their text pool. `text_len` gives the pool's byte count.

A value record is 16 little-endian bytes. It contains a u32 tag (1 Text,
2 Int, 3 Bool), a u32 text byte count, and a u64 payload. Integer
payloads carry signed bits. Boolean payloads carry 0 or 1. Both use a
zero byte count. Argument text payloads give offsets in the text pool.
Text in records emitted by the module carries a pointer into its
memory. A JavaScript host must decode text with
`new TextDecoder('utf-8', {ignoreBOM: true})` to preserve a leading U+FEFF.

- `key(session, collection, values, count)` returns a row token, 0 for
  absent or all ones for not held. A row has one key in the collection's
  declared primary-key terms. Within the collection, the same key
  returns the same token and distinct keys never return the same row.
- `field(session, collection, row, field, result, free, capacity)` writes
  one stored-value record or leaves it invalid. For text, write UTF-8
  starting at `free` and put its byte length and a zero payload in the
  Text record. If the length exceeds `capacity`, report that length
  without writing the text. Text written into the frame stays live
  until the decision ends. The next request offers the remaining space.
- `record_read(session, collection, values, count, token)` emits each
  key read using the same token convention.
- `record_change(session, collection, row, field, value)` emits each net
  field change grouped by row and in field order.

Imports return normally and write only the ranges offered for their call.
Each record passed to an import lasts for that import. The host copies
the record and any text it needs before the import returns.

The verdict is a u64. The low byte gives the status.

| Status | Meaning | Detail |
|---|---|---|
| 0 | Changed | |
| 1 | Unchanged | |
| 2 | Refused | Code in bits 32–63 |
| 3 | NotHeld | |
| 4 | Arguments | |
| 5 | Stored | Slot in bits 8–15 and field in bits 32–63 |
| 6 | Invalid form, frame lengths or nested call | |
| 7 | Fault | |
| 8 | Cannot predict because stored text exceeds the frame | |

Status 8 emits the completed reads and no changes. The host shows the
write pending. The module has no allocation entry point and traps on
an allocation request.
