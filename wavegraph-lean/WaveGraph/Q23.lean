import Init

/-!
# Standalone gain and mixing at the Q23 output rails

The I24 kernels in `wavegraph-dsp/src/dsp.rs` return a PCM sample on
each call. Chaining two such calls can discard a peak before a later
gain brings it back in range. The proofs here characterize the rounding
and clipping of those kernels. `Headroom.lean` models the wider counts
passed between bytecode instructions and proves when the two agree.
-/

namespace WaveGraph.Q23

/-- A signed 24-bit PCM count `x` occupies a 32-bit word. Its amplitude is
`x / 2^23`, so the most negative count represents exactly -1. -/
def Valid (x : Int32) : Prop :=
  -2^23 ≤ x.toInt ∧ x.toInt < 2^23

/-- `I24::from_pcm_i32` keeps the PCM scale. Signed two's complement
has one more negative count than positive counts, so the upper rail
is 2^23 - 1 and the lower rail is -2^23. -/
def clip (n : Int) : Int32 :=
  Int32.ofInt (max (-2^23) (min (2^23 - 1) n))

/-- Clipping before storage leaves a count that fits the signed word. -/
theorem clip_eq (n : Int) :
    (clip n).toInt = max (-2^23) (min (2^23 - 1) n) := by
  apply Int32.toInt_ofInt_of_le <;> omega

/-- Every clipped count can feed the next Q23 operation. -/
theorem clip_valid (n : Int) : Valid (clip n) := by
  unfold Valid
  rw [clip_eq]
  omega

/-- `I24::from_pcm_i32` and its alias `I24::new_unchecked` in
`wavegraph-core/src/sample/pcm.rs` share these signed comparisons.
The checked constructor `I24::new` returns `None` outside the rails. -/
def pcm (word : Int32) : Int32 :=
  if word < -8388608 then -8388608
  else if word > 8388607 then 8388607
  else word

/-- For every signed 32-bit accumulator, the constructor implements
the same mathematical clamp used by the standalone kernels. -/
theorem pcm_eq_clip (word : Int32) : pcm word = clip word.toInt := by
  -- Read the two machine constants and both comparisons as signed
  -- integers so each branch can be compared directly with the clamp.
  rw [← Int32.toInt_inj, clip_eq]
  have lo : (-8388608 : Int32).toInt = -2^23 := by decide
  have hi : (8388607 : Int32).toInt = 2^23 - 1 := by decide
  simp only [pcm, gt_iff_lt, Int32.lt_iff_toInt_lt, apply_ite Int32.toInt, lo, hi]
  split
  · omega
  split <;> omega

/-- No precondition on the raw accumulator is needed. -/
theorem pcm_valid (word : Int32) : Valid (pcm word) := by
  rw [pcm_eq_clip]
  exact clip_valid _

/-- A representable word keeps every bit, including at either rail. -/
theorem pcm_of_valid (word : Int32) (h : Valid word) : pcm word = word := by
  rw [pcm_eq_clip, ← Int32.toInt_inj, clip_eq]
  unfold Valid at h
  omega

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
  clip scaled

/-- Even a gain above unity returns a valid sample. -/
theorem gain_valid (x : Int32) (level : UInt8) : Valid (gain x level) :=
  clip_valid _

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
  unfold gain clip
  rw [scale]

/-- `I24::attenuate` limits the control to [0, 128] before the ordinary
signed multiply. It stores the shifted word directly. -/
def attenuate (x level : Int32) : Int32 :=
  (x * max 0 (min 128 level)) >>> 7

/-- At unity the extreme products are -2^30 and 2^30 - 128.
A smaller nonnegative multiplier can only bring them toward zero. -/
private theorem attenuate_bounds (x level : Int32) (hx : Valid x) :
    let p := x.toInt * max 0 (min 128 level.toInt)
    (-2^30) ≤ p ∧ p < 2^30 := by
  have nonneg : 0 ≤ max 0 (min 128 level.toInt) := by omega
  have lo := Int.mul_le_mul_of_nonneg_right hx.1 nonneg
  have hi := Int.mul_le_mul_of_nonneg_right (Int.le_sub_one_of_lt hx.2) nonneg
  omega

/-- The product fits in 31 signed bits, so machine multiplication is exact. -/
theorem attenuate_product (x level : Int32) (hx : Valid x) :
    (x * max 0 (min 128 level)).toInt = x.toInt * max 0 (min 128 level.toInt) := by
  -- The signed clamp selects the same operand before and after widening.
  have clamp : (max 0 (min 128 level)).toInt = max 0 (min 128 level.toInt) := by
    simp only [Int32.max_def, Int32.min_def, Int32.le_iff_toInt_le, apply_ite Int32.toInt,
      Int.max_def, Int.min_def]
    rfl

  -- Reducing modulo 2^32 leaves this bounded product unchanged.
  have bound := attenuate_bounds x level hx
  rw [Int32.toInt_mul, clamp]
  apply Int.bmod_eq_of_le <;> omega

/-- The arithmetic shift divides by 128 with rounding toward negative infinity. -/
theorem attenuate_eq (x level : Int32) (hx : Valid x) :
    (attenuate x level).toInt = x.toInt * max 0 (min 128 level.toInt) / 128 := by
  change ((x * max 0 (min 128 level)).toBitVec.sshiftRight 7).toInt = _
  rw [BitVec.toInt_sshiftRight, Int32.toInt_toBitVec, Int.shiftRight_eq_div_pow,
      attenuate_product x level hx]
  rfl

/-- Dividing the product bounds by 2^7 restores the signed 24-bit range. -/
theorem attenuate_valid (x level : Int32) (hx : Valid x) : Valid (attenuate x level) := by
  have := attenuate_bounds x level hx
  unfold Valid
  rw [attenuate_eq x level hx]
  omega

/-- At or below unity, gain on a PCM sample needs neither a saturating
product nor a final clip. -/
theorem attenuate_eq_gain (x : Int32) (level : UInt8) (hx : Valid x) (h : level ≤ 128) :
    attenuate x (Int32.ofNat level.toNat) = gain x level := by
  -- Widening a byte preserves its value, and the fader passes this level unchanged.
  rw [UInt8.le_iff_toNat_le] at h
  change level.toNat ≤ 128 at h
  have same : x * max 0 (min 128 (Int32.ofNat level.toNat)) = product x level := by
    rw [← Int32.toInt_inj, attenuate_product _ _ hx, product_exact _ _ hx,
      Int32.toInt_ofNat_of_lt (by omega)]
    congr 1
    omega

  -- The products agree, and the shifted word is already representable.
  rw [gain, ← same, ← pcm_eq_clip]
  exact (pcm_of_valid _ (attenuate_valid x _ hx)).symm

/-- A signed right shift retains the sign, rounding the quotient down. -/
private theorem shift_half (x : Int32) : (x >>> 1).toInt = x.toInt / 2 := by
  change (x.toBitVec.sshiftRight 1).toInt = _
  rw [BitVec.toInt_sshiftRight, Int32.toInt_toBitVec, Int.shiftRight_eq_div_pow]
  rfl

/-- Replacing half gain by a single arithmetic right shift preserves every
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
  rw [← shift_half x, Int32.ofInt_toInt]

/-- `Software.mix` uses ordinary signed addition before converting the
accumulator back to a 24-bit sample. -/
def sum (x y : Int32) : Int32 :=
  x + y

/-- Adding the two lower or upper bounds gives [-2^24, 2^24 - 2].
These 25 signed bits fit in the accumulator, so opposite polarities
cancel before any clipping. -/
theorem sum_exact (x y : Int32) (hx : Valid x) (hy : Valid y) :
    (sum x y).toInt = x.toInt + y.toInt := by
  unfold Valid at hx hy
  rw [sum, Int32.toInt_add]
  apply Int.bmod_eq_of_le <;> omega

/-- The 32-bit saturation used by the previous implementation was
redundant. The 24-bit output clip is still observable. -/
theorem sum_eq_saturating (x y : Int32) (hx : Valid x) (hy : Valid y) :
    sum x y = Int32.ofIntClamp (x.toInt + y.toInt) := by
  rw [← Int32.toInt_inj, sum_exact x y hx hy]
  unfold Valid at hx hy
  symm
  apply Int32.toInt_ofIntClamp
  · rw [Int32.toInt_minValue]
    omega
  · rw [Int32.toInt_maxValue]
    omega

/-- The standalone mixer adds counts without rescaling, then clips to I24. -/
def mix (x y : Int32) : Int32 :=
  clip (sum x y).toInt

/-- The 24-bit clip is the only saturation that can affect a valid pair. -/
theorem mix_eq (x y : Int32) (hx : Valid x) (hy : Valid y) :
    (mix x y).toInt = max (-2^23) (min (2^23 - 1) (x.toInt + y.toInt)) := by
  rw [mix, clip_eq, sum_exact x y hx hy]

/-- Both rails are valid inputs to another gain or mix. -/
theorem mix_valid (x y : Int32) : Valid (mix x y) :=
  clip_valid _

/-- Negative overload clamps to exactly -1 in amplitude units. -/
theorem mix_low (x y : Int32) (hx : Valid x) (hy : Valid y)
    (low : x.toInt + y.toInt < -2^23) : (mix x y).toInt = -2^23 := by
  rw [mix_eq x y hx hy]
  omega

/-- Every representable sum passes through unchanged, including both rails. -/
theorem mix_in_range (x y : Int32) (hx : Valid x) (hy : Valid y)
    (lo : -2^23 ≤ x.toInt + y.toInt) (hi : x.toInt + y.toInt < 2^23) :
    (mix x y).toInt = x.toInt + y.toInt := by
  rw [mix_eq x y hx hy]
  omega

/-- Positive overload clamps to one count below +1. -/
theorem mix_high (x y : Int32) (hx : Valid x) (hy : Valid y)
    (high : 2^23 ≤ x.toInt + y.toInt) : (mix x y).toInt = 2^23 - 1 := by
  rw [mix_eq x y hx hy]
  omega

/-- Regrouping clipped kernel calls can change the audio. Take x = 3/4 of full scale.
Mixing x with itself first clips at 2^23 - 1, so subtracting x leaves
2^21 - 1. Mixing x with its opposite first cancels exactly. -/
theorem mix_not_associative :
    let x : Int32 := 6291456
    mix (mix x x) (-x) = 2097151 ∧ mix x (mix x (-x)) = x ∧
      mix (mix x x) (-x) ≠ mix x (mix x (-x)) := by decide

/-- Halving both inputs first always leaves enough room to add them.
Each half lies in [-2^22, 2^22 - 1]. The two floors remain separate. -/
theorem mix_halves (x y : Int32) (hx : Valid x) (hy : Valid y) :
    (mix (gain x 64) (gain y 64)).toInt = x.toInt / 2 + y.toInt / 2 := by
  rw [mix_eq _ _ (gain_valid x 64) (gain_valid y 64),
      gain64 x hx, gain64 y hy, shift_half, shift_half]
  unfold Valid at hx hy
  omega

/-- Exactly when can a standalone PCM mixer distribute half gain?
For an unclipped sum the two discarded low bits contribute an extra
count precisely when both inputs are odd. A positive overload of one
count with two odd inputs is the sole exception outside the rails. -/
theorem gain64_mix_iff (x y : Int32) (hx : Valid x) (hy : Valid y) :
    gain (mix x y) 64 = mix (gain x 64) (gain y 64) ↔
      (-2^23 ≤ x.toInt + y.toInt ∧ x.toInt + y.toInt < 2^23 ∧
        (x.toInt % 2 = 0 ∨ y.toInt % 2 = 0)) ∨
      (x.toInt + y.toInt = 2^23 ∧ x.toInt % 2 = 1 ∧ y.toInt % 2 = 1) := by
  -- Write each input as 2q + r with r in {0, 1}. When the sum is
  -- 2^23 and both remainders are 1, qx + qy equals 2^22 - 1,
  -- the same count as halving the upper rail. Any larger sum makes
  -- qx + qy at least 2^22. Below the lower rail even the floor of
  -- half the full sum is already too small.
  rw [← Int32.toInt_inj, gain64 _ (mix_valid x y), shift_half,
      mix_eq x y hx hy, mix_halves x y hx hy]
  omega

-- Half a count on either side of silence exposes the rounding direction.
example : gain (-1) 64 = -1 := by decide
example : gain 1 64 = 0 := by decide

-- Rounding alone changes the result from one count to silence.
example : gain (mix 1 1) 64 = 1 ∧ mix (gain 1 64) (gain 1 64) = 0 := by decide

-- Two samples at 3/4 amplitude are even. Only the intermediate clip
-- changes the result, from 3/4 to one count below 1/2.
example : gain (mix 6291456 6291456) 64 = 4194303 ∧
    mix (gain 6291456 64) (gain 6291456 64) = 6291456 := by decide

-- The same sum, one count above the upper rail, can also be reached
-- by two odd or two even inputs. Only the odd pair loses a count to
-- separate rounding, compensating for the intermediate clip.
example : gain (mix 4194303 4194305) 64 = mix (gain 4194303 64) (gain 4194305 64) ∧
    gain (mix 4194304 4194304) 64 ≠ mix (gain 4194304 64) (gain 4194304 64) := by decide

end WaveGraph.Q23
