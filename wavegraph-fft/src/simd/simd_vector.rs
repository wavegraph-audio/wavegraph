//! The vector operations shared by every SIMD backend.
//!
//! Every hardware backend has a distinct zero-sized instruction set
//! witness. A plan checks the CPU once, then passes the witness to its
//! arithmetic operations. Scalar algorithms use the same interface with
//! the unit type. Moving a sample between a slice and a register needs
//! no additional CPU features.

use num_complex::Complex;

use crate::FftDirection;
use crate::common::FftNum;
use crate::simd::parallel_fft::ParallelFft;

/// The two ways of writing the pairwise multiply loops in `simd_mul_slice.rs`. Which one is faster
/// depends on the backend and the precision, and doesn't follow from anything else the vector
/// type says about itself, so each vector type picks one with `SimdVector::MUL_SLICE_ALGORITHM`.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum MulSliceAlgorithm {
    /// A plain loop over complex numbers, which LLVM autovectorizes into deinterleaving loads
    /// where the backend has them.
    Autovectorize,
    /// A vector at a time with `mul_complex`, keeping the data interleaved.
    Interleaved,
}

/// Select the code generated for an entire batch of transforms. Each
/// native implementation can enter exactly the target features checked
/// by its constructor. The scalar fallback needs no runtime dispatch.
pub trait InstructionSet: Copy + Send + Sync {
    fn with_features<I, O, R>(self, run: impl FnOnce(I, O) -> R, input: I, output: O) -> R;
}

impl InstructionSet for () {
    #[inline(always)]
    fn with_features<I, O, R>(self, run: impl FnOnce(I, O) -> R, input: I, output: O) -> R {
        run(input, output)
    }
}

/// The vector operations the shared SIMD algorithms need from a backend's vector type.
///
/// Radices 2 and 4 map directly to the backend's vector trait. Radices 3, 5, and 6
/// use precision-specific structs holding precomputed twiddles. The 128-bit
/// backends share the prime kernel for radix 7. A vector holds one complex
/// f64 sample or two complex f32 samples, one per independent FFT column.
#[allow(dead_code)]
pub trait SimdVector: Copy + Send + Sync + Sized {
    const COMPLEX_PER_VECTOR: usize;
    const RADIXN_CROSS_LAYER_UNROLL: bool; // If true, this platform benefits from doing a 2x unroll of the RadixN cross layers

    /// How the pairwise multiply loops of Bluestein's and Rader's are written for this vector type.
    /// See `MulSliceAlgorithm`.
    const MUL_SLICE_ALGORITHM: MulSliceAlgorithm = MulSliceAlgorithm::Interleaved;

    /// The scalar this vector holds. Always the same type as the `T` of the algorithm using it.
    type ScalarType: FftNum;

    type Butterfly2: ParallelFft<Self, 2>;
    type Butterfly3: ParallelFft<Self, 3>;
    type Butterfly4: ParallelFft<Self, 4>;
    type Butterfly5: ParallelFft<Self, 5>;
    type Butterfly6: ParallelFft<Self, 6>;
    type Butterfly7: ParallelFft<Self, 7>;

    /// A value of this type establishes that this backend can run.
    type Isa: InstructionSet;
    fn detect() -> Self::Isa;

    /// The first element is always used. A one-column vector ignores
    /// the second element and duplicates the first on unpacking.
    fn from_pair(lo: Complex<Self::ScalarType>, hi: Complex<Self::ScalarType>) -> Self;
    fn to_pair(self) -> [Complex<Self::ScalarType>; 2];

    #[inline(always)]
    fn zero_vector() -> Self {
        use num_traits::Zero;
        Self::from_pair(Complex::zero(), Complex::zero())
    }

    /// Transpose two rows of two complex values. The compiler can
    /// implement this permutation with two register shuffles.
    #[inline(always)]
    fn transpose_complex_2x2(data: [Self; 2]) -> [Self; 2] {
        let [a, b] = data[0].to_pair();
        let [c, d] = data[1].to_pair();
        [Self::from_pair(a, c), Self::from_pair(b, d)]
    }

    #[inline(always)]
    fn reverse_complex(data: Self) -> Self {
        let [a, b] = data.to_pair();
        Self::from_pair(b, a)
    }

    // math ops
    fn neg(_: Self::Isa, a: Self) -> Self;
    fn add(_: Self::Isa, a: Self, b: Self) -> Self;
    fn sub(_: Self::Isa, a: Self, b: Self) -> Self;
    fn mul(_: Self::Isa, a: Self, b: Self) -> Self;
    fn fmadd(_: Self::Isa, acc: Self, a: Self, b: Self) -> Self;
    fn nmadd(_: Self::Isa, acc: Self, a: Self, b: Self) -> Self;

    fn broadcast_scalar(_: Self::Isa, value: Self::ScalarType) -> Self;

    /// Pairwise multiply the complex numbers in `left` with the complex numbers in `right`.
    fn mul_complex(_: Self::Isa, left: Self, right: Self) -> Self;

    /// The same as `mul_complex`, except that `left` is conjugated first: the result is
    /// `left.conj() * right`.
    ///
    /// Bluestein's and Rader's both need a product conjugated, and `(a * b).conj()` is
    /// `a.conj() * b.conj()`, so storing the precomputed side pre-conjugated turns every one of
    /// those into this operation. Every backend reaches it in the same instruction count as
    /// `mul_complex`, or one more.
    fn mul_complex_conjugated(_: Self::Isa, left: Self, right: Self) -> Self;

    /// Generates a chunk of twiddle factors starting at (X,Y) and incrementing X
    /// `COMPLEX_PER_VECTOR` times.
    #[inline(always)]
    fn make_mixedradix_twiddle_chunk(
        x: usize,
        y: usize,
        len: usize,
        direction: FftDirection,
    ) -> Self {
        let twiddle = |column: usize| {
            let index = y.checked_mul(column).expect("validated twiddle index");
            crate::twiddles::compute_twiddle(index, len, direction)
        };
        let lo = twiddle(x);
        let hi = if Self::COMPLEX_PER_VECTOR == 2 {
            twiddle(x.checked_add(1).expect("validated second column"))
        } else {
            lo
        };
        Self::from_pair(lo, hi)
    }

    fn make_butterfly2(direction: FftDirection) -> Self::Butterfly2;
    fn make_butterfly3(direction: FftDirection) -> Self::Butterfly3;
    fn make_butterfly4(direction: FftDirection) -> Self::Butterfly4;
    fn make_butterfly5(direction: FftDirection) -> Self::Butterfly5;
    fn make_butterfly6(direction: FftDirection) -> Self::Butterfly6;
    fn make_butterfly7(direction: FftDirection) -> Self::Butterfly7;
}

/// The native 128-bit types (and transparent wrappers) contain four f32
/// or two f64 lanes. Convert by value so no sample needs SIMD alignment.
/// Keep the conversions concrete so the compiler checks both sizes.
#[cfg(any(
    wavegraph_sse,
    all(target_arch = "aarch64", feature = "neon"),
    wavegraph_fcma,
    all(target_arch = "wasm32", feature = "wasm_simd"),
))]
macro_rules! complex_lanes {
    (f32, $wrap:expr, $unwrap:expr) => {
        #[inline(always)]
        fn from_pair(lo: Complex<f32>, hi: Complex<f32>) -> Self {
            ($wrap)(bytemuck::must_cast([lo, hi]))
        }
        #[inline(always)]
        fn to_pair(self) -> [Complex<f32>; 2] {
            bytemuck::must_cast(($unwrap)(self))
        }
    };
    (f64, $wrap:expr, $unwrap:expr) => {
        #[inline(always)]
        fn from_pair(lo: Complex<f64>, _: Complex<f64>) -> Self {
            ($wrap)(bytemuck::must_cast(lo))
        }
        #[inline(always)]
        fn to_pair(self) -> [Complex<f64>; 2] {
            [bytemuck::must_cast(($unwrap)(self)); 2]
        }
    };
    ($float:ident) => {
        $crate::simd::simd_vector::complex_lanes!(
            $float,
            core::convert::identity,
            core::convert::identity
        );
    };
}
#[cfg(any(
    wavegraph_sse,
    all(target_arch = "aarch64", feature = "neon"),
    wavegraph_fcma,
    all(target_arch = "wasm32", feature = "wasm_simd"),
))]
pub(crate) use complex_lanes;
