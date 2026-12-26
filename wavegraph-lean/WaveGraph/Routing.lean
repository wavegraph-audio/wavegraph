import WaveGraph.Equivalence

/-!
# Routing host events across a patch change

A slot can stay bound after a patch stops calling its processor. Rust
rejects a nonempty batch for such a slot before rendering. Route only
the batches the new schedule can read, and report which old processors
the host may need to reset. A voice that misses NoteOff could otherwise
resume sounding when it returns. No reset policy is assumed or proved.
-/

namespace WaveGraph.Rack

/-- Activity depends on CALL, even for sinks and sparse object IDs. -/
def active (ops : List Op) (id : UInt8) : Bool :=
  (ops.filterMap Op.object).contains id

/-- Removing an inactive destination leaves each active batch intact. -/
def routeEvents {Event : Type} (ops : List Op) (events : UInt8 → List Event)
    (id : UInt8) : List Event :=
  if active ops id then events id else []

variable {Event State : Type} {frames : Nat}

/-- The host gets the entire batch for a disconnected slot. The Rust
callback skips empty batches and visits supplied slots in ascending order. -/
def returnEvents (ops : List Op) (events : UInt8 → List Event) (id : UInt8) : List Event :=
  if active ops id then [] else events id

/-- At every address, exactly one side owns a nonempty batch. Joining
the two slices reconstructs the input, including equal-frame order. -/
theorem partition_events (ops : List Op) (events : UInt8 → List Event) (id : UInt8) :
    routeEvents ops events id ++ returnEvents ops events id = events id ∧
    (routeEvents ops events id = [] ∨ returnEvents ops events id = []) := by
  cases h : active ops id <;> simp [routeEvents, returnEvents, h]

theorem routeEvents_active (ops : List Op) (events : UInt8 → List Event) (id : UInt8)
    (called : active ops id = true) : routeEvents ops events id = events id := by
  simp [routeEvents, called]

theorem routeEvents_inactive (ops : List Op) (events : UInt8 → List Event) (id : UInt8)
    (absent : active ops id = false) : routeEvents ops events id = [] := by
  simp [routeEvents, absent]

/-- Hold both backends fixed while peeling off the schedule. They need
only agree on steps that actually occur in this schedule. -/
private theorem run_congr {B S : Type} {a b : Step B S} (start : S) (buses : List B)
    (ops : List Op) (agree : ∀ op ∈ ops, a op = b op) :
    run a start buses ops = run b start buses ops := by
  induction ops generalizing start buses with
  | nil => rfl
  | cons op rest ih =>
    -- A failed read stops both executions. Otherwise the suffix inherits
    -- identical new buses and the entire resulting processor state.
    simp only [run, agree op (by simp)]
    cases gather buses op.reads with
    | none => rfl
    | some inputs =>
      exact ih (b op inputs start).1 (buses ++ (b op inputs start).2.toList)
        (fun other mem => agree other (List.mem_cons_of_mem _ mem))

/-- Only CALL reads a batch, so routing preserves every bus, trace entry,
and state transition even if all processors share state. The unfiltered
table is an abstract reference that Rust's preflight may reject. The host
must still validate retained events and supply a table of the right size. -/
theorem run_routed (native : Native frames State Event) (events : UInt8 → List Event)
    (start : Runtime State Event) (buses : List (Block frames)) (ops : List Op) :
    run (step native (routeEvents ops events)) start buses ops =
      run (step native events) start buses ops := by
  apply run_congr
  intro op mem
  cases op with
  | gain | mix => rfl
  | call id args count =>
    have called : active ops id = true :=
      List.contains_iff_mem.mpr (List.mem_filterMap.mpr ⟨_, mem, rfl⟩)
    funext inputs state
    simp only [step, routeEvents_active ops events id called]

/-- Report disappearing object IDs in the old call order, so the host
can handle the transition explicitly before running the new schedule. -/
def retired (old next : List Op) : List UInt8 :=
  (old.filterMap Op.object).filter fun id => !active next id

theorem mem_retired (old next : List Op) (id : UInt8) :
    id ∈ retired old next ↔ (active old id && !active next id) = true := by
  simp [retired, active]

/-- A rejected edit keeps the old schedule. No reset may run in that case. -/
theorem retired_self (ops : List Op) : retired ops ops = [] := by
  apply List.eq_nil_iff_forall_not_mem.mpr
  intro id
  simp [mem_retired]

/-- The old schedule's one-call rule gives at most one reset candidate
per processor, independent of what the next schedule contains. -/
theorem retired_nodup {code taps : List UInt8} {r : Resources} {old : List Op}
    (accepted : verify code taps = some r) (decoded : decode code = some old)
    (next : List Op) : (retired old next).Nodup := by
  obtain ⟨_, dec, safe⟩ := verify_sound accepted
  cases Option.some.inj (dec.symm.trans decoded)
  exact safe.uniqueCalls.sublist List.filter_sublist

end WaveGraph.Rack
