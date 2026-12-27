import WaveGraph

/-!
# Compare the executable specification with the Rust implementation

`wavegraph-fm1/tests/reference/wire.rs` writes a case per line. The program
and taps each start with their byte count. A rejected program has no report,
whereas an accepted one has all seven counts. Two named rack rows must
also match the source graphs. PCM, gain, and mix rows use
signed PCM counts. Mix rows include the sum and the results of applying
half gain after or before mixing, in that order.

Chain rows exercise the interpreter itself. Two signed PCM sources
precede the code and taps. Four observed PCM counts follow them.

`wavegraph-vm/tests/edits.rs` records a replacement and the next render.
Compare the observed callbacks with the schedules decoded here, including
the old schedule when replacement fails.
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

/- Each event is three bytes in frame, inlet, and message order. Routing
must preserve every byte, including the order of messages at one frame.
Read only the original table. Derive the expected output tables from it
so an erroneous Rust callback cannot become its own reference. -/
private def pending (slots : Nat) (raw : List UInt8) : Option (List (List UInt8)) := do
  let mut rest := raw
  let mut batches := []
  for i in [:slots] do
    if rest.isEmpty then break
    let id :: count :: tail := rest | none
    let n := 3 * count.toNat
    guard (id.toNat == i && n ≤ tail.length)
    batches := tail.take n :: batches
    rest := tail.drop n
  guard rest.isEmpty
  return batches.reverse

/-- Observations include an ID and event count even for a silent call.
All payloads come from a checked count or an omitted trailing slot. -/
private def records (batches : List (UInt8 × List UInt8)) : List UInt8 :=
  batches.flatMap fun (id, payload) => id :: UInt8.ofNat (payload.length / 3) :: payload

/-- Each probe has two message inlets, no signal inlets, and one signal
outlet. The VM checks buffer capacity first, then calls in program order.
The four status codes belong to the fixture format. -/
private def editStatus (slots available : Nat) (ops : List Op) : Option Nat := do
  if values ops > available then return 1
  for op in ops do
    let .call id args outputs := op | none
    if id.toNat ≥ slots then return 2
    if !args.isEmpty || outputs != 1 then return 3
  return 0

/-- Check retirement in old call order, returned and retained batches in
slot order, and the input to every actual processor in new call order. -/
private def checkEdit (fields : List String) : Option Bool := do
  let slots :: available :: rest ← fields.mapM String.toNat? | none
  guard (slots ≤ 256)
  let (before, rest) ← bytes rest
  let (candidate, rest) ← bytes rest
  let (raw, status :: rest) ← bytes rest | none
  let (retired, rest) ← bytes rest
  let (returned, rest) ← bytes rest
  let (kept, rest) ← bytes rest
  let (delivered, []) ← bytes rest | none

  -- Both streams must load. Binding and the replacement's bus budget
  -- are independent checks. Never use the reported status to select a plan.
  let old ← decode before
  let next ← decode candidate
  guard ((verify before []).isSome && (verify candidate []).isSome)
  guard ((← editStatus slots 256 old) == 0)
  let expected ← editStatus slots available next
  let ops := if expected == 0 then next else old

  -- A missing trailing slot supplies no messages. It has no entry in the
  -- host's slice table but may still have a CALL in the selected program.
  let batches ← pending slots raw
  let ids := (List.range batches.length).map UInt8.ofNat
  let events := fun (id : UInt8) => batches[id.toNat]?.getD []
  let routed := Rack.routeEvents ops events
  let back := ids.map fun id => (id, Rack.returnEvents ops events id)
  return status == expected && retired == Rack.retired old ops &&
    returned == records (back.filter fun entry => !entry.2.isEmpty) &&
    kept == records (ids.map fun id => (id, routed id)) &&
    delivered == records (Rack.deliveries routed ops)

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

/-- Standalone kernels clip each result. Replay each order
separately so, for example, two one-count inputs yield 1 and 0. -/
private def checkMix (x y sum post pre : String) : Option Bool := do
  let a ← pcm x
  let b ← pcm y
  let mixed := Q23.mix a b
  let gainAfter := Q23.gain mixed 64
  let gainBefore := Q23.mix (Q23.gain a 64) (Q23.gain b 64)
  return mixed.toInt == (← sum.toInt?) && gainAfter.toInt == (← post.toInt?) &&
    gainBefore.toInt == (← pre.toInt?)

/-- Slots 0 and 1 supply a single frame. Slot 2 copies its first PCM
inlet. The graph, including the second read of the original sum, comes
from the same bytes Rust executed. Compare all four projected outputs. -/
private def checkChain (x y : String) (fields : List String) : Option Bool := do
  let a ← pcm x
  let b ← pcm y
  let (image, actual) := fields.splitAt (fields.length - 4)
  let (code, tail) ← bytes (← image.mapM String.toNat?)
  let (taps, []) ← bytes tail | none
  guard ((verify code taps).isSome && taps.length == 4)
  let ops ← decode code
  let source := fun n => Rack.project (frames := 1) (fun _ => n)
  let native : Rack.Native 1 Unit Unit := fun id outputs inputs _ state =>
    let signal := if id == 0 then source a else if id == 1 then source b
      else inputs.getD 0 (source 0)
    (state, Vector.replicate outputs.toNat signal, [])
  let (_, rendered) ← Graph.render native (fun _ => []) ⟨(), []⟩ [] taps ops
  return rendered.map (fun block => (block 0).val.toInt) == (← actual.mapM String.toInt?)

def main : IO Unit := do
  let input ← IO.getStdin
  let mut full := false
  let mut half := false
  let mut words := 0
  let mut ramps := 0
  let mut lineNo := 0
  let mut programs := 0
  let mut edits := 0
  let mut gains := 0
  let mut mixes := 0
  let mut chains := 0
  repeat
    let line ← input.getLine
    if line.isEmpty then break
    lineNo := lineNo + 1
    let result ← match line.trimAscii.toString.splitOn " " with
      | "edit" :: fields => do
        edits := edits + 1
        pure (checkEdit fields)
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
      | "chain" :: x :: y :: fields => do
        chains := chains + 1
        pure (checkChain x y fields)
      | fields => do
        programs := programs + 1
        pure (checkProgram fields)
    unless result == some true do
      let reason := if result.isNone then "Malformed row" else "Rust and Lean disagree"
      throw (IO.userError s!"{reason} at line {lineNo}: {line}")
  if edits == 0 then
    throw (IO.userError "Expected live edit cases from wavegraph-vm/tests/edits.rs")
  if chains != mixes then
    throw (IO.userError "Expected one VM headroom case per standalone mix")
  if !full || !half || programs == 0 || words == 0 || ramps == 0 || gains == 0 || mixes == 0 then
    throw (IO.userError "Expected both racks, verifier reports, PCM words, ramps, gains, and mixes")
  IO.println s!"Both racks agree, along with {programs} programs, {edits} edits, {words} PCM words, \
    {ramps} ramps, {gains} gains, {mixes} mixes, and {chains} headroom cases."
