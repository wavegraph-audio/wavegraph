# Audio codecs

The [shared crate](../wavegraph-codec/) defines sample rates, channel counts,
and packet errors. These six `no_std` decoders work with caller-owned buffers.
The host chooses how to read files, recover from errors, seek, trim padding,
and convert sample rates. Each decoder returns a frame count per channel.

| Crate | Input to one decode call | Output |
| --- | --- | --- |
| [wavegraph-mp3](wavegraph-mp3/) | MPEG Layer III frame including the header | Planar f32 |
| [wavegraph-flac](wavegraph-flac/) | Native FLAC frame after STREAMINFO setup | Left-aligned planar i32 |
| [wavegraph-pcm](wavegraph-pcm/) | Interleaved integer, float, A-law, or mu-law samples from WAV or AIFF | Interleaved i16 |
| [wavegraph-aac](wavegraph-aac/) | AAC-LC access unit without an ADTS header | Planar f32 |
| [wavegraph-alac](wavegraph-alac/) | Apple Lossless packet after magic cookie setup | Left-aligned planar i32 |
| [wavegraph-vorbis](wavegraph-vorbis/) | Vorbis I audio packet after identification and setup | Planar f32 |

## Hosts

[wavegraph-media](../wavegraph-media/) selects decoders with its existing
seven format features. The loader keeps one buffered file handle, asks a
WaveGraph reader for each packet, and publishes stereo PCM16 pages at
44.1 kHz. A library scan stops after reading the header and display tags.

Enable `alloc` to use the readers without `std`. Implement
`wavegraph_codec::container::Source` for the storage backend or pass a
byte slice. The caller supplies a `Tags` sink and a reusable packet buffer.
Feed each packet to its decoder before discarding the `Trim` counts from
the beginning and end of the decoded frames. This keeps the decoder's
history intact and advances the resampler only for audible samples.
Use `Track::frames` for progress estimates, never to truncate a VBR stream.

| Reader | Crate and module |
| --- | --- |
| WAV, AIFF, and AIFF-C | `wavegraph_pcm::container` |
| MP3 and Xing, LAME, and VBRI timing | `wavegraph_mp3::container` |
| Native and Ogg FLAC | `wavegraph_flac::container` |
| Vorbis packets and granule positions | `wavegraph_vorbis::ogg` |
| AAC-LC in ADTS | `wavegraph_aac::adts` |
| MP4 sample tables, fragments, and iTunes tags | `wavegraph_codec::container::mp4` |
| ID3, Ogg framing, and Xiph comments and pictures | `wavegraph_codec::container::{id3, ogg, xiph}` |

For Vorbis, split `track.extra` at byte 30 to get the identification
and setup packets. Construct the decoder from those packets, then call
`track.reader.configure(&decoder)?` before reading audio. The reader uses
the decoder's block sizes to turn page granules into packet trims.

[wavegraph-djfm](../wavegraph-djfm/) reads native MP3 and FLAC from USB
and uses the two packet decoders directly. Its existing WAV and AIFF path
reads PCM on the device. The remaining codecs and the desktop container
readers are outside the firmware dependency graph.

## Choosing a transform

Each decoder defaults to software. Bind a custom resource to
`AacFrameDecoder::with_fft`, or borrow one for a single packet with
`decode_into_with_fft` on an ordinary AAC or Vorbis decoder. AAC accepts a
callback for that packet. Vorbis accepts `&mut impl ForwardFft`. Keep one
overlap history per stream even if the decoders share an accelerator.

For an AC791N with a free FFT peripheral, first prepare 512- and 64-point
forward complex plans. Call
`wavegraph_fft::ac791n::ForwardEngine::new(&plans, &mut engine)`
and pass the resulting adapter to `with_fft`. The exclusive borrow
covers the decoder's use of the peripheral. On the FM-1, use the optional
[board adapter](../wavegraph-fm1-core/src/fft.rs). When key lock owns
the peripheral on CPU1, leave CPU0 on the software default. The standalone
[AAC benchmark](../wavegraph-djfm/examples/aac-bench/) has CPU1 parked.

For MP3, enabling `fft-dct` makes a nine-point FFT kernel available.
Select it by passing `wavegraph_mp3::fft_dct4` to `decode_with_dct4`.
Existing calls to `decode_with_scratch` always use the scaled DCT.

## Updating the decoders

These crates derive from the [WaveGraph Symphonia fork at 6eaec30](https://github.com/wavegraph-audio/symphonia/tree/6eaec306d9c763c32f5cf252bc722faeec997011).
The corresponding upstream project is [Symphonia](https://github.com/pdeljanov/Symphonia).
The container and metadata readers adapt its 0.6.1 audio formats.
Keep the MPL-2.0 license and file notices when porting fixes.

| Original source | WaveGraph location |
| --- | --- |
| `symphonia-core` packet helpers and transforms | `wavegraph-codec` |
| `symphonia-bundle-mp3` Layer III and `symphonia-bundle-flac` | `wavegraph-mp3` and `wavegraph-flac` |
| `symphonia-codec-{pcm,aac,alac,vorbis}` | Corresponding decoder crate |

Check both the packet tests and desktop container fixtures when moving
a fix across the boundary. Publish `wavegraph-codec` first, followed by
the six decoder crates, then `wavegraph-media`.
