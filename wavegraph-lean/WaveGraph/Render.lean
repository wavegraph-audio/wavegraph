import WaveGraph.Verifier

/-!
# A checked schedule can render a complete block

Keep the audio format abstract. A `Block` can be a 128-frame mono buffer,
and `State` can include all oscillators, event queues, and a trace of calls.
A step must terminate and fill one block per declared result. No assumption
about the sound of those blocks is needed for the storage argument.
-/

namespace WaveGraph

variable {Block State : Type}

/-- Supply the operands in port order and return exactly the declared
number of outputs. Native binding and event validation are host duties. -/
abbrev Step (Block State : Type) :=
  (op : Op) → List Block → State → State × Vector Block op.writes

/-- Use partial lookup so an unavailable input would stop the render.
The same operation selects output taps, including repeated selections. -/
def gather (buses : List Block) (indices : List UInt8) : Option (List Block) :=
  indices.mapM fun i => buses[i.toNat]?

/-- A table lookup below the length succeeds. Repeating the argument for
the remaining ports gives one block per requested input. -/
theorem gather_total (buses : List Block) (indices : List UInt8)
    (ready : ∀ i ∈ indices, i.toNat < buses.length) :
    ∃ inputs, gather buses indices = some inputs ∧ inputs.length = indices.length := by
  induction indices with
  | nil => exact ⟨[], rfl, rfl⟩
  | cons i rest ih =>
    obtain ⟨tail, read, len⟩ := ih (fun j hj => ready j (by simp [hj]))
    have hit := ready i (by simp)
    refine ⟨buses[i.toNat] :: tail, ?_, by simp [len]⟩
    unfold gather at read ⊢
    simp [List.mapM_cons, List.getElem?_eq_getElem hit, read]

/-- Execute each instruction once, passing only its declared inputs.
Appending results preserves every previous block for later consumers. -/
def run (step : Step Block State) (state : State) (buses : List Block) :
    List Op → Option (State × List Block)
  | [] => some (state, buses)
  | op :: rest => do
    let inputs ← gather buses op.reads
    let (next, outputs) := step op inputs state
    run step next (buses ++ outputs.toList) rest

/-- Starting with any ready prefix, execution keeps it intact and appends
exactly the number of blocks the remaining instructions declare. -/
theorem run_total (step : Step Block State) (state : State) (buses : List Block)
    {ops : List Op} (ready : ∀ pre op rest, ops = pre ++ op :: rest →
      ∀ i ∈ op.reads, i.toNat < buses.length + values pre) :
    ∃ final added, run step state buses ops = some (final, buses ++ added) ∧
      added.length = values ops := by
  induction ops generalizing state buses with
  | nil => exact ⟨state, [], by simp [run], rfl⟩
  | cons op rest ih =>
    -- With an empty prefix, every operand must already be in the table.
    have first : ∀ i ∈ op.reads, i.toNat < buses.length := by
      simpa [values] using ready [] op rest rfl
    obtain ⟨inputs, read, _⟩ := gather_total buses op.reads first
    rcases applied : step op inputs state with ⟨next, outputs⟩

    -- Move this operation from the prefix to the stored blocks. Both
    -- descriptions of the next boundary add exactly op.writes buses.
    have tail := ih next (buses ++ outputs.toList)
    obtain ⟨final, added, done, len⟩ := tail (by
      intro pre nextOp remaining eq
      simpa [values, Nat.add_assoc] using
        ready (op :: pre) nextOp remaining (by simp [eq]))
    refine ⟨final, outputs.toList ++ added, ?_, by simp [len, values]⟩
    simpa [run, read, applied] using done

/-- Given a total backend, every accepted program runs to completion
with the reported number of buses, then selects every requested tap. -/
theorem render_total (step : Step Block State) (state : State)
    {code taps : List UInt8} {r : Resources} (accepted : verify code taps = some r) :
    ∃ ops final buses out, decode code = some ops ∧
      run step state [] ops = some (final, buses) ∧ buses.length = r.values ∧
      gather buses taps = some out ∧ out.length = r.taps := by
  obtain ⟨ops, decoded, safe⟩ := verify_sound accepted

  -- Each block starts with an empty table. The verifier's prefix bound
  -- is therefore the only hypothesis needed to run the entire schedule.
  obtain ⟨final, buses, done, len⟩ := run_total step state [] (ops := ops) (by
    intro pre op rest eq
    simpa using (safe.access pre op rest eq).1)

  -- The last table boundary is the one checked for all output taps.
  have size : buses.length = r.values := by simpa [safe.exactCounts, resources] using len
  obtain ⟨out, selected, count⟩ := gather_total buses taps (by simpa [size] using safe.validTaps)
  refine ⟨ops, final, buses, out, decoded, done, size, selected, ?_⟩
  simpa [safe.exactCounts, resources] using count

end WaveGraph
