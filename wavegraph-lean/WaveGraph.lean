import WaveGraph.Q23
import WaveGraph.Render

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
