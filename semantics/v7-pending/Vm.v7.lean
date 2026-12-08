/-
Pending Format-7 opcode additions to `semantics/Contract/Vm.lean` (LLP 1228.001).

Staged outside `semantics/Contract/` while running on hosts without a Lean 4
toolchain (`leanprover/lean4:v4.34.1`) so `semantic-recorded-gate` continues to
verify the unmodified `semantics/Contract/` sources against
`semantics/gate/expectations.json`. On a Lean-equipped host, fold these clauses
into `semantics/Contract/Vm.lean` and run:

  lake build && cargo run --locked -p contract-difftest -- gate --refresh
-/

namespace Contract.Vm.V7Pending

/-- Format-7 appended opcodes in wire order starting at ordinal 54, verified in
structured ISA lockstep by `plan/tests/isa_lockstep.rs`. -/
def v7Opcodes : List (String × List Operand) :=
  [("CollectionWrite", [.u16]), ("CollectionStatus", [.u16]),
   ("StoreLocal", [.u16]), ("AbortTurn", []),
   ("LoadEnv", [.enum]), ("Emit", [.u16, .u8]),
   ("I53Add", []), ("I53Sub", []), ("I53Mul", []),
   ("I53Div", []), ("I53Rem", []), ("I53Neg", []),
   ("IntToFloat", []), ("FloatToInt", [.u8]),
   ("LoadSessionSlot", [.u32]), ("StoreSessionSlot", [.u32]),
   ("Int", [.f64]),
   ("ResourcePhase", [.idx, .u8]),
   ("LoadResourceCurrent", [.idx]),
   ("MutationPhase", [.idx, .u8]),
   ("MutationPhaseKeyed", [.idx, .u8]),
   ("StringScalarCompare", [.u8])]

/-
`Instr` constructors:
  | collectionWrite (site : Nat)
  | collectionStatus (packed : Nat)
  | storeLocal (i : Nat)
  | abortTurn
  | loadEnv (key : Nat)

`Trap` constructor:
  | turnAborted

`Env` fields:
  collectionKeys : List String := []
  collectionStatuses : List (Nat × Value) := []
  hostEnv : Nat → Value := fun _ => Value.unit

`Effects` field:
  collectionWrites : List (Nat × Value) := []

`exec` clauses:
  | .collectionWrite site =>
    if !m.cbs.isEmpty then .error .malformed
    else do
      let (payload, s) ← pop1 m.stack
      let drawIdx := m.fx.collectionWrites.length
      if drawIdx >= 8 then .error .malformed
      else
        let ret := match env.collectionKeys[drawIdx]? with
          | Option.some k => Value.str k
          | Option.none => Value.unit
        .ok (.run { m with
          pc := m.pc + 1,
          stack := ret :: s,
          fx := { m.fx with collectionWrites := m.fx.collectionWrites ++ [(site, payload)] } })
  | .collectionStatus packed =>
    let v := match env.collectionStatuses.find? (fun p => p.1 == packed) with
      | Option.some (_, v) => v
      | Option.none => Value.bool false
    next (v :: m.stack)
  | .storeLocal i =>
    if !m.cbs.isEmpty then .error .malformed
    else do
      let (v, s) ← pop1 m.stack
      if i < m.locals.length then
        .ok (.run { m with pc := m.pc + 1, stack := s, locals := m.locals.set i v })
      else
        .error .badScope
  | .abortTurn =>
    if !m.cbs.isEmpty then .error .malformed
    else .error .turnAborted
  | .loadEnv key =>
    if key >= 3 then .error .malformed
    else next (env.hostEnv key :: m.stack)
  | .emit eventIdx arity =>
    if !m.cbs.isEmpty || m.stack.length != arity then .error .malformed
    else if m.emitDepth >= 16 then .error .emitDepthExceeded
    else -- synchronous parent re-entry in shared L1Journal (`LLP 1229.003` D3.2)
  | .intLit v =>
    if isI53 v then next (Value.int v :: m.stack) else .error .numericFault
  | .i53Add | .i53Sub | .i53Mul | .i53Div | .i53Rem | .i53Neg =>
    -- checked `[-2^53+1, 2^53-1]` arithmetic trapping `.numericFault` on overflow or div/rem by zero
  | .intToFloat | .floatToInt mode =>
    -- exact `i53 -> +0.0-canonical f64` and mode 0 (trunc) | 1 (floor) | 2 (half-away-from-zero)
  | .loadSessionSlot idx | .storeSessionSlot idx =>
    -- shared session cell read/staged write across component frames (`LLP 1229.003` D3.3)

`decode` clauses:
  | "CollectionWrite" => pure (.collectionWrite a0)
  | "CollectionStatus" => pure (.collectionStatus a0)
  | "StoreLocal" => pure (.storeLocal a0)
  | "AbortTurn" => pure .abortTurn
  | "LoadEnv" => pure (.loadEnv a0)

`Instr.text` clauses:
  | .collectionWrite s => s!"CollectionWrite {s}"
  | .collectionStatus p => s!"CollectionStatus {p}"
  | .storeLocal i => s!"StoreLocal {i}"
  | .abortTurn => "AbortTurn"
  | .loadEnv k => s!"LoadEnv {k}"
-/

end Contract.Vm.V7Pending
