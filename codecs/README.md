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
seven format features. WAV and AIFF share PCM. The desktop loader uses
upstream Symphonia for container readers and metadata. Its MP3, FLAC, and
ADTS readers ship in packages that also contain decoders. WaveGraph calls
only the readers from those packages. The loader owns gapless trimming,
stereo PCM16 conversion, and resampling.

[wavegraph-djfm](../wavegraph-djfm/) reads native MP3 and FLAC from USB
and uses the two packet decoders directly. Its existing WAV and AIFF path
reads PCM on the device. The remaining codecs and the desktop container
readers are outside the firmware dependency graph.

## Updating the decoders

These crates derive from the [WaveGraph Symphonia fork at 6eaec30](https://github.com/wavegraph-audio/symphonia/tree/6eaec306d9c763c32f5cf252bc722faeec997011).
The corresponding upstream project is [Symphonia](https://github.com/pdeljanov/Symphonia).
Keep the MPL-2.0 license and file notices when porting fixes.

| Original source | WaveGraph location |
| --- | --- |
| `symphonia-core` packet helpers and transforms | `wavegraph-codec` |
| `symphonia-bundle-mp3` Layer III and `symphonia-bundle-flac` | `wavegraph-mp3` and `wavegraph-flac` |
| `symphonia-codec-{pcm,aac,alac,vorbis}` | Corresponding decoder crate |

Check both the packet tests and desktop container fixtures when moving
a fix across the boundary. Publish `wavegraph-codec` first, followed by
the six decoder crates, then `wavegraph-media`.
