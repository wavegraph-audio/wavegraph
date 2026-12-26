# Exact radix-2 reference

[Reference.lean](Reference.lean) models the shared root table in
[`Radix2`](../../src/algorithm/radix2.rs). It uses the iterative
[CLRS-Lean FFT, Section 30.3](https://github.com/TankTechnology/CLRS-Lean/blob/9352a92ba9b1d44ad1349f9e57ac31c858ec81b8/src/CLRSLean/FourthEdition/Chapter_30/Section_30_3_Efficient_FFT_Implementations/IterativeFFT/Correctness.lean#L96).

For a table of H roots, let `table[j] = w^j` for `j < H`.
At length N, the stride S satisfies `N * S = 2H`. Each child has
length N/2 and stride 2S. The theorem `gridFFT_eq_dft` compares
this rule with the Fourier sum for every input in exact arithmetic
when `w^S` is a primitive Nth root.

For analysis choose `w = exp(-pi i / H)`. For synthesis use its
reciprocal, the conjugate on the unit circle. This gives the same
forward sign as [Mathlib's DFT](https://leanprover-community.github.io/mathlib4_docs/Mathlib/Analysis/Fourier/ZMod.html#ZMod.dft_apply).
WaveGraph omits the inverse factor of 1/N.

## Check the theorem

Run from the WaveGraph root with Git and Elan installed. The checkout
pins the reference, Lean toolchain, and Mathlib independently of Cargo.

```sh
reference="$PWD/wavegraph-fft/tools/fft/Reference.lean"
work=$(mktemp -d)
git clone https://github.com/TankTechnology/CLRS-Lean.git "$work/CLRS-Lean"
cd "$work/CLRS-Lean"
git checkout --detach 9352a92ba9b1d44ad1349f9e57ac31c858ec81b8
lake exe cache get
lake build +CLRSLean.FourthEdition.Chapter_30.Section_30_3_Efficient_FFT_Implementations.IterativeFFT.Correctness
lake env lean "$reference"
```

Inspect the final `#print axioms` output. Only the standard
`propext`, `Classical.choice`, and `Quot.sound` axioms are expected.
Reject a result depending on `sorryAx` or any extra axiom.

This model describes the data dependencies of the butterfly stages.
It does not extract Rust, verify in-place mutation, or bound rounding.
The [crate README](../../README.md) describes the separate checks on
Rust indexing, small transforms, and floating-point impulse responses.
