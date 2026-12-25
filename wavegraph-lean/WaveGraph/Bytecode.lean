import Init

/-!
# From the v1 wire to a block schedule

A single oscillator can feed both stereo channels. CALL advances its phase
once and writes one mono block. GAIN and MIX can read that block as often
as needed. Only the object number identifies state across blocks. A bus
number identifies a result within this block.

The wire grammar lives in `wavegraph-core/src/bytecode.rs`. A program starts
with version 1. The host supplies its ordered output taps separately.
-/

namespace WaveGraph

/-- The three instructions retain inlet order and the exact gain byte. -/
inductive Op where
  | call (id : UInt8) (args : List UInt8) (outputs : UInt8)
  | gain (input level : UInt8)
  | mix (left right : UInt8)
  deriving Repr, DecidableEq

/-- The two sides of a mix may select the same bus. -/
def Op.reads : Op → List UInt8
  | .call _ args _ => args
  | .gain input _ => [input]
  | .mix left right => [left, right]

/-- Each result occupies one new mono bus. A sink can have zero results. -/
def Op.writes : Op → Nat
  | .call _ _ outputs => outputs.toNat
  | .gain .. | .mix .. => 1

/-- A sink still steps its state. Neither arithmetic operation owns any. -/
def Op.object : Op → Option UInt8
  | .call id .. => some id
  | _ => none

/-- Decode to the end of the stream. An unknown opcode, a short header,
or a missing inlet rejects the whole program, even after a valid prefix. -/
def decodeOps : List UInt8 → Option (List Op)
  | [] => some []
  | 1 :: id :: n :: outputs :: rest =>
    -- CALL's input count determines the next instruction boundary.
    -- Check it before taking the slice because take truncates silently.
    if n.toNat ≤ rest.length then
      (decodeOps (rest.drop n.toNat)).map (.call id (rest.take n.toNat) outputs :: ·)
    else none
  | 2 :: bus :: level :: rest => (decodeOps rest).map (.gain bus level :: ·)
  | 3 :: a :: b :: rest => (decodeOps rest).map (.mix a b :: ·)
  | _ => none
termination_by bytes => bytes.length
decreasing_by all_goals simp <;> omega

/-- A version byte alone encodes a schedule with no instructions. -/
def decode : List UInt8 → Option (List Op)
  | 1 :: rest => decodeOps rest
  | _ => none

/-- Output counts add because each instruction appends its results.
Use natural numbers here. Bus 255 is addressable and gives a count of 256. -/
def values : List Op → Nat
  | [] => 0
  | op :: rest => op.writes + values rest

/-- The two fixed port tables are used only for native calls. A MIX reads
two buses directly, even on a host with no native input slots. -/
def Op.inputsNeeded : Op → Nat
  | .call _ args _ => args.length
  | _ => 0

def Op.outputsNeeded : Op → Nat
  | .call _ _ n => n.toNat
  | _ => 0

/-- Calling only object 7 still requires slots 0 through 7. -/
def Op.slots : Op → Nat
  | .call id .. => id.toNat + 1
  | _ => 0

/-- Temporary tables are reused across calls, so their peak determines size. -/
def peak (size : Op → Nat) : List Op → Nat
  | [] => 0
  | op :: rest => max (size op) (peak size rest)

/-- The seven counts returned by `wavegraph_vm::verify`, in table entries. -/
structure Resources where
  operations : Nat
  objects : Nat
  calls : Nat
  values : Nat
  taps : Nat
  maxInputs : Nat
  maxOutputs : Nat
  deriving Repr, DecidableEq

/-- Compute storage directly from the decoded schedule. Repeated taps
require separate selections but share the original block. -/
def resources (ops : List Op) (taps : List UInt8) : Resources :=
  ⟨ops.length, peak Op.slots ops, (ops.filterMap Op.object).length, values ops,
    taps.length, peak Op.inputsNeeded ops, peak Op.outputsNeeded ops⟩

/-- Check one prefix at a time as in `wavegraph-vm/src/bytecode.rs`.
Before each instruction, `used` counts readable buses and `seen` lists
the objects already called. A list makes membership independent of the
Rust implementation's choice of eight 32-bit words. -/
def scan (used : Nat) (seen : List UInt8) : List Op → Bool
  | [] => true
  | op :: rest =>
    -- Check all inlets against the old count. An instruction cannot
    -- use a bus it is about to produce, even with multiple outputs.
    op.reads.all (fun i => i.toNat < used) &&
      match op.object with
      | none => scan (used + op.writes) seen rest
      | some id => !seen.contains id && scan (used + op.writes) (id :: seen) rest

/-- The bus count is monotone, so checking its final value bounds all
earlier prefixes. Host budgets, object binding, and events come later. -/
def verify (code taps : List UInt8) : Option Resources := do
  let ops ← decode code
  let r := resources ops taps
  if scan 0 [] ops && r.values ≤ 256 && taps.all (fun i => i.toNat < r.values)
  then some r else none

end WaveGraph
