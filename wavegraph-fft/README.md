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
let forward = planner.plan_fft_forward(N);
let inverse = planner.plan_fft_inverse(N);

// Add an offset of 0.25 to a cosine with peak amplitude 0.5.
let mut block: [_; N] = std::array::from_fn(|i| {
    let phase = TAU * i as f32 / N as f32;
    Complex::new(0.25 + 0.5 * phase.cos(), 0.0)
});

// At zero frequency all samples add with the same sign. The cosine
// sums to zero over one cycle, leaving 48 * 0.25 = 12.
forward.process(&mut block);
assert!((block[0].re - 12.0).abs() < 1e-4);
block[0] = Complex::default();

// The two transforms together multiply each sample by N. Undo that
// gain to recover the original peak at the start of the cycle.
inverse.process(&mut block);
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

The default build uses `std` and enables AVX with FMA and SSE4.1 on
x86-64, and Neon on AArch64. The planner checks the CPU at runtime and
can fall back to scalar code. See the [feature guide][features] for
optional AArch64 and WebAssembly instructions.
The optional `fcma` backend requires Rust 1.102 and a compatible CPU.
Earlier compilers skip it, including in `--all-features` builds.

## Embedded builds

Disable the default features for a scalar `no_std` build.

```toml
wavegraph-fft = { version = "0.3.0-pre", default-features = false }
```

Planning uses `alloc` and `Arc`. The application must provide a global
allocator, and the target must support pointer-width atomics. Prepare
plans and scratch buffers during setup and call `process_with_scratch`
on each audio block. The convenience method `process` allocates scratch.

To use native SIMD without `std`, enable the corresponding Cargo feature
and compile for a target that guarantees the required instructions.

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
[scratch]: https://docs.rs/wavegraph-fft/latest/wavegraph_fft/#reuse-scratch-space
[features]: https://docs.rs/wavegraph-fft/latest/wavegraph_fft/#cpu-features
[apache]: https://github.com/wavegraph-audio/wavegraph/blob/main/wavegraph-fft/LICENSE-APACHE
[mit]: https://github.com/wavegraph-audio/wavegraph/blob/main/wavegraph-fft/LICENSE-MIT
