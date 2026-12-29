# WaveGraph

[![Build status][ci-badge]][ci]
[![Project Chat][chat-image]][chat-link]

[<img src="assets/wavegraph-icon.svg" alt="WaveGraph" width="240" height="240">](assets/)

WaveGraph runs Pure Data-like audio patches on the FM-1, macOS, 64-bit Linux, and
Windows. The engine interprets a compiled signal graph and processes frame-timed
events using caller-owned buffers. Each instrument is a separate crate. The
[instrument guide](instruments/README.md) shows how to implement one as a patch object.

Watch the [FM-1 demo on YouTube][fm1-demo] or play it in the
[browser emulator](https://wavegraph.org/fm1/). For hardware, use the
[Firmware Hub installer][fm1-hub] or download the [latest FM-1 firmware][fm1-firmware].
The [FM-1 guide](wavegraph-fm1/README.md) covers controls and build instructions.

The [desktop host](wavegraph/) plays a text patch through the system's default
output. Install it with `cargo install --locked wavegraph`, then run `wavegraph`
to play the 3389 rack with two 303s, an 808, and a 909. On Unix, the
[`wr` client](wavegraph-remote/) controls the rack from a second terminal.
[wavegraph.rb](wavegraph-ruby/) embeds the engine or connects to a running
host. Play notes, edit one synth's filter in Hz, and follow its automation
from Ruby.
The [WG-338 desktop app](wg338/) puts both bass lines and both drum machines
on screen with a step editor for each and a live master oscilloscope.

[![Watch the FM-1 demo with the TB-303 waveform on screen][fm1-demo-thumbnail]][fm1-demo]

## Crates

### Migrating to 0.3

Use `wavegraph-core` for the processing contract and sample formats. Replace
`wavegraph_sample::I24` with `wavegraph_core::sample::I24` and move imports
of `FromSample`, `Sample`, and `pcm16_from_f32` the same way. The conversions
and the signed 24-bit PCM layout are unchanged.

Only hosts and apps select concrete instruments. To build a new instrument,
use [wavegraph-voices](wavegraph-voices/) for the shared oscillator, filter,
percussion, voice allocation, and one-shot playback components. The
[block interpreter](wavegraph-vm/) binds processors through `Process`.
It can run a new instrument without a dependency on its crate.

### Workspace packages

| Crate | Description | Release | Documentation |
| --- | --- | --- | --- |
| [`wavegraph`](wavegraph/) | Embeddable Tokio patch host and command-line player | [![crates.io][host-version]][host-crate] | [![docs.rs][host-docs-badge]][host-docs] |
| [`wavegraph-arp`](wavegraph-arp/) | Frame-clocked MIDI arpeggiator | [![crates.io][arp-version]][arp-crate] | [![docs.rs][arp-docs-badge]][arp-docs] |
| [`wavegraph-audio`](wavegraph-audio/) | Routed audio I/O for desktop hosts and the FM-1 | [![crates.io][audio-version]][audio-crate] | [![docs.rs][audio-docs-badge]][audio-docs] |
| [`wavegraph-compiler`](wavegraph-compiler/) | Compile named signal connections to patch bytecode | [![crates.io][compiler-version]][compiler-crate] | [![docs.rs][compiler-docs-badge]][compiler-docs] |
| [`wavegraph-controller`](wavegraph-controller/) | Allocation-free external controller protocols | [![crates.io][controller-version]][controller-crate] | [![docs.rs][controller-docs-badge]][controller-docs] |
| [`wavegraph-core`](wavegraph-core/) | Patch objects, events, PCM samples, and bytecode instructions | [![crates.io][core-version]][core-crate] | [![docs.rs][core-docs-badge]][core-docs] |
| [`wavegraph-delay`](wavegraph-delay/) | Delay lines, comb and allpass filters, plucked strings, and waveguides | [![crates.io][delay-version]][delay-crate] | [![docs.rs][delay-docs-badge]][delay-docs] |
| [`wavegraph-dj`](wavegraph-dj/) | Two stereo decks, stacked waveforms, and a music library | [![crates.io][dj-version]][dj-crate] | [![docs.rs][dj-docs-badge]][dj-docs] |
| [`wavegraph-dj-core`](wavegraph-dj-core/) | Shared deck focus, cue handling, and PCM decimation | [![crates.io][dj-core-version]][dj-core-crate] | [![docs.rs][dj-core-docs-badge]][dj-core-docs] |
| [`wavegraph-djfm`](wavegraph-djfm/) | Two FM-1 decks with scrolling waveforms, filters, and Beat FX | Unreleased | [![controls][controls-badge]][djfm-docs] |
| [`wavegraph-dsp`](wavegraph-dsp/) | Gain, mixing, buffer handoff, and the C API | [![crates.io][dsp-version]][dsp-crate] | [![docs.rs][dsp-docs-badge]][dsp-docs] |
| [`wavegraph-envelopes`](wavegraph-envelopes/) | Sample-clocked ADSR and multistage envelopes, including Hoover’s MKS-50 contour | [![crates.io][envelopes-version]][envelopes-crate] | [![docs.rs][envelopes-docs-badge]][envelopes-docs] |
| [`wavegraph-fft`](wavegraph-fft/) | Fast Fourier transforms with runtime SIMD selection | [![crates.io][fft-version]][fft-crate] | [![docs.rs][fft-docs-badge]][fft-docs] |
| [`wavegraph-fm1`](wavegraph-fm1/) | Four-channel instrument and sequencer firmware for the FM-1 | [![Firmware release][fm1-version]][fm1-firmware] | [![controls][controls-badge]][fm1-docs] |
| [`wavegraph-fm1-core`](wavegraph-fm1-core/) | Run your own DSP graph on CPU1 with RTICX and the FM-1 DAC on CPU0 | [![crates.io][fm1-core-version]][fm1-core-crate] | [![docs.rs][fm1-core-docs-badge]][fm1-core-docs] |
| [`wavegraph-fx`](wavegraph-fx/) | Channel mixing and audio effects | [![crates.io][fx-version]][fx-crate] | [![docs.rs][fx-docs-badge]][fx-docs] |
| [`wavegraph-instrument`](wavegraph-instrument/) | Instrument definitions, snapshots, and faceplates | [![crates.io][instrument-version]][instrument-crate] | [![docs.rs][instrument-docs-badge]][instrument-docs] |
| [`wavegraph-lfo`](wavegraph-lfo/) | Frame-clocked modulation source with a float message outlet | [![crates.io][lfo-version]][lfo-crate] | [![docs.rs][lfo-docs-badge]][lfo-docs] |
| [`wavegraph-media`](wavegraph-media/) | Progressive clip loading, decoding, and waveform analysis | [![crates.io][media-version]][media-crate] | [![docs.rs][media-docs-badge]][media-docs] |
| [`wavegraph-patterns`](wavegraph-patterns/) | Factory MIDI clips for embedded and desktop sequencers | [![crates.io][patterns-version]][patterns-crate] | [![docs.rs][patterns-docs-badge]][patterns-docs] |
| [`wavegraph-rbox`](wavegraph-rbox/) | Read and write rekordbox track analysis files | [![crates.io][rbox-version]][rbox-crate] | [![docs.rs][rbox-docs-badge]][rbox-docs] |
| [`wavegraph-remote`](wavegraph-remote/) | MIDI client and `wr` CLI for live graph discovery and control | [![crates.io][remote-version]][remote-crate] | [![docs.rs][remote-docs-badge]][remote-docs] |
| [`wavegraph-ruby`](wavegraph-ruby/) | Ruby bindings for the patch host and remote client | [![RubyGems][ruby-version]][ruby-gem] | [Guide](wavegraph-ruby/README.md#install) |
| [`wavegraph-sequencer`](wavegraph-sequencer/) | Allocation-free clip playback, transport, scenes, and takes | [![crates.io][sequencer-version]][sequencer-crate] | [![docs.rs][sequencer-docs-badge]][sequencer-docs] |
| [`wavegraph-ui`](wavegraph-ui/) | Portable controls for instrument panels | [![crates.io][ui-version]][ui-crate] | [![docs.rs][ui-docs-badge]][ui-docs] |
| [`wavegraph-vibefm`](wavegraph-vibefm/) | Four-channel acid rack, mixer, and step sequencer for VIBE FM | [![Firmware release][vibefm-version]][vibefm-firmware] | [![play][vibefm-docs-badge]][vibefm-docs] |
| [`wavegraph-vm`](wavegraph-vm/) | Verify signal bytecode, bind native processors, and render blocks | [![crates.io][vm-version]][vm-crate] | [![docs.rs][vm-docs-badge]][vm-docs] |
| [`wavegraph-vocoder`](wavegraph-vocoder/) | Stereo time stretching and pitch shifting with identity phase locking | [![crates.io][vocoder-version]][vocoder-crate] | [![docs.rs][vocoder-docs-badge]][vocoder-docs] |
| [`wavegraph-voices`](wavegraph-voices/) | Oscillators, filters, percussion, PCM playback, and voice allocation | [![crates.io][voices-version]][voices-crate] | [![docs.rs][voices-docs-badge]][voices-docs] |
| [`wg338`](wg338/) | GPU-drawn four-instrument rack and step sequencer | [![crates.io][wg338-version]][wg338-crate] | [![controls][controls-badge]][wg338-docs] |

## Audio codecs

The [codec guide](codecs/) explains how to read containers, decode packets,
and choose a transform backend. Each decoder supports caller-owned storage.

| Crate | Description | Release | Documentation |
| --- | --- | --- | --- |
| [`wavegraph-codec`](wavegraph-codec/) | Shared packet types, bit readers, and container primitives | [![crates.io][codec-version]][codec-crate] | [![docs.rs][codec-docs-badge]][codec-docs] |
| [`wavegraph-aac`](codecs/wavegraph-aac/) | AAC-LC audio frames | [![crates.io][aac-version]][aac-crate] | [![docs.rs][aac-docs-badge]][aac-docs] |
| [`wavegraph-alac`](codecs/wavegraph-alac/) | Apple Lossless packets | [![crates.io][alac-version]][alac-crate] | [![docs.rs][alac-docs-badge]][alac-docs] |
| [`wavegraph-flac`](codecs/wavegraph-flac/) | Native FLAC frames | [![crates.io][flac-version]][flac-crate] | [![docs.rs][flac-docs-badge]][flac-docs] |
| [`wavegraph-mp3`](codecs/wavegraph-mp3/) | MPEG Layer III frames | [![crates.io][mp3-version]][mp3-crate] | [![docs.rs][mp3-docs-badge]][mp3-docs] |
| [`wavegraph-pcm`](codecs/wavegraph-pcm/) | Integer, float, A-law, and mu-law PCM for WAV and AIFF | [![crates.io][pcm-version]][pcm-crate] | [![docs.rs][pcm-docs-badge]][pcm-docs] |
| [`wavegraph-vorbis`](codecs/wavegraph-vorbis/) | Vorbis I audio packets | [![crates.io][vorbis-version]][vorbis-crate] | [![docs.rs][vorbis-docs-badge]][vorbis-docs] |

## Instruments

| Crate | Description | Release | Documentation |
| --- | --- | --- | --- |
| [`wavegraph-303`](instruments/wavegraph-303/) | Roland TB-303 emulation adapted from CHOMPI x0x | [![crates.io][303-version]][303-crate] | [![docs.rs][303-docs-badge]][303-docs] |
| [`wavegraph-808`](instruments/wavegraph-808/) | Synthesized 808 kick, snare, hats, handclap and cowbell with individual outputs | [![crates.io][808-version]][808-crate] | [![docs.rs][808-docs-badge]][808-docs] |
| [`wavegraph-909`](instruments/wavegraph-909/) | Six-voice hybrid 909 with a mono mix and individual outputs | [![crates.io][909-version]][909-crate] | [![docs.rs][909-docs-badge]][909-docs] |
| [`wavegraph-fm`](instruments/wavegraph-fm/) | Four-voice, two-operator FM electric piano, bell and bass | [![crates.io][fm-version]][fm-crate] | [![docs.rs][fm-docs-badge]][fm-docs] |
| [`wavegraph-guitar`](instruments/wavegraph-guitar/) | Four-voice Karplus-Strong guitar with automatic and live pitch bends | [![crates.io][guitar-version]][guitar-crate] | [![docs.rs][guitar-docs-badge]][guitar-docs] |
| [`wavegraph-hoover`](instruments/wavegraph-hoover/) | Four-voice PWM synth with a seven-parameter envelope and ensemble chorus | [![crates.io][hoover-version]][hoover-crate] | [![docs.rs][hoover-docs-badge]][hoover-docs] |
| [`wavegraph-monosynth`](instruments/wavegraph-monosynth/) | Sine, triangle, sawtooth and square monosynth | [![crates.io][monosynth-version]][monosynth-crate] | [![docs.rs][monosynth-docs-badge]][monosynth-docs] |
| [`wavegraph-polysynth`](instruments/wavegraph-polysynth/) | A const-generic bank of monosynth voices | [![crates.io][polysynth-version]][polysynth-crate] | [![docs.rs][polysynth-docs-badge]][polysynth-docs] |
| [`wavegraph-sampler`](instruments/wavegraph-sampler/) | Mono PCM one-shots and four-voice chromatic keyboard sampling | [![crates.io][sampler-version]][sampler-crate] | [![docs.rs][sampler-docs-badge]][sampler-docs] |
| [`wavegraph-supersaw`](instruments/wavegraph-supersaw/) | JP-inspired seven-saw unison with detune and mix | [![crates.io][supersaw-version]][supersaw-crate] | [![docs.rs][supersaw-docs-badge]][supersaw-docs] |
| [`wavegraph-wavetable`](instruments/wavegraph-wavetable/) | Four-voice wavetable scanning with house organ, analog organ, resonant saw, and vocal banks | [![crates.io][wavetable-version]][wavetable-crate] | [![docs.rs][wavetable-docs-badge]][wavetable-docs] |

Most crates require Rust 1.88. The desktop host, `wg338`, `wavegraph-audio`,
`wavegraph-fm1-core`, and `wavegraph-fm1` require Rust 1.95.
`wavegraph-fft`, `wavegraph-vocoder`, the AAC, MP3, and Vorbis decoders,
`wavegraph-dj`, and `wavegraph-djfm` require Rust 1.101. The same minimum
applies when an optional feature pulls in one of those crates.

The DSP engine, instruments and FM-1 audio backend run
without `std` or a heap allocator. The patch compiler uses `alloc`.
To build the API documentation from a checkout, run `cargo doc --workspace --no-deps --open`.

## Patch example

The [engine example](wavegraph-dsp/README.md#follow-a-note-through-two-buses) runs the
monosynth from bytecode at the FM-1 sample rate.

The [patch integration test](wavegraph-dsp/tests/patch.rs) connects two gain objects.
One cord carries audio samples and another carries gain changes. Both objects
apply each change at the same frame. The test renders the patch with `f32`
and signed 24-bit PCM.

```sh
cargo +stable test -p wavegraph-dsp --test patch --locked
```

## Publishing to crates.io

After the first release of a crate, open its crates.io settings and add a
[GitHub trusted publisher](https://crates.io/docs/trusted-publishing) for
`wavegraph-audio/wavegraph` with the `publish` environment. Choose the
workflow that handles the crate's `<package>/v<version>` tag, then enable
**Trusted Publishing Only**.

| Crate | Workflow filename |
| --- | --- |
| `wg338` | [release-wg338.yml](.github/workflows/release-wg338.yml) |
| `wavegraph-dj` | [release-wavegraph-dj.yml](.github/workflows/release-wavegraph-dj.yml) |
| `wavegraph-djfm` | [release-djfm.yml](.github/workflows/release-djfm.yml) |
| `wavegraph-fm1` | [release-fm1.yml](.github/workflows/release-fm1.yml) |
| `wavegraph-vibefm` | [release-vibefm.yml](.github/workflows/release-vibefm.yml) |
| All other publishable crates | [publish.yml](.github/workflows/publish.yml) |

Workspace CI checks tag coverage. To list published workspace crates that
still accept API tokens, run this from the repository root. Only crate
owners can check the configured repository, workflow, and environment.

```sh
query=$(cargo metadata --locked --no-deps --format-version 1 |
  jq -r '[.packages[] | select((.publish // ["crates-io"]) | index("crates-io"))
    | "ids[]=\(.name)"] | join("&")')
curl -fsSg -A 'WaveGraph (https://github.com/wavegraph-audio/wavegraph)' \
  "https://crates.io/api/v1/crates?per_page=100&$query" |
  jq -e '[.crates[] | select(.trustpub_only != true) | .name]'
```

## License

Most WaveGraph crates offer a choice of the [Apache License, Version 2.0](wavegraph-fm1/LICENSE-APACHE)
or the [MIT License](wavegraph-fm1/LICENSE-MIT).

- [`wavegraph-303`](instruments/wavegraph-303/README.md#credits-and-license) uses the MIT License.
- The six [audio decoders](codecs/README.md#license) and [`wavegraph-codec`](wavegraph-codec/README.md#license) use the Mozilla Public License 2.0.
- The [909 cymbals](instruments/wavegraph-909/samples/) and [wavetable banks](instruments/wavegraph-wavetable/banks/) use CC0 1.0.
- The [Orbitron panel lettering](wavegraph-ui/README.md#panel-lettering) uses the SIL Open Font License 1.1.
- The [factory pattern credits](wavegraph-patterns/midi/) identify the MIT-licensed arrangements.

See the [FM-1](wavegraph-fm1/README.md#license), [DJFM](wavegraph-djfm/README.md#license),
[VIBEFM](wavegraph-vibefm/README.md#license), and [WG-338](wg338/README.md#license)
guides for their credits and distribution notices.

[host-version]: https://img.shields.io/crates/v/wavegraph?logo=rust
[host-crate]: https://crates.io/crates/wavegraph
[host-docs-badge]: https://docs.rs/wavegraph/badge.svg
[host-docs]: https://docs.rs/wavegraph/
[ci-badge]: https://github.com/wavegraph-audio/wavegraph/actions/workflows/workspace.yml/badge.svg?branch=main&event=push
[ci]: https://github.com/wavegraph-audio/wavegraph/actions/workflows/workspace.yml
[chat-image]: https://img.shields.io/badge/discord-join_chat-blue.svg
[chat-link]: https://discord.gg/bq8NYQWzm5
[arp-version]: https://img.shields.io/crates/v/wavegraph-arp?logo=rust
[arp-crate]: https://crates.io/crates/wavegraph-arp
[arp-docs-badge]: https://docs.rs/wavegraph-arp/badge.svg
[arp-docs]: https://docs.rs/wavegraph-arp/
[audio-version]: https://img.shields.io/crates/v/wavegraph-audio?logo=rust
[audio-crate]: https://crates.io/crates/wavegraph-audio
[audio-docs-badge]: https://docs.rs/wavegraph-audio/badge.svg
[audio-docs]: https://docs.rs/wavegraph-audio/
[compiler-version]: https://img.shields.io/crates/v/wavegraph-compiler?logo=rust
[compiler-crate]: https://crates.io/crates/wavegraph-compiler
[compiler-docs-badge]: https://docs.rs/wavegraph-compiler/badge.svg
[compiler-docs]: https://docs.rs/wavegraph-compiler/
[controller-version]: https://img.shields.io/crates/v/wavegraph-controller?logo=rust
[controller-crate]: https://crates.io/crates/wavegraph-controller
[controller-docs-badge]: https://docs.rs/wavegraph-controller/badge.svg
[controller-docs]: https://docs.rs/wavegraph-controller/
[core-version]: https://img.shields.io/crates/v/wavegraph-core?logo=rust
[core-crate]: https://crates.io/crates/wavegraph-core
[core-docs-badge]: https://docs.rs/wavegraph-core/badge.svg
[core-docs]: https://docs.rs/wavegraph-core/
[delay-version]: https://img.shields.io/crates/v/wavegraph-delay?logo=rust
[delay-crate]: https://crates.io/crates/wavegraph-delay
[delay-docs-badge]: https://docs.rs/wavegraph-delay/badge.svg
[delay-docs]: https://docs.rs/wavegraph-delay/
[dj-version]: https://img.shields.io/crates/v/wavegraph-dj?logo=rust
[dj-crate]: https://crates.io/crates/wavegraph-dj
[dj-docs-badge]: https://docs.rs/wavegraph-dj/badge.svg
[dj-docs]: https://docs.rs/wavegraph-dj/
[dj-core-version]: https://img.shields.io/crates/v/wavegraph-dj-core?logo=rust
[dj-core-crate]: https://crates.io/crates/wavegraph-dj-core
[dj-core-docs-badge]: https://docs.rs/wavegraph-dj-core/badge.svg
[dj-core-docs]: https://docs.rs/wavegraph-dj-core/
[djfm-docs]: wavegraph-djfm/README.md#controls
[dsp-version]: https://img.shields.io/crates/v/wavegraph-dsp?logo=rust
[dsp-crate]: https://crates.io/crates/wavegraph-dsp
[dsp-docs-badge]: https://docs.rs/wavegraph-dsp/badge.svg
[dsp-docs]: https://docs.rs/wavegraph-dsp/
[envelopes-version]: https://img.shields.io/crates/v/wavegraph-envelopes?logo=rust
[envelopes-crate]: https://crates.io/crates/wavegraph-envelopes
[envelopes-docs-badge]: https://docs.rs/wavegraph-envelopes/badge.svg
[envelopes-docs]: https://docs.rs/wavegraph-envelopes/
[fft-version]: https://img.shields.io/crates/v/wavegraph-fft?logo=rust
[fft-crate]: https://crates.io/crates/wavegraph-fft
[fft-docs-badge]: https://docs.rs/wavegraph-fft/badge.svg
[fft-docs]: https://docs.rs/wavegraph-fft/
[fm1-version]: https://img.shields.io/github/v/release/wavegraph-audio/wavegraph?filter=wavegraph-fm1%2Fv*&label=firmware&sort=date
[fm1-firmware]: https://github.com/wavegraph-audio/wavegraph/releases?q=%22wavegraph-fm1%2Fv0%22
[fm1-hub]: https://thefirmwarehub.com/firmware/wavegraphfm1/
[fm1-demo]: https://www.youtube.com/watch?v=Igtve30bLk8
[fm1-demo-thumbnail]: assets/fm1-demo-303.jpg
[controls-badge]: https://img.shields.io/badge/docs-controls-blue
[fm1-docs]: wavegraph-fm1/README.md#controls
[fm1-core-version]: https://img.shields.io/crates/v/wavegraph-fm1-core?logo=rust
[fm1-core-crate]: https://crates.io/crates/wavegraph-fm1-core
[fm1-core-docs-badge]: https://docs.rs/wavegraph-fm1-core/badge.svg
[fm1-core-docs]: https://docs.rs/wavegraph-fm1-core/
[fx-version]: https://img.shields.io/crates/v/wavegraph-fx?logo=rust
[fx-crate]: https://crates.io/crates/wavegraph-fx
[fx-docs-badge]: https://docs.rs/wavegraph-fx/badge.svg
[fx-docs]: https://docs.rs/wavegraph-fx/
[instrument-version]: https://img.shields.io/crates/v/wavegraph-instrument?logo=rust
[instrument-crate]: https://crates.io/crates/wavegraph-instrument
[instrument-docs-badge]: https://docs.rs/wavegraph-instrument/badge.svg
[instrument-docs]: https://docs.rs/wavegraph-instrument/
[lfo-version]: https://img.shields.io/crates/v/wavegraph-lfo?logo=rust
[lfo-crate]: https://crates.io/crates/wavegraph-lfo
[lfo-docs-badge]: https://docs.rs/wavegraph-lfo/badge.svg
[lfo-docs]: https://docs.rs/wavegraph-lfo/
[media-version]: https://img.shields.io/crates/v/wavegraph-media?logo=rust
[media-crate]: https://crates.io/crates/wavegraph-media
[media-docs-badge]: https://docs.rs/wavegraph-media/badge.svg
[media-docs]: https://docs.rs/wavegraph-media/
[patterns-version]: https://img.shields.io/crates/v/wavegraph-patterns?logo=rust
[patterns-crate]: https://crates.io/crates/wavegraph-patterns
[patterns-docs-badge]: https://docs.rs/wavegraph-patterns/badge.svg
[patterns-docs]: https://docs.rs/wavegraph-patterns/
[rbox-version]: https://img.shields.io/crates/v/wavegraph-rbox?logo=rust
[rbox-crate]: https://crates.io/crates/wavegraph-rbox
[rbox-docs-badge]: https://docs.rs/wavegraph-rbox/badge.svg
[rbox-docs]: https://docs.rs/wavegraph-rbox/
[remote-version]: https://img.shields.io/crates/v/wavegraph-remote?logo=rust
[remote-crate]: https://crates.io/crates/wavegraph-remote
[remote-docs-badge]: https://docs.rs/wavegraph-remote/badge.svg
[remote-docs]: https://docs.rs/wavegraph-remote/
[ruby-version]: https://img.shields.io/gem/v/wavegraph?logo=ruby
[ruby-gem]: https://rubygems.org/gems/wavegraph
[vm-version]: https://img.shields.io/crates/v/wavegraph-vm?logo=rust
[vm-crate]: https://crates.io/crates/wavegraph-vm
[vm-docs-badge]: https://docs.rs/wavegraph-vm/badge.svg
[vm-docs]: https://docs.rs/wavegraph-vm/
[vocoder-version]: https://img.shields.io/crates/v/wavegraph-vocoder?logo=rust
[vocoder-crate]: https://crates.io/crates/wavegraph-vocoder
[vocoder-docs-badge]: https://docs.rs/wavegraph-vocoder/badge.svg
[vocoder-docs]: https://docs.rs/wavegraph-vocoder/
[voices-version]: https://img.shields.io/crates/v/wavegraph-voices?logo=rust
[voices-crate]: https://crates.io/crates/wavegraph-voices
[voices-docs-badge]: https://docs.rs/wavegraph-voices/badge.svg
[voices-docs]: https://docs.rs/wavegraph-voices/
[sequencer-version]: https://img.shields.io/crates/v/wavegraph-sequencer?logo=rust
[sequencer-crate]: https://crates.io/crates/wavegraph-sequencer
[sequencer-docs-badge]: https://docs.rs/wavegraph-sequencer/badge.svg
[sequencer-docs]: https://docs.rs/wavegraph-sequencer/
[ui-version]: https://img.shields.io/crates/v/wavegraph-ui?logo=rust
[ui-crate]: https://crates.io/crates/wavegraph-ui
[ui-docs-badge]: https://docs.rs/wavegraph-ui/badge.svg
[ui-docs]: https://docs.rs/wavegraph-ui/
[vibefm-version]: https://img.shields.io/github/v/release/wavegraph-audio/wavegraph?filter=wavegraph-vibefm%2Fv*&label=firmware&sort=date
[vibefm-firmware]: https://github.com/wavegraph-audio/wavegraph/releases?q=%22wavegraph-vibefm%2Fv0%22
[vibefm-docs-badge]: https://img.shields.io/badge/docs-play-blue
[vibefm-docs]: wavegraph-vibefm/README.md#play
[wg338-version]: https://img.shields.io/crates/v/wg338?logo=rust
[wg338-crate]: https://crates.io/crates/wg338
[wg338-docs]: wg338/README.md#controls
[codec-version]: https://img.shields.io/crates/v/wavegraph-codec?logo=rust
[codec-crate]: https://crates.io/crates/wavegraph-codec
[codec-docs-badge]: https://docs.rs/wavegraph-codec/badge.svg
[codec-docs]: https://docs.rs/wavegraph-codec/
[aac-version]: https://img.shields.io/crates/v/wavegraph-aac?logo=rust
[aac-crate]: https://crates.io/crates/wavegraph-aac
[aac-docs-badge]: https://docs.rs/wavegraph-aac/badge.svg
[aac-docs]: https://docs.rs/wavegraph-aac/
[alac-version]: https://img.shields.io/crates/v/wavegraph-alac?logo=rust
[alac-crate]: https://crates.io/crates/wavegraph-alac
[alac-docs-badge]: https://docs.rs/wavegraph-alac/badge.svg
[alac-docs]: https://docs.rs/wavegraph-alac/
[flac-version]: https://img.shields.io/crates/v/wavegraph-flac?logo=rust
[flac-crate]: https://crates.io/crates/wavegraph-flac
[flac-docs-badge]: https://docs.rs/wavegraph-flac/badge.svg
[flac-docs]: https://docs.rs/wavegraph-flac/
[mp3-version]: https://img.shields.io/crates/v/wavegraph-mp3?logo=rust
[mp3-crate]: https://crates.io/crates/wavegraph-mp3
[mp3-docs-badge]: https://docs.rs/wavegraph-mp3/badge.svg
[mp3-docs]: https://docs.rs/wavegraph-mp3/
[pcm-version]: https://img.shields.io/crates/v/wavegraph-pcm?logo=rust
[pcm-crate]: https://crates.io/crates/wavegraph-pcm
[pcm-docs-badge]: https://docs.rs/wavegraph-pcm/badge.svg
[pcm-docs]: https://docs.rs/wavegraph-pcm/
[vorbis-version]: https://img.shields.io/crates/v/wavegraph-vorbis?logo=rust
[vorbis-crate]: https://crates.io/crates/wavegraph-vorbis
[vorbis-docs-badge]: https://docs.rs/wavegraph-vorbis/badge.svg
[vorbis-docs]: https://docs.rs/wavegraph-vorbis/
[303-version]: https://img.shields.io/crates/v/wavegraph-303?logo=rust
[303-crate]: https://crates.io/crates/wavegraph-303
[303-docs-badge]: https://docs.rs/wavegraph-303/badge.svg
[303-docs]: https://docs.rs/wavegraph-303/
[808-version]: https://img.shields.io/crates/v/wavegraph-808?logo=rust
[808-crate]: https://crates.io/crates/wavegraph-808
[808-docs-badge]: https://docs.rs/wavegraph-808/badge.svg
[808-docs]: https://docs.rs/wavegraph-808/
[909-version]: https://img.shields.io/crates/v/wavegraph-909?logo=rust
[909-crate]: https://crates.io/crates/wavegraph-909
[909-docs-badge]: https://docs.rs/wavegraph-909/badge.svg
[909-docs]: https://docs.rs/wavegraph-909/
[fm-version]: https://img.shields.io/crates/v/wavegraph-fm?logo=rust
[fm-crate]: https://crates.io/crates/wavegraph-fm
[fm-docs-badge]: https://docs.rs/wavegraph-fm/badge.svg
[fm-docs]: https://docs.rs/wavegraph-fm/
[guitar-version]: https://img.shields.io/crates/v/wavegraph-guitar?logo=rust
[guitar-crate]: https://crates.io/crates/wavegraph-guitar
[guitar-docs-badge]: https://docs.rs/wavegraph-guitar/badge.svg
[guitar-docs]: https://docs.rs/wavegraph-guitar/
[hoover-version]: https://img.shields.io/crates/v/wavegraph-hoover?logo=rust
[hoover-crate]: https://crates.io/crates/wavegraph-hoover
[hoover-docs-badge]: https://docs.rs/wavegraph-hoover/badge.svg
[hoover-docs]: https://docs.rs/wavegraph-hoover/
[monosynth-version]: https://img.shields.io/crates/v/wavegraph-monosynth?logo=rust
[monosynth-crate]: https://crates.io/crates/wavegraph-monosynth
[monosynth-docs-badge]: https://docs.rs/wavegraph-monosynth/badge.svg
[monosynth-docs]: https://docs.rs/wavegraph-monosynth/
[polysynth-version]: https://img.shields.io/crates/v/wavegraph-polysynth?logo=rust
[polysynth-crate]: https://crates.io/crates/wavegraph-polysynth
[polysynth-docs-badge]: https://docs.rs/wavegraph-polysynth/badge.svg
[polysynth-docs]: https://docs.rs/wavegraph-polysynth/
[sampler-version]: https://img.shields.io/crates/v/wavegraph-sampler?logo=rust
[sampler-crate]: https://crates.io/crates/wavegraph-sampler
[sampler-docs-badge]: https://docs.rs/wavegraph-sampler/badge.svg
[sampler-docs]: https://docs.rs/wavegraph-sampler/
[supersaw-version]: https://img.shields.io/crates/v/wavegraph-supersaw?logo=rust
[supersaw-crate]: https://crates.io/crates/wavegraph-supersaw
[supersaw-docs-badge]: https://docs.rs/wavegraph-supersaw/badge.svg
[supersaw-docs]: https://docs.rs/wavegraph-supersaw/
[wavetable-version]: https://img.shields.io/crates/v/wavegraph-wavetable?logo=rust
[wavetable-crate]: https://crates.io/crates/wavegraph-wavetable
[wavetable-docs-badge]: https://docs.rs/wavegraph-wavetable/badge.svg
[wavetable-docs]: https://docs.rs/wavegraph-wavetable/
