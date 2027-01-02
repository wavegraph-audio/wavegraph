# wavegraph-media

[![crates.io][crate-badge]][crate]
[![docs.rs][docs-badge]][docs]
[![Build status][ci-badge]][ci]
[![Project Chat][chat-image]][chat-link]

Progressive audio loading and clip analysis for WaveGraph. Analysis runs
independently of playback, and the host owns component storage and scheduling.

The default build is `no_std` and does not allocate. `PeakAccumulator` consumes
PCM a frame at a time and can emit peaks into caller-owned storage. The `alloc`
feature provides a multiresolution peak pyramid and normalized `TrackMetadata`.
`std` adds shared progressive PCM pages, concurrent waveform publication and file access
through `cap-std`.

## Desktop file decoding

Each format feature enables the `std` loader and the corresponding
[WaveGraph container, tag, and packet readers](https://github.com/wavegraph-audio/wavegraph/tree/main/codecs).
WAV and AIFF share the PCM decoder. Choose any combination. WaveGraph DJ
enables all seven by default. The `aac`, `mp3`, and `vorbis` features use
`wavegraph-fft` and require Rust 1.101 or later.

| Feature | Audio files | Metadata used for display |
| --- | --- | --- |
| `mp3` | MP3 (`.mp3`) | ID3v2, with ID3v1 filling missing fields |
| `wav` | PCM WAVE (`.wav`, `.wave`) | RIFF `LIST/INFO` and embedded ID3v2 |
| `aiff` | PCM AIFF and AIFF-C (`.aif`, `.aiff`, `.aifc`) | AIFF `NAME` and `AUTH` chunks and embedded ID3v2 |
| `vorbis` | Ogg Vorbis (`.ogg`, `.oga`) | Vorbis comments and embedded picture blocks |
| `flac` | Native FLAC (`.flac`) | Vorbis comments and FLAC pictures |
| `aac` | AAC-LC in MP4 (`.m4a`, `.mp4`) or ADTS (`.aac`, `.adts`) | MP4/iTunes item-list tags and cover art, or leading ID3v2 on ADTS |
| `alac` | Apple Lossless in MP4 (`.m4a`, `.mp4`, `.alac`) | MP4/iTunes item-list tags and cover art |

The Ogg reader also accepts FLAC when both `vorbis` and `flac` are enabled.
The MP4 reader selects the first supported mono or stereo audio track.
With the corresponding decoders enabled it also accepts MP3, FLAC, and
QuickTime PCM in the same container.

`supports_path` checks the filename extension for discovery and drag-and-drop.
`read_track` probes the audio track and returns its display fields without
decoding PCM. The loader converts mono and stereo input to the same 44.1 kHz
stereo PCM16LE pages for playback, waveforms, and analysis.

One low-rate packet can produce many output pages. The resampler fills
one 2,048-frame page (8 KiB) per call and resumes at the same position
in the input on the next call. Decoder scratch and page buffers use
fallible reservations. A `Clip` retains published pages for playback
and seeking, so its memory use still grows with decoded duration.

The AAC decoder retains encoder priming and trailing padding. In particular,
MP4 edit lists can put the first audible sample at a different timestamp in
other players. WaveGraph's waveform and analysis use its decoded PCM timeline.

`Load::open_with_events` delivers one `LoadEvent::Metadata` before the first
PCM page of every successfully opened file. Its `TrackMetadata` contains the
display title, artist, album, and optional embedded cover. `title_from_filename`
is true whenever the loader supplies the filename stem, even if other tags
are present. Hosts can forward the message and decode the image independently
of playback. Enable the host crate's `media` feature to use the same API
through `wavegraph::media`.

The loader keeps at most 192 KiB per display string and 16 MiB of
encoded artwork. It skips optional fields that cannot be stored,
preserving the filename or an earlier tag as a fallback.

`SongLibrary::open` indexes a directory selected by the application. Each
`LibraryEntry` carries normalized metadata and can create a `TrackSource`.
The source retains the open directory handle, including when a GUI row is
dragged to a deck or a remote client selects a recording later. Scans skip
symlinks and special files. Opening a selection checks the resulting file
handle before probing tags or decoding audio. Call `SongLibrary::from_dir`
to supply an existing `cap_std::fs::Dir`.

`TrackSource::local` accepts an explicit local file selection. For remote
clients, the DSP host resolves a catalog ID to a `LibraryEntry` and opens
that entry's source. The [player guide](https://github.com/wavegraph-audio/wavegraph/blob/main/wavegraph/src/guide/player.md)
shows the command-line workflow.

### MIDI files and master recording

The `midi` feature adds `midi::Performance`, a single part with ordered
note and controller events timed from the file's tempo map. The `record`
feature adds a stereo Q23 input tap and a 24-bit PCM WAV writer on Unix
and Windows. Pass a `record::Recordings` directory and the master rate
to `record::Recorder::<128>::new`. Submit each accepted master block once
to the returned tap. Start a take on a control worker and call
`Take::finish` there to drain the queue and finalize the WAV.

With `midi,record,wav`, `Exports::open` accepts independent audio, MIDI,
and recording directories. Only the recording handle can create a file.
Every `Exports::scan` enumerates the original handles into a fresh
`SongLibrary`. MIDI and recorded rows follow the audio rows, preserving
the audio catalog's order. A client sees IDs and relative display names.

## Mounted libraries

`Library<S>` binds a storage backend to a mount generation. `Storage::entry`
enumerates from index zero, `metadata` returns the backend's display fields,
and `Library::select` checks the generation before asking storage for a recording.
A backend can lend name and tag slices, or return a sector cursor. A card change
or rescan gets a fresh generation so a queued selection cannot play a different song.
`AnalysisStorage` adds `library.analysis(index)` for backends with analysis files.

| Media feature | Available operations | Runtime |
| --- | --- | --- |
| Default | Mount, enumerate, read backend metadata and select a recording | `core` |
| `anlz` | Stream rekordbox DAT, EXT and 2EX with a caller-owned buffer and refill callback | `core` |
| `onelibrary` | Import normalized rows or a portable snapshot, browse ordered playlists, resolve metadata and open audio or analysis through an application-supplied file opener | `alloc` |
| `onelibrary-db` | Read a native `exportLibrary.db` and its committed WAL through SQLCipher | `std` on Unix and Windows |
| `rbox` | Match vendor ANLZ files and read or atomically replace WaveGraph peak/tempo sidecars | Desktop decoder |

Call `SongLibrary::open_with_key` or `from_dir_with_key` to open a OneLibrary
volume with an application-supplied database passphrase. A readable catalog
defines membership, including when the catalog is empty. Its title, artist and
album fill the browser, deck and remote metadata. File tags fill gaps. The
original content IDs and ordered playlists remain accessible through
`SongLibrary::onelibrary`. A missing or unreadable database falls back to audio
discovery throughout the chosen root. `notice()` explains an unreadable database.
Applications that require a catalog can use `onelibrary::read_export` directly.
SQLCipher reads a private copy of the database and WAL. Library browsing and
playback leave the vendor files untouched.

`with_analysis_files()` attaches analysis to a directory mount. A catalog row
selects its named ANLZ set. Folder discovery can also match a unique set by the
recording's device-relative path in `PPTH`. Each companion must name that same
recording. `RekordboxAnalysis::read` streams its grid or waveform, including
individual beats in variable-tempo grids. Embedded callers can feed
`anlz::read` from an SD sector using the same record definitions.

With `rbox`, `AnalysisFiles::open_hot_cues()` returns eight millisecond
positions and a `HotCueFile` for editing individual slots. An exported track
uses its matched ANLZ files. A local track gets a separate `.wg-cues` sidecar
on its first edit. An edit rechecks the recording and its `PPTH`, preserves
unrelated records, and atomically replaces each changed file. Cooperating
writers use a `.wg-lock` sibling to serialize changes. Keep this I/O on a
file worker. Browsing and reading cues require only read access.

To prepare a OneLibrary index for firmware, set `WAVEGRAPH_ONELIBRARY_KEY`
for an encrypted export and run the example. Supply the result to
`OneLibrary::from_snapshot`, then `mount` it with the card's file opener.
The JSON snapshot is WaveGraph's portable index. Native OneLibrary database
access uses the desktop SQLCipher adapter.

```sh
cargo run -p wavegraph-media --features onelibrary-db --example onelibrary_snapshot -- /Volumes/MUSIC > tracks.json
```

rekordbox supports both OneLibrary and the legacy `export.pdb` catalog on a
device. Players choose a supported catalog. ANLZ files hold track analysis
referenced by the catalog. WaveGraph imports the OneLibrary catalog and can
browse plain audio folders on legacy exports. [rekordbox FAQ](https://rekordbox.com/en/support/faq/onelibrary-7/) · [ANLZ format](https://djl-analysis.deepsymmetry.org/rekordbox-export-analysis/anlz.html)

See the [crate documentation](https://docs.rs/wavegraph-media/).

## Tempo analysis

`tempo::TempoDetector` estimates the predominant pulse between 60 and 200 BPM.
Supply the sample rate of the decoded stereo PCM16LE stream. The first estimate
can appear after six seconds of audio. It updates during analysis and at EOF.
An estimate belongs to the recording and can be shared by decks playing it at
different positions. A break with strong alternating accents can still suggest
half or double its intended tempo.

`first_transient_frame()` supplies a stable cue point on the same PCM frame
clock. It looks for a short rise above the background in either channel and
uses eight milliseconds of lookahead to locate the leading edge of that attack.
Quiet noise and codec pre-echo below the attack threshold are skipped. The
cue can arrive before the first BPM estimate. A recording with a pickup
can place this cue before the first musical downbeat.

## Key analysis

`key::KeyDetector` estimates one predominant major or minor key for the
recording. It accepts the same 8–192 kHz stereo PCM16LE stream as the tempo
detector. The first estimate needs eight tonal windows, about 1.7 seconds
of pitched audio at 44.1 kHz. Estimates update as more music arrives.
`finish()` scores the full recording. Weak or ambiguous evidence can return
`None`, including at EOF.

The detector takes local spectral peaks from both channels, folds them across
octaves, and estimates tuning in thirds of a semitone. It gives the bass a
separate vote for the tonic and uses quieter chord tones to distinguish major
and minor. Each instance has fixed inline storage and a const constructor
for caller-owned storage on embedded targets. A completed window runs a
512-point transform during that cursor step.

`Key::tonic()` and `Key::mode()` retain the musical result. `Key::camelot()`
returns a static label such as `8A` for A minor or `8B` for C major.
`Key::traditional()` labels the same keys `Am` and `C`.
The desktop decoder can analyze local MP3s from the command line.

```sh
cargo run --release -p wavegraph-media --features mp3 --example detect_key -- track.mp3
```

## Feeding an analyzer

`cursor::AnalysisCursor::step` feeds either detector from three sources.

| PCM source | Storage | Read behavior |
| --- | --- | --- |
| `Clip::cursor()` (`std`) | Immutable, shared decoder pages | Borrows a page in place and yields if the decoder has yet to publish the next one. |
| `Vec<Frame>` (`alloc`) | A fully decoded track | Moves the buffer into the cursor and borrows a slice on each step. |
| `DecoderBlocks` (core only) | One caller-owned output block | Refills from a sequential decoder after the previous block has been consumed. |

For an FM-2 idle task, keep the detector, cursor, and analysis decoder alive
between wakes. Give that decoder its own file position on microSD. It can open
the track a second time and decode sequentially while playback owns its own
decoder. The task can consume, for example, 128 PCM frames per wake even if
one codec packet produces 1,152 frames. The cursor retains the unread tail.
Use `Pending` to yield while an SD request is outstanding or playback needs the
bus. The frame budget bounds detector input. The driver and codec must also
bound their own work per refill.

## License

The Rust code is licensed under either of

- [Apache License, Version 2.0][apache]
- [MIT License][mit]

at your option.

The [audio codecs](https://github.com/wavegraph-audio/wavegraph/tree/main/codecs#license) use the
Mozilla Public License 2.0.

### Contribution

Unless you explicitly state otherwise, you license any contribution you
intentionally submit for inclusion in this work (as defined in the Apache-2.0
license) under both licenses above, without additional terms or conditions.

[crate-badge]: https://img.shields.io/crates/v/wavegraph-media?logo=rust
[crate]: https://crates.io/crates/wavegraph-media
[docs-badge]: https://docs.rs/wavegraph-media/badge.svg
[docs]: https://docs.rs/wavegraph-media/
[ci-badge]: https://github.com/wavegraph-audio/wavegraph/actions/workflows/wavegraph-media.yml/badge.svg?branch=main&event=push
[ci]: https://github.com/wavegraph-audio/wavegraph/actions/workflows/wavegraph-media.yml
[chat-image]: https://img.shields.io/badge/discord-join_chat-blue.svg
[chat-link]: https://discord.gg/bq8NYQWzm5
[apache]: https://github.com/wavegraph-audio/wavegraph/blob/main/wavegraph-media/LICENSE-APACHE
[mit]: https://github.com/wavegraph-audio/wavegraph/blob/main/wavegraph-media/LICENSE-MIT
