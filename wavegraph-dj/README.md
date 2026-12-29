# WaveGraph DJ

[![crates.io][crate-badge]][crate]
[![docs.rs][docs-badge]][docs]
[![Build status][ci-badge]][ci]
[![Project Chat][chat-image]][chat-link]

A single-window desktop DJ player with deck A on the left, deck B on the
right, and the track library underneath. Between the decks, A’s waveform
scrolls directly above B’s. The white line marks the current position on
both decks. The two seconds to its right show what is coming up, so kicks
that will hit together line up vertically.

Both decks use the same waveform colors. Bass is warm red, midrange is
green, and treble is ice blue. A hi-hat entering over a kick can change
the color even when the kick still sets the peak height. Use the full-track
overview to spot changes in the arrangement and the scrolling view to line
up individual hits. A deck's **Volume** control scales its scrolling trace
around the centerline. The overview, cue flags, and playhead stay readable
with the channel turned down or the crossfader on the opposite deck.

Install the app from crates.io and open a music folder.

```sh
cargo install --locked wavegraph-dj
wavegraph-dj ~/Music
```

To build from source, use Rust 1.101 or later and run this from the
repository root.

```sh
cargo run --locked -p wavegraph-dj -- ~/Music
```

The path is optional. **Open folder** scans a directory and its subdirectories.
WaveGraph DJ remembers the last folder it opened successfully and reopens it
on the next launch. An explicit folder takes precedence. An individual audio
file on the command line opens for that session only.

On macOS, try the experimental Metal renderer for the two scrolling lanes
with the following command. Use the same release build without the
`waveform-mesh` feature to compare it with the cached images at the same
window size and display scale.

```sh
cargo run --release --locked -p wavegraph-dj --features waveform-mesh -- ~/Music
```

Click the gear beside **Master** to open **Preferences**. Choose a library
folder there, or switch **Key notation** between **Camelot** (e.g. `8A`)
and **Traditional** (e.g. `Am`). Changes take effect immediately and save
automatically. Click **Done**, click the gear, or press Escape to return
to the decks. WaveGraph DJ stores these settings in a per-user
`preferences.toml` file managed by `confy`.

The library shows title, artist, album, source **BPM**, and **Key**.
The filename stem supplies a missing title. BPM and key can come from a
rekordbox export, embedded tags (including ID3 `TBPM` and `TKEY`), or saved
WaveGraph analysis. Loading an untagged track fills its row as the analysis
progresses. Unknown values show a dash.

Click **Title**, **Artist**, **Album**, **BPM**, or **Key** to sort the library.
Click the active header to reverse its arrow. Missing fields stay at the end.
Keys sort in wheel order (`1A`, `1B`, `2A`, `2B`, …), and each of the 24
keys has the same color in the library and on either deck. Sorting keeps the
current track selected. The browse encoder follows the displayed order.

The browser uses `wavegraph_media::SongLibrary`, the same directory-backed
catalog a WaveGraph host can export. Loading a row on either deck keeps its
directory handle through decoding. A music folder scan skips symlinks.

The default build opens MP3, PCM WAV and AIFF, Ogg Vorbis, FLAC, AAC-LC,
and Apple Lossless (ALAC). Both AAC and ALAC can use the same `.m4a` or
`.mp4` extension. AAC-LC also opens as an ADTS stream (`.aac`). Each
format has a [Cargo feature](https://github.com/wavegraph-audio/wavegraph/blob/main/wavegraph-media/README.md). For example,
this builds the player with just MP3 and FLAC.

```sh
cargo run --locked -p wavegraph-dj --no-default-features --features mp3,flac -- ~/Music
```

The [Linux build workflow](../.github/workflows/wavegraph-dj.yml) lists
the required ALSA, font and window-system development packages.

With `wavegraph-dj` on your PATH, install the Linux launcher and its icon
from the repository root. Wayland uses the launcher to identify the decks.

```sh
data_dir="${XDG_DATA_HOME:-$HOME/.local/share}"
install -Dm644 wavegraph-dj/assets/icon/wavegraph-dj.svg "$data_dir/icons/hicolor/scalable/apps/org.wavegraph.dj.svg"
install -Dm644 wavegraph-dj/assets/icon/org.wavegraph.dj.desktop "$data_dir/applications/org.wavegraph.dj.desktop"
```

1. Drag an audio file from your file manager or a track from the library onto the
   left deck (A) or right deck (B). You can also select a row and click
   **Load A** or **Load B**. The deck loads paused and cues to the first
   detected transient. An amber line marks that attack on both the overview
   and the scrolling waveform. Until an attack is found, the cue is at zero.
   An embedded cover fills the deck behind its controls. Without
   a readable cover the deck uses its charcoal background.
   The other deck keeps its position and transport state.
2. Click **▶** to play. The button lights in the deck’s color during playback.
   Click it again to stop at the current playhead. The next click resumes from
   that position. Click the full-track overview to seek, even while stopped.
   Press **CUE** while stopped at a new position to set the deck’s main cue.
   A flag marks it on the overview. During playback, **CUE** returns to that
   point and pauses. Hold **CUE** at the marker to audition, then release to
   return. Press **Play** during the audition to keep playing. **Shift+Cue**
   rewinds to the beginning and pauses, keeping the cue. If analysis finds
   the attack after you start playing or move the playhead, it updates only
   the default cue. A cue you set takes precedence, and the amber line stays
   at the original attack. An instant double gets its own copy of the cue.
3. For **instant doubles**, drag the title of a loaded track onto the opposite
   deck. A playing track continues on both decks from the same audio frame.
   A stopped track copies its playhead position. You can then seek or play
   either deck independently.
4. Move either deck’s outer **Tempo** fader down to speed up or up to slow
   down. Its ±8% range changes pitch and tempo together by default. Click
   **Key Lock** below the fader to keep that deck in the recording's original
   key as you change tempo. The button lights in the deck's color while
   locked. The **Pitch** percentage shows the fader position in either mode.
   Key Lock works as soon as the deck has audio to play. Hold Shift while
   dragging for fine adjustment, or double-click to return to the center.
   The BPM display follows the fader. **Elapsed** is the position in the
   recording. **Remain** counts down playback time at the selected speed.
   An approximate duration is marked **≈** until decoding finishes.
5. Drag **Volume** up or down to set a deck’s level. Its stereo VU meter
   reads the channel after effects and volume, before the crossfader.
   Drag the crossfader to blend the decks. The top-bar **Master** knob
   sets the final stereo output level. Double-click a volume knob for 0 dB.

## Deck effects

Each deck has two FX rows before the crossfader. In **Channel FX**, turn
**Filter** left from center to cut highs or right to cut lows. The center
passes the original signal. **Reverb** adds room sound to that deck. Drag
a dial vertically to adjust it, or double-click to restore its default.

In **Beat FX**, select **Echo**, **Flanger**, or **Slicer**, choose a beat
division, set **Depth**, and switch the effect on. In a narrow window,
click the effect name to cycle through the choices. The division sets the
interval between echoes, the length of a flanger sweep cycle, or the
duration of a slicer gate cycle. One beat is a quarter note. At half a
beat, a 120 BPM track echoes every 250 ms while a 100 BPM track on the
other deck echoes every 300 ms. Moving the pitch fader changes the repeat
interval and modulation speed while preserving the first-transient reference.

Each deck takes its beat timing from its loaded track. Echo can start as soon
as analysis finds the BPM. Flanger and Slicer also use the first detected
transient as the start of their cycle. If a track opens with silence, the
first hit opens the slicer gate. Seeking back to the same hit puts the gate
in the same place. A pickup or an opening clap can be that first transient.

You can arm Beat FX during analysis. Channel FX work as soon as the deck
can play. Instant doubles share the track, its BPM and its first-transient
offset. A double copies the playback speed, key lock, fractional sample
position, and buffered stretch audio so the two decks play in phase.
Each deck keeps its own volume and FX settings.

## Hercules DJControl Mix Ultra

Connect the powered-on controller with a USB data cable and open a music folder.
WaveGraph DJ looks for its MIDI ports at startup and while the app is running.
Turn **Browser** to select a track, press **Load** on either deck, then press
**Play**. A second press stops at the current playhead, just like the onscreen
transport. **Cue** and **Shift+Cue** match the onscreen buttons. The Cue LED
lights when the deck is paused at its cue and the Play LED follows playback.
Audio plays through the selected system output.

Each track has **eight hot cues, A–H**. Select **HOT CUE** on the Mix Ultra.
Press an empty pad to mark the current playhead. Press a lit pad to start
playing there, including from pause. **Shift+pad** clears that slot. The
eight pads under each deck overview support the same click and Shift-click
gestures. Their colors match the markers along the bottom of the overview
and scrolling waveform.
The main **Cue** button keeps its own cue point. Both decks share edits when
they load the same recording from the same library.

- Touch the **platter top** to hold the track. Turn it to hear the audio
  scrub forward or backward. Release to resume if the deck was playing.
- Turn the **rim** during playback to push or drag the track into time.
  The bend settles back to the tempo fader setting when the rim stops.
  While paused, the rim makes fine cue-position adjustments. Hold **Shift**
  while turning either surface for faster searching.
- The two **tempo faders** control the onscreen ±8% faders, including their
  center detents and Key Lock behavior. The **channel-volume faders** run
  from silence to 0 dB. The **crossfader** blends A to B with equal gain at
  center. All three mixer faders update the same controls as the mouse.

On macOS, a wired unit appears as **DJControl Mix Ultra** in Audio MIDI
Setup → Window → Show MIDI Studio. The [wired Mac capture][mix-ultra-mac]
shows one MIDI input and one output, with USB vendor/product ID `06f8:b131`.
Use the USB connection on its own for the first test.

To watch raw button and jog-wheel events independently of playback, run the
[standalone MIDI monitor](../wavegraph-controller/README.md#monitor-a-hercules-over-usb).

### Capturing a controller fault

Start WaveGraph DJ from a terminal before plugging in the controller. Move a
working control and an unresponsive one, unplug and reconnect the controller,
then quit the app. Keep the whole log and note which physical controls you
used, on which deck, and roughly when.

```sh
RUST_LOG=warn,wavegraph_dj=info,wavegraph::audio=info,wavegraph_dj::controller=debug \
  cargo run --release --locked -p wavegraph-dj -- ~/Music 2>&1 | tee hercules.log
```

At the default log level, look for the visible input and output port names
and IDs, the input opening, the first incoming packet, the first mapped
control, and the initial LED update. The input and output are selected
independently. Multiple matching endpoints in one direction suspend that
direction until a single match is available. LED feedback requires an open input.

At debug level, `MIDI RX` includes the backend timestamp (`midi_us`), every
byte in hex, and the monitor's decoded label. Releases, unmapped controls,
and SysEx are included. Match the `session` and `packet` on a mapped input
to `dispatching MIDI control`. Its `queue_us` measures the time from the
native callback to UI dispatch. A deck can also report why it ignored a
transport or pad press. `MIDI TX` records each successful LED write.

Backend errors identify the operation and retry delay. WaveGraph DJ recreates
the failed client, backing off from 250 ms to at most two seconds. If a newly
opened input delivers zero packets for five seconds, it is reopened once. An
idle controller may be quiet until you move a control. If the controller sends
repeated MIDI Active Sensing messages, a full second without any further
traffic also triggers a reconnect. To recover a port manually, choose
**WaveGraph DJ > Reconnect MIDI Controller** (Cmd+Option+R on
macOS, Ctrl+Alt+R elsewhere) to reopen both sides while the decks keep playing.
Quit normally to flush the capture and report any log lines dropped under load.

[mix-ultra-mac]: https://community.algoriddim.com/t/hercules-djcontrol-mix-ultra/33012/42

## Playback and analysis

Dropping a track starts the shared `wavegraph-media` loader. The deck becomes playable when
the first page of stereo PCM is ready. The decoder publishes 2,048 frames
at a time on WaveGraph's 44.1 kHz clock and keeps the decoded pages in
memory. Seeking into a decoded page is immediate. If you seek ahead of
the decoder, the deck waits at the requested position and resumes when
those frames arrive. The other deck continues playing.

The audio worker borrows immutable pages for the two stereo samplers in
[decks.wg](src/decks.wg) and sends their mix to `wavegraph::SystemOutput`.
Instant doubles share the growing clip and its analysis, with an independent
transport on each deck. Loading a replacement on one deck keeps the old
decoder running for as long as the other deck still needs that track.

A worker reserved for waveforms reads the same PCM pages and alternates
between tracks. Every 128 stereo frames, it records the lowest and highest
sample and the mean absolute level in each of three bands. The crossover
frequencies are 220 Hz and 2.5 kHz at the 44.1 kHz analysis rate. Measuring
each channel before combining them preserves sounds with opposite polarity
in the left and right channels. The relative band levels set the color.
The scrolling renderer updates only strips that gain samples or enter view.
Unanalyzed time stays blank.

The BPM pass reads those pages with its own cursor on a separate background
worker. Once the estimate is available, each deck displays the playing BPM
at its current pitch setting. Instant doubles share the original estimate.
A short or unpulsed recording can finish with dashes in the BPM display.

The key pass reads the whole recording on the other background worker.
Each deck has a dedicated **KEY** readout on the artist line. A minor
appears as **8A** and C major as **8B**. A pitch
fader adjustment leaves this recording key intact. The estimate can settle
while the deck is paused. Instant doubles share the result, and the key
shows a dash when the tonal evidence is ambiguous and no key was imported.

To add a detector, implement `wavegraph_media::Analyzer` and register its factory
with `AnalysisPool::with_background`. Each pass receives consecutive pages
of interleaved stereo PCM16LE and an end-of-input notification. Keep its
state and publish its component on the clip revision so both decks can use
the result. Background passes share up to two additional workers. A slow
pass can occupy its worker while playback, waveform drawing and decoding
continue.

## Capturing an audio dropout

Watch the dot beside Master while playing. Yellow means a block took at
least 80% of its playback time to render and submit, or the gap between
submissions reached 80% of the output queue's duration. Red means the
output missed frames, the backend reported an xrun, a block missed its
deadline, or a playing deck ran out of decoded audio.

Yellow stays visible for three seconds and red for five. Further events
of the same severity renew the hold. Red takes priority. Click the dot
to dismiss it immediately. New incidents can light it again.

Run the release build from a terminal to save the timestamped diagnostics.

```sh
cargo run --release --locked -p wavegraph-dj -- ~/Music 2>&1 | tee wavegraph-dj.log
```

Share the `opened audio output` line and the warnings around the time you
heard the interruption. Include what you were doing on each deck. The default
`tracing` filter includes these events. Use `RUST_LOG` to override it.

- `audio output dropout` reports device-rate frames padded with silence and
  backend xrun notifications separately. They can describe the same interruption.
  Padding counts start when the callback first consumes queued audio. The
  `device_id` matches the corresponding output-open event.
  Divide `missing_device_frames` by `device_rate_hz` to get the total seconds
  of padding in the reporting window. A backend xrun can occur with zero padding.
- `audio output low headroom` reports the render and submission timing that
  triggered a yellow warning. Compare `max_render_us` with the graph block
  duration and `max_submit_gap_us` with the device queue duration.
- `max_render_us` includes graph rendering, rate conversion and submission.
  `max_submit_gap_us` is the longest interval between rendered blocks and
  `max_device_scan_us` measures time the same worker spent refreshing devices.
  These are maxima over the reporting window. Deck positions are sampled
  when the warning is emitted.
- `deck waiting for decoded audio` identifies the affected deck, the number
  of missing graph-rate frames, and the source position and decoded extent
  at its most recent wait. Seeking ahead of an active decoder can cause this.

## Saved analysis

On the first load, the analysis workers save the final tempo, key, first transient
in decoded frames, waveform peaks, and three band levels per bin alongside the
audio file as `track.mp3.wg-anlz`. On subsequent loads, the workers restore
these results and rebuild the waveform resolutions from the saved finest bins.
Audio playback opens the recording normally. A read-only music folder supports
playback and analysis in memory.

The sidecar uses the ANLZ container with a private `WG03` section. A separate
header checksum lets the browser read BPM and key without loading waveform
bins. Older `WG01` and `WG02` files still supply their saved peaks and musical
metadata. Loading one of these tracks analyzes the PCM for spectral color
and writes the upgraded cache when analysis finishes. The source
size and modification time, analyzer revision, decoded sample rate, peak
resolution, and CRC-32 govern reuse. New data is published by renaming a
completed temporary file in the same directory.

Opening an exported volume uses the shared library's OneLibrary track list
and tags when the database is readable. For encrypted volumes, set
`WAVEGRAPH_ONELIBRARY_KEY` in the environment that launches DJ. The browser
reports a database error when it falls back to the selected folder. A valid
empty catalog displays zero tracks.

The library also opens rekordbox analysis companions. A constant exported
beat grid supplies the source tempo. The library and decks then prefer
OneLibrary metadata, embedded file tags, and native analysis in that order
for each missing field. Variable-tempo grids remain available beat by beat
through the media API. The first transient remains the onset measured from
the audio.

Open the **root of a rekordbox USB export** to import and edit its hot cues.
OneLibrary selects the track’s ANLZ companions. The extended cue list in
`.EXT` holds A–H, and the legacy `.DAT` carries A–C. Edits update the
applicable lists on the volume. A saved hot loop can be triggered at its
start. Its loop boundaries, color, and comment survive edits to other pads.
The desktop rekordbox collection is separate from the USB export.

For an ordinary audio file, edits travel with `track.mp3.wg-cues` beside the
recording. With a legacy `.DAT` alone, this sidecar supplies D–H. Cue positions
use milliseconds in the source track at its original speed. Cue saves run
independently of the waveform cache and audio output. If an edit cannot be
saved, the deck displays the error and restores the previously saved pad.

## License

The Rust code is licensed under either of

- [Apache License, Version 2.0][apache]
- [MIT License][mit]

at your option.

The [audio codecs](https://github.com/wavegraph-audio/wavegraph/tree/main/codecs#license) use the
Mozilla Public License 2.0. See [WaveGraph UI](https://github.com/wavegraph-audio/wavegraph/blob/main/wavegraph-ui/README.md#panel-lettering)
for the panel font credits.

### Contribution

Unless you explicitly state otherwise, you license any contribution you
intentionally submit for inclusion in this work (as defined in the Apache-2.0
license) under both licenses above, without additional terms or conditions.

[crate-badge]: https://img.shields.io/crates/v/wavegraph-dj?logo=rust
[crate]: https://crates.io/crates/wavegraph-dj
[docs-badge]: https://docs.rs/wavegraph-dj/badge.svg
[docs]: https://docs.rs/wavegraph-dj/
[ci-badge]: https://github.com/wavegraph-audio/wavegraph/actions/workflows/wavegraph-dj.yml/badge.svg?branch=main&event=push
[ci]: https://github.com/wavegraph-audio/wavegraph/actions/workflows/wavegraph-dj.yml
[chat-image]: https://img.shields.io/badge/discord-join_chat-blue.svg
[chat-link]: https://discord.gg/bq8NYQWzm5
[apache]: https://github.com/wavegraph-audio/wavegraph/blob/main/wavegraph-fm1/LICENSE-APACHE
[mit]: https://github.com/wavegraph-audio/wavegraph/blob/main/wavegraph-fm1/LICENSE-MIT
