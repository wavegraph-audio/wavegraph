# wavegraph-sampler

[![crates.io][crate-badge]][crate]
[![docs.rs][docs-badge]][docs]
[![Build status][ci-badge]][ci]
[![Project Chat][chat-image]][chat-link]

A PCM sample player with one message inlet. Mono voices have one signal
outlet. The optional `stereo` feature adds players with left and right outlets.
Each `Sampler` borrows a clip and has its own playback position. The sampler
and TR-909 share the [one-shot voice](https://docs.rs/wavegraph-voices/latest/wavegraph_voices/pcm/struct.OneShot.html).
The kit decides when to choke an open hat. The sampler adds pitched playback,
slicing, and polyphony.

To record an instrument on the FM-1 and play it back across the keyboard,
see [Sample a chord into the clipboard](https://github.com/wavegraph-audio/wavegraph/blob/main/wavegraph-fm1/README.md#sample-a-chord-into-the-clipboard).

`Sampler::from_pcm16le` accepts headerless, signed 16-bit little-endian PCM,
including bytes in flash from `include_bytes!`. Playback advances one source
sample per output frame. Prepare the clip at the intended output rate. The
FM-1's 24 MHz / 544 clock is about 44,118 frames/s. The audio callback uses
no heap and converts directly to the graph's signal format, including `I24`
and `f32`.

The optional `packed-pcm` feature requires Rust 1.95 and adds
`Sampler::from_packed` for lossless `fm1_assets::pcm::PackedPcm16` clips.
Each voice streams from the borrowed clip with its own decoder cursor.

The same feature adds `Sampler::from_rice` for the FM-1's WGR1 cymbals.
Each trigger clears three samples of history. A fixed predictor estimates
the next sample from that history, then a Rice-coded residual restores
the exact PCM16 value. The parameter changes every 128 frames while the
predictor runs continuously. The FM-1 build selects the smallest encoding
that keeps every code within 24 bits so playback can read each one in a
single four-byte window.

```rust
use wavegraph_core::{Event, Process, ProcessContext};
use wavegraph_sampler::{Message, Sampler};

let mut voice = Sampler::from_pcm16le(&[0x00, 0xc0, 0x00, 0x40]).expect("two PCM frames");
let mut output = [0.0_f32; 4];
voice.process(&mut ProcessContext {
    frames: output.len(), inputs: &[], outputs: &mut [&mut output],
    events: &[Event { frame: 1, port: 0, message: Message::Trigger }],
    emit: &mut Err,
});
assert_eq!(output, [0.0, -0.5, 0.5, 0.0]);
```

`Trigger` restarts the clip at frame zero. `Stop` and the end of the clip
both produce silence. Messages at the same frame take effect in slice order.

## Stereo playback

Enable the `stereo` crate feature and use `StereoSampler` for a one-shot or
`StereoPitchedSampler` with a bank of `StereoClip`s for chromatic playback.
Both read interleaved, signed 16-bit little-endian PCM. Each four-byte source
frame holds the left sample followed by the right. Connect signal outlet 0
to the left bus and outlet 1 to the right bus.

```rust
# #[cfg(feature = "stereo")] {
use wavegraph_sampler::StereoSampler;

let pcm = [0x00, 0x40, 0x00, 0xc0]; // One frame: left +16384, right -16384.
let mut sampler = StereoSampler::from_pcm16le(&pcm).expect("one stereo frame");
sampler.trigger();
assert_eq!(sampler.next_frame(), [16384, -16384]);
# }
```

Both channels of a pitched voice share its playhead, loop boundaries and
envelopes. Each channel has its own filter history. Slice positions count
source frames, so moving a slice by one advances both channels together.

The `one_shot` example can audition a stereo PCM file at 44.1 kHz through both graph outlets.

```sh
cargo run -q -p wavegraph-sampler --features stereo --example one_shot -- --stereo track.s16le | ffplay -autoexit -nodisp -f s16le -ch_layout stereo -sample_rate 44100 -i -
```

## Chromatic playback

The optional `ima-adpcm` feature adds `Clip::from_ima_adpcm` for the data
chunk of a mono IMA WAV file encoded with 64-byte blocks. Supply the
original frame count to exclude padding. Trims and pitch jumps skip whole
blocks directly. Each voice decodes at most one block to seek to a frame.

`PitchedSampler` plays up to four independent notes from a shared bank into
one mono output. A repeated pitch restarts its voice. A new pitch takes an idle
slot, then the oldest released voice, then the oldest sounding key. Each voice
owns its cursor, velocity, low-pass filter and two envelopes. The four outputs
sum in a wide accumulator and saturate once at PCM16 full scale. Each `Clip::from_pcm16le(bytes, source_hz, root_note)` declares the
recording rate and the MIDI key for native-speed playback. Construct the
player with the bank and output rate. It uses a fractional cursor and linear
interpolation. An octave up doubles speed and halves duration. Source buffers
stay borrowed and may live in flash.

With the optional `packed-pcm` feature, `Clip::from_pcm1` validates a
losslessly packed clip in the FM-1 PCM1 format. The pitch interpolator reads
its two neighboring frames directly and skips whole 32-frame groups when
necessary. `Clip::from_delta_pcm1` accepts PCM1-encoded second differences. Both
predictors reset every 128 frames, so even a long trim skips straight to the
destination block before reconstructing at most 128 source frames. Raw, packed
and predictive clips can share a bank.

`PitchedMessage::Select` and `PitchedMessage::Playback` set up the next
strike. `Playback` selects a start and end in percent and one of three modes:
one-shot, gated or forward loop. Gated and looped notes fade on a matching
note-off. With the default flat amplitude contour a zero playback release uses
a 64-frame de-click, and positive values set the fade in milliseconds.
`Stop` cuts all four voices immediately.

`PitchedMessage::Timbre` sets a four-pole digital resonant low-pass filter
and independent amplitude and filter envelopes. Both use the compact
`wavegraph_envelopes::adsr::Shape`. Cutoff can track the keyboard and strike velocity.
Signed envelope depth selects rising or inverted sweeps. A timbre edit
retimes all sounding voices of the selected clip without resetting their cursors. A shaped
amplitude contour uses its own ADSR release. `Timbre::DRY` passes the
decoded PCM through at full velocity with the filter bypassed.

Tag a rhythmic clip with `Clip::with_native_tempo` and send
`PitchedMessage::Tempo` to follow a transport. Tempo changes preserve the
current position. The root key tracks the beat and other keys transpose by
changing playback speed. Untagged clips retain their tuning. For fractional
DAC clocks use `PitchedSampler::at_sample_rate`.

## Trace a pitched voice in WGL

[sampler.wg][wiring] describes one sounding key. A `NoteOn` on the
message inlet selects a voice and primes its playhead with two source
frames. Rust chooses the clip, slice, and decoder. The same signal graph
then plays raw, compressed, or recorded PCM.

Follow `head.out` through `SamplerVoice`. Each tick captures the two
frames and the fractional position between them, then advances the cursor
once. A stereo frame carries both channels through the same tick. At a
loop seam the second frame comes from the start of the loop. At the end
of a one-shot or slice it is silence. The interpolated frame passes through
the strike velocity and the optional release fade, in that order.

The cable `connect tail.out tone.audio` hands that frame to `Tone`.
Follow it into `SamplerTone` at the `Frame` node. `Adsr.2` sweeps the
resonant low-pass filter and `Adsr.1` controls the final gain. Both
envelopes keep time while the filter is bypassed, so closing the cutoff
mid-note reveals the current sweep.

The build compiles both patches into the same per-voice frame loop.
When the filter is bypassed and both flat envelopes settle at unity,
`Tone` passes the frame straight through. A release or timbre edit
restores the tone graph on the event frame. Both paths share one copy
of the playback code and need no intermediate audio buffers.

## Play a sample

From the workspace root, play the [909 example kit's closed hi-hat][hat] through the
graph's signed 24-bit signal path.

```sh
cargo run -q -p wavegraph-sampler --example one_shot -- instruments/wavegraph-909/samples/closed-hat.s16le | ffplay -autoexit -nodisp -f s16le -sample_rate 44100 -i -
```

To substitute your own WAV, convert it once and pass the raw file to the
same example.

```sh
ffmpeg -i hit.wav -ac 1 -ar 44100 -f s16le hit.s16le
cargo run -q -p wavegraph-sampler --example one_shot -- hit.s16le | ffplay -autoexit -nodisp -f s16le -sample_rate 44100 -i -
```

The [909 kit][909] uses three instances of this player and publishes each
voice on its own signal outlet.

### Slice keyboards and recorded PCM

Attach eight MIDI-keyed source-frame ranges with `Clip::with_slices` and select
`PlaybackMode::Slice`. The root triggers the complete clip. Each mapped key
triggers its range at the root playback rate, with transport speed changes
applied to any tempo-tagged clip. The next strike chokes the current chop.
`PitchedMessage::SliceTrims` sets independent start/end percentages within
the eight ranges. Unmapped keys are silent and leave the current hit sounding.

The `recording` feature accepts native-endian mono PCM16 in an atomic sample
slice. A host can publish one take to multiple players with `replace_recording`.
The final bank entry is the recording slot. Changing its contents retires
voices on that slot while other bank entries keep sounding.

### Stereo time stretching

With the `stereo` feature, `StereoStretcher` plays short sections of
44.1 kHz PCM at their original pitch and overlaps them to follow the host's
tempo. Give each deck its own stretcher. Advance its source clock by the
number of output frames returned times the tempo ratio, retaining the
fraction across calls. Reset the stretcher when seeking or replacing PCM.

The reader supplies bounded windows of interleaved stereo PCM16LE. A
microSD-backed player can predecode into a fixed buffer and yield an empty
slice while waiting for the requested range. A window covers at most 2,048
frames (8 KiB). The stretcher uses integer arithmetic and owns its overlap
and queued output in fixed arrays.

## License

The Rust code is licensed under either of

- [Apache License, Version 2.0][apache]
- [MIT License][mit]

at your option.

### Contribution

Unless you explicitly state otherwise, you license any contribution you
intentionally submit for inclusion in this work (as defined in the Apache-2.0
license) under both licenses above, without additional terms or conditions.

[909]: https://github.com/wavegraph-audio/wavegraph/tree/main/instruments/wavegraph-909
[wiring]: https://github.com/wavegraph-audio/wavegraph/blob/main/instruments/wavegraph-sampler/sampler.wg
[hat]: https://github.com/wavegraph-audio/wavegraph/blob/main/instruments/wavegraph-909/samples/closed-hat.s16le
[apache]: https://github.com/wavegraph-audio/wavegraph/blob/main/instruments/wavegraph-sampler/LICENSE-APACHE
[mit]: https://github.com/wavegraph-audio/wavegraph/blob/main/instruments/wavegraph-sampler/LICENSE-MIT

[crate-badge]: https://img.shields.io/crates/v/wavegraph-sampler?logo=rust
[crate]: https://crates.io/crates/wavegraph-sampler
[docs-badge]: https://docs.rs/wavegraph-sampler/badge.svg
[docs]: https://docs.rs/wavegraph-sampler/
[ci-badge]: https://github.com/wavegraph-audio/wavegraph/actions/workflows/wavegraph-sampler.yml/badge.svg?branch=main&event=push
[ci]: https://github.com/wavegraph-audio/wavegraph/actions/workflows/wavegraph-sampler.yml
[chat-image]: https://img.shields.io/badge/discord-join_chat-blue.svg
[chat-link]: https://discord.gg/bq8NYQWzm5
