# WG-338

[![crates.io][crate-badge]][crate]
[![Controls guide][docs-badge]][docs]
[![Build status][ci-badge]][ci]
[![Project Chat][chat-image]][chat-link]

Play two 303 bass lines and six-voice 808 and 909 drum kits in a single
window. The rack starts with the [3389 patch](../wavegraph/patches/3389.wg) at
122 BPM with the transport stopped at 1.1.1. Choose starting patterns, then
press Space or click the green Play key. The red Record key beside it captures
scenes, individual pattern launches, and 303 knob movements. Click **SONG** in the top bar to see the recorded sequence.
The master oscilloscope shows about 23 ms of the stereo mix summed to mono.
The adjacent L/R meters show
the two output channels independently. Each instrument also has its own scope
directly below its level meter. Both tap the channel after its inserts and
before its volume fader, so you can see a bass line or drum hit with its
fader all the way down.

Each silver 303 has Tune, Cutoff, Resonance, Env Mod, Decay and Accent
across the top. Beside the pitch keyboard, the three-position Muffler shapes
peaks before the OVERDRIVE stage. Sixteen round red LEDs show the input
level. The scope traces are red and rose on the two bass lines, amber on the
808 and orange on the 909. On the 808, four groups of colored keys sit on a
charcoal panel. The 909 uses orange indicators on ivory.

The seven numbered keys below each 303 name recall its FM-1 factory sounds.
The selected key lights, and the label shows the program name. Each recall
loads the voice, both inserts, echo send and gates, and slicer for that channel.
Pump Panel uses its hard saturator here. The FM-1 also has a dedicated parallel stereo return.
With a bass track selected, **P** recalls the next sound and **Shift+P** recalls
the previous one.

Under **LEVELS**, drag the fader beside a drum name to mix that voice. The left end
mutes it, the center tick is unity, and the right end adds nearly 6 dB.
The channel fader to the right sets the level of the whole kit.

Resize the window to zoom the entire rack. Knobs stay round, steps keep
their proportions, and the vector artwork is drawn at the display's
resolution. In a tall window the master waveform grows into the extra
height. Each pattern bank and mixer fills its instrument's row. The fader,
meter, and two sends share the available width of the mixer. The transport
and master effects stay at the top and bottom of the window.

The 808 and 909 start at the same height, with more space than either 303.
Drag the grip below an open instrument to trade height with the next open
instrument. Each faceplate zooms inside its frame. To fold one, drag the
grip past its playable minimum by one gutter width, or click the triangle
at the left of its faceplate. Pulling the grip back before releasing
undoes the fold. The folded strip keeps its knobs, pattern bank, and running
step overview. Its pattern bank keeps the step counter. All four track effects
shelves start folded. Click **FX** to open or close one shelf. The channel
mixers and master effects stay visible, and resizing preserves your folds.

The 909's four knobs tune the kick and set the kick, snare, and clap tails
independently. Center **BD TUNE** for the factory kick pitch of 49.5 Hz.

## Mixer and effects

| Location | Controls |
| --- | --- |
| Right of each instrument | A short level fader sits above the reverb and delay send knobs. The ON button mutes the channel and both post-fader sends while its clip continues and existing tails ring out. |
| Under each instrument | Two serial inserts, beat clock, flanger, pattern filter, and slicer. Click a slot's arrows to select a device and its ON button to bypass it. |
| Along the bottom of each open effects shelf | Three sixteen-step rows gate the echo send, trigger the filter, and open the slicer. The filter offers eight factory rhythms with accented triggers. |
| Master bus along the bottom | Reverb, delay, three-band EQ, stereo-linked compression, limiter ceiling, gain reduction, and stereo output level. |

Both 303s start with **Sidechain** keyed by **909 kick**, at 75% depth and
a 180 Hz crossover. Find it in TB-303 A's second insert and TB-303 B's
first insert. On pattern 01, turn A’s **Depth** down to 0% and back to 75% to
hear the low bass dip on each kick with the same makeup gain. The upper line
mostly plays between kicks. Each slot can also key from its own signal, the
808 kick or either full kit. The detector taps each kit before its channel fader.

Drag knobs vertically. Hold Shift for fine adjustment. On a stepped
control, click the arrows to change the value. Delay divisions count
quarter-note beats, so **3/4** gives a dotted eighth. **FREE** keeps the
delay time fixed as the tempo changes. Each channel's echo gate feeds the shared
delay. Click **ECHO OPEN** to close the gate and let the repeats ring out.
Mixer and effect edits are included when you save a project.

## Pattern banks

Each instrument has a two-row grid of sixteen numbered buttons on the right.
The filled highlight marks the sounding pattern and an underline marks a queued
one. With the transport stopped, the highlight follows the pattern open for editing.
All four start on **1 · Acid Groove**. Before the first Play, a selection opens
for editing and will sound on the first downbeat. While playing, choose a
number to queue that clip for the next bar. The changed instrument starts at
its own bar one while the other three keep their place. Choose a different
number to replace the queued clip, or the sounding number to cancel. While paused, a selection
opens for editing immediately. Use the **BAR** arrows at the left of each
303's **EDIT STEP** header or inside either drum machine's pattern bank to
edit another bar. Resuming
keeps queued launches on the next bar. Restarting plays the selected clips
together from their first step.

To make a variation, click **DUPLICATE** above the numbered keys, then click
the destination slot. The copy includes the original MIDI timing, note and
slide edits, and loop length. **UNDO** restores the slot you last overwrote.

The red **STEPS** counter at the right edge of each bank sets where the displayed pattern
loops, from 1 to 64 sixteenth notes. Click the digits and type, or use the
stacked buttons to change one step at a time. Shift-click changes 16 steps.
Shortening a loop keeps later notes and slides available when you extend it.
A playing track shortened behind its playhead wraps on its next sixteenth.
The other tracks keep time independently, and queued clips still launch on
the shared bar boundary.

Set **SHUFFLE %** beside tempo and enable **SHUFFLE** on each instrument
that should swing. At 0%, the sixteenths are evenly spaced. At 100%, the
second sixteenth of each pair lands two thirds of the way through the eighth.
Try a straight 909 kick with shuffled sixteenth-note hats on the 808.
Adjustments take effect on the next eighth. Scenes and song automation follow
the transport as usual, including when an odd-length pattern wraps. Projects
save the amount and the four switches, and WAV export uses the same timing as
playback. Older projects open with straight timing.

Hold **Alt** (**Option** on macOS) and use the physical row for an instrument
to launch slots 1 through 8. Add **Shift** for slots 9 through 16.

| Instrument | Keys for patterns 1–8 |
| --- | --- |
| TB-303 A | `1 2 3 4 5 6 7 8` |
| TB-303 B | `Q W E R T Y U I` |
| TR-808 | `A S D F G H J K` |
| TR-909 | `Z X C V B N M ,` |

For example, **Alt+S** selects 808 pattern 2 and **Alt+Shift+S** selects
pattern 10. The four keyboard rows come from ReBirth. [ReBirth RB-338 Operation Manual, pp. 223–224](https://www.deepsonic.ch/deep/docs_manuals/propellerhead_rebirth_rb338_v2.01_manual.pdf#page=224)

| Slot | FM-1 pattern | Bars |
| --- | --- | ---: |
| 1 | Acid Groove | 4 |
| 2 | Undertow | 2 |
| 3 | Jack Track | 1 |
| 4 | Negative Space | 2 |
| 5 | Acid Trip – Pulse | 1 |
| 6 | Acid Trip – Full Kit | 1 |
| 7 | Acid Trip – Break | 2 |
| 8 | Devil Fish | 1 |
| 9 | Cold Start | 1 |
| 10 | Fourth Floor | 1 |
| 11 | Half Step | 1 |
| 12 | Snare Pressure | 1 |
| 13 | Ride In | 1 |
| 14 | Side Street | 1 |
| 15 | Back Room | 1 |
| 16 | Last Train | 1 |

The rack and the FM-1 use the same low and high 303, 808 and 909 MIDI clips. The
editor shows one bar at a time. Edits stay with their instrument, slot and
bar for the session, including when you switch away and come back.
Slots 5–13 include parts from **Acid Trip** and **Devil Fish** by verytired. The source
notes and MIT notice accompany the factory clips. Run `wg338 --pattern-credits`
to read the notice in the built application. [Factory MIDI sources](../wavegraph-patterns/midi/)

## Patterns, songs, and scenes

The scene launcher and lane enables sit above the selected-step inspector.
The inspector stays directly above the first 303 as the rack resizes.
Scenes **A–D** remember each lane's selected clip and sequencer enable.
Click **STORE**, then a scene letter to save the current combination. Click
a letter on its own to launch the scene on the next bar. Shift-click also
stores a scene. Unchanged lanes keep their place in their
own clips. The lane buttons mute the sequencers without changing mixer levels.

Click the red **REC** key beside Play to open the song sequence and record a
performance. Recording starts or resumes the transport and captures the next
downbeat. The take stores the scenes and individual instrument patterns
that actually launch. Each instrument keeps its last request for a downbeat.
Moving a 303 control records that instrument's native setting at 32 ticks per
quarter note, including fine adjustments between MIDI values. Click **REC**
again to finish, or let the take fill its 32 bars.
The opening clip and mute combination is preserved even when it differs from
all four stored scenes.

Click **SONG** in the top bar to inspect the take eight bars at a time. The
arrows page through longer takes. A letter marks a scene launch, a dash holds
the previous bar, and an asterisk marks a custom opening combination.
Small marks under a bar identify individual instrument launches. Click the
bar to show four slot controls beside the project keys. Use a lane's minus
or plus to change that launch, or click its readout to return to **HOLD**.
The other instruments and their automation keep their take. Click the same
bar again to close its controls.
Song plays through once by default. With **LOOP** lit, **START** and **END**
set the first and last bars to repeat.
Set both to the same number to repeat one bar. Click a display to type a
bar number, or use its stacked plus and minus keys. Turn **LOOP** off to
continue through the end of the take and stop. These controls leave the
recorded bars intact.

WG-338 project files and WAV export include the recorded instrument events.
The FM-1 bank transfer carries the shared scene take and pattern grids.

A live scene launch overrides the current bar. On a loop jump, each
instrument returns to the scene and phrase position that belong to that bar.
Choose **PATTERN** on the switch above the transport to play the
four instruments' selected patterns independently. Switching to Pattern
during recording leaves **REC** lit. Press it again to finish the take.

## Project files and loop export

Click **SAVE**, type a path, and press Enter to write a `.wg338` project.
The next Save writes to that file. Shift-click Save to choose a new name.
**OPEN** accepts a path, and you can also drop a project on the rack. Open
restores the instruments, mixer, effects, patterns, scenes, take, tempo, and
locators with the transport stopped. Each project carries its original
timed clips, including MIDI events between sixteenth notes. Duplicate, Undo,
Save, and Open preserve each drum voice's replacement hits and rests. Restoring
a voice in a duplicate brings back the timing from the clip you copied.

Set **START** and **END** to the first and last bars you want, choose
**SONG** for the recorded take or **PATTERN** for the current rack, and
click **EXPORT WAV**. The file is stereo, 24-bit PCM at 44.1 kHz. Export
renders from bar one to pick up earlier notes and effect tails, and writes
only the selected bars. The Loop switch can stay off.

Ctrl+O, Ctrl+S, Ctrl+Shift+S, and Ctrl+E open, save, save as, and export.
Use Command on macOS. Escape cancels a path entry.

Closing the rack, quitting, or opening another project asks about unsaved edits.
Choose **SAVE** to finish an active take and write the project before continuing,
**DISCARD** to continue with the edits unsaved, or **CANCEL** to keep working.
Canceling the save path or a failed save keeps the current project open.

## Run

Download the archive for your platform from the
[WG-338 releases](https://github.com/wavegraph-audio/wavegraph/releases?q=WG-338).
On Windows, unzip it and run `wg338.exe`. On macOS, choose
`aarch64-apple-darwin` for Apple Silicon or `x86_64-apple-darwin` for
Intel, unzip it and open `WG-338.app`. The Mac bundles are ad-hoc signed
and have no Apple notarization. On x86-64 Linux, extract the tarball and
run `./wg338`. The Linux build uses Ubuntu 24.04.

To build the desktop app from crates.io, run `cargo install --locked wg338`.
Version 0.0.1 is the earlier command-line preview.

From the workspace checkout, run

```sh
cargo run --release --locked -p wg338
```

The desktop application uses the default output device on macOS, Windows and
64-bit Linux. On Debian or Ubuntu install `libasound2-dev` and `pkg-config`
before building. The graphics backend uses Metal, Direct3D 12 or Vulkan.

Cargo builds use the WG-338 icon in the macOS Dock, on the Windows executable
and taskbar, and on X11 windows. On Linux, register the executable with your
application menu so Wayland can find its icon, including when you launch it
from a terminal. From a checkout, run

```sh
cargo run --release --locked -p wg338 -- --install-desktop-entry
```

An installed binary accepts the same flag. It writes a desktop entry pointing
to that executable and a scalable icon under `$XDG_DATA_HOME` (by default
`~/.local/share`). Run it again if you move the executable.

On macOS, to give a local release build a Finder icon as well, run

```sh
cargo build --release --locked -p wg338
wg338/release/bundle-macos.sh target/release/wg338 target/release/WG-338.app
```

To try the editor with silent, clocked DSP, run

```sh
cargo run --release --locked -p wg338 -- --headless-audio
```

With `--timings`, the app reports elapsed time from entry to splash submission,
rack preparation, and the first rack frame. Every 240 presented frames and on clean
exit, it also reports p99 drawable acquisition, CPU draw and submit, and time
from the oldest pending input to submission. Measuring physical display latency
requires compositor feedback or an external measurement.

## Controls

| Gesture | Action |
| --- | --- |
| F11 / Escape | Toggle full screen / leave full screen |
| Space or the green ▶ Ⅱ button | Start playback, pause, or resume at the held position. The button lights when the output accepts playing audio. |
| Shift-Space or Shift-click the transport | Restart all four selected clips at step one |
| Click the red BPM or STEPS digits | Type a value. Enter accepts it, Escape cancels it, and clicking another control commits a valid entry. Tempo accepts 30 to 300 BPM. |
| Click the stacked + / - buttons | Change by 1. Shift changes tempo by 10 BPM or loop length by 16 steps. |
| Drag a knob vertically | Adjust the parameter. Hold Shift for finer adjustments. |
| Drag the channel fader | Adjust that track's level and both post-fader sends together. |
| Click a 303's numbered preset key | Recall that factory sound. P and Shift+P step through sounds on the selected 303. |
| Click SAW / SQR | Switch that 303's oscillator waveform |
| Click MUFFLER OFF / 1 / 2 | Bypass, round the strongest peaks, or catch more of each accent before OVERDRIVE |
| Click or drag along a 303's numbered steps | Choose the step to edit |
| Press a 303 pitch key | Write that pitch into the selected step |
| Press Rest, Accent or Slide | Edit the selected step on that 303 |
| Click or drag across a drum lane | Paint hits from an empty cell or erase from an occupied cell |
| Tab / Shift-Tab, Left / Right | Select an instrument and a step |
| Up / Down | Transpose a bass step by a semitone, or select a drum lane. Shift transposes by an octave. |
| Enter or Delete | Toggle or clear the selected note or hit |
| Shift+Delete or Shift+Backspace | Restore the selected drum voice's original hits and timing at this step |
| Shift-click or A | Change accent on a 303 or 808 step. On the 808, a brighter amber LED marks an accented hit. |
| S | Slide into the following 303 step when it has a note, including from the loop's last step to its first |

Relaunching loads the factory rack. Open a saved project to resume an edit.

To build a bass line, choose a numbered step and press a pitch key. Use the
octave buttons to reach pitches outside the displayed octave. The Accent
button marks an individual note. The Accent knob sets how strongly the synth
responds to all accented notes on that bass line.

Some factory clips automate the 303 knobs. Moving a knob takes over that
parameter for the current clip, including its repeats. The other automation
lanes keep playing. A pause preserves the override. Changing clips or
restarting playback releases it.

## Architecture

The first native window paints the WaveGraph wordmark and boot waveform with
the WG-338 version. The build embeds 1× and 2× artwork as runs of pixels so
the lettering stays sharp on Retina displays. After the window submits its
first paint, the audio host and GPU renderer initialize
in parallel. The rack window opens as soon as setup is complete and the splash
has been visible for one second. The first rack frame dismisses the splash.

The window uses `Host::start_with_pattern_banks` to start the
[WaveGraph host](../wavegraph/README.md) and obtain an in-process editor.
The host keeps the audio stream open while the sequencer is stopped. Its DSP
thread applies edits and transport commands in order at the next block it
renders. For each frame, the window reads one snapshot of the latest PCM
block accepted by the output. The transport lamp, playhead, pattern lights
and meters all use that snapshot. Device buffering can put them ahead of the
speakers.

The panel draws with a Vello GPU backend for [wavegraph-ui](../wavegraph-ui/).
The renderer retains each instrument's paths and lettering and caches the
static rack in a GPU texture. A proportional window resize scales that image
in one draw. When the master bus changes shape or a divider moves, the GPU
samples each instrument's rectangle from the same texture and the renderer
redraws responsive groups whose dimensions changed. Each device group's cached
pixels include its parameter readouts, so the compact mixer strips can reuse
their artwork when they move. Once the drag settles,
the renderer draws the vectors at the final pixel resolution. A pattern edit
refreshes the affected instruments and reuses the other faceplates. A second
GPU texture holds the rack with its knob pointers, faders, and readouts
during playback. A stopped rack can present an isolated edit directly from
the backdrop.
When a value changes, the renderer restores that area's background and
draws its new value. Playback adds the playhead, meters, and five scope
traces to the finished rack. Each scope has
its own rising-edge trigger and retains the minimum and maximum sample in
each pixel column. A GPU shader draws all five traces over the Vello rack.
It measures the distance to nearby waveform segments in screen pixels so
steep attacks keep their width and their joins stay smooth. Where several
samples share a pixel, it fills the band between their peaks.
The small displays use fixed vertical magnification (4× for bass, 2× for
drums). The meters retain their 48 dB scale.
After a pause, the scopes and meters follow the instrument and effect tails.
The window sleeps once they settle below display resolution for one echo
interval. An idle window uses the host's Tokio runtime to wake on a transport
change or a visible signal. Silent blocks leave it asleep.

### Audio and display timing

Mixxx tracks the interval from the audio callback to the DAC and calculates
which sample its waveform should show at the next vertical refresh. Godot
similarly accounts for time since the last mix and output latency when driving
visuals from music. A next step for WG-338 is to timestamp output blocks with
CPAL's predicted playback time, then choose the transport state that will be
audible when the frame appears. Keeping recent block positions would preserve
step, pause and clip-launch boundaries. [Mixxx implementation](https://github.com/mixxxdj/mixxx/blob/b4c56cd08cabbdab3662178ce5eac29dcd35ee02/src/waveform/visualplayposition.cpp) · [Godot audio synchronization](https://docs.godotengine.org/en/stable/tutorials/audio/sync_with_audio.html) · [CPAL output timestamps](https://docs.rs/cpal/0.18.2/cpal/struct.OutputStreamTimestamp.html)

The rack requests one frame of presentation latency and acquires its drawable
before sampling the audio state. A deeper GPU queue can help meet refresh
deadlines while increasing visual latency, a tradeoff also exposed by mpv.
Presentation feedback, where available, can measure the gap between GPU
submission and display. [mpv swapchain depth](https://mpv.io/manual/master/#options-swapchain-depth) · [Vulkan presentation timing](https://docs.vulkan.org/refpages/latest/refpages/source/VK_EXT_present_timing.html)

## Synchronize with an FM-1

Connect an FM-1 running WaveGraph firmware with bank sync support by USB.
Back up the FM-1 before installing new firmware. Installation restores
the factory bank. This version can receive edits from the eight-slot firmware
when its original eight clips per instrument match. Sending requires the
same sixteen-slot factory bank on both devices. The FM-1 bank format transfers
notes and slides within its factory bars. Custom loop lengths and steps added
beyond those bars are local to the desktop session.

**Receive from FM-1** loads the device's last saved sequence bank into
WG-338. Save on the FM-1 first to include hardware edits. **Send to FM-1**
replaces the two bass banks, the 808 bank, the 909 bank and all four scenes
on the device. Stop the FM-1 and save pending edits before sending. The
remaining instrument banks stay on the FM-1.

Each scene stores a clip selection and a sequencer enable for each of the
four lanes. Click a scene to launch it on the next bar, or shift-click to
store the current combination. The lane buttons enable and mute sequencer
lanes. Receiving also carries the FM-1's complete recorded take, including
its opening scene and up to 32 bars of launches and holds. WG-338 can replay
that take or record a replacement; Send returns the received or newly recorded
take to the FM-1. A fresh desktop session without a take preserves the device's
take. Finish recording before transferring a bank. Individual arrangement
bar editing remains available on the FM-1.

The bank sync buttons appear when an FM-1 connects and disappear when it
disconnects. WG-338 checks for the device in the background and opens its
MIDI ports when a transfer starts. Set `WG338_FM1_PORT` to a name that
uniquely matches its MIDI input and output to select the ports explicitly.

## Releases

Each desktop release includes a GitHub build attestation for the four
archives, the four executables inside them, and `SHA256SUMS`. Download the
Sigstore bundle alongside the archive. To check an Apple Silicon download,
set `version` to the release version and `repo` to the repository that
built it. Builds made before the transfer use `fm1-rust/wavegraph`.

```sh
version=0.2.0
repo=wavegraph-audio/wavegraph
gh attestation verify "wg338-$version-aarch64-apple-darwin.zip" \
  --bundle "wg338-$version.sigstore.json" \
  --repo "$repo" \
  --signer-workflow "$repo/.github/workflows/release-wg338.yml" \
  --source-ref "refs/tags/wg338/v$version"
```

The same command accepts an extracted executable, such as `wg338.exe` or
`WG-338.app/Contents/MacOS/wg338`.

On crates.io, configure the `wg338` trusted publisher for
`wavegraph-audio/wavegraph`, workflow `release-wg338.yml`, environment `publish`.
Publish new versions of the rack's dependencies in dependency order. Cargo
resolves the source package against crates.io, so wait for each prerequisite
to appear there before tagging its dependents.

For a desktop release, update the version in `wg338/Cargo.toml` and the
workspace lockfile, and add a matching section to `wg338/CHANGELOG.md`.
Push a tag matching the package version, such as `wg338/v0.2.0`.
The **Release WG-338** workflow runs the tests and the archived executables
on Windows x64, Linux x64 and Intel macOS. The Intel Mac also cross-compiles
the Apple Silicon app and its test binary. It checks the Mach-O architecture
and code signature of each Mac app after unzipping it. Running the Apple
Silicon build requires an Apple Silicon Mac.
On a release tag, the workflow verifies the source package against crates.io
and publishes it as soon as that check passes. In parallel, it builds the
binaries and verifies their attestations against the workflow, tag and source
commit before publishing the GitHub release.
The GitHub release includes the archives, checksums and Sigstore bundle.
The workflow downloads the public assets and checks them against the signed
checksums. **Run workflow** on a branch builds the archives and verifies
the source package ahead of tagging.

Workspace and packaged builds compile the rack's four banks from the editable
MIDI files in `wavegraph-patterns`. USB sync uses the fingerprint of the full
FM-1 factory image, including its six additional banks.

The desktop splash uses exports of the [project wordmark](../assets/wavegraph-wordmark.svg).
After editing the SVG, run `assets/render.sh` from the repository root with
Inkscape and ImageMagick. Ordinary builds use the packaged artwork.

## License

The Rust code is licensed under either of

- [Apache License, Version 2.0][apache]
- [MIT License][mit]

at your option.

The embedded Ubuntu Light typeface from `epaint_default_fonts` is distributed
under the [Ubuntu Font Licence 1.0](https://github.com/wavegraph-audio/wavegraph/blob/main/wg338/Ubuntu-FONT-LICENSE.txt).

The transport title uses outlines of Matt McInerney’s Orbitron Medium and Bold.
The TB-303 and Bass Line lettering on both faceplates uses the FM-1's Orbitron Bold.
[Font source and license](https://github.com/theleagueof/orbitron/tree/13e6a5222aa6818d81c9acd27edd701a2d744152)

The desktop archives include both font notices in `Font-LICENSES.txt`. A standalone
or Cargo-installed binary prints the same notices with `wg338 --font-licenses`.

### Contribution

Unless you explicitly state otherwise, you license any contribution you
intentionally submit for inclusion in this work (as defined in the Apache-2.0
license) under both licenses above, without additional terms or conditions.

[crate-badge]: https://img.shields.io/crates/v/wg338?logo=rust
[crate]: https://crates.io/crates/wg338
[docs-badge]: https://img.shields.io/badge/docs-controls-blue
[docs]: https://github.com/wavegraph-audio/wavegraph/blob/main/wg338/README.md#controls
[ci-badge]: https://github.com/wavegraph-audio/wavegraph/actions/workflows/wg338.yml/badge.svg?branch=main&event=push
[ci]: https://github.com/wavegraph-audio/wavegraph/actions/workflows/wg338.yml
[chat-image]: https://img.shields.io/badge/discord-join_chat-blue.svg
[chat-link]: https://discord.gg/bq8NYQWzm5
[apache]: https://github.com/wavegraph-audio/wavegraph/blob/main/wg338/LICENSE-APACHE
[mit]: https://github.com/wavegraph-audio/wavegraph/blob/main/wg338/LICENSE-MIT
