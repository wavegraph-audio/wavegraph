# wavegraph-fm

[![crates.io][crate-badge]][crate]
[![docs.rs][docs-badge]][docs]
[![Build status][ci-badge]][ci]
[![Project Chat][chat-image]][chat-link]

A four-voice, two-operator FM instrument for WaveGraph. A sine modulator shifts
the carrier's phase. The **ratio** sets the spacing of the sidebands and the
**index** sets their strength. Harder strikes increase both volume and index.
The modulator's **level envelope** sets how that brightness evolves. **Feedback**
feeds the previous modulator sample back into its phase.

Each key starts three ADSRs. The carrier envelope controls the note's volume.
The modulator envelope controls its sidebands. The pitch envelope bends both
operators together and preserves their frequency ratio. Set its depth from
−1200 to +1200 cents. All keys use the patch's shape and depth, and each key
runs its own attack and release. The four ADSR parameters use WaveGraph's
stepped times in microseconds and a sustain percentage.

The factory patches are Tine EP (2:1 electric piano), Glass Bell
(approximately √2:1), Wire Bass (1:1 with feedback and a short two-semitone
pitch drop), and Marimba (2:1 with a short strike). Zero index produces a sine.
The engine reduces the index in the upper register and silences a carrier bent
beyond Nyquist. `Fm::new` starts on Tine EP. The FM-1 app selects Marimba
when you assign FM and maps the panel keys two octaves higher for that program.

For the bright, hollow sound of the opening of "Change" by Tears for Fears,
try [`Patch::MARIMBA`] in Poly mode. Play E4 softly and E6 harder at the same
time. If the lower key sounds at f, the upper key supplies 4f and its short
third harmonic adds 12f. The two keys use two of the four voices. Play either
key by itself to hear how the strike fades into a pure tone.

```rust
use wavegraph_core::{Event, Process, ProcessContext};
use wavegraph_fm::{Fm, Message, Patch, Tuning};

let tuning = Tuning::new(44_100, 1).unwrap();
let mut fm = Fm::new(&tuning);
let mut audio = [0.0_f32; 128];
let events = [
    Event { frame: 0, port: 0, message: Message::Patch(Patch::BELL) },
    Event { frame: 0, port: 0, message: Message::NoteOn { note: 69, velocity: 100 } },
];
fm.process(&mut ProcessContext {
    frames: audio.len(), inputs: &[], outputs: &mut [&mut audio],
    events: &events, emit: &mut Err,
});
assert!(audio.iter().any(|&sample| sample != 0.0));
```

The processor borrows one tuning table, allocates no heap memory and accepts
frame-timed messages on inlet zero. Its mono output supports both `f32` and
`I24`. Poly, Chord and Unison use WaveGraph's four-voice keyboard modes.

## License

The Rust code is licensed under either of

- [Apache License, Version 2.0][apache]
- [MIT License][mit]

at your option.

### Contribution

Unless you explicitly state otherwise, you license any contribution you
intentionally submit for inclusion in this work (as defined in the Apache-2.0
license) under both licenses above, without additional terms or conditions.

[crate-badge]: https://img.shields.io/crates/v/wavegraph-fm?logo=rust
[crate]: https://crates.io/crates/wavegraph-fm
[docs-badge]: https://docs.rs/wavegraph-fm/badge.svg
[docs]: https://docs.rs/wavegraph-fm/
[ci-badge]: https://github.com/wavegraph-audio/wavegraph/actions/workflows/wavegraph-fm.yml/badge.svg?branch=main&event=push
[ci]: https://github.com/wavegraph-audio/wavegraph/actions/workflows/wavegraph-fm.yml
[chat-image]: https://img.shields.io/badge/discord-join_chat-blue.svg
[chat-link]: https://discord.gg/bq8NYQWzm5
[apache]: https://github.com/wavegraph-audio/wavegraph/blob/main/instruments/wavegraph-fm/LICENSE-APACHE
[mit]: https://github.com/wavegraph-audio/wavegraph/blob/main/instruments/wavegraph-fm/LICENSE-MIT
