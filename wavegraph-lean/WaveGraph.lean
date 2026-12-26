import WaveGraph.FM1
import WaveGraph.Interpolation

/-!
# WaveGraph signal programs

A source in slot 7 writes bus 0. GAIN appends a half-level copy on bus 1.
Selecting that copy twice still advances the source once. Reversing the
two instructions would read bus 0 before it exists.
-/

open WaveGraph

example : verify [1, 1, 7, 0, 1, 2, 0, 64] [1, 1] =
    some ⟨2, 8, 1, 2, 2, 0, 1⟩ := by decide +kernel
example : verify [1, 2, 0, 64, 1, 7, 0, 1] [1, 1] = none := by decide +kernel

-- Two calls to a sink would advance its state twice without writing a bus.
example : verify [1, 1, 7, 0, 0, 1, 7, 0, 0] [] = none := by decide +kernel

open WaveGraph.Graph

-- Scheduling declaration 1 makes 0 ready. It must run before 2, even
-- though 2 was already ready. The original native slot IDs survive.
example : compile ⟨[.gain (1, 0) 64, .call 3 [] 1, .call 4 [] 1], [(0, 0)]⟩ =
    some ([1, 1, 3, 0, 1, 2, 0, 64, 1, 4, 0, 1], [1]) := by decide +kernel

-- The shared-source example from wavegraph-fm1/tests/reference.rs.
-- Double the first outlet on a wide bus, then halve it to recover the
-- original count. The dry branch halves the outlet directly.
example : validates ⟨[.call 0 [] 2, .mix (0, 0) (0, 0), .gain (1, 0) 64,
                        .gain (0, 0) 64], [(2, 0), (3, 0)]⟩
    [1, 1, 0, 0, 2, 3, 0, 0, 2, 2, 64, 2, 0, 64] [3, 4] = true := by decide +kernel

-- Reject a cycle, an invalid outlet that could alias the next bus, a
-- missing export, and a second call through the same native binding.
example : compile ⟨[.gain (1, 0) 64, .gain (0, 0) 64], []⟩ = none := by decide +kernel
example : compile ⟨[.call 0 [] 1, .call 1 [] 1, .gain (0, 1) 64], []⟩ = none := by decide +kernel
example : compile ⟨[], [(0, 0)]⟩ = none := by decide +kernel
example : compile ⟨[.call 7 [] 0, .call 7 [] 0], []⟩ = none := by decide +kernel
