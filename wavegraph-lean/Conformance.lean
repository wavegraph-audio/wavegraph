import WaveGraph

/-!
# Compare the executable specification with the Rust implementation

`wavegraph-fm1/tests/reference/wire.rs` writes a case per line. The program
and taps each start with their byte count. A rejected program has no report,
whereas an accepted one has all seven counts. Gain rows use signed PCM counts.
-/

open WaveGraph

/-- Check each field before converting to a byte so a malformed fixture
cannot wrap an out-of-range object or bus number. -/
private def bytes (fields : List Nat) : Option (List UInt8 × List Nat) := do
  let n :: rest := fields | none
  let (data, tail) := rest.splitAt n
  guard (data.length == n && data.all (· < 256))
  return (data.map UInt8.ofNat, tail)

/-- Compare the Rust verifier's decision and resource counts independently
of the separate instruction and port limits used by the FM-1 loader. -/
private def checkProgram (fields : List String) : Option Bool := do
  let (code, tail) ← bytes (← fields.mapM String.toNat?)
  let (taps, report) ← bytes tail
  match report with
  | [] => return decide (verify code taps = none)
  | [ops, slots, calls, buses, selections, inputs, outputs] =>
    let expected : Resources := ⟨ops, slots, calls, buses, selections, inputs, outputs⟩
    return decide (verify code taps = some expected)
  | _ => none

/-- Compare in signed counts, keeping the rounding of negative fractions
visible even when the expected output is only one count below silence. -/
private def checkGain (x level y : String) : Option Bool := do
  let sample ← x.toInt?
  let scale ← level.toNat?
  guard (-2^23 ≤ sample && sample < 2^23 && scale < 256)
  let actual := Q23.gain (Int32.ofInt sample) (UInt8.ofNat scale)
  return actual.toInt == (← y.toInt?)

def main : IO Unit := do
  let input ← IO.getStdin
  let mut programs := 0
  let mut gains := 0
  repeat
    let line ← input.getLine
    if line.isEmpty then break
    let result ← match line.trimAscii.toString.splitOn " " with
      | ["gain", x, level, y] => do
        gains := gains + 1
        pure (checkGain x level y)
      | fields => do
        programs := programs + 1
        pure (checkProgram fields)
    unless result == some true do
      let reason := if result.isNone then "Malformed row" else "Rust and Lean disagree"
      throw (IO.userError s!"{reason} at line {programs + gains}: {line}")
  if programs == 0 || gains == 0 then
    throw (IO.userError "Expected both verifier and gain cases")
  IO.println s!"Rust and Lean agree on {programs} programs and {gains} gain cases."
