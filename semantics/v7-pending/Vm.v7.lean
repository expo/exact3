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
   ("Int", [.f64])]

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
