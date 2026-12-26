import WaveGraph.Bytecode

/-!
# From named outlets to a stable execution order

A cable can point forward in the declaration list. Keep each producer's
declaration number fixed as we schedule the graph, so moving the producer
ahead of its consumer leaves the cable attached to the same outlet.

We follow Kahn's algorithm (A. B. Kahn, "Topological sorting of large
networks", CACM 5(11), 1962). As in `wavegraph-compiler/src/lib.rs`, the
earliest declaration wins a tie. That choice matters for the order of
stateful calls, including sinks whose outputs reach no public tap.
-/

namespace WaveGraph.Graph

/-- A source port is a pair of zero-based indices, first the producer's
declaration, then its signal outlet within that declaration. -/
abbrev Port := Nat × Nat

/-- A resolved graph retains inlet order, including repeated sources.
The native object's byte ID is independent of its position in the plan. -/
inductive Node where
  | call (id : UInt8) (inputs : List Port) (outputs : UInt8)
  | gain (input : Port) (level : UInt8)
  | mix (left right : Port)
  deriving DecidableEq, Repr

/-- Every inlet must be supplied by an earlier step of the plan. -/
def Node.inputs : Node → List Port
  | .call _ args _ => args
  | .gain input _ => [input]
  | .mix left right => [left, right]

/-- Each outlet supplies one bus. A sink can supply none. -/
def Node.width : Node → Nat
  | .call _ _ outputs => outputs.toNat
  | .gain .. | .mix .. => 1

/-- Pair each node with its original declaration number before sorting. -/
abbrev Vertex := Node × Nat

/-- Outlets are allocated consecutively in catalog order. -/
def pins (v : Vertex) : List Port :=
  (List.range v.1.width).map fun k => (v.2, k)

@[simp] theorem pins_length (v : Vertex) : (pins v).length = v.1.width := by
  simp [pins]

/-- External taps retain their own order and can repeat a port. -/
structure Wiring where
  nodes : List Node
  taps : List Port

/-- The compiler's pending cable count is zero exactly when every
producer has run. Testing each inlet handles parallel cables too.
Outlet bounds are checked separately when resolving ports to buses. -/
private def ready (done : List Nat) (v : Vertex) : Bool :=
  v.1.inputs.all fun src => done.contains src.1

/-- One unit of fuel pays for one declaration. Erasing the first ready
vertex leaves the rest in declaration order, even when its removal
unblocks an earlier declaration. No choice with vertices left means
a cycle or a missing producer. -/
private def orderAux (done : List Nat) : List Vertex → Nat → Option (List Vertex)
  | [], _ => some []
  | _ :: _, 0 => none
  | todo@(_ :: _), fuel + 1 => do
    let v ← todo.find? (ready done)
    (orderAux (v.2 :: done) (todo.erase v) fuel).map (v :: ·)

/-- Schedule every declaration, including those unreachable from taps. -/
def order (nodes : List Node) : Option (List Vertex) :=
  orderAux [] nodes.zipIdx nodes.length

/-- At an arbitrary split of the remaining plan, each source comes
from a declaration already scheduled or from the prefix before the split. -/
private def Ordered (done : List Nat) (plan : List Vertex) : Prop :=
  ∀ pre v rest, plan = pre ++ v :: rest →
    ∀ src ∈ v.1.inputs, src.1 ∈ done ∨ src.1 ∈ pre.map Prod.snd

private theorem order_aux {done : List Nat} {todo plan : List Vertex} {fuel : Nat}
    (ok : orderAux done todo fuel = some plan) : todo.Perm plan ∧ Ordered done plan := by
  induction fuel generalizing done todo plan with
  | zero =>
    cases todo <;> simp [orderAux] at ok
    subst plan
    simp [Ordered]
  | succ fuel ih =>
    cases todo with
    | nil =>
      simp [orderAux] at ok
      subst plan
      simp [Ordered]
    | cons hd tl =>
      rw [orderAux] at ok
      obtain ⟨v, chosen, tail⟩ := Option.bind_eq_some_iff.mp ok
      obtain ⟨rest, next, rfl⟩ := Option.map_eq_some_iff.mp tail
      obtain ⟨perm, ordered⟩ := ih next

      -- Move just the chosen declaration to the front. The induction
      -- hypothesis accounts for all remaining declarations exactly once.
      refine ⟨(List.perm_cons_erase (List.mem_of_find?_eq_some chosen)).trans
        (.cons v perm), ?_⟩

      -- The first vertex can only depend on previously scheduled nodes.
      -- Any later one may also depend on this newly scheduled vertex.
      intro pre w suffix split src inlet
      cases pre with
      | nil =>
        cases split
        have found : ready done v = true := List.find?_some chosen
        exact .inl (List.contains_iff_mem.mp (List.all_eq_true.mp found src inlet))
      | cons _ pre =>
        cases split
        simpa [or_assoc, or_left_comm] using ordered pre w suffix rfl src inlet

/-- No declaration is lost or duplicated by a successful schedule. -/
theorem perm_order {nodes : List Node} {plan : List Vertex} (ok : order nodes = some plan) :
    nodes.zipIdx.Perm plan :=
  (order_aux ok).1

/-- In a successful plan, every inlet's producer precedes its consumer.
This includes a cable whose producer was declared after the consumer. -/
theorem ready_order {nodes : List Node} {plan : List Vertex} (ok : order nodes = some plan)
    {pre : List Vertex} {v : Vertex} {rest : List Vertex} (split : plan = pre ++ v :: rest)
    {src : Port} (inlet : src ∈ v.1.inputs) : src.1 ∈ pre.map Prod.snd := by
  simpa using (order_aux ok).2 pre v rest split src inlet

end WaveGraph.Graph
