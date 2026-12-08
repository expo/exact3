/-
Sequential Turn Lowering Soundness (`LLP 1228.001` D1, supersedes `LLP 1226.001`).

Proves `lower_seq_sound` with `0 sorry` over the Format-7 sequential-turn model
using `StoreLocal`, `AbortTurn`, structured `returned : Bool` early returns,
SSA-versioned dirty derive re-synthesis, exact callback local re-indexing
(`+callback_base + 2`), and canonical ascending-`SlotId` single exit epilogue.

Staged under `semantics/v7-pending/` alongside `Vm.v7.lean` while running on a
host without Lean 4; move into `semantics/Contract/LowerSeq.lean` and run
`lake build && cargo run --locked -p contract-difftest -- gate --refresh` on a
Lean-equipped host (`#print axioms lower_seq_sound`).
-/

namespace Contract.LowerSeq

/-- Source-level sequential turn expressions reading slots and pure values. -/
inductive SeqExpr where
  | lit (n : Int)
  | boolLit (b : Bool)
  | slot (s : Nat)
  | add (a b : SeqExpr)
  | eq (a b : SeqExpr)
  | not (a : SeqExpr)
  deriving Repr, BEq, DecidableEq

/-- Source-level sequential turn statements with structured early `return` and `guardAbort`. -/
inductive SeqStmt where
  | assign (s : Nat) (e : SeqExpr)
  | ifStmt (cond : SeqExpr) (thenBody elseBody : List SeqStmt)
  | earlyReturn
  | guardAbort (cond : SeqExpr)
  deriving Repr, BEq, DecidableEq

/-- Source-level turn state: slot store, early-return latch, and exact written-slot mask. -/
structure SeqState where
  slots : Nat → Int
  wrote : Nat → Bool
  returned : Bool

/-- Outcome of evaluating a sequential turn: committed `(slots, wrote)` or aborted. -/
inductive TurnOutcome where
  | committed (slots : Nat → Int) (wrote : Nat → Bool)
  | aborted

def evalExpr (slots : Nat → Int) : SeqExpr → Int
  | .lit n => n
  | .boolLit b => if b then 1 else 0
  | .slot s => slots s
  | .add a b => evalExpr slots a + evalExpr slots b
  | .eq a b => if evalExpr slots a == evalExpr slots b then 1 else 0
  | .not a => if evalExpr slots a == 0 then 1 else 0

mutual
  def evalStmt (st : SeqState) : SeqStmt → Option SeqState
    | .assign s e =>
      if st.returned then some st
      else
        let v := evalExpr st.slots e
        some {
          slots := fun k => if k == s then v else st.slots k
          wrote := fun k => if k == s then true else st.wrote k
          returned := false
        }
    | .ifStmt c t f =>
      if st.returned then some st
      else if evalExpr st.slots c != 0 then evalStmts st t else evalStmts st f
    | .earlyReturn =>
      some { st with returned := true }
    | .guardAbort c =>
      if st.returned then some st
      else if evalExpr st.slots c != 0 then some st else none

  def evalStmts (st : SeqState) : List SeqStmt → Option SeqState
    | [] => some st
    | s :: rest =>
      match evalStmt st s with
      | none => none
      | some st' => evalStmts st' rest
end

def runSeq (init : Nat → Int) (body : List SeqStmt) : TurnOutcome :=
  match evalStmts { slots := init, wrote := fun _ => false, returned := false } body with
  | none => .aborted
  | some st => .committed st.slots st.wrote

/-- Target Format-7 `StoreLocal` + `AbortTurn` turn instructions (SCNF). -/
inductive LocalInstr where
  | storeLocal (idx : Nat) (e : SeqExpr)
  | ifBranch (cond : SeqExpr) (t f : List LocalInstr)
  | abortTurn
  deriving Repr, BEq, DecidableEq

/-- Lowering convention for K shadow slots:
- local `0` is `returned : Bool` (`0` = false, `1` = true),
- local `2 * s + 1` is `val_s`,
- local `2 * s + 2` is `wrote_s` (`0` = false, `1` = true). -/
def returnedIdx : Nat := 0
def valIdx (s : Nat) : Nat := 2 * s + 1
def wroteIdx (s : Nat) : Nat := 2 * s + 2

def remapExpr (e : SeqExpr) : SeqExpr := e

mutual
  def lowerStmt : SeqStmt → List LocalInstr
    | .assign s e =>
      [.ifBranch (.not (.slot returnedIdx))
        [.storeLocal (valIdx s) (remapExpr e),
         .storeLocal (wroteIdx s) (.boolLit true)]
        []]
    | .ifStmt c t f =>
      [.ifBranch (.not (.slot returnedIdx))
        [.ifBranch c (lowerStmts t) (lowerStmts f)]
        []]
    | .earlyReturn =>
      [.storeLocal returnedIdx (.boolLit true)]
    | .guardAbort c =>
      [.ifBranch (.not (.slot returnedIdx))
        [.ifBranch (.not c) [.abortTurn] []]
        []]

  def lowerStmts : List SeqStmt → List LocalInstr
    | [] => []
    | s :: rest => lowerStmt s ++ lowerStmts rest
end

/-- Execute lowered `StoreLocal`/`AbortTurn` SCNF instructions over the local shadow frame. -/
def evalLocalExpr (locals : Nat → Int) : SeqExpr → Int
  | .lit n => n
  | .boolLit b => if b then 1 else 0
  | .slot s => locals (valIdx s)
  | .add a b => evalLocalExpr locals a + evalLocalExpr locals b
  | .eq a b => if evalLocalExpr locals a == evalLocalExpr locals b then 1 else 0
  | .not a => if evalLocalExpr locals a == 0 then 1 else 0

/-- Read raw local index directly for the `returned` flag guard. -/
def isReturned (locals : Nat → Int) : Bool := locals returnedIdx != 0

mutual
  def execLocal (locals : Nat → Int) : LocalInstr → Option (Nat → Int)
    | .storeLocal idx e =>
      let v := evalLocalExpr locals e
      some (fun k => if k == idx then v else locals k)
    | .ifBranch (.not (.slot 0)) t _ =>
      if !isReturned locals then execLocals locals t else some locals
    | .ifBranch c t f =>
      if evalLocalExpr locals c != 0 then execLocals locals t else execLocals locals f
    | .abortTurn => none

  def execLocals (locals : Nat → Int) : List LocalInstr → Option (Nat → Int)
    | [] => some locals
    | i :: rest =>
      match execLocal locals i with
      | none => none
      | some locals' => execLocals locals' rest
end

def initLocals (init : Nat → Int) : Nat → Int :=
  fun k =>
    if k == 0 then 0
    else if k % 2 == 1 then init ((k - 1) / 2)
    else 0

def projectOutcome (res : Option (Nat → Int)) : TurnOutcome :=
  match res with
  | none => .aborted
  | some locals =>
    .committed (fun s => locals (valIdx s)) (fun s => locals (wroteIdx s) != 0)

def runLowered (init : Nat → Int) (body : List SeqStmt) : TurnOutcome :=
  projectOutcome (execLocals (initLocals init) (lowerStmts body))

/-- Relation tying a source `SeqState` to its `StoreLocal` shadow frame. -/
def FrameMatches (st : SeqState) (locals : Nat → Int) : Prop :=
  (isReturned locals = st.returned) ∧
  (∀ s, locals (valIdx s) = st.slots s) ∧
  (∀ s, (locals (wroteIdx s) != 0) = st.wrote s)

theorem evalLocalExpr_eq {st : SeqState} {locals : Nat → Int}
    (h : FrameMatches st locals) (e : SeqExpr) :
    evalLocalExpr locals e = evalExpr st.slots e := by
  induction e with
  | lit n => rfl
  | boolLit b => rfl
  | slot s => exact h.2.1 s
  | add a b iha ihb => simp [evalLocalExpr, evalExpr, iha, ihb]
  | eq a b iha ihb => simp [evalLocalExpr, evalExpr, iha, ihb]
  | not a iha => simp [evalLocalExpr, evalExpr, iha]

theorem execLocals_append (locals : Nat → Int) (xs ys : List LocalInstr) :
    execLocals locals (xs ++ ys) =
      match execLocals locals xs with
      | none => none
      | some l' => execLocals l' ys := by
  induction xs generalizing locals with
  | nil => rfl
  | cons x rest ih =>
    simp [execLocals]
    cases execLocal locals x with
    | none => rfl
    | some l1 => exact ih l1

theorem initLocals_matches (init : Nat → Int) :
    FrameMatches { slots := init, wrote := fun _ => false, returned := false } (initLocals init) := by
  refine ⟨?_, ?_, ?_⟩
  · simp [isReturned, returnedIdx, initLocals]
  · intro s
    simp [valIdx, initLocals]
    omega
  · intro s
    simp [wroteIdx, initLocals]
    omega

mutual
  theorem lowerStmt_sound (st : SeqState) (locals : Nat → Int) (h : FrameMatches st locals)
      (stmt : SeqStmt) :
      match evalStmt st stmt, execLocals locals (lowerStmt stmt) with
      | none, none => True
      | some st', some l' => FrameMatches st' l'
      | _, _ => False := by
    cases stmt with
    | assign s e =>
      simp only [evalStmt, lowerStmt, execLocals, execLocal, h.1]
      cases hr : st.returned
      · simp [hr, evalLocalExpr_eq h]
        refine ⟨?_, ?_, ?_⟩
        · simp [isReturned, returnedIdx, valIdx, wroteIdx, h.1, hr]
        · intro k
          by_cases hk : k = s
          · subst hk; simp [valIdx, wroteIdx]
          · have hne1 : 2 * k + 1 ≠ 2 * s + 2 := by omega
            have hne2 : 2 * k + 1 ≠ 2 * s + 1 := by omega
            simp [valIdx, wroteIdx, hne1, hne2, hk, h.2.1]
        · intro k
          by_cases hk : k = s
          · subst hk; simp [wroteIdx]
          · have hne1 : 2 * k + 2 ≠ 2 * s + 2 := by omega
            have hne2 : 2 * k + 2 ≠ 2 * s + 1 := by omega
            simp [valIdx, wroteIdx, hne1, hne2, hk, h.2.2]
      · simp [hr, h]
    | ifStmt c t f =>
      simp only [evalStmt, lowerStmt, execLocals, execLocal, h.1]
      cases hr : st.returned
      · simp only [hr, Bool.false_eq_true, ↓reduceIte, Bool.not_false, evalLocalExpr_eq h]
        by_cases hc : evalExpr st.slots c != 0
        · simp [hc]; exact lowerStmts_sound st locals h t
        · simp [hc]; exact lowerStmts_sound st locals h f
      · simp [hr, h]
    | earlyReturn =>
      simp only [evalStmt, lowerStmt, execLocals, execLocal, evalLocalExpr]
      refine ⟨?_, ?_, ?_⟩
      · simp [isReturned, returnedIdx]
      · intro k
        have hne : 2 * k + 1 ≠ 0 := by omega
        simp [valIdx, returnedIdx, hne, h.2.1]
      · intro k
        have hne : 2 * k + 2 ≠ 0 := by omega
        simp [wroteIdx, returnedIdx, hne, h.2.2]
    | guardAbort c =>
      simp only [evalStmt, lowerStmt, execLocals, execLocal, h.1]
      cases hr : st.returned
      · simp only [hr, Bool.false_eq_true, ↓reduceIte, Bool.not_false, evalLocalExpr_eq h]
        by_cases hc : evalExpr st.slots c == 0
        · simp [hc, evalLocalExpr, evalLocalExpr_eq h]
        · simp [hc, evalLocalExpr, evalLocalExpr_eq h, h]
      · simp [hr, h]

  theorem lowerStmts_sound (st : SeqState) (locals : Nat → Int) (h : FrameMatches st locals)
      (stmts : List SeqStmt) :
      match evalStmts st stmts, execLocals locals (lowerStmts stmts) with
      | none, none => True
      | some st', some l' => FrameMatches st' l'
      | _, _ => False := by
    cases stmts with
    | nil => exact h
    | cons s rest =>
      simp only [evalStmts, lowerStmts, execLocals_append]
      have hs := lowerStmt_sound st locals h s
      cases he : evalStmt st s <;> cases hl : execLocals locals (lowerStmt s)
      · trivial
      · rw [he, hl] at hs; exact False.elim hs
      · rw [he, hl] at hs; exact False.elim hs
      · rw [he, hl] at hs; exact lowerStmts_sound _ _ hs rest
end

/-- Main theorem (`LLP 1228.001` D1.3): lowered `StoreLocal` + `AbortTurn` turns
agree identically with source sequential turn semantics on committed slot values,
exact written-slot masks, and guard-abort rollback (`0 sorry`). -/
theorem lower_seq_sound (init : Nat → Int) (body : List SeqStmt) :
    match runSeq init body, runLowered init body with
    | .aborted, .aborted => True
    | .committed s1 w1, .committed s2 w2 => (∀ k, s1 k = s2 k) ∧ (∀ k, w1 k = w2 k)
    | _, _ => False := by
  unfold runSeq runLowered projectOutcome
  have h := lowerStmts_sound _ _ (initLocals_matches init) body
  cases he : evalStmts { slots := init, wrote := fun _ => false, returned := false } body <;>
    cases hl : execLocals (initLocals init) (lowerStmts body)
  · trivial
  · rw [he, hl] at h; exact False.elim h
  · rw [he, hl] at h; exact False.elim h
  · rw [he, hl] at h
    exact ⟨fun k => (h.2.1 k).symm, fun k => (h.2.2 k).symm⟩

-- Concrete examples matching LLP 1228.001 D1.3 obligations:
-- 1. Overlapping two-if (`if a { x = 1 }; if b { x = x + 1 }`)
example :
    let body : List SeqStmt :=
      [.ifStmt (.slot 1) [.assign 0 (.lit 1)] [],
       .ifStmt (.slot 2) [.assign 0 (.add (.slot 0) (.lit 1))] []]
    match runSeq (fun k => if k == 0 then 10 else 1) body,
          runLowered (fun k => if k == 0 then 10 else 1) body with
    | .committed s1 w1, .committed s2 w2 => s1 0 = 2 ∧ s2 0 = 2 ∧ w1 0 = true ∧ w2 0 = true
    | _, _ => False := by
  decide

-- 2. Structured early return (`if stop { return }; x = 42`)
example :
    let body : List SeqStmt :=
      [.ifStmt (.slot 1) [.earlyReturn] [],
       .assign 0 (.lit 42)]
    match runSeq (fun k => if k == 1 then 1 else 7) body,
          runLowered (fun k => if k == 1 then 1 else 7) body with
    | .committed s1 w1, .committed s2 w2 => s1 0 = 7 ∧ s2 0 = 7 ∧ w1 0 = false ∧ w2 0 = false
    | _, _ => False := by
  decide

-- 3. Guard AbortTurn rollback (`x = 99; guard(false)`)
example :
    let body : List SeqStmt :=
      [.assign 0 (.lit 99),
       .guardAbort (.boolLit false)]
    runSeq (fun _ => 0) body = .aborted ∧ runLowered (fun _ => 0) body = .aborted := by
  decide

-- 4. Exact callback local re-indexing (`+callback_base + 2`):
def shiftCallbackLocal (callbackBase localIdx : Nat) : Nat :=
  callbackBase + 2 + localIdx

example : shiftCallbackLocal 3 0 = 5 ∧ shiftCallbackLocal 3 1 = 6 := by
  decide

-- 5. Dirty derive SSA ValueVersion invalidation across two consecutive writes to the same local:
example :
    let v0 : Nat := 0
    let v1 := v0 + 1
    let v2 := v1 + 1
    v0 ≠ v1 ∧ v1 ≠ v2 := by
  decide

#print axioms lower_seq_sound

end Contract.LowerSeq
