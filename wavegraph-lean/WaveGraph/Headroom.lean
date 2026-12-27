import WaveGraph.Q23

/-!
# Headroom between bytecode operations

A Q23 bus counts units of 2^-23 throughout the graph. Keeping all 32
signed bits between arithmetic operations leaves eight more bits above
the PCM rails. Only `pcm` projects a bus to a native I24 inlet or host
buffer. A later reader of the same bus still gets the wide count.

This headroom is finite. Repeated doubling can reach an Int32 rail.
The mixing laws below start with three valid 24-bit inputs, for which
even the largest partial sum fits in 26 signed bits.
-/

namespace WaveGraph.Q23

/-- Sign-extend the bus and zero-extend the gain byte before multiplying.
The product has seven extra fractional bits until the scaling shift. -/
def wideProduct (x : Int32) (level : UInt8) : Int64 :=
  x.toInt64 * Int64.ofNat level.toNat

/-- Even at a bus rail, the product magnitude is at most 2^31 * 255,
strictly below 2^39. Ordinary signed 64-bit multiplication is exact. -/
theorem wideProduct_exact (x : Int32) (level : UInt8) :
    (wideProduct x level).toInt = x.toInt * level.toNat := by
  -- Multiplication by an unsigned byte preserves both signed bounds.
  have nonneg : 0 ≤ (level.toNat : Int) := Int.natCast_nonneg _
  have lo := Int.mul_le_mul_of_nonneg_right x.le_toInt nonneg
  have hi := Int.mul_le_mul_of_nonneg_right (Int.le_of_lt x.toInt_lt) nonneg
  have := level.toNat_lt

  -- Widening preserves both operands and the product cannot wrap.
  rw [wideProduct, Int64.toInt_mul, Int32.toInt_toInt64, Int64.toInt_ofNat_of_lt (by omega)]
  apply Int.bmod_eq_of_le <;> omega

/-- Scale by level / 128, rounding negative fractions down. The only
saturation here protects the 32-bit bus after the shift. -/
def wideGain (x : Int32) (level : UInt8) : Int32 :=
  Int32.ofIntClamp (wideProduct x level >>> 7).toInt

/-- Shifting the exact signed product implements floor division by 128. -/
theorem wideGain_eq (x : Int32) (level : UInt8) :
    wideGain x level = Int32.ofIntClamp (x.toInt * level.toNat / 128) := by
  unfold wideGain
  congr 1
  change ((wideProduct x level).toBitVec.sshiftRight 7).toInt = _
  rw [BitVec.toInt_sshiftRight, Int64.toInt_toBitVec, Int.shiftRight_eq_div_pow,
      wideProduct_exact]
  rfl

/-- Half gain on a wide bus still implements a one-bit signed shift,
including for over-range samples. Applying PCM clipping first would
make this false for signals above the output rails. -/
theorem wideGain64 (x : Int32) : wideGain x 64 = x >>> 1 := by
  rw [wideGain_eq]
  change Int32.ofIntClamp (x.toInt * 64 / 128) = _
  have shift : (x >>> 1).toInt = x.toInt / 2 := by
    change (x.toBitVec.sshiftRight 1).toInt = _
    rw [BitVec.toInt_sshiftRight, Int32.toInt_toBitVec, Int.shiftRight_eq_div_pow]
    rfl
  rw [show x.toInt * 64 / 128 = x.toInt / 2 by omega, ← shift, Int32.ofIntClamp_toInt]

/-- MIX adds counts in the same units. Saturating at the signed bus
rails prevents an overloaded sum from wrapping to the opposite sign. -/
def wideMix (x y : Int32) : Int32 :=
  Int32.ofIntClamp (x.toInt + y.toInt)

/-- For a pair of PCM inputs the widened sum fits exactly. This also
relates both projections of a shared bus to the standalone kernel. -/
theorem wideMix_exact (x y : Int32) (hx : Valid x) (hy : Valid y) :
    (wideMix x y).toInt = x.toInt + y.toInt := by
  rw [wideMix, ← sum_eq_saturating x y hx hy, sum_exact x y hx hy]

/-- Observing a single MIX still gives the original saturated PCM sum. -/
theorem pcm_wideMix (x y : Int32) (hx : Valid x) (hy : Valid y) :
    pcm (wideMix x y) = mix x y := by
  rw [pcm_eq_clip, wideMix_exact x y hx hy, mix, sum_exact x y hx hy]

/-- Observing a single GAIN still gives the original saturated PCM word. -/
theorem pcm_wideGain (x : Int32) (level : UInt8) (hx : Valid x) :
    pcm (wideGain x level) = gain x level := by
  -- For 24-bit inputs, even the unshifted product fits Int32. Scaling
  -- brings it closer to zero, so the bus clamp has no effect.
  have lo := (product x level).le_toInt
  have hi := (product x level).toInt_lt
  rw [product_exact x level hx] at lo hi
  rw [pcm_eq_clip, wideGain_eq, Int32.toInt_ofIntClamp
      (by rw [Int32.toInt_minValue]; omega) (by rw [Int32.toInt_maxValue]; omega)]
  exact (gain_eq x level hx).symm

/-- Either parenthesization produces the same result with one final clip.
Both partial sums are exact. Their common total lies between -3 * 2^23
and 3 * (2^23 - 1), well inside the signed bus rails. -/
theorem wideMix_assoc (x y z : Int32) (hx : Valid x) (hy : Valid y) (hz : Valid z) :
    pcm (wideMix (wideMix x y) z) = clip (x.toInt + y.toInt + z.toInt) ∧
    pcm (wideMix x (wideMix y z)) = clip (x.toInt + y.toInt + z.toInt) := by
  have left := wideMix_exact x y hx hy
  have right := wideMix_exact y z hy hz
  unfold Valid at hx hy hz
  rw [pcm_eq_clip, pcm_eq_clip, wideMix.eq_def (wideMix x y), wideMix.eq_def x (wideMix y z),
      left, right, ← Int.add_assoc, Int32.toInt_ofIntClamp
      (by rw [Int32.toInt_minValue]; omega) (by rw [Int32.toInt_maxValue]; omega)]
  exact ⟨rfl, rfl⟩

/-- Adding a signal and then its opposite recovers every input bit.
Negation in the wide domain even admits the opposite of I24.MIN. -/
theorem wideMix_cancel (x y : Int32) (hx : Valid x) (hy : Valid y) :
    pcm (wideMix (wideMix x y) (-y)) = x := by
  have neg : (-y).toInt = -y.toInt := by
    rw [Int32.toInt_neg]
    unfold Valid at hy
    apply Int.bmod_eq_of_le <;> omega
  rw [wideMix.eq_def (wideMix x y), wideMix_exact x y hx hy, neg, Int.add_neg_cancel_right,
      Int32.ofIntClamp_toInt, pcm_of_valid x hx]

/-- For every PCM input, MIX x x followed by GAIN 64 is the identity.
Doubling first leaves no fractional count to discard at half gain. -/
theorem wideGain64_double (x : Int32) (hx : Valid x) :
    pcm (wideGain (wideMix x x) 64) = x := by
  rw [wideGain_eq, wideMix_exact x x hx hx]
  change pcm (Int32.ofIntClamp ((x.toInt + x.toInt) * 64 / 128)) = x
  rw [show (x.toInt + x.toInt) * 64 / 128 = x.toInt by omega,
      Int32.ofIntClamp_toInt, pcm_of_valid x hx]

end WaveGraph.Q23
