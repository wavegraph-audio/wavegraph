import WaveGraph

/-!
# Compare the executable specification with the Rust implementation

`wavegraph-fm1/tests/reference/wire.rs` writes a case per line. The program
and taps each start with their byte count. A rejected program has no report,
whereas an accepted one has all seven counts. Two named rack rows must
also match the source graphs. PCM, gain, and mix rows use
signed PCM counts. Mix rows include the sum and the results of applying
half gain after or before mixing, in that order.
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

/-- A valid program can still swap two channels. Check the compiler's
actual output against the resolved graph for each route. -/
private def checkRack (graph : Graph.Wiring) (fields : List String) : Option Bool := do
  let (code, tail) ← bytes (← fields.mapM String.toNat?)
  let (taps, []) ← bytes tail | none
  return Graph.validates graph code taps

/-- Test the sample boundary before any gain or mix can hide a bad word. -/
private def checkPcm (x y : String) : Option Bool := do
  let word ← x.toInt?
  guard (-2^31 ≤ word && word < 2^31)
  return (Q23.clip word).toInt == (← y.toInt?)

/-- A position may extend beyond the segment. Validate the source widths
before evaluating the same clamped, signed displacement as Rust. -/
private def checkRamp (fields : List String) : Option Bool := do
  let [a, b, t, n, y] ← fields.mapM String.toInt? | none
  guard (-2^15 ≤ a && a < 2^15 && -2^15 ≤ b && b < 2^15)
  guard (-2^63 ≤ t && t < 2^63 && 0 < n && n < 2^16)
  return Q23.interpolatePcm16 (Int16.ofInt a) (Int16.ofInt b) t n == y

/-- Check the original integer before narrowing so every DSP input
satisfies the same signed 24-bit bound as a Rust I24. -/
private def pcm (field : String) : Option Int32 := do
  let word ← field.toInt?
  guard (-2^23 ≤ word && word < 2^23)
  return Int32.ofInt word

/-- Compare in signed counts, keeping the rounding of negative fractions
visible even when the expected output is only one count below silence. -/
private def checkGain (x level y : String) : Option Bool := do
  let sample ← pcm x
  let scale ← level.toNat?
  guard (scale < 256)
  let actual := Q23.gain sample (UInt8.ofNat scale)
  return actual.toInt == (← y.toInt?)

/-- Clipping and flooring occur at each operation. Replay each order
separately so, for example, two one-count inputs yield 1 and 0. -/
private def checkMix (x y sum post pre : String) : Option Bool := do
  let a ← pcm x
  let b ← pcm y
  let mixed := Q23.mix a b
  let gainAfter := Q23.gain mixed 64
  let gainBefore := Q23.mix (Q23.gain a 64) (Q23.gain b 64)
  return mixed.toInt == (← sum.toInt?) && gainAfter.toInt == (← post.toInt?) &&
    gainBefore.toInt == (← pre.toInt?)

def main : IO Unit := do
  let input ← IO.getStdin
  let mut full := false
  let mut half := false
  let mut words := 0
  let mut ramps := 0
  let mut lineNo := 0
  let mut programs := 0
  let mut gains := 0
  let mut mixes := 0
  repeat
    let line ← input.getLine
    if line.isEmpty then break
    lineNo := lineNo + 1
    let result ← match line.trimAscii.toString.splitOn " " with
      | "rack" :: "full" :: fields => do
        full := true
        pure (checkRack FM1.full fields)
      | "rack" :: "half" :: fields => do
        half := true
        pure (checkRack FM1.half fields)
      | ["pcm", x, y] => do
        words := words + 1
        pure (checkPcm x y)
      | "ramp" :: fields => do
        ramps := ramps + 1
        pure (checkRamp fields)
      | ["gain", x, level, y] => do
        gains := gains + 1
        pure (checkGain x level y)
      | ["mix", x, y, sum, post, pre] => do
        mixes := mixes + 1
        pure (checkMix x y sum post pre)
      | fields => do
        programs := programs + 1
        pure (checkProgram fields)
    unless result == some true do
      let reason := if result.isNone then "Malformed row" else "Rust and Lean disagree"
      throw (IO.userError s!"{reason} at line {lineNo}: {line}")
  if !full || !half || programs == 0 || words == 0 || ramps == 0 || gains == 0 || mixes == 0 then
    throw (IO.userError "Expected both racks, verifier reports, PCM words, ramps, gains, and mixes")
  IO.println s!"Both racks agree, along with {programs} programs, {words} PCM words, \
    {ramps} ramps, {gains} gains, and {mixes} mixes."
