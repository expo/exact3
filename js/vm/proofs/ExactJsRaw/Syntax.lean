/-!
Bytecode, packed word, and span syntax modeled from:
- `js/vm-api/src/bytecode.rs`
- `js/vm/src/verify.rs`
- `js/vm/src/dispatch.rs`
-/

namespace ExactJsRaw

/-- Operand classifications (`js/vm-api/src/bytecode.rs:59-74`). -/
inductive Operand where
  | reg | span | count | imm | bool | const | key | func
  | upvalue | global | shape | target | handler | site
  deriving DecidableEq, Repr

/-- Core opcodes relevant to the unchecked dispatch loop and verifier
    (`js/vm-api/src/bytecode.rs:107-137`, `js/vm/src/dispatch.rs:26-38`). -/
inductive Op where
  | loadConst | loadInt | loadUndef | loadNull | loadBool | move
  | loadGlobal | storeGlobal | loadUpvalue | loadCell
  | checkBinding | checkFuel
  | toNumber | toNumeric | not | strictEq | eq | isObject
  | add | sub | increment | decrement | mul | div | mod
  | lt | le | gt | ge
  | bitAnd | bitOr | bitXor | shl | shr | ushr
  | coreGlobal | getProp | setProp | getElem
  | jump | jumpIfTrue | jumpIfFalse
  | ret | throw
  | newClosure | newFunction
  | other (sig : List Operand)
  deriving DecidableEq, Repr

/-- Operand signature of each opcode (`js/vm-api/src/bytecode.rs:107-137`). -/
def Op.operands : Op → List Operand
  | .loadConst    => [.reg, .const]
  | .loadInt      => [.reg, .imm]
  | .loadUndef    => [.reg]
  | .loadNull     => [.reg]
  | .loadBool     => [.reg, .bool]
  | .move         => [.reg, .reg]
  | .loadGlobal   => [.reg, .global]
  | .storeGlobal  => [.global, .reg]
  | .loadUpvalue  => [.reg, .upvalue]
  | .loadCell     => [.reg, .reg]
  | .checkBinding => [.reg, .global, .global]
  | .checkFuel    => []
  | .toNumber     => [.reg, .reg]
  | .toNumeric    => [.reg, .reg]
  | .not          => [.reg, .reg]
  | .strictEq     => [.reg, .reg, .reg]
  | .eq           => [.reg, .reg, .reg]
  | .isObject     => [.reg, .reg]
  | .add | .sub | .increment | .decrement | .mul | .div | .mod
  | .lt | .le | .gt | .ge
  | .bitAnd | .bitOr | .bitXor | .shl | .shr | .ushr => [.reg, .reg, .reg]
  | .coreGlobal   => [.reg, .key]
  | .getProp      => [.reg, .reg, .key, .site]
  | .setProp      => [.reg, .key, .reg, .site]
  | .getElem      => [.reg, .reg, .reg]
  | .jump         => [.target]
  | .jumpIfTrue   => [.reg, .target]
  | .jumpIfFalse  => [.reg, .target]
  | .ret          => [.reg]
  | .throw        => [.reg]
  | .newClosure   => [.reg, .func, .span, .count]
  | .newFunction  => [.reg, .func, .span, .count, .imm]
  | .other sig    => sig

/-- Opcodes packed in immediate format (`js/vm/src/dispatch.rs:41-51`). -/
def Op.isImmediate : Op → Bool
  | .loadConst | .loadInt | .loadGlobal | .storeGlobal
  | .jump | .jumpIfTrue | .jumpIfFalse => true
  | _ => false

/-- Opcodes that continue a linear span (`js/vm/src/dispatch.rs:15-38`). -/
def Op.isLinear : Op → Bool
  | .loadConst | .loadInt | .loadUndef | .loadNull | .loadBool
  | .loadGlobal | .storeGlobal | .loadUpvalue | .loadCell
  | .move | .checkBinding | .checkFuel
  | .toNumber | .toNumeric | .add | .sub | .increment | .decrement
  | .mul | .div | .mod | .lt | .le | .gt | .ge | .not
  | .strictEq | .eq | .isObject
  | .bitAnd | .bitOr | .bitXor | .shl | .shr | .ushr
  | .coreGlobal | .getProp | .getElem => true
  | _ => false

/-- Terminating opcodes allowed at function end (`js/vm/src/verify.rs:329-335`). -/
def Op.isTerminator : Op → Bool
  | .ret | .throw | .jump => true
  | _ => false

/-- Decoded instruction (`js/vm/src/verify.rs:21-25`). -/
structure Instruction where
  op : Op
  args : Fin 5 → Nat

/-- Exception handler range (`js/vm-api/src/bytecode.rs:144-149`). -/
structure HandlerRange where
  startPc : Nat
  endPc : Nat
  handlerPc : Nat
  catchReg : Nat
  deriving DecidableEq, Repr

/-- Constant pool entry (`js/vm/src/verify.rs:26-29`). -/
inductive Literal where
  | word (bits : UInt64)
  | string (bytesLen : Nat)
  deriving DecidableEq, Repr

/-- Encoded dispatch word tag (`js/vm/src/dispatch.rs:91-136`). -/
inductive PackedKind where
  | inline (op : Op) (a b c d imm : Nat)
  | wide (idx : Nat)
  | reduction (idx : Nat)
  deriving DecidableEq, Repr

/-- Packed word carrying its span length (`js/vm/src/dispatch.rs:97-157`). -/
structure Word where
  kind : PackedKind
  spanLen : Nat
  deriving DecidableEq, Repr

/-- Verified function body (`js/vm/src/verify.rs:30-46`). -/
structure Body where
  sites : Nat
  registers : Nat
  captures : Nat
  exported : Bool
  decoded : List Instruction
  words : List Word
  wideCount : Nat
  reductionCount : Nat
  handlers : List HandlerRange

/-- Verified program (`js/vm/src/verify.rs:55-71`). -/
structure Program where
  constants : List Literal
  helpersLen : Nat
  shapesCount : Nat
  functions : List Body
  globals : Nat
  fuelVersion : Nat

/-- Maximum span length (`js/vm/src/dispatch.rs:95`). -/
def maxSpan : Nat := 1024

/-- Reverse span computation matching `Word::set_spans` (`js/vm/src/dispatch.rs:138-153`). -/
def computeSpansAux : List Word → Nat → List Nat
  | [], _ => []
  | w :: rest, tail =>
      match w.kind with
      | .reduction _ => 1 :: computeSpansAux rest 0
      | .wide _ => 1 :: computeSpansAux rest 1
      | .inline op _ _ _ _ _ =>
          let nextTail := if op.isLinear then min (tail + 1) maxSpan else 1
          nextTail :: computeSpansAux rest nextTail

def computeSpans (words : List Word) : List Nat :=
  (computeSpansAux words.reverse 0).reverse

end ExactJsRaw
