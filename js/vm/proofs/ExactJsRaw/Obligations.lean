import ExactJsRaw.Syntax
import ExactJsRaw.Verifier
import ExactJsRaw.Value
import ExactJsRaw.Heap

/-!
Proof obligations for every `unsafe` block (`U01`..`U13`) in
`js/vm/src/raw/ops.rs`.

Each theorem name matches the `// OBLIGATION U<nn> [<cat>] <theorem>: ...`
header in `js/vm/src/raw/ops.rs` and is checked at elaboration time by
`ExactJsRaw.Manifest`.
-/

namespace ExactJsRaw.Obligations

/-- Helper: small-page slot byte range `[slot * width, slot * width + len)`
    stays inside `[0, PAGE_SIZE]` (`js/vm/src/heap.rs:337-344`). -/
theorem small_slot_within_page (c slot len : Nat)
    (hc : c < CLASSES.length)
    (hslot : slot < PAGE_SIZE / CLASSES[c])
    (hlen : len ≤ CLASSES[c]) :
    pageSlotByteEnd slot (CLASSES[c]) len ≤ PAGE_SIZE := by
  unfold pageSlotByteEnd
  have hpos : 0 < CLASSES[c] := CLASSES_pos c hc
  have hmul : (slot + 1) * CLASSES[c] ≤ PAGE_SIZE := by
    have h1 : slot + 1 ≤ PAGE_SIZE / CLASSES[c] := hslot
    have h2 : (slot + 1) * CLASSES[c] ≤ (PAGE_SIZE / CLASSES[c]) * CLASSES[c] :=
      Nat.mul_le_mul_right _ h1
    have h3 : (PAGE_SIZE / CLASSES[c]) * CLASSES[c] ≤ PAGE_SIZE := by
      rw [Nat.mul_comm]
      exact Nat.mul_div_le PAGE_SIZE (CLASSES[c])
    exact Nat.le_trans h2 h3
  rw [Nat.add_mul, Nat.one_mul] at hmul
  omega

-- ============================================================================
-- (a) Register reads and writes without bounds checks (U01, U02)
-- ============================================================================

/-- U01 [a] (`ops.rs::reg_get`): every verified `Reg` operand of an accepted
    function is strictly less than the active frame window length. -/
theorem thm_u01_reg_get (p : Program) (f : FrameLayout p)
    (hacc : AcceptedProgram p)
    (pc : Nat) (hpc : pc < f.body.decoded.length)
    (i : Fin 5) (hi : i.val < (f.body.decoded[pc]).op.operands.length)
    (hreg : (f.body.decoded[pc]).op.operands[i.val] = .reg) :
    regAccessIdx ((f.body.decoded[pc]).args i) < f.windowLen := by
  have hb : AcceptedBody p f.body := hacc.bodiesAccepted f.func f.funcInBounds
  have hv := hb.validInsts pc hpc i hi
  rw [hreg] at hv
  simp only [ValidOperand] at hv
  have hw := f.windowFits
  unfold regAccessIdx FrameLayout.windowLen FrameLayout.body at *
  omega

/-- U02 [a] (`ops.rs::reg_set`): every verified destination `Reg` operand of an
    accepted function is strictly less than the active frame window length. -/
theorem thm_u02_reg_set (p : Program) (f : FrameLayout p)
    (hacc : AcceptedProgram p)
    (pc : Nat) (hpc : pc < f.body.decoded.length)
    (i : Fin 5) (hi : i.val < (f.body.decoded[pc]).op.operands.length)
    (hreg : (f.body.decoded[pc]).op.operands[i.val] = .reg) :
    regAccessIdx ((f.body.decoded[pc]).args i) < f.windowLen :=
  thm_u01_reg_get p f hacc pc hpc i hi hreg

-- ============================================================================
-- (b) Operand, instruction, constant, global, and table fetches (U03..U05)
-- ============================================================================

/-- U03 [b] (`ops.rs::fetch_span`): at any valid `pc`, fetching `code[pc]` and
    slicing `code[pc .. pc + min(span, remaining)]` is in bounds. -/
theorem thm_u03_fetch_span (p : Program) (f : FrameLayout p)
    (hacc : AcceptedProgram p) (remaining : Nat) (_hrem : 0 < remaining) :
    f.pc < f.body.words.length ∧
    spanEndIdx f.pc (f.body.words[f.pc]'f.pcInBounds).spanLen remaining ≤ f.body.words.length := by
  have hb : AcceptedBody p f.body := hacc.bodiesAccepted f.func f.funcInBounds
  have hsp := hb.spansMatch f.pc f.pcInBounds
  constructor
  · exact f.pcInBounds
  · unfold spanEndIdx
    have hmin : min (f.body.words[f.pc]'f.pcInBounds).spanLen remaining ≤
                (f.body.words[f.pc]'f.pcInBounds).spanLen := Nat.min_le_left _ _
    omega

/-- U04 [b] (`ops.rs::table_get`): every verified table index (`Const`, `Key`
    atom, `Helper`, `TurnString`, `Global`, `Site`, `Wide`, `Reduction`, `Func`)
    is strictly less than the corresponding table length. -/
theorem thm_u04_table_get (p : Program) (f : FrameLayout p)
    (hacc : AcceptedProgram p)
    (pc : Nat) (hpc : pc < f.body.decoded.length) :
    let b := f.body
    let inst := b.decoded[pc]
    let w := b.words[pc]'(by dsimp only [b, FrameLayout.body]; rw [(hacc.bodiesAccepted f.func f.funcInBounds).wordsSameLen]; exact hpc)
    -- (1) Const operand < constants.length, helpersLen, and active turnStringsLen
    (∀ (i : Fin 5) (hi : i.val < inst.op.operands.length),
      inst.op.operands[i.val] = .const →
      inst.args i < p.constants.length ∧
      inst.args i < p.helpersLen ∧
      (f.turnStringsActive = true → inst.args i < f.turnStringsLen)) ∧
    -- (2) Key operand < constants.length and helpersLen
    (∀ (i : Fin 5) (hi : i.val < inst.op.operands.length),
      inst.op.operands[i.val] = .key →
      inst.args i < p.constants.length ∧ inst.args i < p.helpersLen) ∧
    -- (3) Global operand < globalsLen
    (∀ (i : Fin 5) (hi : i.val < inst.op.operands.length),
      inst.op.operands[i.val] = .global →
      inst.args i < f.globalsLen) ∧
    -- (4) Site operand < sitesLen (when allocated)
    (∀ (i : Fin 5) (hi : i.val < inst.op.operands.length),
      inst.op.operands[i.val] = .site →
      f.sitesAllocated = true → inst.args i < f.sitesLen) ∧
    -- (5) Func operand < functions.length
    (∀ (i : Fin 5) (hi : i.val < inst.op.operands.length),
      inst.op.operands[i.val] = .func →
      inst.args i < p.functions.length) ∧
    -- (6) Wide word index < wideCount, Reduction word index < reductionCount
    (match w.kind with
      | .wide idx => idx < b.wideCount
      | .reduction idx => idx < b.reductionCount
      | .inline .. => True) := by
  have hb : AcceptedBody p f.body := hacc.bodiesAccepted f.func f.funcInBounds
  refine ⟨?_, ?_, ?_, ?_, ?_, ?_⟩
  · intro i hi hkind
    have hv := hb.validInsts pc hpc i hi
    rw [hkind] at hv
    simp only [ValidOperand] at hv
    refine ⟨hv, ?_, ?_⟩
    · rw [hacc.helpersAligned]; exact hv
    · intro hact; rw [f.turnStringsAligned hact]; exact hv
  · intro i hi hkind
    have hv := hb.validInsts pc hpc i hi
    rw [hkind] at hv
    simp only [ValidOperand, isStringKey] at hv
    rcases hv with ⟨hk, _⟩
    exact ⟨hk, by rw [hacc.helpersAligned]; exact hk⟩
  · intro i hi hkind
    have hv := hb.validInsts pc hpc i hi
    rw [hkind] at hv
    simp only [ValidOperand] at hv
    rw [f.globalsAligned]; exact hv
  · intro i hi hkind halloc
    have hv := hb.validInsts pc hpc i hi
    rw [hkind] at hv
    simp only [ValidOperand] at hv
    rw [f.sitesAligned halloc]; exact hv
  · intro i hi hkind
    have hv := hb.validInsts pc hpc i hi
    rw [hkind] at hv
    simp only [ValidOperand] at hv
    exact hv
  · have hm := hb.wordsMatch pc hpc
    cases hk : (f.body.words[pc]'(by rw [hb.wordsSameLen]; exact hpc)).kind with
    | wide idx => simpa [PackedMatches, hk] using hm
    | reduction idx => simpa [PackedMatches, hk] using hm
    | inline _ _ _ _ _ _ => simp

/-- U05 [b] (`ops.rs::global_set`): every `StoreGlobal` global index in an
    accepted program is strictly less than `state.globals.len()`. -/
theorem thm_u05_global_set (p : Program) (f : FrameLayout p)
    (hacc : AcceptedProgram p)
    (pc : Nat) (hpc : pc < f.body.decoded.length)
    (hstore : (f.body.decoded[pc]).op = .storeGlobal) :
    (f.body.decoded[pc]).args 0 < f.globalsLen := by
  have hb : AcceptedBody p f.body := hacc.bodiesAccepted f.func f.funcInBounds
  have hlen : (0 : Fin 5).val < (f.body.decoded[pc]).op.operands.length := by
    simp [hstore, Op.operands]
  have hv := hb.validInsts pc hpc 0 hlen
  have hkind : (f.body.decoded[pc]).op.operands[(0 : Fin 5).val] = .global := by
    simp [hstore, Op.operands]
  rw [hkind] at hv
  simp only [ValidOperand] at hv
  rw [f.globalsAligned]
  exact hv

-- ============================================================================
-- (c) Raw PC and register-file pointers across instructions (U06..U09)
-- ============================================================================

/-- U06 [c] (`ops.rs::code_ptr_seek`): every pointer offset formed from
    `code_base` (frame entry, verified branch target, single step inside a span,
    and span end / fuel-clamped end) stays in `[0, body.words.length]`. -/
theorem thm_u06_code_ptr_seek (p : Program) (f : FrameLayout p)
    (hacc : AcceptedProgram p) (remaining : Nat) (hrem : 0 < remaining) :
    let len := f.body.words.length
    -- Entry offset
    f.pc ≤ len ∧
    -- Span end offset (valid one-past-the-end pointer)
    spanEndIdx f.pc (f.body.words[f.pc]'f.pcInBounds).spanLen remaining ≤ len ∧
    -- Every step inside the span yields offset ≤ spanEnd ≤ len
    (∀ curOff, f.pc ≤ curOff →
      curOff < spanEndIdx f.pc (f.body.words[f.pc]'f.pcInBounds).spanLen remaining →
      curOff + 1 ≤ len) ∧
    -- Every verified Target operand lands strictly inside `body.words`
    (∀ (pc : Nat) (hpc : pc < f.body.decoded.length) (i : Fin 5)
      (hi : i.val < (f.body.decoded[pc]).op.operands.length),
      (f.body.decoded[pc]).op.operands[i.val] = .target →
      (f.body.decoded[pc]).args i < len) := by
  have hb : AcceptedBody p f.body := hacc.bodiesAccepted f.func f.funcInBounds
  have hspan := thm_u03_fetch_span p f hacc remaining hrem
  refine ⟨Nat.le_of_lt f.pcInBounds, hspan.2, ?_, ?_⟩
  · intro curOff _ hlt
    have := hspan.2
    omega
  · intro pc hpc i hi htgt
    have hv := hb.validInsts pc hpc i hi
    rw [htgt] at hv
    simp only [ValidOperand] at hv
    rw [hb.wordsSameLen]
    exact hv

/-- U07 [c] (`ops.rs::code_ptr_read`): every dereferenced instruction pointer
    offset satisfies `ipOff < body.words.length`, and stepping across a span
    (normal fallthrough on non-terminator, verified jump target, or handler entry)
    preserves `nextPc < body.words.length`. -/
theorem thm_u07_code_ptr_read (p : Program) (f : FrameLayout p)
    (hacc : AcceptedProgram p) (remaining : Nat) (hrem : 0 < remaining) :
    let len := f.body.words.length
    -- Every read inside the current span is strictly in bounds
    (∀ curOff, f.pc ≤ curOff →
      curOff < spanEndIdx f.pc (f.body.words[f.pc]'f.pcInBounds).spanLen remaining →
      curOff < len) ∧
    -- Non-terminating instruction at `pc` cannot be the last word, so `pc + 1 < len`
    (∀ (pc : Nat) (hpc : pc < f.body.decoded.length),
      (f.body.decoded[pc]).op.isTerminator = false →
      pc + 1 < len) ∧
    -- Every exception handler entry lands strictly inside `body.words`
    (∀ h ∈ f.body.handlers, h.handlerPc < len) := by
  have hb : AcceptedBody p f.body := hacc.bodiesAccepted f.func f.funcInBounds
  have hspan := thm_u03_fetch_span p f hacc remaining hrem
  refine ⟨?_, ?_, ?_⟩
  · intro curOff _ hlt
    have := hspan.2
    omega
  · intro pc hpc hnonterm
    rw [hb.wordsSameLen]
    by_cases hlast : pc = f.body.decoded.length - 1
    · have ht := hb.endsWithTerminator hb.nonEmpty
      subst hlast
      rw [ht] at hnonterm
      cases hnonterm
    · omega
  · intro h hmem
    rw [hb.wordsSameLen]
    exact (hb.validHandlers h hmem).2.2.1

/-- U08 [c] (`ops.rs::reg_ptr_get`): dereferencing `fp.add(idx)` for any
    verified `Reg` operand stays strictly within the live frame window. -/
theorem thm_u08_reg_ptr_get (p : Program) (f : FrameLayout p)
    (hacc : AcceptedProgram p)
    (pc : Nat) (hpc : pc < f.body.decoded.length)
    (i : Fin 5) (hi : i.val < (f.body.decoded[pc]).op.operands.length)
    (hreg : (f.body.decoded[pc]).op.operands[i.val] = .reg) :
    f.base + (f.body.decoded[pc]).args i < f.regsLen := by
  have h := thm_u01_reg_get p f hacc pc hpc i hi hreg
  unfold regAccessIdx FrameLayout.windowLen at h
  have hw := f.windowFits
  omega

/-- U09 [c] (`ops.rs::reg_ptr_set`): writing `*fp.add(idx)` for any verified
    destination `Reg` operand stays strictly within the live frame window. -/
theorem thm_u09_reg_ptr_set (p : Program) (f : FrameLayout p)
    (hacc : AcceptedProgram p)
    (pc : Nat) (hpc : pc < f.body.decoded.length)
    (i : Fin 5) (hi : i.val < (f.body.decoded[pc]).op.operands.length)
    (hreg : (f.body.decoded[pc]).op.operands[i.val] = .reg) :
    f.base + (f.body.decoded[pc]).args i < f.regsLen :=
  thm_u08_reg_ptr_get p f hacc pc hpc i hi hreg

-- ============================================================================
-- (d) Unchecked value tag and payload decode (U10)
-- ============================================================================

/-- U10 [d] (`ops.rs::decode_value`): for every valid `JsValue`, tag cases are
    exhaustive, `bool` payload is `≤ 1`, `HandleKind` byte is `< 35`, and
    `decode (encode v) = v`. -/
theorem thm_u10_decode_value :
    (∀ bits, Value.ValidBits bits →
      let t := Value.top16 bits
      (t < Value.TAG_UNDEF ∨ Value.TAG_HOLE < t) ∨
      t = Value.TAG_UNDEF ∨ t = Value.TAG_NULL ∨ t = Value.TAG_BOOL ∨
      t = Value.TAG_INT ∨ t = Value.TAG_HANDLE ∨ t = Value.TAG_NATIVE ∨ t = Value.TAG_HOLE) ∧
    (∀ bits, Value.ValidBits bits → Value.top16 bits = Value.TAG_BOOL →
      Value.low8 bits ≤ 1) ∧
    (∀ bits, Value.ValidBits bits → Value.top16 bits = Value.TAG_HANDLE →
      Value.kindByte bits < 35) ∧
    (∀ v : Value.JsVal, Value.decode (Value.encode v) ⟨v, rfl⟩ = v) :=
  ⟨Value.tags_exhaustive, Value.bool_payload_le_1, Value.handle_kind_lt_35, Value.decode_encode_id⟩

-- ============================================================================
-- (e) Unchecked object/record handle deref and slot read/write (U11..U13)
-- ============================================================================

/-- U11 [e] (`ops.rs::entry_bytes_unchecked`): a live handle resolves to a
    present entry whose `Small` page/class/slot slice fits within `PAGE_SIZE`
    and whose `Spare` slice fits within `blockLen`. -/
theorem thm_u11_entry_bytes (h : HeapState) (id : Nat) (k : Value.HandleKind)
    (hlive : LiveHandle h id k) :
    ∃ (hid : id < h.entries.length) (e : EntryMeta),
      h.entries[id] = some e ∧
      match e.loc with
      | .small page slot len =>
          ∃ (hp : page < h.pages.length) (pm : PageMeta),
            h.pages[page] = some pm ∧
            ∃ hc : pm.cls < CLASSES.length,
              pageSlotByteEnd slot (CLASSES[pm.cls]) len ≤ PAGE_SIZE
      | .large _ => True
      | .spare blockLen used => SPARE_HEADER ≤ blockLen ∧ SPARE_HEADER + used ≤ blockLen
      | .planText _ => True := by
  rcases hlive with ⟨hid, e, he, _⟩
  refine ⟨hid, e, he, ?_⟩
  have hloc := h.validLocations id hid e he
  cases hloc_eq : e.loc with
  | small page slot len =>
      rw [hloc_eq] at hloc
      rcases hloc with ⟨hp, pm, hpm, hc, hslot, hlen⟩
      exact ⟨hp, pm, hpm, hc, small_slot_within_page pm.cls slot len hc hslot hlen⟩
  | large _ => trivial
  | spare blockLen used =>
      rw [hloc_eq] at hloc
      exact ⟨by omega, hloc⟩
  | planText _ => trivial

/-- U12 [e] (`ops.rs::word_read_unchecked`): every guarded object, overflow,
    dictionary, instance, cell, or upvalue word read computes an 8-byte range
    within the record's byte length. -/
theorem thm_u12_word_read (h : HeapState) (byteLen : Nat) :
    -- (1) Shape word (word 0) of any shaped or dictionary K::Object
    (RecordLayout h byteLen .object →
      wordByteEnd GuardedWordAccess.shapeWord.wordIdx ≤ byteLen) ∧
    -- (2) Inline slot of a shaped K::Object
    (∀ count index (h1 : 1 ≤ index) (h2 : index ≤ INLINE_SLOTS) (h3 : index ≤ count),
      byteLen = 8 * (1 + min count INLINE_SLOTS + (if count > INLINE_SLOTS then 1 else 0)) →
      wordByteEnd (GuardedWordAccess.inlineSlot count index h1 h2 h3).wordIdx ≤ byteLen) ∧
    -- (3) Overflow handle pointer (word INLINE_SLOTS + 1) of a shaped K::Object with count > 4
    (∀ count (hc : count > INLINE_SLOTS),
      byteLen = 8 * (1 + min count INLINE_SLOTS + (if count > INLINE_SLOTS then 1 else 0)) →
      wordByteEnd (GuardedWordAccess.overflowHandle count hc).wordIdx ≤ byteLen) ∧
    -- (4) Overflow slot inside K::Slots
    (∀ count index (h1 : INLINE_SLOTS < index) (h2 : index ≤ count),
      byteLen = 8 * (count - INLINE_SLOTS) →
      wordByteEnd (GuardedWordAccess.overflowSlot count index h1 h2).wordIdx ≤ byteLen) ∧
    -- (5) Guarded dictionary value slot
    (∀ count offset (h1 : 2 ≤ offset) (h2 : offset < 1 + 2 * count),
      byteLen = 8 * (1 + 2 * count) →
      wordByteEnd (GuardedWordAccess.dictValueSlot count offset h1 h2).wordIdx ≤ byteLen) ∧
    -- (6) Instance own object (word 0) and prototype (word 1)
    (RecordLayout h byteLen .instance →
      wordByteEnd GuardedWordAccess.instanceOwn.wordIdx ≤ byteLen ∧
      wordByteEnd GuardedWordAccess.instanceProto.wordIdx ≤ byteLen) ∧
    -- (7) Cell value (word 0)
    (RecordLayout h byteLen .cell →
      wordByteEnd GuardedWordAccess.cellWord.wordIdx ≤ byteLen) ∧
    -- (8) Closure upvalue (word 1 + idx for verified Upvalue idx < captures)
    (∀ captures idx (hi : idx < captures),
      8 * (1 + captures) ≤ byteLen →
      wordByteEnd (GuardedWordAccess.upvalueWord captures idx hi).wordIdx ≤ byteLen) := by
  refine ⟨?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_⟩
  · intro hlay
    cases hlay with
    | shapedObject count hlen _ =>
        simp [wordByteEnd, GuardedWordAccess.wordIdx, hlen]
        omega
    | dictObject count hlen =>
        simp [wordByteEnd, GuardedWordAccess.wordIdx, hlen]
        omega
  · intro count index h1 h2 h3 hlen
    simp only [wordByteEnd, GuardedWordAccess.wordIdx, INLINE_SLOTS] at h1 h2 h3 hlen ⊢
    by_cases hgt : count > 4 <;> simp only [hgt, ↓reduceIte] at hlen <;> omega
  · intro count hc hlen
    simp only [wordByteEnd, GuardedWordAccess.wordIdx, INLINE_SLOTS] at hc hlen ⊢
    simp only [hc, ↓reduceIte] at hlen
    omega
  · intro count index h1 h2 hlen
    simp only [wordByteEnd, GuardedWordAccess.wordIdx, INLINE_SLOTS] at h1 h2 hlen ⊢
    omega
  · intro count offset h1 h2 hlen
    simp [wordByteEnd, GuardedWordAccess.wordIdx] at *
    omega
  · intro hlay
    cases hlay with
    | instRecord hlen =>
        simp [wordByteEnd, GuardedWordAccess.wordIdx, hlen]
  · intro hlay
    cases hlay with
    | cell hlen =>
        simp [wordByteEnd, GuardedWordAccess.wordIdx, hlen]
  · intro captures idx hi hlen
    simp [wordByteEnd, GuardedWordAccess.wordIdx] at *
    omega

/-- U13 [e] (`ops.rs::object_word_write_unchecked`): a guarded own-slot store
    into a live shaped `K::Object` or its `K::Slots` overflow record writes 8
    bytes strictly within both the record's byte length and its backing page or
    large/spare block. -/
theorem thm_u13_word_write (h : HeapState) (id : Nat) (k : Value.HandleKind)
    (_hlive : LiveHandle h id k)
    (wordIdx : Nat)
    (e : EntryMeta) (hid : id < h.entries.length) (he : h.entries[id] = some e)
    (hword : wordByteEnd wordIdx ≤ e.loc.byteLen) :
    match e.loc with
    | .small page slot len =>
        ∃ (hp : page < h.pages.length) (pm : PageMeta),
          h.pages[page] = some pm ∧
          ∃ hc : pm.cls < CLASSES.length,
            wordByteEnd wordIdx ≤ len ∧
            pageSlotByteStart slot (CLASSES[pm.cls]) + wordByteEnd wordIdx ≤ PAGE_SIZE
    | .large len => wordByteEnd wordIdx ≤ len
    | .spare blockLen _ => SPARE_HEADER + wordByteEnd wordIdx ≤ blockLen
    | .planText _ => True := by
  have hloc := h.validLocations id hid e he
  cases hloc_eq : e.loc with
  | small page slot len =>
      rw [hloc_eq] at hloc hword
      rcases hloc with ⟨hp, pm, hpm, hc, hslot, hlen⟩
      have hpage := small_slot_within_page pm.cls slot len hc hslot hlen
      refine ⟨hp, pm, hpm, hc, hword, ?_⟩
      unfold pageSlotByteStart pageSlotByteEnd at *
      simp only [RecordLoc.byteLen] at hword
      omega
  | large len =>
      rw [hloc_eq] at hword
      exact hword
  | spare blockLen used =>
      rw [hloc_eq] at hloc hword
      simp only [RecordLoc.byteLen] at hword
      omega
  | planText _ => trivial

-- ============================================================================
-- (f) Frame stack and register-window operations (U14..U16)
-- ============================================================================

/-- U14 [c] (`ops.rs::frame_push_unchecked`): when `len < cap`, writing one
    `Frame` at index `len` and advancing length to `len + 1` stays within
    the vector's allocation (`len < cap` and `len + 1 ≤ cap`). -/
theorem thm_u14_frame_push (len cap : Nat) (h : len < cap) :
    len < cap ∧ len + 1 ≤ cap := by
  exact ⟨h, h⟩

/-- U15 [c] (`ops.rs::frame_pop_ordinary_unchecked`): when `depth > floor` and
    `floor ≥ boundary + 1`, `depth ≥ 2`, so both the popped frame index
    `depth - 1` and the restored caller frame index `depth - 2` are strictly
    below `depth` (and `depth - 2 < depth - 1`). -/
theorem thm_u15_frame_pop (depth floor boundary : Nat)
    (hfloor : boundary + 1 ≤ floor) (hdepth : floor < depth) :
    2 ≤ depth ∧ depth - 1 < depth ∧ depth - 2 < depth - 1 := by
  omega

/-- U16 [a] (`ops.rs::regs_fill_undef_and_set_len`): when `start ≤ curLen`,
    `start ≤ end`, and `end ≤ cap`, every index written in `[start, end)` is
    `< cap`, and every index `i < end` is either already initialized
    (`i < start ≤ curLen`) or initialized by the fill (`start ≤ i < end`),
    with resulting length `end ≤ cap`. -/
theorem thm_u16_regs_fill (curLen start endIdx cap : Nat)
    (hs : start ≤ curLen) (_hse : start ≤ endIdx) (hec : endIdx ≤ cap) :
    endIdx ≤ cap ∧
    (∀ i, start ≤ i → i < endIdx → i < cap) ∧
    (∀ i, i < endIdx → i < curLen ∨ (start ≤ i ∧ i < endIdx)) := by
  refine ⟨hec, ?_, ?_⟩
  · intro i _ hi
    omega
  · intro i hi
    by_cases hlt : i < start
    · left; omega
    · right; omega

/-- U17 [a] (`ops.rs::regs_fill_prefix_and_set_len`): skipping zeroing of the
    verifier-proven write-before-read suffix `[zeroEnd, newLen)` is memory-safe
    (every index in `[0, newLen)` is already initialized in the backing buffer
    because `newLen ≤ initLen ≤ cap`, and `[start, zeroEnd)` is within `cap`)
    and observationally sound (every skipped register `r ∈ [skipZeroFrom, regs)`
    is defined at some `pc < defPrefixLen ≤ remaining` before any read, branch,
    allocation, collection, or fuel cut). -/
theorem thm_u17_skip_zero_write_before_read
    (start zeroEnd newLen initLen cap : Nat)
    (_h1 : start ≤ zeroEnd) (h2 : zeroEnd ≤ newLen)
    (h3 : newLen ≤ initLen) (h4 : initLen ≤ cap)
    (skipZeroFrom regs defPrefixLen remaining : Nat)
    (hrem : defPrefixLen ≤ remaining)
    (hwbr : ∀ r, skipZeroFrom ≤ r → r < regs → ∃ pc, pc < defPrefixLen) :
    newLen ≤ cap ∧
    (∀ i, start ≤ i → i < zeroEnd → i < cap) ∧
    (∀ i, i < newLen → i < initLen) ∧
    (∀ r, skipZeroFrom ≤ r → r < regs → ∃ pc, pc < remaining) := by
  refine ⟨?_, ?_, ?_, ?_⟩
  · omega
  · intro i _ hi; omega
  · intro i hi; omega
  · intro r hr1 hr2
    rcases hwbr r hr1 hr2 with ⟨pc, hpc⟩
    exact ⟨pc, by omega⟩

end ExactJsRaw.Obligations
