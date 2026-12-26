import CLRSLean.FourthEdition.Chapter_30.Section_30_3_Efficient_FFT_Implementations.IterativeFFT.Correctness

/-! # Radix-2 transforms on a shared root table

Model the exact coefficient at Rust index j times stride. The two halves of
a group have already been transformed when the bottom-up loop reaches it.
Writing those dependencies recursively lets us compare directly with
CLRS-Lean, fourth edition, Section 30.3.

The model assumes exact powers through the last stored root. It leaves
mutation, word sizes, and floating-point arithmetic to separate checks.
-/

open CLRS.Chapter30

namespace WaveGraph

variable {K : Type*}

/-- Each rotation contributes with opposite signs to the two output bins. -/
def layer [Ring K] {b : Nat} (roots even odd : PowTwoVec K b) :
    PowTwoVec K (b + 1) :=
  joinHalves (fun j => even j + roots j * odd j)
    (fun j => even j - roots j * odd j)

/-- A transform of half the length visits every second root of the parent.
The singleton needs no table entry. -/
def gridFFT [Ring K] (table : Nat → K) :
    {b : Nat} → Nat → PowTwoVec K b → PowTwoVec K b
  | 0, _, x => x
  | b + 1, stride, x =>
      layer (b := b) (fun j => table (j.val * stride))
        (gridFFT table (stride * 2) (evenCoeffs x))
        (gridFFT table (stride * 2) (oddCoeffs x))

/-- The reference layer generates powers in sequence. Parameterizing our
layer by the same vector gives its two outputs by definition. -/
private theorem layer_powers [Ring K] {b : Nat} (w : K) (u v : PowTwoVec K b) :
    layer (twiddlePowers w (2 ^ b)) u v = butterflyLayer w u v := by
  rfl

/-- For a transform of length N, the stride spans a full period in N steps.
Only the first H entries are constrained. The rest can be arbitrary. -/
theorem gridFFT_eq_iterative [Ring K] (table : Nat → K) (w : K) (H : Nat)
    (ht : ∀ i < H, table i = w ^ i) {b : Nat} (stride : Nat)
    (hs : 0 < stride) (size : 2 ^ b * stride = 2 * H) (x : PowTwoVec K b) :
    gridFFT table stride x = iterativeRadix2FFT (w ^ stride) x := by
  induction b generalizing stride with
  | zero => rw [gridFFT, iterativeRadix2FFT_zero]
  | succ b ih =>
      -- Cancel the two halves. Doubling the stride now gives each
      -- child exactly the same grid size as its parent.
      have half : 2 ^ b * stride = H := by
        rw [pow_succ', Nat.mul_assoc] at size
        omega
      have child : 2 ^ b * (stride * 2) = 2 * H := by
        rw [← Nat.mul_assoc, half, Nat.mul_comm]

      -- Each local j is below 2^b. Thus j * stride is a stored index
      -- and w^(j * stride) = (w^stride)^j is the reference twiddle.
      have roots : (fun j : Fin (2 ^ b) => table (j.val * stride)) =
          twiddlePowers (w ^ stride) (2 ^ b) := by
        funext j
        have bound : j.val * stride < H := by
          rw [← half]
          exact Nat.mul_lt_mul_of_pos_right j.isLt hs
        rw [ht _ bound, twiddlePowers_eq_pow, ← pow_mul, Nat.mul_comm j.val]

      -- The two recursive calls use (w^stride)^2, just as the
      -- iterative reference does before its final layer.
      have children := ih (stride * 2) (by omega) child
      rw [gridFFT, roots, children (evenCoeffs x), children (oddCoeffs x),
        pow_mul w stride 2, layer_powers, iterativeRadix2FFT_succ]

/-- Every input vector gives the unnormalized Fourier sum. Choose w so
w^stride is the negative-phase primitive root for analysis, or its
reciprocal for synthesis. Neither direction divides by N. -/
theorem gridFFT_eq_dft [Field K] [CharZero K] (table : Nat → K) (w : K) (H : Nat)
    (ht : ∀ i < H, table i = w ^ i) {b : Nat} (stride : Nat)
    (hs : 0 < stride) (size : 2 ^ b * stride = 2 * H)
    (hroot : IsPrimitiveRoot (w ^ stride) (2 ^ b)) (x : PowTwoVec K b) :
    gridFFT table stride x = dft (w ^ stride) x :=
  (gridFFT_eq_iterative table w H ht stride hs size x).trans
    (iterativeRadix2FFT_eq_dft hroot x)

#print axioms gridFFT_eq_dft

end WaveGraph
