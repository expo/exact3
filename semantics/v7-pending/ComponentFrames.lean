/-
Staged Format-7 PIC ComponentDef runtime frame operational semantics and
theorem statements (`LLP 1227.003` D6, `LLP 1228.002` D1–D2).

Staged outside `semantics/Contract/` while running on hosts without a Lean 4
toolchain so `semantic-recorded-gate` continues to verify the unmodified
`semantics/Contract/` sources against `semantics/gate/expectations.json`.
On a Lean-equipped host, fold into `semantics/Contract/ComponentFrames.lean`
and run:

  lake build && cargo run --locked -p contract-difftest -- gate --refresh
-/

namespace Contract.ComponentFrames.V7Pending

/-- Explicit lexical execution environment carrying `codeOwnerDef` (`LLP 1228.002` D2.1). -/
structure Env where
  frame : Nat
  scope : Nat
  codeOwnerDef : Nat
  deriving DecidableEq, Repr

/-- Dual read domain across component boundaries (`LLP 1227.003` D2.3). -/
inductive ReadDomain where
  | confirmed
  | optimistic
  deriving DecidableEq, Repr

/-- Structural step along `mount_parent` forming a history-independent `CanonicalFramePath`. -/
inductive FrameStep where
  | useSite (anchorId : Nat)
  | arm (armIdx : Nat)
  | rowInt (k : Int)
  | rowStr (k : String)
  | outlet (ordinal : Nat)
  deriving DecidableEq, Repr

abbrev CanonicalFramePath := List FrameStep

/-- Frame lifecycle states unifying `S4b` Slice 2 (`LLP 1227.003` D2.4). -/
inductive FrameLifecycle where
  | mounted
  | hiddenPaused
  | retired
  deriving DecidableEq, Repr

/-- Kind-partitioned PIC external import kinds (`LLP 1228.002` D1.2). -/
inductive ImportKind where
  | str | data | ty | defRef | collection | source | fetch | route
  | context | stack | themeToken | icon | keyframes
  deriving DecidableEq, Repr

/-- Tagged component event binding (`LLP 1227.003` D3.3, matching `CompSem.lean` `resolveAction`). -/
inductive EventBinding where
  | none
  | action (localAction : Nat) (boundArity : Nat)
  | forwardEvent (parentEventIdx : Nat) (boundArity : Nat)
  deriving DecidableEq, Repr

/-- Static and runtime depth limits (`LLP 1227.003` D2.4). -/
def MAX_DEF_DEPTH : Nat := 16
def MAX_MOUNT_DEPTH : Nat := 64
def MAX_EMIT_DEPTH : Nat := 16

/-
Target theorems to discharge with `0 sorry` once folded into `semantics/Contract/ComponentFrames.lean`:

1. `theorem pic_def_local_isolation`:
   For every valid PIC plan `p` and `d >= 1`, every `LoadSlot`, `StoreSlot`, `LoadDerive`,
   `LoadResource`, `Send`, `CollectionWrite`, and `def_imports` reference inside `d` resolves
   strictly within `d`'s def-local slice or `d`'s resolved import array, independent of any
   other def's table lengths or insertion order.

2. `theorem slot_fill_uses_caller_code_owner_def`:
   Evaluating a `SlotFill` body runs in `Env.mk callerFrame projectedScope callerDef`,
   resolving `LoadSlot 0` and `Str 0` against `callerFrame` and `callerDef`'s imports
   regardless of the visual `mount_parent` callee's `slot 0` or `import 0`.

3. `theorem component_frames_equiv_expansion`:
   For every valid acyclic Format-7 PIC `Plan` whose stateful/effectful components sit outside
   `Each`, `FrameArena` execution is bisimilar to Format-7 syntactic expansion on published
   scene trees, `CanonicalFramePath`-projected states, revisions, and first faults.

4. `theorem component_frames_s4b_laws`:
   - `CanonicalFramePath` non-aliasing & reorder preservation of `(FrameId, MountLifetimeId)`;
   - Cross-frame atomic L1 rollback on parent trap / `AbortTurn` / false guard;
   - `HiddenPaused`: Phase L0 commits on arrival (retiring optimistic overlay + firing
     surviving outer `refreshes`), Phase L1 is held until resume and dropped on `HiddenPaused -> Retired`;
   - Detached `Send` ("save & close modal"): Phase L0 commits, L1 skipped, surviving outer `refreshes` run;
   - Lazy virtualized frames: untouched clean off-screen frames retire cleanly while dirty/sending
     frames stay live and throttled off-screen loads stay `Pending` outside `CanonicalState`.
-/

end Contract.ComponentFrames.V7Pending
