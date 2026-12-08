/-
  Contract.LowerSeq — Format-7 `StoreLocal` + `AbortTurn` sequential-turn lowering soundness
  (`LLP 1228.001` D1.3, `LLP 1229.003` D4.4).

  Uses explicit `LocalExpr.loadLocal idx` (with `returnedIdx = 0`, `valIdx s = 2 * s + 1`,
  `wroteIdx s = 2 * s + 2`) so user expressions reading `.slot 0` (`loadLocal 1`) NEVER
  collide with the `returned` flag (`loadLocal 0`).
-/

namespace Contract.LowerSeq

/-- Source sequential-turn expression over pre-turn/shadowed slots. -/
inductive SeqExpr where
  | lit (n : Int)
  | boolLit (b : Bool)
  | slot (s : Nat)
  | add (a b : SeqExpr)
  | eq (a b : SeqExpr)
  | not (a : SeqExpr)
  deriving Repr, BEq, DecidableEq

/-- Source sequential-turn statements. -/
inductive SeqStmt where
  | assign (s : Nat) (e : SeqExpr)
  | ifStmt (cond : SeqExpr) (t f : List SeqStmt)
  | earlyReturn
  | guardAbort (cond : SeqExpr)
  deriving Repr, BEq, DecidableEq

/-- Source sequential turn state. -/
structure SeqState where
  slots : Nat → Int
  wrote : Nat → Bool
  returned : Bool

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
      else if evalExpr st.slots c != 0 then evalStmts st t
      else evalStmts st f
    | .earlyReturn =>
      some { st with returned := true }
    | .guardAbort c =>
      if st.returned then some st
      else if evalExpr st.slots c == 0 then none
      else some st

  def evalStmts (st : SeqState) : List SeqStmt → Option SeqState
    | [] => some st
    | s :: rest =>
      match evalStmt st s with
      | none => none
      | some st' => evalStmts st' rest
end

inductive TurnOutcome where
  | aborted
  | committed (slots : Nat → Int) (wrote : Nat → Bool)

def runSeq (init : Nat → Int) (body : List SeqStmt) : TurnOutcome :=
  match evalStmts { slots := init, wrote := fun _ => false, returned := false } body with
  | none => .aborted
  | some st => .committed st.slots st.wrote

/-- Lowered bytecode expression addressing raw local indices (`LoadLocal idx`). -/
inductive LocalExpr where
  | lit (n : Int)
  | boolLit (b : Bool)
  | loadLocal (idx : Nat)
  | add (a b : LocalExpr)
  | eq (a b : LocalExpr)
  | not (a : LocalExpr)
  deriving Repr, BEq, DecidableEq

/-- Lowered Format-7 SCNF instructions over local slots (`StoreLocal` + `AbortTurn`). -/
inductive LocalInstr where
  | storeLocal (idx : Nat) (e : LocalExpr)
  | ifBranch (cond : LocalExpr) (t f : List LocalInstr)
  | abortTurn
  deriving Repr, BEq, DecidableEq

/-- Lowering convention for shadow slots:
- local `0` is `returned : Bool` (`0` = false, `1` = true),
- local `2 * s + 1` is `val_s`,
- local `2 * s + 2` is `wrote_s` (`0` = false, `1` = true). -/
def returnedIdx : Nat := 0
def valIdx (s : Nat) : Nat := 2 * s + 1
def wroteIdx (s : Nat) : Nat := 2 * s + 2

/-- Remap a source expression onto raw `LocalExpr` addressing `valIdx s` (never `0`). -/
def lowerExpr : SeqExpr → LocalExpr
  | .lit n => .lit n
  | .boolLit b => .boolLit b
  | .slot s => .loadLocal (valIdx s)
  | .add a b => .add (lowerExpr a) (lowerExpr b)
  | .eq a b => .eq (lowerExpr a) (lowerExpr b)
  | .not a => .not (lowerExpr a)

mutual
  def lowerStmt : SeqStmt → List LocalInstr
    | .assign s e =>
      [.ifBranch (.not (.loadLocal returnedIdx))
        [.storeLocal (valIdx s) (lowerExpr e),
         .storeLocal (wroteIdx s) (.boolLit true)]
        []]
    | .ifStmt c t f =>
      [.ifBranch (.not (.loadLocal returnedIdx))
        [.ifBranch (lowerExpr c) (lowerStmts t) (lowerStmts f)]
        []]
    | .earlyReturn =>
      [.storeLocal returnedIdx (.boolLit true)]
    | .guardAbort c =>
      [.ifBranch (.not (.loadLocal returnedIdx))
        [.ifBranch (.not (lowerExpr c)) [.abortTurn] []]
        []]

  def lowerStmts : List SeqStmt → List LocalInstr
    | [] => []
    | s :: rest => lowerStmt s ++ lowerStmts rest
end

/-- Execute lowered `LocalExpr` directly over the raw local-index table. -/
def evalLocalExpr (locals : Nat → Int) : LocalExpr → Int
  | .lit n => n
  | .boolLit b => if b then 1 else 0
  | .loadLocal idx => locals idx
  | .add a b => evalLocalExpr locals a + evalLocalExpr locals b
  | .eq a b => if evalLocalExpr locals a == evalLocalExpr locals b then 1 else 0
  | .not a => if evalLocalExpr locals a == 0 then 1 else 0

/-- Read raw local index 0 for the `returned` flag. -/
def isReturned (locals : Nat → Int) : Bool := locals returnedIdx != 0

mutual
  def execLocal (locals : Nat → Int) : LocalInstr → Option (Nat → Int)
    | .storeLocal idx e =>
      let v := evalLocalExpr locals e
      some (fun k => if k == idx then v else locals k)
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
    evalLocalExpr locals (lowerExpr e) = evalExpr st.slots e := by
  induction e with
  | lit n => rfl
  | boolLit b => rfl
  | slot s => exact h.2.1 s
  | add a b iha ihb => simp [lowerExpr, evalLocalExpr, evalExpr, iha, ihb]
  | eq a b iha ihb => simp [lowerExpr, evalLocalExpr, evalExpr, iha, ihb]
  | not a iha => simp [lowerExpr, evalLocalExpr, evalExpr, iha]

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

theorem not_returned_eval {st : SeqState} {locals : Nat → Int}
    (h : FrameMatches st locals) :
    (evalLocalExpr locals (.not (.loadLocal returnedIdx)) != 0) = !st.returned := by
  have hr : (locals returnedIdx != 0) = st.returned := h.1
  simp only [evalLocalExpr]
  by_cases hz : locals returnedIdx == 0
  · have hzero : locals returnedIdx = 0 := beq_iff_eq.mp hz
    rw [hzero] at hr
    simp [hzero, ← hr]
  · have hnz : locals returnedIdx ≠ 0 := by intro heq; exact hz (beq_iff_eq.mpr heq)
    have hne : (locals returnedIdx != 0) = true := by simp [bne_iff_ne, hnz]
    rw [hne] at hr
    simp [hz, ← hr]

mutual
  theorem lowerStmt_sound (st : SeqState) (locals : Nat → Int) (h : FrameMatches st locals)
      (stmt : SeqStmt) :
      match evalStmt st stmt, execLocals locals (lowerStmt stmt) with
      | none, none => True
      | some st', some l' => FrameMatches st' l'
      | _, _ => False := by
    cases stmt with
    | assign s e =>
      simp only [evalStmt, lowerStmt, execLocals, execLocal, not_returned_eval h]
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
      simp only [evalStmt, lowerStmt, execLocals, execLocal, not_returned_eval h]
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
      simp only [evalStmt, lowerStmt, execLocals, execLocal, not_returned_eval h]
      cases hr : st.returned
      · simp only [hr, Bool.false_eq_true, ↓reduceIte, Bool.not_false, evalLocalExpr, evalLocalExpr_eq h]
        by_cases hc : evalExpr st.slots c == 0
        · simp [hc]
        · simp [hc, h]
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

/-- Main theorem (`LLP 1228.001` D1.3, `LLP 1229.003` D4.4): lowered `StoreLocal` + `AbortTurn`
turns agree identically with source sequential turn semantics on committed slot values, exact
written-slot masks, and guard-abort rollback (`0 sorry`), including user `.slot 0` conditions. -/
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

-- W1 counterexample 1 (`LLP 1229.003` D4.4): `if (!slot 0)` with `slot 0 == 1` must take `else`!
example :
    let body : List SeqStmt :=
      [.ifStmt (.not (.slot 0)) [.assign 1 (.lit 10)] [.assign 1 (.lit 20)]]
    match runSeq (fun k => if k == 0 then 1 else 0) body,
          runLowered (fun k => if k == 0 then 1 else 0) body with
    | .committed s1 w1, .committed s2 w2 => s1 1 = 20 ∧ s2 1 = 20 ∧ w1 1 = true ∧ w2 1 = true
    | _, _ => False := by
  decide

-- W1 counterexample 2 (`LLP 1229.003` D4.4): `guardAbort (.slot 0)` with `slot 0 == 1` must NOT abort!
example :
    let body : List SeqStmt :=
      [.assign 1 (.lit 7), .guardAbort (.slot 0)]
    match runSeq (fun k => if k == 0 then 1 else 0) body,
          runLowered (fun k => if k == 0 then 1 else 0) body with
    | .committed s1 w1, .committed s2 w2 => s1 1 = 7 ∧ s2 1 = 7 ∧ w1 1 = true ∧ w2 1 = true
    | _, _ => False := by
  decide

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

#print axioms lower_seq_sound

end Contract.LowerSeq
