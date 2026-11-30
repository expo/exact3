import ExactJsRaw.Verifier
import ExactJsRaw.Value

/-!
Frame layout, heap handle table, small-page allocator, shaped object layout,
and unchecked access index models (`js/vm/src/vm.rs`, `js/vm/src/heap.rs`,
`js/vm/src/heap_image.rs`, `js/vm/src/shape.rs`, `js/vm/src/snapshot.rs`,
`js/vm/src/ic.rs`, `js/vm/src/gc.rs`).
-/

namespace ExactJsRaw

/-- Page and object layout constants (`js/vm/src/heap.rs:6-9, 55`, `js/vm/src/shape.rs:9`). -/
def PAGE_SIZE : Nat := 16384
def SPARE_HEADER : Nat := 8
def INLINE_SLOTS : Nat := 4

/-- Size classes (`js/vm/src/heap.rs:7-9`). -/
def CLASSES : List Nat :=
  [16, 32, 48, 64, 96, 128, 192, 256, 384, 512, 768, 1024, 2048, 4096]

theorem CLASSES_len : CLASSES.length = 14 := rfl

theorem CLASSES_pos (c : Nat) (h : c < CLASSES.length) : 0 < CLASSES[c] := by
  match c with
  | 0 | 1 | 2 | 3 | 4 | 5 | 6 | 7 | 8 | 9 | 10 | 11 | 12 | 13 => simp [CLASSES]
  | _ + 14 => simp [CLASSES] at h; omega

/-- Active frame layout invariant maintained by `Realm::frame`, `frame_in_place`,
    `push_suspended`, `pop`, `load`, and `snapshot::restore`
    (`vm.rs:88-204`, `suspension.rs:130-163`, `door.rs:374-376`, `snapshot.rs:468-490, 999-1009`). -/
structure FrameLayout (p : Program) where
  func : Nat
  funcInBounds : func < p.functions.length
  pc : Nat
  base : Nat
  regsLen : Nat
  globalsLen : Nat
  turnStringsLen : Nat
  turnStringsActive : Bool
  sitesLen : Nat
  sitesAllocated : Bool
  pcInBounds : pc < (p.functions[func]'funcInBounds).words.length
  windowFits : base + (p.functions[func]'funcInBounds).registers ≤ regsLen
  globalsAligned : globalsLen = p.globals
  turnStringsAligned : turnStringsActive = true → turnStringsLen = p.constants.length
  sitesAligned : sitesAllocated = true → sitesLen = (p.functions[func]'funcInBounds).sites

/-- The active function body of a `FrameLayout`. -/
def FrameLayout.body {p : Program} (f : FrameLayout p) : Body :=
  p.functions[f.func]'f.funcInBounds

/-- Slice length of `&mut self.regs[base..]` (`vm.rs:293`). -/
def FrameLayout.windowLen {p : Program} (f : FrameLayout p) : Nat :=
  f.regsLen - f.base

/-- Heap page metadata (`js/vm/src/heap.rs:40-47`). -/
structure PageMeta where
  cls : Nat
  next : Nat
  deriving DecidableEq, Repr

/-- Record storage location (`js/vm/src/heap.rs:49-54`). -/
inductive RecordLoc where
  | small (page slot len : Nat)
  | large (len : Nat)
  | spare (blockLen used : Nat)
  | planText (len : Nat)
  deriving DecidableEq, Repr

/-- Logical byte length of a record (`js/vm/src/heap.rs:332-346`). -/
def RecordLoc.byteLen : RecordLoc → Nat
  | .small _ _ len => len
  | .large len => len
  | .spare _ used => used
  | .planText len => len

/-- Handle table entry (`js/vm/src/heap.rs:76-84`). -/
structure EntryMeta where
  kind : Value.HandleKind
  loc : RecordLoc
  deriving DecidableEq, Repr

/-- Abstract heap state for bounds reasoning (`js/vm/src/heap.rs:88-112`). -/
structure HeapState where
  entries : List (Option EntryMeta)
  pages : List (Option PageMeta)
  /-- Valid location invariant maintained by `Heap::location` (`heap.rs:403-483`)
      and checked by `Heap::decode` (`heap_image.rs:84-252`). -/
  validLocations :
    ∀ (id : Nat) (h : id < entries.length) (e : EntryMeta),
      entries[id] = some e →
      match e.loc with
      | .small page slot len =>
          ∃ (hp : page < pages.length) (pm : PageMeta),
            pages[page] = some pm ∧
            ∃ hc : pm.cls < CLASSES.length,
              slot < PAGE_SIZE / CLASSES[pm.cls] ∧
              len ≤ CLASSES[pm.cls]
      | .large _ => True
      | .spare blockLen used => SPARE_HEADER + used ≤ blockLen
      | .planText _ => e.kind = .string

/-- A live handle of expected kind in `HeapState`. -/
def LiveHandle (h : HeapState) (id : Nat) (k : Value.HandleKind) : Prop :=
  ∃ (hid : id < h.entries.length) (e : EntryMeta),
    h.entries[id] = some e ∧ e.kind = k

/-- Word layout invariants enforced at allocation (`shape.rs:817-832`, `object.rs:124`,
    `vm.rs:723, 737-786`) and restore (`snapshot.rs:350-415, 533-595`). -/
inductive RecordLayout (h : HeapState) (byteLen : Nat) : Value.HandleKind → Prop where
  /-- Shaped `K::Object` with `count` properties (`shape.rs:817-832`, `snapshot.rs:363-377`). -/
  | shapedObject (count : Nat)
      (hlen : byteLen = 8 * (1 + min count INLINE_SLOTS + (if count > INLINE_SLOTS then 1 else 0)))
      (overflow : count > INLINE_SLOTS →
        ∃ (ovId : Nat) (ovByteLen : Nat),
          LiveHandle h ovId .slots ∧
          ovByteLen = 8 * (count - INLINE_SLOTS)) :
      RecordLayout h byteLen .object
  /-- Dictionary `K::Object` with `count` key/value pairs (`snapshot.rs:380-387`). -/
  | dictObject (count : Nat) (hlen : byteLen = 8 * (1 + 2 * count)) :
      RecordLayout h byteLen .object
  /-- Overflow `K::Slots` record (`snapshot.rs:372-375, 534`). -/
  | slots (extra : Nat) (hlen : byteLen = 8 * extra) :
      RecordLayout h byteLen .slots
  /-- `K::Instance` record: word 0 is own object, word 1 is prototype (`object.rs:124`, `snapshot.rs:410`). -/
  | instRecord (hlen : byteLen = 16) :
      RecordLayout h byteLen .instance
  /-- `K::Cell` record: 1 word (`vm.rs:723`, `snapshot.rs:533`). -/
  | cell (hlen : byteLen = 8) :
      RecordLayout h byteLen .cell
  /-- `K::Closure` record for a function with `captures` upvalues (`verify.rs:474-488`, `snapshot.rs:577-582`). -/
  | closure (captures : Nat) (hlen : 8 * (1 + captures) ≤ byteLen) :
      RecordLayout h byteLen .closure

/-- Guarded IC slot access kinds (`js/vm/src/ic.rs:244-328, 573-676`, `gc.rs:211, 389`). -/
inductive GuardedWordAccess where
  | shapeWord                                           -- word 0 of any K::Object
  | inlineSlot (count index : Nat) (h1 : 1 ≤ index) (h2 : index ≤ INLINE_SLOTS) (h3 : index ≤ count)
  | overflowHandle (count : Nat) (h : count > INLINE_SLOTS)
  | overflowSlot (count index : Nat) (h1 : INLINE_SLOTS < index) (h2 : index ≤ count)
  | dictValueSlot (count offset : Nat) (h1 : 2 ≤ offset) (h2 : offset < 1 + 2 * count)
  | instanceOwn                                         -- word 0 of K::Instance
  | instanceProto                                       -- word 1 of K::Instance
  | cellWord                                            -- word 0 of K::Cell
  | upvalueWord (captures idx : Nat) (h : idx < captures)

/-- Computed word index for each guarded access (`js/vm/src/raw/dispatch.rs`). -/
def GuardedWordAccess.wordIdx : GuardedWordAccess → Nat
  | .shapeWord                => 0
  | .inlineSlot _ index _ _ _ => index
  | .overflowHandle _ _       => INLINE_SLOTS + 1
  | .overflowSlot _ index _ _ => index - INLINE_SLOTS - 1
  | .dictValueSlot _ off _ _  => off
  | .instanceOwn              => 0
  | .instanceProto            => 1
  | .cellWord                 => 0
  | .upvalueWord _ idx _      => 1 + idx

/-- Unchecked index computations modeled directly from `js/vm/src/raw/ops.rs`. -/
def regAccessIdx (regOperand : Nat) : Nat := regOperand
def spanEndIdx (pc spanLen remaining : Nat) : Nat := pc + min spanLen remaining
def pageSlotByteStart (slot width : Nat) : Nat := slot * width
def pageSlotByteEnd (slot width len : Nat) : Nat := slot * width + len
def wordByteEnd (wordIdx : Nat) : Nat := (wordIdx + 1) * 8

end ExactJsRaw
