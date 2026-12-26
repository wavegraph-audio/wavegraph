import WaveGraph.Render
import WaveGraph.Headroom

/-!
# Changing the master gain without retriggering a voice

The FM-1's two rack routes share a schedule. The full route reads the
master's left and right outputs directly. The half route appends two
GAIN 64 instructions and selects their results. A difference in processor
state or event order might first become audible in a later block, so
comparing this block's samples alone would be insufficient.

The host supplies a fixed binding of total native processors and the same
validated input event batches to both schedules. Their state can include
the entire device's processor bank and any state of the event sink.
Native ports carry signed 24-bit PCM. Arithmetic instructions exchange
32-bit Q23 counts so a later gain can recover a hot mix.
-/

namespace WaveGraph.Rack

/-- A mono bus stores one wide count per frame. The same definition
works for a zero-frame control tick and a 128-frame audio callback. -/
abbrev Block (frames : Nat) := Fin frames → Int32

/-- Processor ports and host outputs have the narrower PCM range. -/
abbrev PcmBlock (frames : Nat) := Fin frames → {x : Int32 // Q23.Valid x}

/-- An observer gets a clipped copy. Sharing this signal with a processor
or a host tap leaves the original bus available to arithmetic readers. -/
def project {frames : Nat} (x : Block frames) : PcmBlock frames :=
  fun t => ⟨Q23.pcm (x t), Q23.pcm_valid _⟩

/-- Widen a native output without changing its Q23 scale. -/
def widen {frames : Nat} (x : PcmBlock frames) : Block frames :=
  fun t => (x t).val

/-- Each native invocation retains its object number and both ordered
event batches. Concatenating calls preserves the VM's emission order,
even when the next object emits at an earlier frame offset. -/
structure Call (Event : Type) where
  id : UInt8
  received : List Event
  emitted : List Event

/-- Equality of runtimes includes the state used to start the next block
and the full trace, including calls with no messages or no outputs. -/
structure Runtime (State Event : Type) where
  state : State
  trace : List (Call Event)

/-- The callback receives signal inputs in inlet order and returns one
complete block per declared signal outlet. Its state transition and
emissions can depend on all supplied inputs, events, and prior state. -/
abbrev Native (frames : Nat) (State Event : Type) :=
  UInt8 → (outputs : UInt8) → List (PcmBlock frames) → List Event → State →
    State × Vector (PcmBlock frames) outputs.toNat × List Event

variable {frames : Nat} {State Event : Type}

/-- Scale a wide input before limiting the result to the bus range. -/
def gain (x : Block frames) (level : UInt8) : Block frames :=
  fun t => Q23.wideGain (x t) level

/-- Keep the eight extra bits of headroom available to later readers. -/
def mix (x y : Block frames) : Block frames :=
  fun t => Q23.wideMix (x t) (y t)

/-- The generic Step interface accepts any input list. The silence
fallback makes it total on malformed lists. A successful gather supplies
one block per read, so the VM never takes that branch. -/
def signal (inputs : List (Block frames)) (i : Nat) : Block frames :=
  inputs.getD i (fun _ => 0)

/-- Only CALL enters a processor. Neither arithmetic operation reads the
event table, changes processor state, or appends to the trace. -/
def step (native : Native frames State Event) (events : UInt8 → List Event) :
    Step (Block frames) (Runtime State Event)
  | .call id _ count, inputs, start =>
    let (next, outputs, emitted) := native id count (inputs.map project) (events id) start.state
    (⟨next, start.trace ++ [⟨id, events id, emitted⟩]⟩, outputs.map widen)
  | .gain _ level, inputs, start =>
    (start, Vector.singleton (gain (signal inputs 0) level))
  | .mix .., inputs, start =>
    (start, Vector.singleton (mix (signal inputs 0) (signal inputs 1)))

/-- A suffix starts with the entire state and table produced by the
prefix. A failed prefix prevents the suffix from running at all. -/
theorem run_append {B S : Type} (backend : Step B S) (start : S) (buses : List B)
    (pre rest : List Op) :
    run backend start buses (pre ++ rest) =
      (run backend start buses pre).bind fun p => run backend p.1 p.2 rest := by
  induction pre generalizing start buses with
  | nil => rfl
  | cons op pre ih =>
    -- Both executions gather the same inlets, then pass the same native
    -- outputs and next state to the remaining instructions.
    simp only [List.cons_append, run]
    cases gather buses op.reads with
    | none => rfl
    | some ins =>
      exact ih (backend op ins start).1 (buses ++ (backend op ins start).2.toList)

variable (native : Native frames State Event) (events : UInt8 → List Event)

/-- A processor observes its slot and all received events in slice order. -/
def Call.input (call : Call Event) : UInt8 × List Event :=
  (call.id, call.received)

/-- Native calls consume batches in execution order, including empty
batches. The host indexes those same batches in slot order. -/
def deliveries (ops : List Op) : List (UInt8 × List Event) :=
  (ops.filterMap Op.object).map fun id => (id, events id)

/-- Every successful schedule appends exactly the native calls and their
input batches. The previous trace survives a change of route. -/
theorem delivery_order (start : Runtime State Event) (buses : List (Block frames))
    (ops : List Op) {final : Runtime State Event} {result : List (Block frames)}
    (done : run (step native events) start buses ops = some (final, result)) :
    final.trace.map Call.input = start.trace.map Call.input ++ deliveries events ops := by
  induction ops generalizing start buses with
  | nil =>
    cases done
    simp [deliveries]
  | cons op rest ih =>
    -- A call contributes its slot and the batch indexed by it. A gain
    -- or mix contributes none, even when two inputs share a signal.
    rw [run] at done
    obtain ⟨inputs, _, tail⟩ := Option.bind_eq_some_iff.mp done
    rw [ih _ _ tail]
    cases op <;> simp [Op.object, List.filterMap_cons, Call.input, deliveries]

/-- Forgetting the batches leaves exactly the object IDs in program order. -/
theorem call_order (start : Runtime State Event) (buses : List (Block frames))
    (ops : List Op) {final : Runtime State Event} {result : List (Block frames)}
    (done : run (step native events) start buses ops = some (final, result)) :
    final.trace.map Call.id = start.trace.map Call.id ++ ops.filterMap Op.object := by
  have h := congrArg (List.map Prod.fst) (delivery_order native events start buses ops done)
  simpa [deliveries, List.map_map, Function.comp_def, Call.input] using h

/-- The singleton inlet supplies every frame multiplied by the gain byte.
The suffix sees the wide block and the unmodified processor state. -/
theorem run_gain (start : Runtime State Event) (buses : List (Block frames))
    (i level : UInt8) (x : Block frames) (rest : List Op) (read : buses[i.toNat]? = some x) :
    run (step native events) start buses (.gain i level :: rest) =
      run (step native events) start (buses ++ [gain x level]) rest := by
  have selected : gather buses [i] = some [x] := by simp [gather, List.mapM_cons, read]
  rw [run, show (Op.gain i level).reads = [i] from rfl, selected]
  rfl

/-- Both mix inlets read the original table. Even when they name the same
bus, the suffix reads a fresh block containing the wide sum. -/
theorem run_mix (start : Runtime State Event) (buses : List (Block frames))
    (i j : UInt8) (x y : Block frames) (rest : List Op)
    (left : buses[i.toNat]? = some x) (right : buses[j.toNat]? = some y) :
    run (step native events) start buses (.mix i j :: rest) =
      run (step native events) start (buses ++ [mix x y]) rest := by
  have selected : gather buses [i, j] = some [x, y] := by
    simp [gather, List.mapM_cons, left, right]
  rw [run, show (Op.mix i j).reads = [i, j] from rfl, selected]
  rfl

/-- Both schedules reach one and the same runtime, including the exact
ordered input and output messages. The longer schedule retains all old
buses and appends only the two shifted signals in left-to-right order.
This law applies before projection. In general, a clipped full-level
output lacks the headroom needed to reconstruct the half-level one. -/
def Equivalent (backend : Step (Block frames) (Runtime State Event))
    (start : Runtime State Event) (full half : List Op) (fullTaps halfTaps : List UInt8) : Prop :=
  ∃ final buses left right,
    run backend start [] full = some (final, buses) ∧
    final.trace.map Call.id = start.trace.map Call.id ++ full.filterMap Op.object ∧
    gather buses fullTaps = some [left, right] ∧
    let trimmed := [gain left 64, gain right 64]
    run backend start [] half = some (final, buses ++ trimmed) ∧
    gather (buses ++ trimmed) fullTaps = some [left, right] ∧
    gather (buses ++ trimmed) halfTaps = some trimmed ∧
    ∀ t, gain left 64 t = left t >>> 1 ∧ gain right 64 t = right t >>> 1

/-- An accepted stereo prefix with two spare bus numbers can append the
two master trims without advancing any processor again. If B is the
reported bus count, the new taps must name B and B + 1 in that order.
The FM-1 uses original taps 19 and 20 and new taps 21 and 22. -/
theorem full_half (start : Runtime State Event)
    {code : List UInt8} {ops : List Op} {r : Resources} {l rgt l' r' : UInt8}
    (accepted : verify code [l, rgt] = some r) (decoded : decode code = some ops)
    (first : l'.toNat = r.values) (second : r'.toNat = r.values + 1) :
    Equivalent (step native events) start ops (ops ++ [.gain l 64, .gain rgt 64])
      [l, rgt] [l', r'] := by
  -- Acceptance supplies both the complete prefix execution and the bound
  -- for each original tap. No signal content or processor law is assumed
  -- beyond the typed native contract.
  obtain ⟨_, dec, safe⟩ := verify_sound accepted
  cases Option.some.inj (dec.symm.trans decoded)
  obtain ⟨final, buses, done, size⟩ :=
    run_total (step native events) start [] (ops := ops) (by
      intro pre op rest eq
      simpa using (safe.access pre op rest eq).1)
  have count : buses.length = r.values := by simpa [safe.exactCounts, resources] using size
  have hl : l.toNat < buses.length := by
    rw [count]
    exact safe.validTaps l (by simp)
  have hr : rgt.toNat < buses.length := by
    rw [count]
    exact safe.validTaps rgt (by simp)
  let x := buses[l.toNat]
  let y := buses[rgt.toNat]
  have left : buses[l.toNat]? = some x := List.getElem?_eq_getElem hl
  have right : buses[rgt.toNat]? = some y := List.getElem?_eq_getElem hr
  refine ⟨final, buses, x, y, done, call_order native events start [] ops done, ?_, ?_⟩
  · simp [gather, List.mapM_cons, left, right]

  -- The first write cannot shadow the right input. After the second
  -- write both original taps still point into the preserved prefix.
  refine ⟨?_, ?_, ?_, ?_⟩
  · rw [run_append, done]
    change run _ final buses _ = _
    rw [run_gain native events final buses l 64 x _ left,
        run_gain native events final _ rgt 64 y _ (by rw [List.getElem?_append_left hr, right])]
    simp [run]
  · simp [gather, List.mapM_cons, List.getElem?_append_left hl, List.getElem?_append_left hr,
          left, right]

  -- Subtracting the old count turns B and B + 1 into offsets 0 and 1
  -- in the new pair. Each half gain rounds down exactly once.
  · simp [gather, List.mapM_cons, List.getElem?_append, first, second, count,
          Nat.not_lt_of_ge (Nat.le_succ r.values)]
  · intro t
    exact ⟨Q23.wideGain64 (x t), Q23.wideGain64 (y t)⟩

end WaveGraph.Rack
