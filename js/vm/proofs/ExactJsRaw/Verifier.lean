import ExactJsRaw.Syntax

/-!
Model of the bytecode verifier (`js/vm/src/verify.rs`) and word lowering
(`js/vm/src/dispatch.rs`, `js/vm/src/reduction.rs`).
Every predicate clause cites the exact lines of the Rust verifier it models.
-/

namespace ExactJsRaw

/-- `key(k)`: constant `k` exists and is a string (`js/vm/src/verify.rs:179`). -/
def isStringKey (p : Program) (k : Nat) : Prop :=
  ∃ h : k < p.constants.length,
    match p.constants[k] with
    | .string _ => True
    | .word _ => False

/-- Per-operand admission check (`js/vm/src/verify.rs:272-299, 336-348, 418-435`). -/
def ValidOperand (p : Program) (b : Body) (args : Fin 5 → Nat) (i : Fin 5) (kind : Operand) : Prop :=
  let a := args i
  match kind with
  | .reg     => a < b.registers                                 -- verify.rs:274
  | .span    => a ≤ b.registers                                 -- verify.rs:275
  | .count   => ∃ h : 0 < i.val,                                -- verify.rs:276-281
                  args ⟨i.val - 1, by omega⟩ + a ≤ b.registers
  | .const   => a < p.constants.length                          -- verify.rs:282
  | .key     => isStringKey p a                                 -- verify.rs:283, 295-296
  | .func    => a < p.functions.length                          -- verify.rs:284
  | .site    => a < b.sites                                     -- verify.rs:285
  | .bool    => a < 2                                           -- verify.rs:286
  | .global  => a < p.globals                                   -- verify.rs:287, 418-435
  | .upvalue => a < b.captures                                  -- verify.rs:288
  | .handler => a < b.handlers.length                           -- verify.rs:289
  | .shape   => a < p.shapesCount                               -- verify.rs:290
  | .target  => a < b.decoded.length                            -- verify.rs:336-348
  | .imm     => True                                            -- verify.rs:291

/-- Every operand of `inst` satisfies `ValidOperand` (`js/vm/src/verify.rs:266-300`). -/
def ValidInstruction (p : Program) (b : Body) (inst : Instruction) : Prop :=
  ∀ (i : Fin 5) (h : i.val < inst.op.operands.length),
    ValidOperand p b inst.args i (inst.op.operands[i.val])

/-- Exception handler bounds (`js/vm/src/verify.rs:349-363`). -/
def ValidHandler (b : Body) (h : HandlerRange) : Prop :=
  h.startPc < h.endPc ∧
  h.endPc ≤ b.decoded.length ∧
  h.handlerPc < b.decoded.length ∧
  h.catchReg < b.registers ∧
  ¬ (h.startPc ≤ h.handlerPc ∧ h.handlerPc < h.endPc)

/-- Relation between a verified `Instruction` and its packed `Word`
    (`js/vm/src/dispatch.rs:112-136`, `js/vm/src/reduction.rs:28-50`). -/
def PackedMatches (b : Body) (inst : Instruction) (w : Word) : Prop :=
  match w.kind with
  | .wide idx => idx < b.wideCount                              -- dispatch.rs:133-135
  | .reduction idx => idx < b.reductionCount                    -- reduction.rs:45-46
  | .inline op a bArg c d imm =>
      op = inst.op ∧
      (if op.isImmediate then
        match op with
        | .jump        => a = 0 ∧ imm = inst.args 0             -- dispatch.rs:117
        | .storeGlobal => a = inst.args 1 ∧ imm = inst.args 0   -- dispatch.rs:118
        | _            => a = inst.args 0 ∧ imm = inst.args 1   -- dispatch.rs:119
      else
        a = inst.args 0 ∧ bArg = inst.args 1 ∧
        c = inst.args 2 ∧ d = inst.args 3 ∧ inst.args 4 = 0)    -- dispatch.rs:124-131

/-- Predicate satisfied by an accepted function body
    (`js/vm/src/verify.rs:205-384, 437-490`, `js/vm/src/dispatch.rs:112-157`). -/
structure AcceptedBody (p : Program) (b : Body) : Prop where
  /-- `verify.rs:210-213`: register and capture limits. -/
  regBounds : 1 ≤ b.registers ∧ b.registers ≤ 65535
  captureBounds : b.captures ≤ 65535
  /-- `verify.rs:214-219`: exported functions capture nothing. -/
  exportNoCaptures : b.exported = true → b.captures = 0
  /-- `verify.rs:329-335`: body is non-empty and ends in Return, Throw, or Jump. -/
  nonEmpty : 0 < b.decoded.length
  endsWithTerminator :
    ∀ _h : 0 < b.decoded.length,
      (b.decoded[b.decoded.length - 1]'(by omega)).op.isTerminator = true
  /-- `verify.rs:266-300, 342-348`: every instruction's operands are verified. -/
  validInsts :
    ∀ (pc : Nat) (h : pc < b.decoded.length),
      ValidInstruction p b (b.decoded[pc])
  /-- `verify.rs:349-363`: every exception handler range is valid. -/
  validHandlers : ∀ h ∈ b.handlers, ValidHandler b h
  /-- `verify.rs:451-457`: packed word array has the same length as decoded code. -/
  wordsSameLen : b.words.length = b.decoded.length
  /-- `dispatch.rs:112-136`, `reduction.rs:28-50`: every word matches its instruction. -/
  wordsMatch :
    ∀ (pc : Nat) (h : pc < b.decoded.length),
      PackedMatches b (b.decoded[pc]) (b.words[pc]'(by rw [wordsSameLen]; exact h))
  /-- `dispatch.rs:138-153`: `Word::set_spans` bounds every span inside `words`. -/
  spansMatch :
    ∀ (pc : Nat) (h : pc < b.words.length),
      let w := b.words[pc]
      1 ≤ w.spanLen ∧ pc + w.spanLen ≤ b.words.length
  /-- `dispatch.rs:145-150`: non-linear instructions end a span (`spanLen = 1`). -/
  nonLinearEndsSpan :
    ∀ (pc : Nat) (h : pc < b.words.length),
      match b.words[pc].kind with
      | .inline op _ _ _ _ _ => op.isLinear = false → b.words[pc].spanLen = 1
      | .wide _ | .reduction _ => b.words[pc].spanLen = 1

/-- Predicate satisfied by an accepted program (`js/vm/src/verify.rs:94-516`). -/
structure AcceptedProgram (p : Program) : Prop where
  /-- `verify.rs:146-147, 418-435`: bounded global count. -/
  globalBounds : p.globals ≤ 65538
  /-- `verify.rs:495-501`: helper cache aligns 1-to-1 with constants. -/
  helpersAligned : p.helpersLen = p.constants.length
  /-- `verify.rs:205-384, 437-470`: every function body is accepted. -/
  bodiesAccepted : ∀ (fi : Nat) (h : fi < p.functions.length), AcceptedBody p (p.functions[fi])
  /-- `verify.rs:471-490`: closure/function capture counts agree with target body. -/
  closureCapturesMatch :
    ∀ (fi : Nat) (hf : fi < p.functions.length) (pc : Nat)
      (hpc : pc < (p.functions[fi]).decoded.length),
      let inst := (p.functions[fi]).decoded[pc]
      (inst.op = .newClosure →
        ∃ ht : inst.args 1 < p.functions.length,
          inst.args 3 = (p.functions[inst.args 1]).captures) ∧
      (inst.op = .newFunction →
        ∃ ht : inst.args 1 < p.functions.length,
          inst.args 3 = (p.functions[inst.args 1]).captures + 2)

/-- Helper lemma: `computeSpansAux` always yields lengths in `[1, rest.length + 1]`,
    providing the inductive basis for `AcceptedBody.spansMatch` (`dispatch.rs:138-153`). -/
theorem computeSpansAux_length (ws : List Word) (tail : Nat) :
    (computeSpansAux ws tail).length = ws.length := by
  induction ws generalizing tail with
  | nil => rfl
  | cons w rest ih =>
      simp only [computeSpansAux]
      cases w.kind <;> simp [ih]

theorem computeSpans_length (ws : List Word) :
    (computeSpans ws).length = ws.length := by
  simp [computeSpans, computeSpansAux_length]

/-- Every entry produced by `computeSpansAux ws tail` lies in `[1, i + 1 + tail]`.
    Applied to `words.reverse` with `tail = 0`, index `i` corresponds to
    `pc = words.length - 1 - i`, giving `1 ≤ span ≤ i + 1 = words.length - pc`,
    i.e. `pc + span ≤ words.length` (`dispatch.rs:138-153`). -/
theorem computeSpansAux_bound (ws : List Word) (tail : Nat) :
    ∀ (i : Nat) (h : i < (computeSpansAux ws tail).length),
      1 ≤ (computeSpansAux ws tail)[i] ∧
      (computeSpansAux ws tail)[i] ≤ i + 1 + tail := by
  induction ws generalizing tail with
  | nil =>
      intro i h
      simp [computeSpansAux] at h
  | cons w rest ih =>
      intro i h
      cases hk : w.kind with
      | reduction idx =>
          simp only [computeSpansAux, hk] at h ⊢
          cases i with
          | zero => simp
          | succ j =>
              have hj := ih 0 j (by simpa using h)
              simp only [List.getElem_cons_succ]
              omega
      | wide idx =>
          simp only [computeSpansAux, hk] at h ⊢
          cases i with
          | zero => simp
          | succ j =>
              have hj := ih 1 j (by simpa using h)
              simp only [List.getElem_cons_succ]
              omega
      | inline op a b c d imm =>
          simp only [computeSpansAux, hk] at h ⊢
          by_cases hlin : op.isLinear = true
          · simp only [hlin, ↓reduceIte] at h ⊢
            cases i with
            | zero =>
                simp only [List.getElem_cons_zero, maxSpan]
                omega
            | succ j =>
                have hj := ih (min (tail + 1) maxSpan) j (by simpa using h)
                simp only [List.getElem_cons_succ]
                omega
          · simp only [hlin, Bool.false_eq_true, ↓reduceIte] at h ⊢
            cases i with
            | zero => simp
            | succ j =>
                have hj := ih 1 j (by simpa using h)
                simp only [List.getElem_cons_succ]
                omega

end ExactJsRaw
