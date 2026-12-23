# wavegraph-wavetable

[![crates.io][crate-badge]][crate]
[![docs.rs][docs-badge]][docs]
[![Build status][ci-badge]][ci]
[![Project Chat][chat-image]][chat-link]

A four-voice wavetable instrument for WaveGraph. Each key has two clocks. The
oscillator repeats a single cycle at the note frequency. A separate cursor
selects the frame, so notes played an octave apart traverse a bank in the same
number of milliseconds. Stagger the notes in a chord to hear different vowels
on each key.

## Factory programs

The FM-1 and the optional `catalog` instrument open on **House Organ**.
One D4 key plays D2, F2, A2, and C3. Transpose the root down two octaves
before the keyboard expands it to a minor seventh (0, 3, 7, 10 semitones).
The chord uses all four voices. The newest key takes priority.

| Program | Single-cycle frames | Initial scan |
| --- | --- | --- |
| House Organ | Triangle at the root, sines at 3x and 6x | OneShot, 40 to 0 in 70 ms |
| Analog Organ | Triangle/saw blend at the root, triangle at 4x, square at 8x | OneShot, 40 to 0 in 70 ms |
| Resonant Saw | 64 WaveEdit frames | Stepped |
| Vocal Formants | 64 WaveEdit frames | PingPong |

The two organ programs use the former FM-1 organ's oscillator mixes.
All layers repeat at integer multiples of the root, so their sum fits
in one cycle. The build script stores this cycle twice, once dry and
once with a 16x square pulse. Scanning back to the dry frame fades out
the pulse while the body sustains. START controls the initial percussion
and TIME sets its decay. The old tone setting is baked into the cycles.
At high pitches the band-limited tables omit upper harmonics, including
the pulse when it no longer fits.

Both organs keep the usual gain through velocity 32. Above that point,
the gain rises more slowly, reaching the equivalent of velocity 64 at
127. This leaves about 6 dB more headroom for a hard stab. The player
applies the curve once per strike, before mixing the four voices. A bank
change uses the original strike velocity for any notes still sounding.
The WaveEdit banks retain their linear velocity response.

`PRESETS` supplies the keyboard, envelope, and scan settings in
`FACTORY_BANKS` order. The low-level player still accepts custom banks,
and `BANKS` keeps the two original WaveEdit indices for existing callers.
Hosts using the optional instrument definition register the kind
`wavetable`. Replace old `organ` nodes with `wavetable` and set the new
scan controls explicitly. The previous organ controls and saved sounds
have a different format.

## Voice graph

[wavetable.wg][voice] wires one key. Rust selects a voice slot and sets its
pitch and velocity at note-on. Between events, all sounding keys share a
borrowed bank, scan settings, and envelope timings. The build script lifts
these inputs out of the sample loop and compiles the rest of the graph
into that loop. The same graph reads packed cycles and compressed flash
data without allocating buffers between nodes.

Follow the two inputs to the table reader that change with time. Phase
selects a point in a cycle. Position selects a frame or a blend of frames.
Stepped and Smooth hold a position, OneShot and PingPong move a cursor,
and Envelope uses a second ADSR. Only the amplitude ADSR decides when a
key is silent, so a vowel can keep changing during the release.

[voice]: https://github.com/wavegraph-audio/wavegraph/blob/main/instruments/wavegraph-wavetable/wavetable.wg

## Reading compressed cycles from flash

The `compact` feature builds `COMPACT_BANKS` in factory order from the same
signed 12-bit samples. Load each with `Bank::from_delta12`, apply
`with_organ_response` to the two organs, and pass the banks to
`Wavetable::from_delta_banks`. The ordinary `Bank::from_packed12` and
`Wavetable::new` paths still accept the original layout.

A phase lookup needs adjacent points, sometimes in two different frames.
Encoding a frame as a difference from its predecessor would make a jump
to frame 63 depend on all 63 earlier frames. Instead, for each harmonic
limit the encoder chooses a set of full-width cycles called anchors.
Each remaining cycle stores signed differences from one anchor. If the
largest difference needs ten bits, all differences in that cycle get
ten bits. The bit address of point `i` is then simply `10 * i`. No earlier
samples need decoding. Identical cycles share an anchor with no differences.

WTD1 starts with the four magic bytes and a little-endian 32-bit frame
count. Each frame has six little-endian directory words for its 256, 128,
64, 32, 32, and 32 point cycles. Bits 31..18 and 17..4 hold absolute
word offsets to the anchor and differences. Bits 3..0 give the difference
width, zero for a direct read. Streams start on word boundaries, low bit
first. A final zero word permits a four-byte read at the last point.
The fundamental has only one harmonic. Half a period advances its phase
by pi, reversing the sign. The encoder verifies exact antisymmetry after
quantization before omitting those 16 points. Lookup restores both signs
before interpolating, including at the wrap.

## Scan controls

MIDI CCs 16, 74, 75, and 80 set START, END, TIME, and MODE, respectively.
For TIME, values 0 through 5 cover 50 to 100 ms in 10 ms increments.
Send CC 75 with value 2 to return to the organ's 70 ms decay. The remaining
values extend the sweep to 8 seconds.

| Scan mode | Behavior while a note sounds |
| --- | --- |
| Stepped | START selects the nearest frame. |
| Smooth | START crossfades adjacent frames at the same oscillator phase. |
| OneShot | Each strike travels from START to END over TIME and holds there. |
| PingPong | Each strike travels from START to END over TIME and reverses at each endpoint. |
| Envelope | Each strike sweeps from START to END on attack, decays to its sustain position, and returns toward START on release. |

Positions use 0–127 across the bank. Swap START and END for a reverse sweep.
Editing TIME during a sweep preserves its progress. Re-striking a pitch
restarts its oscillator and scan. In Envelope mode, send
`Message::PositionEnvelope(Adsr)` to shape the sweep. A 50% sustain holds
halfway between the endpoints. `Message::Envelope(Adsr)` sets amplitude
independently, so a longer amp release lets the return sweep ring out.
Editing either envelope preserves the progress of sounding notes.

```rust
use wavegraph_core::{Event, Process, ProcessContext, Tuning};
use wavegraph_wavetable::{BANKS, Message, Scan, Wavetable};

let tuning = Tuning::new(24_000_000, 544).unwrap();
let mut synth = Wavetable::new(&tuning, &BANKS).unwrap();
let events = [
    Message::Bank(1),
    Message::Scan(Scan::VOCAL),
    Message::NoteOn { note: 57, velocity: 104 },
].map(|message| Event { frame: 0, port: 0, message });
let mut out = [0.0_f32; 128];
synth.process(&mut ProcessContext {
    frames: 128, inputs: &[], outputs: &mut [&mut out], events: &events, emit: &mut Err,
});
assert!(out.iter().any(|&sample| sample != 0.0));
```

The oscillator interpolates across each cycle boundary. At note-on it picks
the brightest of six prefiltered tables whose stored harmonics fit below
Nyquist. Banks and tuning can be shared by multiple instruments. Rendering
uses fixed voice storage, works with both float and signed 24-bit PCM, and
requires neither a heap nor an operating system.

The Waldorf WAVE's stepped/smooth control inspired the position modes. The
FIZMO manual describes a Transwave as ordered frames whose selection can be
modulated. The timed modes are our own take on that idea. Resonant Saw and
Vocal Formants come from WaveEdit Online. [WAVE parameter reference][wave] ·
[FIZMO User’s Guide, printed pp. 26–27][fizmo] · [Bank sources and importer](https://github.com/wavegraph-audio/wavegraph/blob/main/instruments/wavegraph-wavetable/banks/README.md).

[wave]: https://unofficial.waldorf-wave.de/os/OS_1-900_WAVE_Sysex_manual.pdf
[fizmo]: https://synthmanuals.com/manuals/ensoniq/fizmo/owners_manual/fizmoownersmanual.pdf

## License

The Rust code is licensed under either of

- [Apache License, Version 2.0][apache]
- [MIT License][mit]

at your option.

The two WaveEdit banks are available under [CC0 1.0][cc0].

### Contribution

Unless you explicitly state otherwise, you license any contribution you
intentionally submit for inclusion in this work (as defined in the Apache-2.0
license) under both licenses above, without additional terms or conditions.

[crate-badge]: https://img.shields.io/crates/v/wavegraph-wavetable?logo=rust
[crate]: https://crates.io/crates/wavegraph-wavetable
[docs-badge]: https://docs.rs/wavegraph-wavetable/badge.svg
[docs]: https://docs.rs/wavegraph-wavetable/
[ci-badge]: https://github.com/wavegraph-audio/wavegraph/actions/workflows/wavegraph-wavetable.yml/badge.svg?branch=main&event=push
[ci]: https://github.com/wavegraph-audio/wavegraph/actions/workflows/wavegraph-wavetable.yml
[chat-image]: https://img.shields.io/badge/discord-join_chat-blue.svg
[chat-link]: https://discord.gg/bq8NYQWzm5
[apache]: https://github.com/wavegraph-audio/wavegraph/blob/main/instruments/wavegraph-wavetable/LICENSE-APACHE
[mit]: https://github.com/wavegraph-audio/wavegraph/blob/main/instruments/wavegraph-wavetable/LICENSE-MIT
[cc0]: https://github.com/wavegraph-audio/wavegraph/blob/main/instruments/wavegraph-wavetable/banks/LICENSE-CC0
