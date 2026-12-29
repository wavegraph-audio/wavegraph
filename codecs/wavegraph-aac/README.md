# wavegraph-aac

[![crates.io][crate-badge]][crate]
[![docs.rs][docs-badge]][docs]
[![Build status][ci-badge]][ci]
[![Project Chat][chat-image]][chat-link]

Allocation-free, mono or stereo AAC-LC decoding with 1,024 samples per
channel per access unit. Supply MPEG-4 AudioSpecificConfig or an empty
slice and the sample rate and channel count from ADTS. Pass only the raw
AAC payload to `decode_into`. The container layer owns header parsing,
priming, and padding. Call `reset` after seeking. Each channel has its own
overlap history and caller-owned f32 output plane.

A known AAC-LC configuration can use the const constructor
`AacFrameDecoder::from_adts` for static placement. The decoder packs
codebooks, scales, and the stereo mask in coded order. One long window
or eight short windows can use at most 120 group-band entries and eight
temporal noise shaping filters per channel.

The default `decode_into` uses software regardless of which features are
enabled elsewhere in the program.

Keep one decoder per stream so successive frames share overlap history.
For 44.1 kHz stereo, the two-byte AudioSpecificConfig selects both the
rate and the channel layout.

```rust
use wavegraph_aac::AacFrameDecoder;
use wavegraph_codec::Result;

fn decode_track(packets: &[&[u8]]) -> Result<()> {
    let mut decoder = AacFrameDecoder::try_new(&[0x12, 0x10], 0, 0)?;
    let mut left = [0.0; 1024];
    let mut right = [0.0; 1024];
    for packet in packets {
        let frames = decoder.decode_into(packet, &mut [&mut left, &mut right])?;
        assert_eq!(frames, 1024);
        // Consume the left and right samples before decoding the next packet.
    }
    Ok(())
}
```

## Select a transform

Use `with_fft` to bind an owned or exclusively borrowed `ForwardFft` to
one decoder. A long window needs one 512-point transform per channel.
A short sequence needs eight 64-point transforms. Setup checks support for
both lengths. Each call must return an unnormalized forward complex FFT
in natural order. A rejected resource leaves the stream usable:
`AttachError::into_decoder` returns the decoder with its overlap history.
`ForwardPlans` also accepts the shared plans returned by `FftPlanner`.

For example, this decoder uses two immutable software plans and one
caller-owned scratch area. Both radix-2 plans require zero scratch.
The plan adapter also accepts a local implementation with no thread
safety guarantees.

```rust
use wavegraph_aac::AacFrameDecoder;
use wavegraph_fft::{FftDirection, ForwardPlans, algorithm::Radix2, num_complex::Complex32};

fn play(packet: &[u8]) -> Result<(), Box<dyn core::error::Error>> {
    let mut long = [Complex32::default(); 256];
    let mut short = [Complex32::default(); 32];
    let plans = [
        Radix2::new(512, FftDirection::Forward, &mut long)?,
        Radix2::new(64, FftDirection::Forward, &mut short)?,
    ];
    let mut fft = ForwardPlans::new(&plans, &mut [])?;
    let mut decoder = AacFrameDecoder::from_adts(44_100, 2)?.with_fft(&mut fft)?;
    let mut left = [0.; 1024];
    let mut right = [0.; 1024];
    decoder.decode_into(packet, &mut [&mut left, &mut right])?;
    Ok(())
}
```

Use `decode_into_with_fft` on an ordinary decoder to borrow an accelerator
for just one packet, for example when alternating two decoders in static
storage. Its callback returns `wavegraph_codec::Result<()>`. A configured
decoder preserves the engine's typed failure in
`DecodeError::Transform(TransformError::Backend(error))`. Use
`into_parts` to recover the decoder and engine. An FFT failure resets
both channels, including any overlap already written for the left.
Discard the output and resume from a clean stream boundary.

## Memory and stream support

Use `AacFrameDecoder` for inline storage. For alternating decks, keep
one `AacStreamDecoder` per stream and lend each call the same
`AacScratch`. The two spectra, inverse MDCT output, and FFT work area
use 8 + 8 + 4 KiB. The scratch can contain arbitrary values on entry.
It must be separate from the live 1,024 output samples per channel.
See the DJFM `aac-bench` example for borrowing unused PCM plane tails.

Both decoders retain at most 576 overlap samples per channel. Long
falls store 512 samples before windowing and recover the other half
by reflection. Short falls store the 576 windowed samples that can
contribute to the next packet. All samples retain full f32 precision.

The host build script generates
read-only windows, scale factors, and transform coefficients. Two tables
with 24 floats in total replace the sine calls for temporal noise shaping.
The decoder expands the filter in place as it reads each coefficient.
There is no runtime heap or standard library dependency. HE-AAC, program
configuration elements, and 960-sample frames are unsupported.

## License

The decoder derives from WaveGraph's fork of [Symphonia](https://github.com/pdeljanov/Symphonia),
including code by Kostya Shishkov originally written for NihAV.
See the [test fixtures][fixtures] for the commands used to generate the
synthetic streams and reference samples.

Distributed under the [Mozilla Public License 2.0][mpl].

[crate-badge]: https://img.shields.io/crates/v/wavegraph-aac?logo=rust
[crate]: https://crates.io/crates/wavegraph-aac
[docs-badge]: https://docs.rs/wavegraph-aac/badge.svg
[docs]: https://docs.rs/wavegraph-aac/
[ci-badge]: https://github.com/wavegraph-audio/wavegraph/actions/workflows/wavegraph-aac.yml/badge.svg?branch=main&event=push
[ci]: https://github.com/wavegraph-audio/wavegraph/actions/workflows/wavegraph-aac.yml
[chat-image]: https://img.shields.io/badge/discord-join_chat-blue.svg
[chat-link]: https://discord.gg/bq8NYQWzm5
[fixtures]: https://github.com/wavegraph-audio/wavegraph/blob/main/codecs/wavegraph-aac/tests/data/README.md
[mpl]: https://github.com/wavegraph-audio/wavegraph/blob/main/codecs/wavegraph-aac/LICENSE
