# wavegraph-supersaw

[![crates.io][crate-badge]][crate]
[![docs.rs][docs-badge]][docs]
[![Build status][ci-badge]][ci]
[![Project Chat][chat-image]][chat-link]

A polyphonic instrument inspired by the Roland JP-8000/8080 Super Saw. One note drives a
center saw and six detuned saws through a pitch-tracking high-pass and a
resonant two-pole low-pass. Each note has independent filters and envelopes. The instrument
has one message inlet and one mono signal outlet. It supports `f32` and
signed 24-bit PCM, runs without a heap, and accepts frame-timed events.

| Message | Action |
| --- | --- |
| `NoteOn { note, velocity }` | Gate both envelopes and set the peak amplitude from velocity. Allocate one seven-saw voice per key in Poly mode. |
| `VoiceMode(mode)` | Poly plays independent keys. Chord plays the selected intervals, and Unison spreads all four stacks around one pitch. Both follow the newest held root. |
| `NoteOff(note)` | Release the matching note. Zero-velocity note-on does the same. |
| `Detune(0..=127)` | Spread three saws above and three below the center. The last few steps open up rapidly. |
| `Mix(0..=127)` | Raise the six side saws together. A little of them is audible even at zero. |
| `CutoffHz(hz)` | Set the base low-pass cutoff, initially 5 kHz. |
| `Resonance(0..=127)` | Emphasize the cutoff, from a Butterworth response at zero to Q = 5. |
| `AmpEnvelope(Adsr)` | Shape the output gain. The factory contour has a 2 ms attack and release and full sustain. |
| `FilterEnvelope(Adsr)` | Sweep from the base cutoff to two octaves above it. The factory contour has an 8 ms attack, 250 ms decay, 35% sustain and 125 ms release. |

Use `Supersaw::new(&tuning)` for the original four-voice bank or
`SupersawVoices::<6>::new(&tuning)` for six independent keys in Poly mode.
Set the `Tuning` to the physical output rate.
One tuning table can serve the monosynth and supersaw. Each voice’s seven 32-bit phase
accumulators run at twice that rate. Their phases continue across notes, knob
changes and rests. A key-tracking one-pole high-pass shapes the sum, and a
31-tap half-band filter removes high-frequency energy before decimation.
Sharp saws can still alias, especially in the highest octaves.
The low-pass runs at the output rate after decimation. Its cutoff stays below
Nyquist across the envelope sweep. Editing either ADSR while a note sounds
preserves its current level. Once the amp release ends, the oscillators skip
ahead in silence while any remaining filter release continues into the next strike.

[The Usual Suspects' 39C3 talk] describes the seven ramps, high-pass stage
and 88.2 kHz internal rate. The high-pass follows the pitch tracking reported
in [Adam Szabo’s JP recordings]. The asymmetric pitch intervals, nonlinear detune
response and fixed center level here follow [Joakim's JE-8086 traces] and
[control measurements]. The phase seeds, filter implementations, output
headroom, resonant low-pass and envelope settings are WaveGraph choices.

`Supersaw::new` uses the portable seven-ramp mixer. On pi32v2 the
`pi32v2-simd` feature also builds a kernel that sums the same 24-bit
ramps with paired 32-bit adds. A host that has established instruction
support can select it with `with_paired_ramps`. WaveGraph FM-1 makes that
choice at boot and uses it for every subsequently assigned Super Saw.

## Voice graph

[supersaw.wg][voice] describes one key at two sample rates. The build
script compiles three connected parts into Rust.

- **SuperSawVoice** schedules up to 32 output frames at a time. SevenSaws
  keeps the center and six sides together. The portable path generates
  samples on demand, and the FM-1 can mix an entire block with paired
  adds. Both feed the same high-pass, which writes alternating samples
  straight into the two phases of the half-band filter.
- **SuperSawControl** combines the filter sweep, velocity slew, and amp
  envelope. Notes struck together can share control frames while their
  oscillators and filters remain independent. When the sweep and velocity
  settle, only the amp needs to advance. Conversely, at 100% sustain,
  the factory amp spends 160 ms decaying from 1 to 1. Once velocity
  settles, the filter can sweep against a fixed gain. The amp still
  counts elapsed frames so live edits keep their original timing.
- **SuperSawOutput** pairs each decimated sample with its control frame.
  The low-pass and VCA run in the loop that adds the key to the mix.

Four held notes advance 4 x 7 x 2 = 56 oscillator phases per output
frame. The single SevenSaws node lets the backend do this work without
allocating a separate signal buffer for each oscillator.

[voice]: https://github.com/wavegraph-audio/wavegraph/blob/main/instruments/wavegraph-supersaw/supersaw.wg

## Play a note

```rust
use wavegraph_core::{Event, Process, ProcessContext};
use wavegraph_supersaw::{Message, Supersaw, Tuning};

let tuning = Tuning::new(44_100, 1).unwrap();
let mut voice = Supersaw::new(&tuning);
let mut samples = [0.0_f32; 128];
voice.process(&mut ProcessContext {
    frames: samples.len(),
    inputs: &[],
    outputs: &mut [&mut samples],
    events: &[Event {
        frame: 0,
        port: 0,
        message: Message::NoteOn { note: 69, velocity: 100 },
    }],
    emit: &mut Err,
});
```

## License

The Rust code is licensed under either of

- [Apache License, Version 2.0][apache]
- [MIT License][mit]

at your option.

### Contribution

Unless you explicitly state otherwise, you license any contribution you
intentionally submit for inclusion in this work (as defined in the Apache-2.0
license) under both licenses above, without additional terms or conditions.

[The Usual Suspects' 39C3 talk]: https://media.ccc.de/v/39c3-from-silicon-to-darude-sand-storm-breaking-famous-synthesizer-dsps
[Adam Szabo’s JP recordings]: https://www.adamszabo.com/internet/adam_szabo_how_to_emulate_the_super_saw.pdf
[Joakim's JE-8086 traces]: https://atosynth.blogspot.com/2026/02/confirming-that-code-is-correct.html
[control measurements]: https://atosynth.blogspot.com/2026/02/jp80x0-midi-to-coefficient-mapping.html
[apache]: https://github.com/wavegraph-audio/wavegraph/blob/main/instruments/wavegraph-supersaw/LICENSE-APACHE
[mit]: https://github.com/wavegraph-audio/wavegraph/blob/main/instruments/wavegraph-supersaw/LICENSE-MIT

[crate-badge]: https://img.shields.io/crates/v/wavegraph-supersaw?logo=rust
[crate]: https://crates.io/crates/wavegraph-supersaw
[docs-badge]: https://docs.rs/wavegraph-supersaw/badge.svg
[docs]: https://docs.rs/wavegraph-supersaw/
[ci-badge]: https://github.com/wavegraph-audio/wavegraph/actions/workflows/wavegraph-supersaw.yml/badge.svg?branch=main&event=push
[ci]: https://github.com/wavegraph-audio/wavegraph/actions/workflows/wavegraph-supersaw.yml
[chat-image]: https://img.shields.io/badge/discord-join_chat-blue.svg
[chat-link]: https://discord.gg/bq8NYQWzm5
