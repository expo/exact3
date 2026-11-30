/-!
Formal model of the NaN-boxed `JsValue` encoding (`js/vm/src/value.rs:4-184`)
and the unchecked decoder `raw::ops::decode_value` (`js/vm/src/raw/ops.rs`, U10).

Proves:
1. Every valid `HandleKind` discriminant is `< 35`.
2. Every valid encoded `Bool` has low byte `≤ 1`.
3. Tag classes are disjoint and exhaustive over valid values.
4. Decoding after encoding is the exact identity (`decode_encode_id`).
-/

namespace ExactJsRaw.Value

/-- All 35 heap handle kinds (`js/vm/src/value.rs:4-40`). -/
inductive HandleKind where
  | object | array | string | closure | cell | arrayBuffer | typedArray
  | promise | map | set | weakMap | weakSet | weakRef | finalizationRegistry
  | recordView | iterator | nativeFn | cls | instance | getter | symbol
  | slots | builtinFn | boundFn | primitiveBox | enumeration | generator
  | suspended | iteratorRecord | asyncGenerator | asyncRequest | proxy
  | bigInt | date | moduleNamespace
  deriving DecidableEq, Repr

/-- Discriminant value matching `#[repr(u8)]` (`js/vm/src/value.rs:3-40`). -/
def HandleKind.toNat : HandleKind → Nat
  | .object               => 0
  | .array                => 1
  | .string               => 2
  | .closure              => 3
  | .cell                 => 4
  | .arrayBuffer          => 5
  | .typedArray           => 6
  | .promise              => 7
  | .map                  => 8
  | .set                  => 9
  | .weakMap              => 10
  | .weakSet              => 11
  | .weakRef              => 12
  | .finalizationRegistry => 13
  | .recordView           => 14
  | .iterator             => 15
  | .nativeFn             => 16
  | .cls                  => 17
  | .instance             => 18
  | .getter               => 19
  | .symbol               => 20
  | .slots                => 21
  | .builtinFn            => 22
  | .boundFn              => 23
  | .primitiveBox         => 24
  | .enumeration          => 25
  | .generator            => 26
  | .suspended            => 27
  | .iteratorRecord       => 28
  | .asyncGenerator       => 29
  | .asyncRequest         => 30
  | .proxy                => 31
  | .bigInt               => 32
  | .date                 => 33
  | .moduleNamespace      => 34

/-- Unchecked inverse of `HandleKind.toNat` on `n < 35`, modeling
    `core::mem::transmute::<u8, HandleKind>(kind_byte)` (`js/vm/src/raw/ops.rs`). -/
def HandleKind.decodeUnchecked (n : Nat) (h : n < 35) : HandleKind :=
  match n with
  | 0  => .object
  | 1  => .array
  | 2  => .string
  | 3  => .closure
  | 4  => .cell
  | 5  => .arrayBuffer
  | 6  => .typedArray
  | 7  => .promise
  | 8  => .map
  | 9  => .set
  | 10 => .weakMap
  | 11 => .weakSet
  | 12 => .weakRef
  | 13 => .finalizationRegistry
  | 14 => .recordView
  | 15 => .iterator
  | 16 => .nativeFn
  | 17 => .cls
  | 18 => .instance
  | 19 => .getter
  | 20 => .symbol
  | 21 => .slots
  | 22 => .builtinFn
  | 23 => .boundFn
  | 24 => .primitiveBox
  | 25 => .enumeration
  | 26 => .generator
  | 27 => .suspended
  | 28 => .iteratorRecord
  | 29 => .asyncGenerator
  | 30 => .asyncRequest
  | 31 => .proxy
  | 32 => .bigInt
  | 33 => .date
  | 34 => .moduleNamespace
  | _ + 35 => absurd h (by omega)

theorem HandleKind.toNat_lt_35 (k : HandleKind) : k.toNat < 35 := by
  cases k <;> decide

theorem HandleKind.decodeUnchecked_toNat (k : HandleKind) :
    HandleKind.decodeUnchecked k.toNat k.toNat_lt_35 = k := by
  cases k <;> rfl

/-- Tag constants (`js/vm/src/value.rs:88-100`). -/
def TAG_UNDEF  : Nat := 0x7ff9
def TAG_NULL   : Nat := 0x7ffa
def TAG_BOOL   : Nat := 0x7ffb
def TAG_INT    : Nat := 0x7ffc
def TAG_HANDLE : Nat := 0x7ffd
def TAG_NATIVE : Nat := 0x7ffe
def TAG_HOLE   : Nat := 0x7fff

/-- Canonical NaN-boxed float bit patterns (`js/vm/src/value.rs:89, 101-103, 158-159`):
    either non-NaN IEEE-754 binary64 bits or canonical quiet `NAN = 0x7ff8_0000_0000_0000`.
    In particular, the top 16 bits are never in `[0x7ff9, 0x7fff]`. -/
def isCanonicalFloatBits (bits : Nat) : Prop :=
  bits < 18446744073709551616 ∧
  let tag := bits / 281474976710656
  tag < TAG_UNDEF ∨ TAG_HOLE < tag

/-- Exhaustive tag classification returned by `decode_value`. -/
inductive ValueTag where
  | float | undefined | null | bool | int | handle | native | hole
  deriving DecidableEq, Repr

/-- Abstract semantic value carried by a valid `JsValue`. -/
inductive JsVal where
  | float (bits : Nat) (hcanon : isCanonicalFloatBits bits)
  | undefined
  | null
  | bool (b : Bool)
  | int (n : Nat) (h32 : n < 4294967296)
  | handle (kind : HandleKind) (id : Nat) (h32 : id < 4294967296)
  | native (id : Nat) (hbound : id < 0x30000)
  | hole

def boolBit : Bool → Nat
  | false => 0
  | true  => 1

/-- Bitwise encoding (`js/vm/src/value.rs:88-144`). -/
def encode : JsVal → Nat
  | .float bits _      => bits
  | .undefined         => TAG_UNDEF * 281474976710656
  | .null              => TAG_NULL * 281474976710656
  | .bool b            => TAG_BOOL * 281474976710656 + boolBit b
  | .int n _           => TAG_INT * 281474976710656 + n
  | .handle k id _     => TAG_HANDLE * 281474976710656 + k.toNat * 4294967296 + id
  | .native id _       => TAG_NATIVE * 281474976710656 + id
  | .hole              => TAG_HOLE * 281474976710656

/-- Top 16 bits of a 64-bit value word (`(bits >> 48) as u16`). -/
def top16 (bits : Nat) : Nat := bits / 281474976710656

/-- Low byte (`bits as u8`). -/
def low8 (bits : Nat) : Nat := bits % 256

/-- Handle-kind byte (`(bits >> 32) as u8`). -/
def kindByte (bits : Nat) : Nat := (bits / 4294967296) % 256

/-- Low 32-bit payload (`bits as u32`). -/
def low32 (bits : Nat) : Nat := bits % 4294967296

/-- Predicate characterizing valid 64-bit `JsValue` words (`js/vm/src/value.rs:175-183`,
    `js/vm/src/heap.rs:784-790`, `js/vm/src/verify.rs:154-158`). -/
def ValidBits (bits : Nat) : Prop :=
  ∃ v : JsVal, encode v = bits

/-- Value tag classifier matching `decode_value` (`js/vm/src/raw/ops.rs`). -/
def classifyTag (bits : Nat) : ValueTag :=
  let t := top16 bits
  if t < TAG_UNDEF ∨ TAG_HOLE < t then .float
  else if t = TAG_UNDEF then .undefined
  else if t = TAG_NULL then .null
  else if t = TAG_BOOL then .bool
  else if t = TAG_INT then .int
  else if t = TAG_HANDLE then .handle
  else if t = TAG_NATIVE then .native
  else .hole

theorem encode_lt_u64 (v : JsVal) : encode v < 18446744073709551616 := by
  cases v with
  | float bits h => exact h.1
  | undefined => dsimp only [encode, TAG_UNDEF]; omega
  | null => dsimp only [encode, TAG_NULL]; omega
  | bool b => cases b <;> (dsimp only [encode, boolBit, TAG_BOOL]; omega)
  | int n h32 => dsimp only [encode, TAG_INT]; omega
  | handle k id h32 =>
      have hk := k.toNat_lt_35
      dsimp only [encode, TAG_HANDLE]
      omega
  | native id hb => dsimp only [encode, TAG_NATIVE]; omega
  | hole => dsimp only [encode, TAG_HOLE]; omega

theorem top16_encode (v : JsVal) :
    match v with
    | .float bits _ => top16 (encode v) = bits / 281474976710656
    | .undefined    => top16 (encode v) = TAG_UNDEF
    | .null         => top16 (encode v) = TAG_NULL
    | .bool _       => top16 (encode v) = TAG_BOOL
    | .int _ _      => top16 (encode v) = TAG_INT
    | .handle _ _ _ => top16 (encode v) = TAG_HANDLE
    | .native _ _   => top16 (encode v) = TAG_NATIVE
    | .hole         => top16 (encode v) = TAG_HOLE := by
  cases v with
  | float _ _ => rfl
  | undefined => dsimp only [encode, top16, TAG_UNDEF]
  | null => dsimp only [encode, top16, TAG_NULL]
  | bool b => cases b <;> dsimp only [encode, top16, boolBit, TAG_BOOL]
  | int n h32 => dsimp only [encode, top16, TAG_INT]; omega
  | handle k id h32 =>
      have hk := k.toNat_lt_35
      dsimp only [encode, top16, TAG_HANDLE]
      omega
  | native id hb => dsimp only [encode, top16, TAG_NATIVE]; omega
  | hole => dsimp only [encode, top16, TAG_HOLE]

/-- Exhaustiveness: every valid `JsValue` word falls into the exact tag branch
    of `decode_value`, and the `unreachable_unchecked` arm is impossible. -/
theorem tags_exhaustive (bits : Nat) (hv : ValidBits bits) :
    let t := top16 bits
    (t < TAG_UNDEF ∨ TAG_HOLE < t) ∨
    t = TAG_UNDEF ∨ t = TAG_NULL ∨ t = TAG_BOOL ∨
    t = TAG_INT ∨ t = TAG_HANDLE ∨ t = TAG_NATIVE ∨ t = TAG_HOLE := by
  rcases hv with ⟨v, rfl⟩
  cases v with
  | float b hc => left; exact hc.2
  | undefined => right; left; exact top16_encode .undefined
  | null => right; right; left; exact top16_encode .null
  | bool b => right; right; right; left; exact top16_encode (.bool b)
  | int n h => right; right; right; right; left; exact top16_encode (.int n h)
  | handle k id h => right; right; right; right; right; left; exact top16_encode (.handle k id h)
  | native id h => right; right; right; right; right; right; left; exact top16_encode (.native id h)
  | hole => right; right; right; right; right; right; right; exact top16_encode .hole

/-- Soundness of `transmute::<u8, bool>(bits as u8)` in U10. -/
theorem bool_payload_le_1 (bits : Nat) (hv : ValidBits bits) (ht : top16 bits = TAG_BOOL) :
    low8 bits ≤ 1 := by
  rcases hv with ⟨v, rfl⟩
  cases v with
  | float b hc =>
      have h2 := hc.2
      dsimp only [encode, top16, TAG_UNDEF, TAG_BOOL, TAG_HOLE] at ht h2
      omega
  | bool b => cases b <;> (dsimp only [encode, low8, boolBit, TAG_BOOL]; omega)
  | undefined => have := top16_encode .undefined; rw [this] at ht; dsimp only [TAG_UNDEF, TAG_BOOL] at ht; omega
  | null => have := top16_encode .null; rw [this] at ht; dsimp only [TAG_NULL, TAG_BOOL] at ht; omega
  | int n h => have := top16_encode (.int n h); rw [this] at ht; dsimp only [TAG_INT, TAG_BOOL] at ht; omega
  | handle k id h => have := top16_encode (.handle k id h); rw [this] at ht; dsimp only [TAG_HANDLE, TAG_BOOL] at ht; omega
  | native id h => have := top16_encode (.native id h); rw [this] at ht; dsimp only [TAG_NATIVE, TAG_BOOL] at ht; omega
  | hole => have := top16_encode .hole; rw [this] at ht; dsimp only [TAG_HOLE, TAG_BOOL] at ht; omega

/-- Soundness of `transmute::<u8, HandleKind>((bits >> 32) as u8)` in U10. -/
theorem handle_kind_lt_35 (bits : Nat) (hv : ValidBits bits) (ht : top16 bits = TAG_HANDLE) :
    kindByte bits < 35 := by
  rcases hv with ⟨v, rfl⟩
  cases v with
  | float b hc =>
      have h2 := hc.2
      dsimp only [encode, top16, TAG_UNDEF, TAG_HANDLE, TAG_HOLE] at ht h2
      omega
  | handle k id h32 =>
      have hk := k.toNat_lt_35
      dsimp only [encode, kindByte, TAG_HANDLE]
      omega
  | undefined => have := top16_encode .undefined; rw [this] at ht; dsimp only [TAG_UNDEF, TAG_HANDLE] at ht; omega
  | null => have := top16_encode .null; rw [this] at ht; dsimp only [TAG_NULL, TAG_HANDLE] at ht; omega
  | bool b => have := top16_encode (.bool b); rw [this] at ht; dsimp only [TAG_BOOL, TAG_HANDLE] at ht; omega
  | int n h => have := top16_encode (.int n h); rw [this] at ht; dsimp only [TAG_INT, TAG_HANDLE] at ht; omega
  | native id h => have := top16_encode (.native id h); rw [this] at ht; dsimp only [TAG_NATIVE, TAG_HANDLE] at ht; omega
  | hole => have := top16_encode .hole; rw [this] at ht; dsimp only [TAG_HOLE, TAG_HANDLE] at ht; omega

/-- Helper: native payload bound when `top16 bits = TAG_NATIVE`. -/
theorem native_payload_bound (bits : Nat) (hv : ValidBits bits) (ht : top16 bits = TAG_NATIVE) :
    low32 bits < 0x30000 := by
  rcases hv with ⟨v, rfl⟩
  cases v with
  | float b hc =>
      have h2 := hc.2
      dsimp only [encode, top16, TAG_UNDEF, TAG_NATIVE, TAG_HOLE] at ht h2
      omega
  | native id hb =>
      dsimp only [encode, low32, TAG_NATIVE]
      omega
  | undefined => have := top16_encode .undefined; rw [this] at ht; dsimp only [TAG_UNDEF, TAG_NATIVE] at ht; omega
  | null => have := top16_encode .null; rw [this] at ht; dsimp only [TAG_NULL, TAG_NATIVE] at ht; omega
  | bool b => have := top16_encode (.bool b); rw [this] at ht; dsimp only [TAG_BOOL, TAG_NATIVE] at ht; omega
  | int n h => have := top16_encode (.int n h); rw [this] at ht; dsimp only [TAG_INT, TAG_NATIVE] at ht; omega
  | handle k id h => have := top16_encode (.handle k id h); rw [this] at ht; dsimp only [TAG_HANDLE, TAG_NATIVE] at ht; omega
  | hole => have := top16_encode .hole; rw [this] at ht; dsimp only [TAG_HOLE, TAG_NATIVE] at ht; omega

/-- Helper: canonical float bits when `top16 bits` is outside `[TAG_UNDEF, TAG_HOLE]`. -/
theorem float_bits_canonical (bits : Nat) (hv : ValidBits bits)
    (ht : top16 bits < TAG_UNDEF ∨ TAG_HOLE < top16 bits) :
    isCanonicalFloatBits bits := by
  rcases hv with ⟨v, rfl⟩
  exact ⟨encode_lt_u64 v, ht⟩

/-- Unchecked value decoder modeling `raw::ops::decode_value` (`js/vm/src/raw/ops.rs`). -/
def decode (bits : Nat) (hv : ValidBits bits) : JsVal :=
  if hflt : top16 bits < TAG_UNDEF ∨ TAG_HOLE < top16 bits then
    .float bits (float_bits_canonical bits hv hflt)
  else if htU : top16 bits = TAG_UNDEF then .undefined
  else if htN : top16 bits = TAG_NULL then .null
  else if htB : top16 bits = TAG_BOOL then .bool (low8 bits = 1)
  else if htI : top16 bits = TAG_INT then .int (low32 bits) (Nat.mod_lt _ (by omega))
  else if htH : top16 bits = TAG_HANDLE then
    .handle (HandleKind.decodeUnchecked (kindByte bits) (handle_kind_lt_35 bits hv htH))
            (low32 bits) (Nat.mod_lt _ (by omega))
  else if htNat : top16 bits = TAG_NATIVE then
    .native (low32 bits) (native_payload_bound bits hv htNat)
  else .hole

/-- Decoding after encoding is the exact identity for every `JsVal`. -/
theorem decode_encode_id (v : JsVal) :
    decode (encode v) ⟨v, rfl⟩ = v := by
  cases v with
  | float bits hc =>
      have hflt : top16 bits < TAG_UNDEF ∨ TAG_HOLE < top16 bits := hc.2
      dsimp only [encode]
      unfold decode
      rw [dite_eq_left_of_eq_true (eq_true hflt)]
  | undefined =>
      have ht : top16 (encode .undefined) = TAG_UNDEF := top16_encode .undefined
      simp [decode, ht, TAG_UNDEF, TAG_HOLE]
  | null =>
      have ht : top16 (encode .null) = TAG_NULL := top16_encode .null
      simp [decode, ht, TAG_UNDEF, TAG_NULL, TAG_HOLE]
  | bool b =>
      have ht : top16 (encode (.bool b)) = TAG_BOOL := top16_encode (.bool b)
      cases b
      · have hl : low8 (encode (.bool false)) = 0 := by dsimp only [encode, low8, boolBit, TAG_BOOL]
        simp [decode, ht, hl, TAG_UNDEF, TAG_NULL, TAG_BOOL, TAG_HOLE]
      · have hl : low8 (encode (.bool true)) = 1 := by dsimp only [encode, low8, boolBit, TAG_BOOL]
        simp [decode, ht, hl, TAG_UNDEF, TAG_NULL, TAG_BOOL, TAG_HOLE]
  | int n h32 =>
      have ht : top16 (encode (.int n h32)) = TAG_INT := top16_encode (.int n h32)
      have hmod : low32 (encode (.int n h32)) = n := by
        dsimp only [encode, low32, TAG_INT]; omega
      simp [decode, ht, hmod, TAG_UNDEF, TAG_NULL, TAG_BOOL, TAG_INT, TAG_HOLE]
  | handle k id h32 =>
      have ht : top16 (encode (.handle k id h32)) = TAG_HANDLE := top16_encode (.handle k id h32)
      have hk := k.toNat_lt_35
      have hkb : kindByte (encode (.handle k id h32)) = k.toNat := by
        dsimp only [encode, kindByte, TAG_HANDLE]; omega
      have hid : low32 (encode (.handle k id h32)) = id := by
        dsimp only [encode, low32, TAG_HANDLE]; omega
      simp [decode, ht, hkb, hid, TAG_UNDEF, TAG_NULL, TAG_BOOL, TAG_INT, TAG_HANDLE, TAG_HOLE,
            HandleKind.decodeUnchecked_toNat]
  | native id hb =>
      have ht : top16 (encode (.native id hb)) = TAG_NATIVE := top16_encode (.native id hb)
      have hid : low32 (encode (.native id hb)) = id := by
        dsimp only [encode, low32, TAG_NATIVE]; omega
      simp [decode, ht, hid, TAG_UNDEF, TAG_NULL, TAG_BOOL, TAG_INT, TAG_HANDLE, TAG_NATIVE, TAG_HOLE]
  | hole =>
      have ht : top16 (encode .hole) = TAG_HOLE := top16_encode .hole
      simp [decode, ht, TAG_UNDEF, TAG_NULL, TAG_BOOL, TAG_INT, TAG_HANDLE, TAG_NATIVE, TAG_HOLE]

end ExactJsRaw.Value
