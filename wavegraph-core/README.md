# wavegraph-core

[![crates.io][crate-badge]][crate]
[![docs.rs][docs-badge]][docs]
[![Build status][ci-badge]][ci]
[![Project Chat][chat-image]][chat-link]

The `wavegraph-core` crate defines the interface for building Pure Data-like audio patches without an allocator.
A patch object implements `Process` and declares its inlets and outlets in
left-to-right order. A signal cord lends an upstream sample buffer to a
downstream inlet. A message cord delivers a payload at a frame offset.
Objects can process signals, messages, or both.

For example, a gain object can take a signal on inlet 0 and gain changes on
inlet 1. A change at frame 97 affects sample 97. The same interface lets a
sequencer send a note with accent and slide to a 303, or a mixer read several
mono signals. The host owns the patch cords, schedule and buffers.

Patches select their message and sample types. For example, a message enum
can represent bangs, numbers, symbols and lists. Signal samples default to
`f32`, with 1.0 representing nominal full scale. A processor can use
[`sample::Sample`] to convert between formats. The
[patch integration test][patch] runs the same pair of connected objects with
`f32` and signed 24-bit PCM and stores messages in a fixed-capacity `heapless::Vec`.

A board adapter can implement `Dsp<S>` to provide block gain and mix kernels.
Its `bus_format` selects the arithmetic between bytecode instructions.
Use `BusFormat::I24` for signed Q23 headroom or `BusFormat::F32` for
floating-point headroom. The default keeps custom kernels in control
of every step.
Oscillators can share a `Tuning` with MIDI phase increments and the output sample period.
The core crate has no dependencies. `wavegraph-dsp` supplies the scalar
kernels, and `wavegraph-vm` verifies and runs the signal program.

An instrument can implement `PresetBank` alongside `Process`. Its associated
preset type implements `Preset`, which supplies a panel name and a description.
A host borrows the ordered bank with `presets()`, clones its selection, and
passes it to `load_preset()`. Each instrument owns its sounds and recall behavior.

## Audio samples

Starting in 0.3, replace the `wavegraph-sample` dependency with
`wavegraph-core` and import its types from `wavegraph_core::sample`.
The separate `wavegraph-sampler` instrument plays recorded audio.

Use `FromSample` to preserve signal level across formats. Signed PCM
and floating-point audio have zero at silence. Unsigned PCM16 uses
32,768 for silence. For a mixer sum already in 24-bit units,
`I24::from_pcm_i32` clips it without changing the scale.

```rust
use wavegraph_core::sample::{FromSample, I24, Sample};

let half = I24::from_sample(0.5_f32);
assert_eq!(half.to_sample::<i16>(), 1 << 14);
let sum = half.inner() + half.inner();
assert_eq!(I24::from_pcm_i32(sum), I24::MAX);
```

## Components

WaveGraph borrows its component model from entity-component-system (ECS)
architectures. The host gives a process instance or a shared clip an entity
ID and attaches optional, typed data to that ID. A system can be an ordinary
Rust function that borrows the stores it needs through `ComponentStore<E, C>`
or `ComponentStoreMut<E, C>`. For small embedded racks, `ComponentTable<E, C, N>`
stores up to `N` entries inline.

For example, each sampler deck owns its playback position. The host can key
the selected clip by deck ID and the beat grid by clip revision. Two decks
can play different parts of the same recording and share one beat grid.
The [two-sampler integration test][components] uses a peak measurement to
demonstrate the same lookup as one deck switches clips.

## Patch bytecode

The same `Op` enum is available to host compilers and embedded interpreters.
Instructions encode into caller-provided storage and borrow input bus lists
when decoded. A file or USB payload carries one version byte followed by the
encoded instructions. The compiler and VM each compute a
`bytecode::Resources` report locally. The report occupies no wire bytes.

```rust
use wavegraph_core::{Op, bytecode::VERSION};

let voice = Op::Call { object: 0, inputs: &[], outputs: 1 };
let gain = Op::Gain { input: 0, level: 64 };
let mut program = [0; 8];
program[0] = VERSION;
assert_eq!(voice.encode(&mut program[1..]), Ok(4));
assert_eq!(gain.encode(&mut program[5..]), Ok(3));

let (first, rest) = Op::decode(&program[1..]).unwrap();
assert_eq!(first, voice);
assert_eq!(Op::decode(rest), Ok((gain, &[][..])));
```

## License

The `sample` module descends from [RustAudio's `dasp_sample`][source]
via `wavegraph-sample`. Copyright (c) 2016 RustAudio Developers and
(c) 2026 WaveGraph Developers.

The Rust code is licensed under either of

- [Apache License, Version 2.0][apache]
- [MIT License][mit]

at your option.

### Contribution

Unless you explicitly state otherwise, you license any contribution you
intentionally submit for inclusion in this work (as defined in the Apache-2.0
license) under both licenses above, without additional terms or conditions.

[crate-badge]: https://img.shields.io/crates/v/wavegraph-core?logo=rust
[crate]: https://crates.io/crates/wavegraph-core
[docs-badge]: https://docs.rs/wavegraph-core/badge.svg
[docs]: https://docs.rs/wavegraph-core/
[ci-badge]: https://github.com/wavegraph-audio/wavegraph/actions/workflows/wavegraph-core.yml/badge.svg?branch=main&event=push
[ci]: https://github.com/wavegraph-audio/wavegraph/actions/workflows/wavegraph-core.yml
[chat-image]: https://img.shields.io/badge/discord-join_chat-blue.svg
[chat-link]: https://discord.gg/bq8NYQWzm5
[source]: https://github.com/RustAudio/dasp/tree/d0892971a3b72dee9b3ff0d16f94b0962605e858/dasp_sample
[components]: https://github.com/wavegraph-audio/wavegraph/blob/main/instruments/wavegraph-sampler/tests/components.rs
[patch]: https://github.com/wavegraph-audio/wavegraph/blob/main/wavegraph-dsp/tests/patch.rs
[apache]: https://github.com/wavegraph-audio/wavegraph/blob/main/wavegraph-core/LICENSE-APACHE
[mit]: https://github.com/wavegraph-audio/wavegraph/blob/main/wavegraph-core/LICENSE-MIT
