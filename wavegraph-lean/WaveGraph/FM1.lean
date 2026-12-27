import WaveGraph.Translation
import WaveGraph.Routing

/-!
# The two FM-1 rack routes

Read `wavegraph-fm1/assets/rack/graph.wg` in declaration order. Each
main/aux pair goes to inserts (7), which must run before the mixer (4).
That leaves the slot numbers fixed while moving inserts ahead of the
mixer, reverb (5), and delay (6). The master (8) reads both effect
returns, the dry mix, four auxiliaries, and the insert side signal.

The host test supplies the bytes and tap tables from the Rust build.
Checking them against these graphs also checks the inlet order chosen
here for each catalog entry.
-/

namespace WaveGraph.FM1

open Graph Rack

/-- Output zero of each channel is the main signal, and one is its aux.
The mixer's three outputs are dry, reverb send, and delay send. -/
def full : Wiring where
  nodes := [
    .call 0 [] 2, .call 1 [] 2, .call 2 [] 2, .call 3 [] 2,
    .call 4 [(7, 0), (7, 1), (7, 2), (7, 3)] 3,
    .call 5 [(4, 1)] 1,
    .call 6 [(4, 2)] 1,
    .call 7 [(0, 0), (0, 1), (1, 0), (1, 1), (2, 0), (2, 1), (3, 0), (3, 1)] 6,
    .call 8 [(4, 0), (5, 0), (6, 0), (0, 1), (1, 1), (2, 1), (3, 1), (7, 4)] 2]
  taps := [(8, 0), (8, 1)]

/-- The trim nodes are declarations 9 and 10. Neither has a state slot. -/
def half : Wiring where
  nodes := full.nodes ++ [.gain (8, 0) 64, .gain (8, 1) 64]
  taps := [(9, 0), (10, 0)]

/-- Four stereo pairs use buses 0 through 7. Inserts then occupies 8
through 13, the mixer 14 through 16, and the returns 17 and 18. -/
def fullOps : List Op := [
  .call 0 [] 2, .call 1 [] 2, .call 2 [] 2, .call 3 [] 2,
  .call 7 [0, 1, 2, 3, 4, 5, 6, 7] 6,
  .call 4 [8, 9, 10, 11] 3, .call 5 [15] 1, .call 6 [16] 1,
  .call 8 [14, 17, 18, 1, 3, 5, 7, 12] 2]

def halfOps : List Op := fullOps ++ [.gain 19 64, .gain 20 64]

/-- A failed encoding would give an empty stream, which cannot verify. -/
def fullCode := (encode fullOps).getD []
def halfCode := (encode halfOps).getD []

/-- Check both actual translations, including the common native prefix,
the exact trim operands, and the outputs in left-to-right order. -/
theorem images :
    validates full fullCode [19, 20] = true ∧
    validates half halfCode [21, 22] = true ∧
    decode fullCode = some fullOps ∧ decode halfCode = some halfOps ∧
    verify fullCode [19, 20] = some ⟨9, 9, 9, 21, 2, 8, 6⟩ ∧
    verify halfCode [21, 22] = some ⟨11, 9, 9, 23, 2, 8, 6⟩ := by decide +kernel

variable {frames : Nat} {State Event : Type}
variable (native : Native frames State Event) (events : UInt8 → List Event)

/-- On any block, from any common starting state, both routes invoke
slots 0, 1, 2, 3, 7, 4, 5, 6, and 8 in that order. Their next states
agree, all 21 original signals survive, and the selected half outputs
are the signed shifts of the corresponding master samples. -/
theorem full_half (start : Runtime State Event) :
    Equivalent (step native events) start fullOps halfOps [19, 20] [21, 22] := by
  obtain ⟨_, _, decoded, _, accepted, _⟩ := images
  exact Rack.full_half native events start accepted decoded rfl rfl

private theorem follows_graph (start : Runtime State Event) {graph : Wiring}
    {code taps : List UInt8} {ops : List Op}
    (ok : validates graph code taps = true) (decoded : decode code = some ops) :
    interpret native events start graph = render native events start [] taps ops := by
  obtain ⟨_, _, _, _, _, _, _, dec, _, source, target⟩ :=
    translation_correct native events start ok
  cases Option.some.inj (dec.symm.trans decoded)
  exact source.trans target.symm

/-- A schedule of native calls can only append valid PCM blocks. In
particular, the FM-1 master is a native stereo processor. Neither of
its outlets can use the extra bits available on arithmetic buses. -/
private theorem calls_valid (start : Runtime State Event) (buses : List (Block frames))
    (ops : List Op) {final : Runtime State Event} {result : List (Block frames)}
    (calls : ops.all (fun op => op.object.isSome) = true)
    (valid : ∀ b ∈ buses, ∀ t, Q23.Valid (b t))
    (done : run (step native events) start buses ops = some (final, result)) :
    ∀ b ∈ result, ∀ t, Q23.Valid (b t) := by
  induction ops generalizing start buses with
  | nil =>
    cases done
    exact valid
  | cons op rest ih =>
    -- A successful read supplies the arguments. Every newly appended
    -- word comes from widening a processor's typed PCM output.
    rw [List.all_cons, Bool.and_eq_true] at calls
    rw [run] at done
    obtain ⟨inputs, _, tail⟩ := Option.bind_eq_some_iff.mp done
    cases op with
    | gain | mix => simp [Op.object] at calls
    | call id args n =>
      simp only [step, Op.writes, Vector.toList_map] at tail
      apply ih _ _ calls.2 _ tail
      refine List.forall_mem_append.mpr ⟨valid, ?_⟩
      rw [List.forall_mem_map]
      exact fun block _ t => (block t).property

/-- Projecting a master output before halving it preserves every bit
because the master writes PCM. This would fail for a hot MIX tap. -/
private theorem master_shift (x : Block frames) (t : Fin frames) (hx : Q23.Valid (x t)) :
    (project (gain x 64) t).val = (project x t).val >>> 1 := by
  change Q23.pcm (Q23.wideGain (x t) 64) = Q23.pcm (x t) >>> 1
  rw [Q23.pcm_wideGain _ _ hx, Q23.gain64 _ hx, Q23.pcm_of_valid _ hx]

/-- Transfer the bytecode result back to the source graphs. Whichever
route the host chooses, the next block starts with the same state and
trace. The two selected PCM outputs differ by exactly one arithmetic
shift. Neither direction of this edit retires any processor. -/
theorem routes (start : Runtime State Event) :
    ∃ final l r l' r',
      interpret native events start full = some (final, [l, r]) ∧
      interpret native events start half = some (final, [l', r']) ∧
      (∀ t, (l' t).val = (l t).val >>> 1 ∧ (r' t).val = (r t).val >>> 1) ∧
      retired fullOps halfOps = [] ∧ retired halfOps fullOps = [] := by
  obtain ⟨a, b, da, db, _⟩ := images
  obtain ⟨final, buses, l, r, ran, _, taps, trimmed, _, selected, _⟩ :=
    full_half native events start
  refine ⟨final, project l, project r, project (gain l 64), project (gain r 64),
          ?_, ?_, ?_, by decide +kernel, by decide +kernel⟩
  · rw [follows_graph native events start a da]
    simp [render, ran, taps]
  · rw [follows_graph native events start b db]
    simp [render, trimmed, selected]
  · have valid := calls_valid native events start [] fullOps (by decide +kernel) (by simp) ran
    simp [gather, List.mapM_cons, Option.bind_eq_some_iff] at taps
    intro t
    exact ⟨master_shift _ t (valid _ (List.mem_of_getElem? taps.1) t),
           master_shift _ t (valid _ (List.mem_of_getElem? taps.2) t)⟩

-- The verifier accepts swapped channels and a repeated dry tap. The
-- graph validator rejects both even though the resource counts match.
example : verify fullCode [20, 19] = verify fullCode [19, 20] ∧
    validates full fullCode [20, 19] = false ∧
    verify halfCode [19, 19] = verify halfCode [21, 22] ∧
    validates half halfCode [19, 19] = false := by decide +kernel

-- Swapping the two effect slots preserves both port counts and unique
-- calls, but would deliver the reverb's events to the wrong processor.
example :
    let stale := (encode ((fullOps.set 6 (.call 6 [15] 1)).set 7 (.call 5 [16] 1))).getD []
    verify stale [19, 20] = verify fullCode [19, 20] ∧
    validates full stale [19, 20] = false := by decide +kernel

end WaveGraph.FM1
