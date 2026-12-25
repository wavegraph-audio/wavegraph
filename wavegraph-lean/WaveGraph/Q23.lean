import Init

/-!
# Half gain on the FM-1

The half route appends two GAIN instructions at level 64, one per channel.
This model follows the I24 implementation of `Software.gain` in
`wavegraph-dsp/src/dsp.rs`. The result applies independently to each sample.
-/

namespace WaveGraph.Q23

/-- A signed 24-bit PCM count `x` occupies a 32-bit word. Its amplitude is
`x / 2^23`, so the most negative count represents exactly -1. -/
def Valid (x : Int32) : Prop :=
  -2^23 ≤ x.toInt ∧ x.toInt < 2^23

/-- Form the exact product and saturate to the signed 32-bit range, as
Rust's `saturating_mul` does after zero-extending the gain byte. -/
def product (x : Int32) (level : UInt8) : Int32 :=
  Int32.ofIntClamp (x.toInt * level.toNat)

/-- No gain byte can saturate the product of a valid sample. -/
theorem product_exact (x : Int32) (level : UInt8) (hx : Valid x) :
    (product x level).toInt = x.toInt * level.toNat := by
  -- Multiplying both bounds by a nonnegative byte preserves their order.
  have nonneg : 0 ≤ (level.toNat : Int) := Int.natCast_nonneg _
  have lo := Int.mul_le_mul_of_nonneg_right hx.1 nonneg
  have hi := Int.mul_le_mul_of_nonneg_right (Int.le_of_lt hx.2) nonneg

  -- The magnitude is at most 2^23 * 255, strictly below 2^31.
  have := level.toNat_lt
  apply Int32.toInt_ofIntClamp
  · rw [Int32.toInt_minValue]
    omega
  · rw [Int32.toInt_maxValue]
    omega

/-- One gain step is 1/128. Keep seven fractional bits in the product,
discard them with an arithmetic shift, then clip to the PCM range. -/
def gain (x : Int32) (level : UInt8) : Int32 :=
  let scaled := (product x level >>> 7).toInt
  Int32.ofInt (max (-2^23) (min (2^23 - 1) scaled))

/-- The signed shift rounds toward negative infinity for every gain byte. -/
theorem gain_eq (x : Int32) (level : UInt8) (hx : Valid x) :
    gain x level = Int32.ofInt (max (-2^23) (min (2^23 - 1)
      (x.toInt * level.toNat / 128))) := by
  -- Interpret the sign-extended bits as an integer. For a positive divisor,
  -- Lean's Euclidean quotient equals the floor, including for negative PCM.
  have scale : (product x level >>> 7).toInt = x.toInt * level.toNat / 128 := by
    change ((product x level).toBitVec.sshiftRight 7).toInt = _
    rw [BitVec.toInt_sshiftRight, Int32.toInt_toBitVec, Int.shiftRight_eq_div_pow,
        product_exact x level hx]
    rfl
  unfold gain
  rw [scale]

/-- Replacing GAIN 64 by a single arithmetic right shift preserves every
bit of the output word, even when the input is negative and odd. -/
theorem gain64 (x : Int32) (hx : Valid x) : gain x 64 = x >>> 1 := by
  -- Cancelling 64 in floor(64 * x / 128) gives floor(x / 2). Halving
  -- brings both rails toward zero, so neither clipping bound can apply.
  rw [gain_eq x 64 hx]
  change Int32.ofInt (max (-2^23) (min (2^23 - 1) (x.toInt * 64 / 128))) = _
  unfold Valid at hx
  rw [show x.toInt * 64 / 128 = x.toInt / 2 by omega,
      Int.min_eq_right (by omega), Int.max_eq_right (by omega)]

  -- A one-bit arithmetic shift implements precisely that floor.
  have half : (x >>> 1).toInt = x.toInt / 2 := by
    change (x.toBitVec.sshiftRight 1).toInt = _
    rw [BitVec.toInt_sshiftRight, Int32.toInt_toBitVec, Int.shiftRight_eq_div_pow]
    rfl
  rw [← half, Int32.ofInt_toInt]

-- Half a count on either side of silence exposes the rounding direction.
example : gain (-1) 64 = -1 := by decide
example : gain 1 64 = 0 := by decide

end WaveGraph.Q23
