import WaveGraph.Q23

/-!
# Linear interpolation from PCM16 to Q23

`I24::interpolate_pcm16` shifts a signed 16-bit sample left by eight
bits to put it on the 24-bit scale. It adds a fraction of the scaled
difference to the first sample. Rust's signed division truncates this
displacement toward zero, including on a descending ramp.
-/

namespace WaveGraph.Q23

/-- Clamp the position to the segment before multiplying. Rust passes
a nonzero u16 step count. The integer model allows any signed position. -/
def interpolatePcm16 (a b : Int16) (fraction steps : Int) : Int :=
  let t := max 0 (min steps fraction)
  a.toInt * 256 + ((b.toInt - a.toInt) * t * 256).tdiv steps

/-- The difference and the clamped position each have magnitude at most
65535. Their product needs at most 32 magnitude bits plus a sign,
and scaling by 256 keeps the numerator strictly below 2^40 in magnitude. -/
theorem interpolate_numerator (a b : Int16) (fraction steps : Int)
    (pos : 0 < steps) (bound : steps ≤ 65535) :
    let t := max 0 (min steps fraction)
    let n := (b.toInt - a.toInt) * t * 256
    (-2^40) < n ∧ n < 2^40 := by
  have ha := And.intro a.le_toInt a.toInt_lt
  have hb := And.intro b.le_toInt b.toInt_lt
  have ht : 0 ≤ max 0 (min steps fraction) := by omega
  have lo := Int.mul_le_mul_of_nonneg_right (show -65535 ≤ b.toInt - a.toInt by omega) ht
  have hi := Int.mul_le_mul_of_nonneg_right (show b.toInt - a.toInt ≤ 65535 by omega) ht
  dsimp
  omega

/-- For an upward displacement d, 0 ≤ d*t ≤ d*steps. Truncation agrees
with floor on this interval and cannot carry the result past d. -/
private theorem rising {d t steps : Int} (hd : 0 ≤ d) (ht : 0 ≤ t) (endAt : t ≤ steps)
    (pos : 0 < steps) : 0 ≤ (d * t).tdiv steps ∧ (d * t).tdiv steps ≤ d := by
  have nonneg := Int.mul_nonneg hd ht
  rw [Int.tdiv_eq_ediv_of_nonneg nonneg]
  exact ⟨Int.ediv_nonneg nonneg (Int.le_of_lt pos),
    Int.ediv_le_of_le_mul pos (Int.mul_le_mul_of_nonneg_left endAt hd)⟩

/-- Both ascending and descending segments stay inside the scaled endpoints. -/
theorem interpolate_between (a b : Int16) (fraction steps : Int) (pos : 0 < steps) :
    let y := interpolatePcm16 a b fraction steps
    min (a.toInt * 256) (b.toInt * 256) ≤ y ∧ y ≤ max (a.toInt * 256) (b.toInt * 256) := by
  -- Move the factor 256 onto the difference to measure displacement in Q23.
  let d := (b.toInt - a.toInt) * 256
  let t := max 0 (min steps fraction)
  have ht : 0 ≤ t := by omega
  have last : t ≤ steps := by omega
  dsimp [interpolatePcm16]
  rw [Int.mul_right_comm (b.toInt - a.toInt)]
  by_cases up : 0 ≤ d
  · have upBound := rising up ht last pos
    dsimp [d, t] at upBound
    omega
  · -- Negating a falling displacement gives an upward one. Truncation
    -- toward zero commutes with this sign change, unlike floor.
    have down := rising (show 0 ≤ -d by omega) ht last pos
    rw [Int.neg_mul, Int.neg_tdiv] at down
    dsimp [d, t] at down
    omega

/-- Scaling the endpoints gives the interval [-8388608, 8388352].
Narrowing to i32 preserves the count and needs no extra Q23 clamp. -/
theorem interpolate_valid (a b : Int16) (fraction steps : Int) (pos : 0 < steps) :
    let y := interpolatePcm16 a b fraction steps
    (Int32.ofInt y).toInt = y ∧ Valid (Int32.ofInt y) := by
  have inside := interpolate_between a b fraction steps pos
  have ha := And.intro a.le_toInt a.toInt_lt
  have hb := And.intro b.le_toInt b.toInt_lt
  dsimp [Valid] at inside ⊢
  rw [Int32.toInt_ofInt_of_le (by omega) (by omega)]
  omega

end WaveGraph.Q23
