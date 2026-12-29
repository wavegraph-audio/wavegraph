# wavegraph-rbox

[![crates.io][crate-badge]][crate]
[![docs.rs][docs-badge]][docs]
[![Build status][ci-badge]][ci]
[![Project Chat][chat-image]][chat-link]

An independent Rust reader and writer for rekordbox per-track analysis files.
The default build uses only `core`. The `std` feature adds blocking adapters
for ordinary files, pipes, and in-memory streams.

## Prior art

| Project | What its design provides |
| --- | --- |
| [Deep Symmetry’s format notes](https://djl-analysis.deepsymmetry.org/rekordbox-export-analysis/anlz.html) and [crate-digger’s Kaitai schema](https://github.com/Deep-Symmetry/crate-digger/blob/main/src/main/kaitai/rekordbox_anlz.ksy) | The reverse-engineered field layouts, length conventions, and units used for interoperability. |
| [rbox-anlz](https://docs.rs/rbox-anlz/0.3.2/rbox_anlz/struct.Anlz.html) | A file-backed editor indexes sections, decodes them on demand, and preserves untouched sections when saving. Its rekordbox 7 exports served as interoperability fixtures. |
| [rekordcrate](https://docs.rs/rekordcrate/0.3.0/rekordcrate/anlz/) | A typed file model built with `binrw`, including owned sections and beat vectors. [binrw requires alloc for its no_std mode](https://docs.rs/binrw/0.15.2/binrw/#no_std-support). |
| [prolink-rekordbox](https://docs.rs/prolink-rekordbox/0.5.0/prolink_rekordbox/anlz/struct.AnlzFile.html) | Parses a file slice into an owned collection of tags for later lookup. |

WaveGraph reads forward through a caller-owned buffer. The reader emits a
beat as soon as its eight bytes arrive and lends waveform columns directly
from the current buffer. A section or record can cross any number of refills.
The consumer owns everything it chooses to retain. The writer calculates
headers from section counts and asks the producer to fill space directly in
the output buffer. Short reads and writes resume at the next unconsumed byte.
Memory is independent of track duration. Neither operation requires a seek.

| ANLZ section | Read and write |
| --- | --- |
| `PPTH` | UTF-16BE path with a trailing zero. The writer adds the terminator. |
| `PQTZ` | Beat in bar, hundredths of BPM, and milliseconds from track start. |
| `PWAV`, `PWV3` | Packed monochrome overview and scrolling columns. |
| Other tags | Stream opaque header extensions and payloads, including duplicate and empty tags. |

The writer creates new files and can carry opaque tags byte-for-byte, including
the tag-specific headers for cues and color waveforms. It generates canonical
headers for the four typed tags. Hardware-specific export databases and
companion files are outside this crate.

`cues::hot_cues` reads the eight pad positions from an ANLZ byte slice
without allocating. It prefers the `PCO2` extended hot cue list over `PCOB`.
Memory cues use a separate list. With `std`, `cues::edit_hot_cue` updates one
slot while preserving the other entries, comments, loop details and unknown
sections. The caller publishes the edited bytes to storage.

## RTICX and desktop files

A low-priority RTICX task supplies a sector buffer and awaits its SD file
operation in each callback. Yield once per refill or flush when a cached
transfer can complete immediately. This bounds parser work per poll for a
fixed section plan and bounded event handlers. The driver controls bus latency.
The [RTICX example](examples/rticx.rs) exercises both directions across
multiple sectors using a memory-backed file.

With `std`, call `anlz::read_from(file, visitor)` and
`anlz::write_to(file, sections, source)` on a background worker. Both accept
open files, so the caller controls creation, replacement, and permissions.
WaveGraph DJ writes its native analysis in a private sidecar next to the MP3.
The `sidecar` module exposes the same fixed-size analysis header on both targets.
It records the source revision, sample rate, exact PCM frame count, BPM, and
first transient. The payload also retains the signed minimum and maximum of
each waveform bin. In `WG03`, each peak pair is followed by its bass,
midrange, and treble amplitudes. A CRC-32 covers the header and bins.

## License

The Rust code is licensed under either of

- [Apache License, Version 2.0][apache]
- [MIT License][mit]

at your option.

### Contribution

Unless you explicitly state otherwise, you license any contribution you
intentionally submit for inclusion in this work (as defined in the Apache-2.0
license) under both licenses above, without additional terms or conditions.

[crate-badge]: https://img.shields.io/crates/v/wavegraph-rbox?logo=rust
[crate]: https://crates.io/crates/wavegraph-rbox
[docs-badge]: https://docs.rs/wavegraph-rbox/badge.svg
[docs]: https://docs.rs/wavegraph-rbox/
[ci-badge]: https://github.com/wavegraph-audio/wavegraph/actions/workflows/wavegraph-rbox.yml/badge.svg?branch=main&event=push
[ci]: https://github.com/wavegraph-audio/wavegraph/actions/workflows/wavegraph-rbox.yml
[chat-image]: https://img.shields.io/badge/discord-join_chat-blue.svg
[chat-link]: https://discord.gg/bq8NYQWzm5
[apache]: https://github.com/wavegraph-audio/wavegraph/blob/main/wavegraph-rbox/LICENSE-APACHE
[mit]: https://github.com/wavegraph-audio/wavegraph/blob/main/wavegraph-rbox/LICENSE-MIT
