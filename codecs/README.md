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

[WaveGraph DJFM](../wavegraph-djfm/) streams MP3, FLAC, and AAC-LC
from USB. It reads AAC from ADTS streams and M4A files. The firmware
reads PCM from WAV and AIFF itself. It does not need the desktop
container readers.

## Memory limits

A packet can span many pages, and even a short header can describe a
large table. Readers check the size of each field before reserving its
storage. Tables kept together also need a combined budget. All limits
below apply to one stream.

| Storage | Limit |
| --- | --- |
| AAC in ADTS | 8,191 bytes including the header and any CRC |
| Native MP3 | 1,441 bytes including padding at the largest supported frame size |
| WAVE and AIFF | 2,048 frames per packet, at most 32 KiB for stereo 64-bit samples |
| Native FLAC | 24-bit frame and metadata lengths, plus 16 bytes of frame lookahead |
| Ogg FLAC and Vorbis | 16 MiB per assembled packet |
| MP4, including AAC and ALAC | 1 MiB per packet, 64 KiB per decoder configuration, 32 MiB for the retained index |
| Owned Vorbis decoder | 16 MiB shared by packed setup data, descriptors, tree nodes, and caches |

These limits are separate. For example, an MP4 reader keeps its index
while reading the next packet. Caller-owned storage, decoded samples,
and any data retained by a tag sink also count towards the host's memory
use. A reader can reuse a larger buffer supplied by the caller.

Required buffer reservations return `Error::LimitError` on failure.
Optional metadata can be skipped. ID3, MP4, and native PCM readers skip
encoded text fields over 64 KiB. Xiph comments borrow UTF-8 directly.
Decoded artwork is limited to 16 MiB of encoded image data. The host
chooses whether to copy a picture and how to decode its pixels.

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

The decoders derive from WaveGraph's fork of [Symphonia](https://github.com/pdeljanov/Symphonia).
The original port used commit
`6eaec306d9c763c32f5cf252bc722faeec997011`. The
[MP3 decoder](wavegraph-mp3/README.md#license) records its own starting
point. The container and metadata readers adapt the audio formats from
upstream Symphonia 0.6.1.

| Original source | WaveGraph location |
| --- | --- |
| `symphonia-core` packet helpers and transforms | `wavegraph-codec` |
| `symphonia-bundle-mp3` Layer III and `symphonia-bundle-flac` | `wavegraph-mp3` and `wavegraph-flac` |
| `symphonia-codec-{pcm,aac,alac,vorbis}` | Corresponding decoder crate |

Check both the packet tests and desktop container fixtures when moving
a fix across the boundary. If a new `wavegraph-fft` version is
required, publish it before `wavegraph-codec`. Then publish the six
decoders followed by `wavegraph-media`.

## License

The six decoders and `wavegraph-codec` use the
[Mozilla Public License 2.0](../wavegraph-codec/LICENSE).
Keep the license and file notices when porting fixes. Each crate's
README identifies its upstream sources and credits.
