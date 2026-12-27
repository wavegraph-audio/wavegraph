import WaveGraph.Graph
import WaveGraph.Encoder
import WaveGraph.Equivalence

/-!
# From signal cables to bytecode

A cable names a declaration and an outlet. The source interpreter follows
that pair directly, even if a later declaration had to run first. The VM
reads a bus by number. To relate them, keep the cable names in allocation
order in `layout`. Pairing this list with the VM's bus table gives exactly
the source environment after the same steps.

Both interpreters visit ready declarations in the prescribed order. A
processor may observe earlier calls through its state, so an arbitrary
permutation of independent nodes need not give the same event trace.
-/

namespace WaveGraph.Graph

open Rack

/-- Resolve an outlet against the prefix already produced. If the name is
absent, idxOf returns the length. Check both bounds before narrowing. -/
def address (layout : List Port) (p : Port) : Option UInt8 :=
  let i := layout.idxOf p
  if i < layout.length ∧ i < 256 then some (UInt8.ofNat i) else none

/-- Preserve inlet order and multiplicity. A repeated cable reads the same
mono block twice without scheduling its producer twice. -/
def addresses (layout ports : List Port) : Option (List UInt8) :=
  ports.mapM (address layout)

/-- Attach the resolved operands without changing the state slot, output
count, or gain byte. Each arithmetic operation has a fixed arity. -/
def instruction : Node → List UInt8 → Option Op
  | .call id _ n, args => some (.call id args n)
  | .gain _ level, [i] => some (.gain i level)
  | .mix .., [i, j] => some (.mix i j)
  | _, _ => none

/-- Allocate contiguous results in outlet order after reading all inputs.
Only the final layout can resolve the exported taps. -/
def translate (layout : List Port) (taps : List Port) :
    List Vertex → Option (List Op × List UInt8)
  | [] => do return ([], ← addresses layout taps)
  | v :: rest => do
    let args ← addresses layout v.1.inputs
    let op ← instruction v.1 args
    let tail ← translate (layout ++ pins v) taps rest
    return (op :: tail.1, tail.2)

/-- A v1 program needs both the stream and the ordered tap table. Check
the resulting image against the portable VM limits and slot discipline. -/
def compile (graph : Wiring) : Option (List UInt8 × List UInt8) := do
  let plan ← order graph.nodes
  let body ← translate [] graph.taps plan
  let code ← encode body.1
  let _ ← verify code body.2
  return (code, body.2)

/-- Compare an external compiler's output with this graph's translation.
A well-formed stream alone cannot detect a swapped stereo pair. -/
def validates (graph : Wiring) (code taps : List UInt8) : Bool :=
  decide (compile graph = some (code, taps))

variable {B : Type}

/-- Follow the cables directly in the association list of named results. -/
def readPorts (env : List (Port × B)) (ports : List Port) : Option (List B) :=
  ports.mapM fun p => env.lookup p

private theorem lookup_zip (p : Port) (layout : List Port) (buses : List B)
    (aligned : layout.length = buses.length) :
    (layout.zip buses).lookup p = buses[layout.idxOf p]? := by
  induction layout generalizing buses with
  | nil => cases buses <;> simp_all
  | cons q rest ih =>
    cases buses with
    | nil => simp at aligned
    | cons x xs =>
      -- Both searches stop at the same head. Otherwise the VM skips
      -- exactly the bus paired with the discarded name.
      by_cases eq : p = q
      · subst q
        simp
      · simp [List.lookup_cons, List.idxOf_cons, beq_eq_false_iff_ne.mpr eq, Ne.symm eq, ih xs (by simpa using aligned)]

/-- Each translated inlet reads the same signal by name and by number.
Induction on the list also covers repeated and empty selections. -/
theorem read_addresses {layout ports : List Port} {indices : List UInt8}
    (buses : List B) (aligned : layout.length = buses.length)
    (ok : addresses layout ports = some indices) :
    readPorts (layout.zip buses) ports = gather buses indices := by
  unfold addresses at ok
  unfold readPorts gather
  induction ports generalizing indices with
  | nil => cases ok; rfl
  | cons p rest ih =>
    rw [List.mapM_cons] at ok
    obtain ⟨i, found, tail⟩ := Option.bind_eq_some_iff.mp ok
    obtain ⟨is, more, done⟩ := Option.bind_eq_some_iff.mp tail
    cases done
    -- Narrowing preserves the index because address checks the byte bound.
    unfold address at found
    dsimp only at found
    split at found
    · rename_i h
      cases found
      rw [List.mapM_cons, List.mapM_cons, lookup_zip p layout buses aligned, ih more,
          UInt8.toNat_ofNat', Nat.mod_eq_of_lt h.2]
    · contradiction

variable {frames : Nat} {State Event : Type}
variable (native : Native frames State Event) (events : UInt8 → List Event)

/-- A source node acts on named inputs, with no knowledge of bus numbers
or instruction encoding. Calls alone project inputs to PCM, enter a
native processor, and widen the results for the remaining graph. -/
def evalNode (node : Node) (inputs : List (Block frames)) (start : Runtime State Event) :
    Runtime State Event × List (Block frames) :=
  match node with
  | .call id _ n =>
    let (next, outputs, emitted) := native id n (inputs.map project) (events id) start.state
    (⟨next, start.trace ++ [⟨id, events id, emitted⟩]⟩, (outputs.map widen).toList)
  | .gain _ level => (start, [gain (signal inputs 0) level])
  | .mix .. => (start, [mix (signal inputs 0) (signal inputs 1)])

/-- Evaluate declarations in the chosen order. Store wide results under
the original declaration and outlet. Project exports only after selecting
the complete ordered tap list, including any duplicate selections. -/
def evaluate (start : Runtime State Event) (env : List (Port × Block frames))
    (taps : List Port) : List Vertex → Option (Runtime State Event × List (PcmBlock frames))
  | [] => do return (start, (← readPorts env taps).map project)
  | v :: rest => do
    let inputs ← readPorts env v.1.inputs
    let (next, outputs) := evalNode native events v.1 inputs start
    evaluate next (env ++ (pins v).zip outputs) taps rest

/-- Run a decoded suffix and project the selected wide buses to PCM. -/
def render (start : Runtime State Event) (buses : List (Block frames))
    (taps : List UInt8) (ops : List Op) : Option (Runtime State Event × List (PcmBlock frames)) := do
  let result ← run (step native events) start buses ops
  return (result.1, (← gather result.2 taps).map project)

private theorem instruction_sound {node : Node} {args : List UInt8} {op : Op}
    (ok : instruction node args = some op) :
    op.reads = args ∧ op.writes = node.width ∧
    ∀ inputs start, evalNode native events node inputs start =
      let result := step native events op inputs start
      (result.1, result.2.toList) := by
  unfold instruction at ok
  split at ok <;> cases ok <;> exact ⟨rfl, rfl, fun _ _ => rfl⟩

/-- The simulation starts at any instruction boundary. The names allocated
so far correspond one for one with the current buses. Every future read,
including the final tap selection, observes the same block. -/
theorem simulate (start : Runtime State Event) {layout taps : List Port}
    (buses : List (Block frames)) {plan : List Vertex} {ops : List Op} {outs : List UInt8}
    (aligned : layout.length = buses.length)
    (ok : translate layout taps plan = some (ops, outs)) :
    evaluate native events start (layout.zip buses) taps plan =
      render native events start buses outs ops := by
  induction plan generalizing layout start buses ops with
  | nil =>
    rw [translate] at ok
    obtain ⟨indices, chosen, done⟩ := Option.bind_eq_some_iff.mp ok
    cases done
    rw [evaluate, read_addresses buses aligned chosen]
    rfl
  | cons v rest ih =>
    rw [translate] at ok
    obtain ⟨args, wires, more⟩ := Option.bind_eq_some_iff.mp ok
    obtain ⟨op, lowered, tail⟩ := Option.bind_eq_some_iff.mp more
    obtain ⟨⟨suffix, indices⟩, translated, done⟩ := Option.bind_eq_some_iff.mp tail
    cases done
    obtain ⟨reads, writes, same⟩ := instruction_sound native events lowered

    -- Follow this node's cables before appending its own results. The
    -- instruction thus receives the same inputs and makes the same call.
    rw [evaluate, read_addresses buses aligned wires, ← reads, render, run]
    cases gather buses op.reads with
    | none => rfl
    | some inputs =>
      simp only [same]
      let result := step native events op inputs start

      -- Exactly one name per new block keeps the two tables aligned.
      -- Zipping across this boundary recovers the extended environment.
      have next := ih result.1 (buses ++ result.2.toList) (by simp [aligned, writes]) translated
      rw [List.zip_append aligned] at next
      exact next

/-- Execute the graph without building or reading a byte stream. -/
def interpret (start : Runtime State Event) (graph : Wiring) :
    Option (Runtime State Event × List (PcmBlock frames)) := do
  let plan ← order graph.nodes
  evaluate native events start [] graph.taps plan

/-- For every accepted translation, each declaration is scheduled once.
Both executions finish, agree on the entire native state and event trace,
and produce the same ordered list of PCM blocks. The witness of successful
execution rules out a vacuous equality between two failures. -/
theorem translation_correct (start : Runtime State Event)
    {graph : Wiring} {code taps : List UInt8}
    (ok : validates graph code taps = true) :
    ∃ plan ops report final out,
      order graph.nodes = some plan ∧ graph.nodes.zipIdx.Perm plan ∧
      decode code = some ops ∧ verify code taps = some report ∧
      interpret native events start graph = some (final, out) ∧
      render native events start [] taps ops = some (final, out) := by
  have emitted := of_decide_eq_true ok
  unfold compile at emitted
  obtain ⟨plan, sorted, body⟩ := Option.bind_eq_some_iff.mp emitted
  obtain ⟨⟨ops, indices⟩, lowered, wire⟩ := Option.bind_eq_some_iff.mp body
  obtain ⟨bytes, encoded, check⟩ := Option.bind_eq_some_iff.mp wire
  obtain ⟨r, accepted, done⟩ := Option.bind_eq_some_iff.mp check
  cases done

  -- Round-tripping the actual bytes identifies the program for which the
  -- verifier supplies totality with the one constructed by translation.
  have decoded := decode_encode encoded
  obtain ⟨_, final, buses, out, dec, ran, _, selected, _⟩ :=
    render_total (step native events) start accepted
  cases Option.some.inj (dec.symm.trans decoded)
  have rendered : render native events start [] indices ops = some (final, out.map project) := by
    simp [render, ran, selected]

  -- The empty environment starts the induction with no live signals.
  refine ⟨plan, ops, r, final, out.map project, sorted, perm_order sorted, decoded, accepted,
          ?_, rendered⟩
  rw [interpret, sorted]
  exact (simulate native events start [] rfl lowered).trans rendered

end WaveGraph.Graph
