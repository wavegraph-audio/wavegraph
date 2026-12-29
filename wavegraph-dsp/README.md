# wavegraph-dsp

[![crates.io][crate-badge]][crate]
[![docs.rs][docs-badge]][docs]
[![Build status][ci-badge]][ci]
[![Project Chat][chat-image]][chat-link]

`wavegraph-dsp` runs compiled audio patches on caller-owned buffers without a
heap. The application supplies the instruments, sample format, and DSP backend.
Each instrument keeps its state between blocks. The patch tells the renderer
which instruments to run and how to combine their signals. Bind any voice
that implements `wavegraph_core::Process` for the patch's message and sample
types. Only the application needs to know which instruments it connects.

The [VM](https://docs.rs/wavegraph-vm/) verifies the wiring, binds the
processors, and runs the schedule. This crate supplies the software DSP
backend, buffer handoff, and C API. Existing Rust callers can keep using
`wavegraph_dsp::bytecode` and, with the `async` feature, `wavegraph_dsp::control`.

## Follow a note through two buses

A **frame** is one instant across all channels. A **bus** holds one channel
for a whole block of frames. To put a voice on the left and a quieter
copy on the right, run the voice once into bus 0. Scale those samples by
`64 / 128` into bus 1. Both channels now hear the same oscillator phase.

```rust
use wavegraph_dsp::{Event, Process, bytecode::Program, dsp::Software};
use wavegraph_voices::{SubtractiveMessage as Message, SubtractiveVoice, Tuning, Waveform};
use wavegraph_core::sample::I24;

// Decode once, outside the audio callback. Each instruction appends
// its output after the buses produced by earlier instructions.
let program = [
    1,          // version
    1, 0, 0, 1, // call object 0 with no signal inputs and one output (bus 0)
    2, 0, 64,   // scale bus 0 by 64/128, producing bus 1
];
let schedule = Program::<2>::decode(&program).unwrap();

// The FM-1 sample clock produces one frame every 544 ticks at 24 MHz.
// The voice uses that exact ratio to advance its oscillator.
const TUNING: Tuning = Tuning::new(24_000_000, 544).unwrap();
let mut voice = SubtractiveVoice::new(&TUNING);
let mut objects: [&mut dyn Process<Message, I24>; 1] = [&mut voice];
let mut patch = schedule.bind(&mut objects).unwrap();

// Both events go to inlet 0 of object 0. Select the square wave
// before striking A4, with no intervening sample.
let notes = [
    Event { frame: 2, port: 0, message: Message::Waveform(Waveform::Square) },
    Event { frame: 2, port: 0, message: Message::NoteOn { note: 69, velocity: 100 } },
];

// The voice starts silent. Just before frame 2 it applies both
// messages. The gain stage reads the new sound at that same frame.
let mut buses = [[I24::SILENCE; 256]; 2];
patch.render(&mut Software, &mut buses, &[&notes], |_, event| Err(event)).unwrap();
assert_eq!(buses[1][1].inner(), 0);
assert!(buses[1][2].inner() > 0);
assert_eq!(buses[1][2].inner(), buses[0][2].inner() >> 1);
```

The note starts `2 * 544 / 24_000_000` seconds into the block, about 45
microseconds. The voice renders frames 0 and 1, applies both messages in
order, then renders the rest of the block. That's how a single call to the
voice can start a note at an exact sample within a 256-frame block.

## Inside the renderer

- [From a patch to buses][bytecode] shows how a `.wg` file becomes the
  two [wire instructions][wire] above and why a new output can never
  overwrite a signal still in use.
- [Gain and mixing][dsp] explains the signed shift in the last assertion,
  why a negative half-count rounds to -1, and when mixing clips.
- [Rerouting a held note][replace] changes the program partway through a
  sawtooth cycle. The next sample shows how the voice keeps its phase.
- [Variable block lengths][slices] use the same schedule with borrowed
  slices when the host chooses the frame count at runtime.

## When does a live edit take effect?

Run `cargo run -p wavegraph-dsp --example live_edit` to check the exact
PCM counts when an edit removes one of two playing clips. The
[offline example](https://github.com/wavegraph-audio/wavegraph/blob/main/wavegraph-dsp/examples/live_edit.rs)
uses ordinary `Program::bind`.
It calls `try_reset` on the removed processor and recovers a queued stop
with `route_events`. On reconnection the stopped clip waits for a trigger
while the other clip has played every frame in sequence.

An editor can decode a second program while the first plays. Between blocks,
`Patch::replace` checks the new routing against the existing objects and
buffers. If the first block rendered with the new program misses its deadline,
the oscillator has already advanced, but the output has yet to accept the edit.

With the `async` feature, split an [`EditQueue`][control] between the editor
and the render host. The [held-note test][held] follows one edit through
three blocks.

1. The editor awaits `control.commit(&next)`.
2. The host calls `host.begin_block(|plan| patch.replace(plan, buses.len()))`
   and keeps the returned revision with the block. A rejected replacement
   returns its error to the editor.
3. When the output accepts a block, the host calls
   `host.submitted(revision, first_frame)`. The editor receives the revision
   and the first accepted frame on the host's render timeline.

The queue holds one edit in caller-owned storage. Rendering stays synchronous.
Choose a critical section and task waker that fit the audio deadline. On the
FM-1 both endpoints run on CPU0, where the critical section masks interrupts.
Desktop tests use the process-wide mutex from `critical-section/std`.

To delegate rendering to another core, use [two mailboxes][mailbox] in
coherent memory. Lend the worker a tagged buffer through one and receive it
back through the other. A missed deadline leaves the buffer with its borrower.
The [two-thread test][handoff] exercises this exchange.

## Platform DSP

`dsp::Software` keeps headroom between bytecode operations. A signal at
0.8 mixed with itself reaches 1.6. Adding -0.8 brings it back to 0.8.
A tap on the sum returns 1.0 without affecting that cancellation.
Standalone block kernels still return saturated samples. See the
[VM arithmetic rules](https://github.com/wavegraph-audio/wavegraph/blob/main/wavegraph-vm/README.md#headroom)
for native ports, floating-point outputs, and fixed-point limits.

For optimized block operations, implement `wavegraph_core::Dsp` and pass
that backend to `render`. Instruments and board adapters can depend
directly on [`wavegraph-core`][core]. This crate re-exports its `Event`, `Op`,
`Port`, `Process`, and `ProcessContext` types.

For the FM-1, use the BSP's rational `FRAME_RATE` for tuning and render
`BLOCK_FRAMES` at a time. Write `I24::inner()` into the left and right words
of the stereo output block and submit it with `Stream::try_write`. Retain the
rendered block on `WouldBlock` so a retry does not advance the synth twice.
See the [FM-1 audio driver][fm1].

## Embedding from C

The [C embedding guide][c-guide] follows one sample through an oscillator,
a gain stage, and a mix in a planar `float` buffer. It includes static and
shared library builds, ownership rules, and a complete example.

Enable `ffi` for the [C API][ffi] and use the generated C/C++ header.
Only this module permits unsafe code. Without the feature the crate forbids
unsafe code throughout. The independent `std` feature links the host runtime
for standalone C libraries.

## License

The Rust code is licensed under either of

- [Apache License, Version 2.0][apache]
- [MIT License][mit]

at your option.

### Contribution

Unless you explicitly state otherwise, you license any contribution you
intentionally submit for inclusion in this work (as defined in the Apache-2.0
license) under both licenses above, without additional terms or conditions.

[crate-badge]: https://img.shields.io/crates/v/wavegraph-dsp?logo=rust
[crate]: https://crates.io/crates/wavegraph-dsp
[docs-badge]: https://docs.rs/wavegraph-dsp/badge.svg
[docs]: https://docs.rs/wavegraph-dsp/
[ci-badge]: https://github.com/wavegraph-audio/wavegraph/actions/workflows/wavegraph-dsp.yml/badge.svg?branch=main&event=push
[ci]: https://github.com/wavegraph-audio/wavegraph/actions/workflows/wavegraph-dsp.yml
[chat-image]: https://img.shields.io/badge/discord-join_chat-blue.svg
[chat-link]: https://discord.gg/bq8NYQWzm5
[core]: https://docs.rs/wavegraph-core/
[wire]: https://docs.rs/wavegraph-core/latest/wavegraph_core/bytecode/
[bytecode]: https://docs.rs/wavegraph-vm/latest/wavegraph_vm/bytecode/
[dsp]: https://docs.rs/wavegraph-dsp/latest/wavegraph_dsp/dsp/
[replace]: https://docs.rs/wavegraph-dsp/latest/wavegraph_dsp/bytecode/#rerouting-a-held-note
[slices]: https://docs.rs/wavegraph-vm/latest/wavegraph_vm/bytecode/struct.Patch.html#method.render_slices
[control]: https://docs.rs/wavegraph-vm/latest/wavegraph_vm/control/
[mailbox]: https://docs.rs/wavegraph-dsp/latest/wavegraph_dsp/mailbox/
[ffi]: https://docs.rs/wavegraph-dsp/latest/wavegraph_dsp/ffi/
[held]: https://github.com/wavegraph-audio/wavegraph/blob/main/wavegraph-dsp/tests/control.rs
[handoff]: https://github.com/wavegraph-audio/wavegraph/blob/main/wavegraph-dsp/tests/mailbox.rs
[c-guide]: https://github.com/wavegraph-audio/wavegraph/blob/main/wavegraph-dsp/FFI.md
[fm1]: https://github.com/fm1-rust/fm1-rust/blob/main/fm1/src/audio.rs
[apache]: https://github.com/wavegraph-audio/wavegraph/blob/main/wavegraph-dsp/LICENSE-APACHE
[mit]: https://github.com/wavegraph-audio/wavegraph/blob/main/wavegraph-dsp/LICENSE-MIT
