# Changelog

## 0.3.1 (2026-12-29)

- Require Rust 1.101 to inline functions with target features. Check CPU
  support when constructing native plans and use bounds-checked sample
  access throughout the scalar and SIMD transforms.
- Share transform kernels between the scalar and SIMD backends and
  between builds with and without `std`.
- Share the prime-length FFT butterflies across SSE, Neon, FCMA, and
  WebAssembly SIMD. The kernels no longer require a source generator.
- Add `PackedRealFft` for bidirectional, in-place real transforms.
  Bind a software plan to its scratch with `PackedRealPlan` or an
  AC791N plan to its engine with `ac791n::PackedRealEngine`.

## 0.3.0 (2026-12-27)

- **Breaking** — return typed errors from variable-size planning and
  execution. Reject malformed batches before changing any buffer.
- Allow thread-local plans while keeping planner results shareable.
  Add `ForwardFft` for exclusive engines and `ForwardPlans` for borrowed
  software plans with reusable scratch.
- Implement `Length`, `Direction` and `Fft` for `Arc<F>`, so planner
  results compose with `ForwardPlans`.
- Replace the `fm1` feature with the optional `fft` adapter in
  `wavegraph-fm1-core`. Generic chip algorithms remain under `ac791n`.
- Extend the Kani checks to shape errors, buffer preservation, real and
  lapped layouts, hardware configurations and DMA capacity.
- Add fixed f32 DCT-II and DCT-IV kernels for MP3 and an unwindowed
  inverse MDCT for AAC and Vorbis. All accept caller-owned storage.
- Add an opt-in `ac791n` backend for real and complex `f32` FFTs. Pair
  it with `dct` for types II, III, and IV, or `mdct` for windowed
  transforms. Use the FM-1 BSP to own the engine and its DMA storage.
- Add forward and inverse real FFTs with packed and separate buffers.
  Use the existing planner for even lengths, or share a compile-time
  `TwiddleTable` across power-of-two real and complex FFTs without a heap.
- Add optional `dct` and `mdct` features derived from [RustDCT 0.7.1][rustdct].
  Use `alloc` for general planning or borrow buffers for fixed type-II/III
  kernels, FFT-backed type IV, and windowed MDCT synthesis and analysis.
- Add `algorithm::Radix2` with caller-owned twiddles. Disabling default
  features now builds without an allocator. Enable `alloc` to retain
  the general planner on `no_std` targets.
- Introduce `wavegraph-fft` as a fork of [RustFFT at `02ef21d4`][upstream]
  by Allen Welkie, Elliott Mahler, and the RustFFT contributors. Use
  `wavegraph_fft` in Rust imports.
- Add `Length::is_empty` to check for a zero-length transform.
- Share the SSE, Neon, FCMA, and WebAssembly SIMD planners. Enable FCMA
  on Rust 1.102 and later when the processor supports it.

## RustFFT history

The [upstream changelog][history] records RustFFT releases through 6.4.1.
The [4.0 to 5.0 migration guide][migration] applies to those upstream versions.

[upstream]: https://github.com/ejmahler/RustFFT/tree/02ef21d4cd6333e77b4e17957ac1695ffa80d119
[rustdct]: https://github.com/ejmahler/rust_dct/tree/f13431b2adefe172f38f9dbbde51f2e86a0b6f2c
[history]: https://github.com/ejmahler/RustFFT/blob/02ef21d4cd6333e77b4e17957ac1695ffa80d119/CHANGELOG.md
[migration]: https://github.com/ejmahler/RustFFT/blob/02ef21d4cd6333e77b4e17957ac1695ffa80d119/UpgradeGuide4to5.md
