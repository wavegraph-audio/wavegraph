# wavegraph-fx

[![crates.io][crate-badge]][crate]
[![docs.rs][docs-badge]][docs]
[![Build status][ci-badge]][ci]
[![Project Chat][chat-image]][chat-link]

Fixed-storage, `no_std` effects for signed Q23 audio. The FM-1 uses a
`ChannelMixer<4, 3>` to apply each track fader once and produce the dry sum,
reverb send and delay send on successive outlets. Each effect has a
wet-only return that can be added to the dry bus. With the default two outputs,
`ChannelMixer<4>` supplies a single send. `SendMixer` remains available as a
two-input send-only node.

- `Reverb` uses four comb filters and two allpasses with 17,048 bytes of
  caller-owned storage tuned for approximately 44.1 kHz.
- `Delay::new(line, rate_hz)` borrows one `i16` per frame of maximum delay.
  `Message::TimeMs` sets echo spacing and `Message::Feedback` sets the fraction
  fed back (0–95%). Zero feedback gives a single echo. Changes to the time
  crossfade the live taps over 64 frames.
- Send `Message::Spiral(true)` to glide the delay tap through captured audio.
  A longer interval lowers the pitch of the return while the tap is moving.
  A shorter one raises it. Two short feedback paths spread the repeats.
  `Message::Spiral(false)` restores Echo. Both modes share the same history.
  For an insert, `Delay::spiral` mixes the return into a mono slice in place,
  with a single depth control for return level and feedback.
- `Chorus::new(period)` provides the channel insert's two moving delay taps.
  `Chorus::mks50(period)` voices the Hoover's built-in ensemble with the Alpha
  Juno rate curve and filtered bucket-brigade returns. Use `stereo_frame` for
  left/right, `mid_side_block` for a stereo mix with a mono-compatible center,
  or `Process` for a mono insert. [Hoover chorus circuit and references](https://github.com/wavegraph-audio/wavegraph/blob/main/instruments/wavegraph-hoover/README.md#modeling-the-chorus)
- `Flanger::new(rate_hz)` mixes the dry signal with a fractionally delayed
  copy. A 0.10–3.94 Hz triangle LFO sweeps a 64-sample PCM16 line. At full
  depth the delay runs from one sample to 2 ms, up to 63 samples. Send
  `Message::Flanger(FlangerControls)` to edit rate, depth, feedback (up to
  75%) and mix. `Message::Enabled(false)` fades the insert to dry.
- `Saturator` applies drive, shapes the clipped signal, then adjusts its wet
  level and mix. Shape 0 uses the original cubic curve. Shape 128 hard-clips
  with the same low-level gain and peak. Sweeps between the two change the
  harmonics around the clipping knee.
- `PatternFilter` sweeps a resonant low-pass or band-pass filter over any mono
  input. Set cutoff, resonance, envelope amount and decay with
  `Message::PatternFilter`. At each step, send the accent from one of the
  eight sixteen-step `FILTER_PATTERNS` as a sample-offset `Message::FilterTrigger`.
  A zero accent lets the last sweep decay. With amount at zero the cutoff
  stays fixed. The player supplies the clock, so a held note can pulse
  independently of its note pattern.
- `SidechainDucker<N>` takes the program on signal inlet 0. Route a kick
  or another signal to a further inlet, then use `Message::SidechainKey` to
  choose the detector. `SidechainDepth` controls the gain reduction and
  `SidechainHz` sets the low-shelf corner. The low band ducks more deeply
  than the highs. Disabling the insert crossfades to unity dry audio.
- `Limiter` catches sample peaks without lookahead. Pass a mono sample
  or a stereo pair in floating-point Q23 units before clipping the mix.
  A peak on either side reduces both channels by the same amount. Gain
  recovers with an 80 ms time constant. DJFM drives this stage directly.
- `MasterBus` runs three-band EQ, a feed-forward compressor, makeup gain,
  and the same `Limiter`. Its mono graph port accepts Q23. For a wide mixer,
  pass a signed sum in Q23 units to `process_sample` before it saturates.
  `ChannelMixer::with_dry_headroom(3)` accommodates four boosted tracks.
  Restore those three bits when summing the dry bus with the wet returns.

Mixer and effect controls accept sample-offset events. `Message::Wet` scales a
return, and `Message::Enabled(false)` mutes it while its tail continues to decay.

## Beat-synchronized effects

`BeatClock` carries the master BPM and one `BeatDivision` shared by every
`BeatFx`. A division is a fraction of a quarter-note beat. Use `Message::BeatTime`
to update Echo spacing, Flanger sweep length or Slicer pattern length at a graph frame. Send
`Message::BeatPhase` with `clock.phase(whole_beats, fraction_q32)` to anchor
Flanger or Slicer at that frame. A host driving the DSP directly can pass both via
`BeatFx::sync`. These processors implement the usual WaveGraph `Process`.

`Delay::with_rate` accepts the exact audio sample-rate ratio. For long
intervals in limited SRAM, `with_long_taps` takes two additional buffers
for four- and sixteen-frame averages stored as companded PCM.

`Slicer` gates a mono signal over sixteen equal parts of the selected Beat FX
cycle. Send `Message::StepPattern(StepPattern::from_bits(mask))` to set the
cells, least significant bit first. Lit cells pass the input at unity.
`SlicerControls::depth` controls attenuation on unlit cells. The gate ramps
gain at step and bypass transitions. The FM-1 shares one clock conversion
across all four gates.

`Scatter` captures the live input while bypassed. Hold the effect on for a
fill: it divides the previous Beat FX cycle into quarters and plays the first
quarter twice, the fourth backwards, then the second forwards. Releasing the
effect blends back to the live input at its current position in at most 16
frames. Send `Message::Enabled` for sample-timed punches, or call
`set_enabled` directly.

Each mono instance borrows two cycles of PCM16 history. At 44.1 kHz and
120 BPM, a quarter-beat cycle needs 5,513 frames per bank, or 22,052 bytes
per channel. For stereo, send identical clock and control events to two
instances with separate histories. Playback stays dry until a full cycle is
available and whenever the selected cycle exceeds the supplied storage.

A sequencer can also send a per-track mask as `MixerMessage::SendGate` on a step boundary to gate new
effect input while the return continues to ring.

## License

The Rust code is licensed under either of

- [Apache License, Version 2.0][apache]
- [MIT License][mit]

at your option.

### Contribution

Unless you explicitly state otherwise, you license any contribution you
intentionally submit for inclusion in this work (as defined in the Apache-2.0
license) under both licenses above, without additional terms or conditions.

[crate-badge]: https://img.shields.io/crates/v/wavegraph-fx?logo=rust
[crate]: https://crates.io/crates/wavegraph-fx
[docs-badge]: https://docs.rs/wavegraph-fx/badge.svg
[docs]: https://docs.rs/wavegraph-fx/
[ci-badge]: https://github.com/wavegraph-audio/wavegraph/actions/workflows/wavegraph-fx.yml/badge.svg?branch=main&event=push
[ci]: https://github.com/wavegraph-audio/wavegraph/actions/workflows/wavegraph-fx.yml
[chat-image]: https://img.shields.io/badge/discord-join_chat-blue.svg
[chat-link]: https://discord.gg/bq8NYQWzm5
[apache]: https://github.com/wavegraph-audio/wavegraph/blob/main/wavegraph-fx/LICENSE-APACHE
[mit]: https://github.com/wavegraph-audio/wavegraph/blob/main/wavegraph-fx/LICENSE-MIT
