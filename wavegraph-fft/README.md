# wavegraph-fft

[![crates.io][crate-badge]][crate]
[![docs.rs][docs-badge]][docs]
[![Build status][ci-badge]][ci]
[![Project Chat][chat-image]][chat-link]

`wavegraph-fft` converts a block of samples into a spectrum and back.
Each frequency bin carries both amplitude and phase, so you can change
the balance of a sound and reconstruct the waveform. This fork of
[RustFFT][upstream] supports complex `f32` and `f64` transforms of any
positive length, including prime lengths.

## Remove a DC offset

At 48 kHz, a block of 48 samples spans one millisecond. A 1 kHz cosine
fits exactly once, so its energy falls in bins 1 and 47, the positive
and negative frequencies. Adding a constant to every sample changes
only bin 0. We can remove that offset without touching the tone.

```rust
use std::f32::consts::TAU;
use wavegraph_fft::{FftPlanner, num_complex::Complex};

const N: usize = 48;
let mut planner = FftPlanner::<f32>::new();
let forward = planner.plan_fft_forward(N)?;
let inverse = planner.plan_fft_inverse(N)?;

// Add an offset of 0.25 to a cosine with peak amplitude 0.5.
let mut block: [_; N] = std::array::from_fn(|i| {
    let phase = TAU * i as f32 / N as f32;
    Complex::new(0.25 + 0.5 * phase.cos(), 0.0)
});

// At zero frequency all samples add with the same sign. The cosine
// sums to zero over one cycle, leaving 48 * 0.25 = 12.
forward.process(&mut block)?;
assert!((block[0].re - 12.0).abs() < 1e-4);
block[0] = Complex::default();

// The two transforms together multiply each sample by N. Undo that
// gain to recover the original peak at the start of the cycle.
inverse.process(&mut block)?;
for sample in &mut block {
    *sample /= N as f32;
}
assert!((block[0].re - 0.5).abs() < 1e-5);
```

## Reuse a plan during playback

The planner chooses an algorithm and prepares its tables. Keep the plans
for as many blocks as you need. The `process` calls above allocate scratch
space as needed. For an audio callback, [prepare scratch buffers][scratch]
before playback and reuse them with `process_with_scratch`.

The minimum supported Rust version is 1.101. This lets the SIMD kernels
combine `#[target_feature]` with `#[inline(always)]`.

The default build uses `std` and enables AVX with FMA and SSE4.1 on
x86-64, and Neon on AArch64. The planner checks the CPU at runtime and
can fall back to scalar code. See the [feature guide][features] for
optional AArch64 and WebAssembly instructions.
The optional `fcma` backend requires Rust 1.102 and a compatible CPU.
Earlier compilers skip it, including in `--all-features` builds.

## SIMD safety

The scalar algorithms and shared transform code forbid unsafe Rust.
A native plan checks its instruction set at construction. The vector
type determines which check is required and which function runs the
batch. That lets the inner loops reuse the check for every sample.

SIMD kernels load whole complex samples from checked slices and convert
fixed-size arrays to registers by value with `bytemuck::must_cast`.
The slice needs only the alignment of its samples. In particular, AVX2
Rader can gather a `Complex<f32>` from an address four bytes past an
eight-byte boundary. Builds without SIMD features omit this dependency.

The remaining unsafe operations enter native target-feature functions
or borrow generic slices with an identical representation. The latter
require either an exact type match or an even number of real samples
for the real and imaginary pairs in `Complex<T>`.

## Migrating a transform

Return or handle the `Result` from planning and execution. For example,
this callback uses the scalar software backend explicitly. Allocate its
workspace at setup and keep separate buffers per concurrent caller.

```rust
use wavegraph_fft::{FftPlannerScalar, TransformError, num_complex::Complex32};

fn process_pair() -> Result<(), TransformError> {
    let mut planner = FftPlannerScalar::<f32>::new();
    let plan = planner.plan_fft_forward(128)?;
    let mut work = vec![Complex32::default(); plan.get_inplace_scratch_len()];
    let mut blocks = [Complex32::default(); 256];
    plan.process_with_scratch(&mut blocks, &mut work)
}
```

`Fft`, DCT, DST and MDCT implementations can be thread-local. Use
`SharedFft<T>` for the planner's `Arc<dyn Fft<T> + Send + Sync>`. Sharing
a borrowed plan across threads requires the underlying plan to be `Sync`.
A custom implementation must report stable lengths and scratch sizes.
Fixed-size array kernels keep their statically checked APIs.

A zero-width complex plan ignores all slices. Otherwise, an empty batch
still needs sufficient scratch. Invalid dimensions, a partial final block
or short scratch reject the entire call before any kernel runs. Input,
output and work buffers retain their contents. A failure during execution
can leave partial results. Unwindowed IMDCT makes a stronger guarantee
for retries, described below. `TransformError<E>` distinguishes these
validation errors from an external `Backend(E)` failure.

For mutable execution, implement `ForwardFft` or adapt a slice of
immutable plans and one scratch area with `ForwardPlans::new`. Pass the
resource by value or `&mut` to the decoder's `with_fft` method. AAC needs
both 512 and 64 points, in natural order with no forward gain. To share a
single resource between streams sequentially, use the per-call callback.
The [codec guide](https://github.com/wavegraph-audio/wavegraph/tree/main/codecs#choosing-a-transform)
shows how to choose a backend. Enabling acceleration features keeps the
default codec on software.

## Embedded builds

Disable default features for a scalar `no_std` build with no allocator
or pointer-width atomics. This profile exposes the fixed butterflies,
`Radix2`, and `RealFft` for power-of-two lengths.

```toml
wavegraph-fft = { version = "0.3.1", default-features = false }
```

Prepare the table once and share it between directions. A forward and
inverse pair multiplies the input by the transform length. Divide by
that length once to recover the original samples.

```rust
use wavegraph_fft::{FftDirection, algorithm::Radix2, num_complex::Complex32};

const N: usize = 1024;
let mut roots = [Complex32::default(); N / 2];
let forward = Radix2::new(N, FftDirection::Forward, &mut roots).expect("valid FFT");
let inverse = forward.with_direction(FftDirection::Inverse);

let mut block = [Complex32::default(); N];
block[1].re = 1.0;
forward.process(&mut block)?;
inverse.process(&mut block)?;
assert!((block[1].re / N as f32 - 1.0).abs() < 1e-5);
```

For `Complex32`, the block occupies `8 * N` bytes and the table occupies
`4 * N` bytes for `N >= 2`. No additional scratch buffer is needed. On a
small stack, put both arrays in application-owned static storage. The
plan borrows the initialized table for its lifetime.

To keep `FftPlanner` and arbitrary transform lengths without `std`, use
the `alloc` feature. This requires pointer-width atomics and a global
allocator. The SIMD features also enable `alloc`. Without `std`, compile
for a target that guarantees the required instructions.

```toml
wavegraph-fft = { version = "0.3.1", default-features = false, features = ["alloc"] }
```

## Real FFTs and shared tables

For `N` real samples, the negative frequencies are determined by the
positive ones. `RealFft` packs adjacent samples into `N / 2` complex
values, runs one complex FFT, and recovers the `N / 2 + 1` bins from
DC through Nyquist. The inverse reverses those steps. A round trip
multiplies each sample by `N`, just like the full complex transform.

Use `forward` and `inverse` to preserve the input. To reuse one buffer,
pack even samples in the real parts and odd samples in the imaginary
parts. Leave one extra complex slot for Nyquist.

```rust
use wavegraph_fft::{RealFft, TwiddleTable, num_complex::Complex32};

static ROOTS: TwiddleTable<f32, 1024> = TwiddleTable::<f32, 1024>::new();
let plan = RealFft::from_table(2048, &ROOTS).expect("valid length");
let mut block = [Complex32::default(); 1025];
block[0] = Complex32::new(1.0, -1.0);

// The two samples cancel at DC and add at Nyquist.
plan.forward_packed(&mut block, &mut [])?;
assert_eq!(block[0].re, 0.0);
assert_eq!(block[1024].re, 2.0);
plan.inverse_packed(&mut block, &mut [])?;
assert!((block[0].im / 2048.0 + 1.0).abs() < 1e-5);
```

The packed block uses 8,200 writable bytes with no additional scratch.
The 8 KiB table is computed at compile time. Its placement in flash or
RAM depends on the linker script. Share it across channels, directions,
and smaller powers of two with `RealFft::from_table` or `Radix2::from_table`.
Use `RealFft::new` to initialize a caller-owned table at runtime.

With `alloc`, `FftPlanner::plan_fft_real` supports any positive even length.
It selects the complex FFT backend, including SIMD where available.
Reserve `plan.get_scratch_len()` complex values once for both directions.

Use `PackedRealFft` when a caller needs both directions on one mutable
resource. `PackedRealPlan::new(plan, scratch)` binds a software plan to
its scratch. With the `ac791n` feature, `ac791n::PackedRealEngine::new(plan,
&mut engine)` binds a device plan to an exclusive engine. Both adapters
accept one packed block per call and preserve the layout and gain above.
The original `RealFft` methods still accept separate scratch or an engine
at each call.

The real FFT adapts the paired-bin calculation from
[resonant-fft 0.4.0][resonant]. The compile-time roots adapt the table
generation technique from [ac791n-fft][ac791n].

### Verifying the shared radix-2 table

The radix-2 harnesses in `src/algorithm/radix2/proofs.rs` check each
permutation bit and stage index over the verifier's full word width.
On a four-root grid, they check every requested length, the final
stride used by real transforms, and the one-point forward transform
on every complex `f32` bit pattern. Both four-point Fourier sums are
checked on all signed 16-bit complex inputs using the private kernel
with `i32` and exact roots. This does not model floating-point rounding.

The impulse tests in `tests/radix2.rs` compare the shared `f32` table
with phases computed in `f64` in both directions. They cover all
columns through 32 points, then each individual index bit and the
last column through 2048 points.

The [Lean model](https://github.com/wavegraph-audio/wavegraph/blob/main/wavegraph-fft/tools/fft/README.md)
proves that the same table strides give the unnormalized Fourier sum
for every input at every power-of-two length, assuming exact roots and
arithmetic. It models the butterfly stages independently of Rust's
in-place updates.

See [Checking kernel preconditions](#checking-kernel-preconditions)
to run Kani. The index proofs assume valid plans and complete blocks.
The batch validator rejects a partial final block with `IncompleteBlock`.

## Cosine, sine, and lapped transforms

Enable `dct` for discrete cosine and sine transforms. Enable `mdct` to
include both plus the modified discrete cosine transform and its inverse.
Both features are optional and independent of `alloc`.

With `alloc`, `dct::DctPlanner` selects DCT and DST types I through VIII.
It uses the same FFT implementations as `FftPlanner`. The type-II and
type-III kernels share a plan, as do both type-IV kernels. For MDCT,
plans of the same length can share a DCT-IV and use different windows.
Prepare the plans and their scratch before starting the audio stream.

Without an allocator, the type-II and type-III butterflies cover 2, 3,
4, 8, and 16 samples. For an even length `N`, `dct::Dct4ViaFft` borrows
an `N / 2`-point FFT and `N / 2` complex rotations. This also gives
`mdct::MdctViaDct4` a way to process overlapping frames without a heap.

For fixed blocks, `dct::fixed` offers 6- and 18-point DCT-IVs and
a 32-point DCT-II. Each function writes a separate output array and
needs no planner. These are the default MP3 kernels.

For AAC and Vorbis, `mdct::imdct_with_scratch` writes all 2N samples
without a window. The decoder supplies N/2 complex scratch values and
keeps its own window transitions and overlap. Prepare rotations with
`mdct::fill_imdct_rotations`, using gain 1/(2N) for AAC and 1 for
Vorbis. A table of N/4 FFT roots also serves shorter power-of-two
blocks. The fallible `mdct::try_imdct_with_fft` accepts a forward FFT
callback and leaves the output untouched if that transform fails.
For power-of-two lengths, retry with `imdct_with_scratch` on the same
buffers. For other positive multiples of four, call `try_imdct_with_fft`
again with a compatible software FFT.

For a long MP3 block, a 9-point FFT gives an alternate 18-point DCT-IV. The
corresponding MDCT consumes two 18-sample blocks and emits 18 bins.
With `f32`, the rotations take 72 bytes, the window takes 144 bytes,
and a 144-byte scratch buffer serves both analysis and synthesis.
The inverse adds into the output blocks so adjacent frames can overlap.
See the [MDCT example][mdct] for the window and boundary handling.

The cosine, sine, and lapped transforms adapt [RustDCT 0.7.1][rustdct]
by Elliott Mahler and contributors. WaveGraph uses its own FFT plans,
supports borrowed storage, and shares the sine and cosine tables for
direct sums through reflection symmetry.

## FM-1 hardware transforms

The `ac791n` feature supplies the chip-level algorithms without a
board dependency. For FM-1, enable `fft` on `wavegraph-fm1-core` and
import its `fft` module. Claim the device once with stable DMA storage.
Move the owning engine to the audio worker. Each plan borrows it
exclusively for a job. After timeout the driver denies further DMA
access. Keep a software path available for recovery.

```rust,ignore
use core::num::NonZeroU32;
use fm1::fft::Storage;
use wavegraph_fm1_core::fft::Fm1Engine;

static STORAGE: Storage<2050> = Storage::new();
let driver = board.take_fft(&STORAGE).expect("claim FFT at startup");
// Measure the poll budget against the audio deadline on the board.
let polls = NonZeroU32::new(10_000).expect("nonzero budget");
let mut worker = Fm1Engine::new(driver, polls);
let real = worker.plan_real(2048).expect("supported real FFT");
```

For 2,048 real samples use a block of 1,025 `Complex32` values in the
packed layout above. Call `real.forward_packed(&mut worker, &mut block)`
and `real.inverse_packed(&mut worker, &mut block)`. The block and the
separate integer DMA buffer each occupy 8,200 bytes, plus the BSP
descriptor and alignment. Place large buffers outside the audio stack.

Custom engine command types must implement `ac791n::Configuration`.
The constructors check the returned command's length, layout, and direction
before deriving the DMA footprint. A real plan requires matching commands
in both directions. The FM-1 adapter reads these properties directly from
`fm1::fft::Plan`.

| Transform | BSP plan | Additional complex slots for rotations and work, each |
| --- | --- | --- |
| Real FFT, length N | `Plan::real` at N | 0 |
| Complex FFT, length N | `Plan::complex` at N | 0 |
| DCT-II / III, length N | Real FFT at N | N/2 + 1 |
| DCT-IV, length N | Forward complex FFT at N/2 | N/2 |
| MDCT / IMDCT, N bins | Same as DCT-IV, plus a 2N-sample window | N/2 |

For example, a 320-point DCT-IV uses the 160-point complex engine.
Pass the result of `worker.plan_complex(160, FftDirection::Forward)?`
to `ac791n::Dct4::new`. For DCT-II and III, pass the real plan to
`ac791n::Dct23::new`. Prepare rotations
once outside the audio callback. A DCT-II/III pair or two DCT-IVs
give a gain of N/2. Use `mdct::window_fn::Window::fill_invertible`
for half-overlapping MDCT frames with synthesis gain built in.

The engine returns `PlanError::Unsupported` for missing schedules and
`PlanError::Storage` for insufficient DMA space. Keep a software plan
for unsupported sizes such as the 9-point FFT in an 18-bin MP3 transform.
The hardware path scales each frame by a power of two, rounds to signed
integers, and restores WaveGraph's unnormalized gain. This costs
precision for quiet samples near loud ones. For sparse spectra, the
sum of absolute values gives a tighter bound than assuming every
sample is at the peak. The forward path keeps the sum of absolute
integer inputs below `2^27`, including rounding. On an FM-1 a 960-point
real FFT showed a large error for a pulse at that amplitude, even
though the expected output fit in 29 signed bits. This is an empirical
precaution. Intermediate stages can still round or overflow. Check
levels and worst-case latency on the board before use.

## Checking kernel preconditions

Run these commands at the workspace root. CI uses the same tool versions.

```sh
rustup toolchain install nightly-2026-11-21 --profile minimal --component miri --component rust-src
cargo +stable install --locked --version 0.4.10 cargo-careful
cargo +stable install --locked --version 0.69.0 kani-verifier
cargo kani setup
```

On x86-64, enable SSE and AVX under Miri. The 43-point alignment test
uses normal dispatch and also runs without SIMD flags. The seven-point
test constructs AVX2 Rader directly so a planner change cannot bypass
the full and tail gathers. Without AVX2 and FMA, Miri skips that test.

```sh
RUSTFLAGS="-Ctarget-feature=+avx,+fma,+avx2,+sse4.1" MIRIFLAGS="-Zmiri-strict-provenance" \
  cargo +nightly-2026-11-21 miri test --locked -p wavegraph-fft --features avx,sse --test alignment
RUSTFLAGS="-Ctarget-feature=+avx,+fma,+avx2,+sse4.1" MIRIFLAGS="-Zmiri-strict-provenance" \
  cargo +nightly-2026-11-21 miri test --locked -p wavegraph-fft --features avx,sse --lib -- \
  --exact avx::avx_raders::unit_tests::offset_complex32_gathers
```

For native CPU selection, checked standard-library code, and the
allocation-free retry path, use the following commands without x86 flags.

```sh
cargo +nightly-2026-11-21 careful test --locked -p wavegraph-fft --features ac791n,mdct --lib --tests
cargo +nightly-2026-11-21 miri test --locked -p wavegraph-fft --no-default-features --features ac791n,mdct \
  --test dct --test ac791n -- --exact unwindowed::failed_fft_can_overwrite_scratch_before_retry \
  timeout_blocks_even_a_silent_retry
cargo kani -p wavegraph-fft --lib --no-default-features --features ac791n,mdct --output-format terse
```

The Kani harnesses call the production batch, real, cosine and lapped
transform validators. Full-width arithmetic checks cover length errors,
overflow, scratch requirements, packed bin counts and window sizes.
The execution harnesses use small buffers and check rejection before
writes independently of numerical accuracy. They exclude allocator
exhaustion and arbitrary user arithmetic, trait implementations or
callbacks. They do not prove panic freedom of the whole library.

The coverage harnesses in `src/proofs.rs` call the production helpers.
They bound whole batches to eight elements and scratch to four, check
two real pairs by bit pattern, and check an eight-bin inverse with
finite bins and identity rotations. The empty-batch proof also covers
plan widths whose double would overflow. Miri checks actual intrinsics.
The harness in `src/ac791n.rs` checks both plan constructors over all
`usize` lengths, with independent availability in each direction.
These checks do not establish numerical accuracy or DMA completion.

## License

The Rust code is licensed under either of

- [Apache License, Version 2.0][apache]
- [MIT License][mit]

at your option.

### Contribution

Unless you explicitly state otherwise, you license any contribution you
intentionally submit for inclusion in this work (as defined in the Apache-2.0
license) under both licenses above, without additional terms or conditions.

[crate-badge]: https://img.shields.io/crates/v/wavegraph-fft?logo=rust
[crate]: https://crates.io/crates/wavegraph-fft
[docs-badge]: https://docs.rs/wavegraph-fft/badge.svg
[docs]: https://docs.rs/wavegraph-fft/
[ci-badge]: https://github.com/wavegraph-audio/wavegraph/actions/workflows/wavegraph-fft.yml/badge.svg?branch=main&event=push
[ci]: https://github.com/wavegraph-audio/wavegraph/actions/workflows/wavegraph-fft.yml
[chat-image]: https://img.shields.io/badge/discord-join_chat-blue.svg
[chat-link]: https://discord.gg/bq8NYQWzm5
[upstream]: https://github.com/ejmahler/RustFFT/tree/02ef21d4cd6333e77b4e17957ac1695ffa80d119
[rustdct]: https://github.com/ejmahler/rust_dct/tree/f13431b2adefe172f38f9dbbde51f2e86a0b6f2c
[resonant]: https://github.com/TheKoren/resonant/blob/c7bfb35316f2ad0b2aaf8c7fd2378beb877f27f1/resonant-fft/src/rfft.rs
[ac791n]: https://github.com/micrubdev/ac791n-fft/blob/49eda7b30c0d2197e81a6a859333d5fb7d309ee9/src/fft256.rs
[mdct]: https://docs.rs/wavegraph-fft/latest/wavegraph_fft/mdct/
[scratch]: https://docs.rs/wavegraph-fft/latest/wavegraph_fft/struct.FftPlanner.html#reuse-scratch-space
[features]: https://docs.rs/wavegraph-fft/latest/wavegraph_fft/#cpu-features
[apache]: https://github.com/wavegraph-audio/wavegraph/blob/main/wavegraph-fft/LICENSE-APACHE
[mit]: https://github.com/wavegraph-audio/wavegraph/blob/main/wavegraph-fft/LICENSE-MIT
