# WaveGraph VIBEFM

[![Firmware release][firmware-badge]][firmware]
[![Play guide][docs-badge]][docs]
[![Build status][ci-badge]][ci]
[![Project Chat][chat-image]][chat-link]

Start with two 303 bass lines, an 808, and a 909 on a four-channel mixer
and sample-clocked sequencer. Press **PLAY** to hear the factory rack.
Turn **A** to select a channel and **SHIFT+A** to change its instrument.
Each channel can run a TB-303, TR-808, TR-909, Monosynth, Polysynth,
Hoover, Guitar, or SuperSaw. Polysynth, Hoover, Guitar, and SuperSaw
each play six voices per channel. You can load four copies of the same
instrument.

## Play

In the [VIBE FM Playground][playground], open the firmware picker,
choose **+ Load your own .wasm**, and select `wavegraph-vibefm.wasm`.
Click the device to give it keyboard focus. In the [desktop plugin][plugin],
drop `wavegraph-vibefm.zip` onto the window.
The bundle includes the touch manifest for direct fader and dial drags.

The pink title uses a 960 x 640 render reduced to the native 480 x 320
screen. Its short cue comes from the FM-1 renderer. Tap the title to
skip it. The first key, button, or encoder skips it and still works.

| Control | Action |
| --- | --- |
| A | Select channel 1 through 4 on any playing page. |
| SHIFT+A | Browse instruments on this channel. Release SHIFT to load, or press F2 to cancel. |
| Selected channel tab or MENU | Open the instrument picker without holding SHIFT. |
| PLAY / STOP | Start the rack from the beginning or stop playback and silence held notes. The rack starts stopped. |
| F1 OUT | Connect a melodic track to MIDI and CV/gate. A chord sends its lowest recorded pitch or the most recent live key. Press again on that track, or press on a drum track, to disconnect. |
| F2 / K1 / RETURN | Open the selected instrument's sound panel. |
| K2 | Open the selected sound's envelope controls. On a 303, tapping the output scope does the same thing. |
| K3 | Open the arpeggiator. Press again on this page to switch latch on or off. |
| K4 | Open the selected strip's sends. You can also tap MIX, then FX. |
| F3 / K5 | Open the mixer. Encoders 1 through 4 set the four channel levels. Tap a fader to set it or drag it to ride the level. |
| F4 | Mute or unmute the selected channel. Each mixer strip also has its own mute button. The fader setting survives mute. |
| F6 / K6 | Open the selected channel's sequencer. Press again on Polysynth, Hoover, Guitar, or SuperSaw to switch between GRID and NOTES. F5 switches between steps and tools. |
| DATA | Turn to select one of the channel's 16 editable patterns. A playing track switches at the next shared bar. |
| HOME | Open the control guide. Press it from SEQ for sequencer shortcuts. |

### Live controls

Outside SEQ, **K2** opens the 303 envelope display, alternates AMP and
FILTER on Mono, Poly, and SuperSaw, alternates TIMES and LEVELS on
Hoover, or opens Guitar's bend editor. Drum kits keep their sound page.
In SEQ the same three keys still control accent, slide, and undo.

The 303 scope simulates a normal note and three accents using the same
envelope circuit and reference phrase as FM-1. Read filter cutoff,
accent sweep, and VCA level from top to bottom. Turn 1 through 4 or drag
the faders to edit envelope amount, decay, accent, and attack. Tap the
traces to return to the live waveform. No preview notes reach the speakers.

Press **K3**, then **F5**, and hold a chord on a melodic channel. The
arp starts on the first key and follows the rack tempo. Choose ascending,
descending, up/down, played order, or random, from quarters to 32nds
including triplets. Use up to four octaves and set the gate from 1% to
100%. LATCH holds a phrase until the next chord. Turning latch off,
stopping, or leaving the channel clears released notes. The underlying
clip keeps its place through the gaps. The arp plays live pitches and
drives OUT. It runs without sequencer swing or transport phase lock.
NOTES and recording keep the pitches you actually play.

### Strip and master effects

Press **K4**, then turn B or tap a bank. **F5** or the ON/OFF button
bypasses just that bank. **RESET** restores its defaults. Tap **SOLO**
to isolate a channel without changing its mute or level. While solo is
active, F3 shows the solo channel and clears it. K5 always opens MIX.

| Bank | Controls |
| --- | --- |
| LFO | Sine, triangle, saw, or square at 0.1 to 12 Hz. Modulate volume or pan. |
| EQ | Boost or cut low, mid, and high by up to 12 dB. |
| DRIVE | Set drive, mix, level, and the soft-to-hard clipping curve. |
| PHASER | Set speed, depth, feedback, and mix. |
| SEND | Raise room or echo from zero, pan, and trim the strip. Sends follow the channel fader. |
| ECHO | Pick a beat fraction, feedback, return level, and Echo or Spiral. A 3/4 beat echo at 120 BPM lasts 375 ms. |
| ROOM | Adjust decay and return level. |
| BUS EQ | Apply three-band EQ to the dry mix and both returns. |
| GLUE | Adjust threshold, ratio, makeup gain, and limiter ceiling for the stereo mix. |

Gold tabs affect the whole rack. The two shared returns start enabled
with all sends at zero. Mute stops new input and lets the tails decay.
STOP clears both returns. The strip processes EQ, drive, and phaser
before modulation, pan, and trim. The scope taps the dry instrument.
Each strip keeps its settings across swaps. A swap clears its insert
history and leaves the other three strips playing.

### Swap an instrument

Try replacing the second bass line with another 808. On SOUND, MIX, or
SEQ, turn **A** to channel 2. Hold **SHIFT** and turn **A** one click
right. The highlight moves to **TR-808** while **LOADED** stays beside
the 303. Keep turning to browse with the old instrument still playing.
Press **F2 CANCEL** to back out, or release **SHIFT** to load.

For touch, tap the selected numbered tab, then tap an instrument row.
You can also press **MENU** where available, turn **A** or **DATA** to
browse, and press **DATA**, **ENTER**, or **F6 LOAD** to confirm.
**F2 CANCEL** closes either picker. The host reserves **SHIFT+HOME**.

Loading a different instrument cuts that channel's notes and tails.
During playback the new pattern joins at the next shared sixteenth,
in phase with the other channels. The fader and mute stay put. Recording
disarms, the channel's undo clears, and **OUT** disconnects if this
channel was driving it.

Each instrument on each channel has its own sound, 16 patterns, and
selected slot. Switch back to the 303 to pick up your bass line again.
The sound settings last for the session. The patterns can be saved.

### Bass lines

The 303 starts with the low line on channels 1 and 3 and the high line
on channels 2 and 4. Each copy has its own patch. **B** recalls an instrument
preset, including Acid House, Harmony, and Pump Panel. **F5 ROW** steps
through the encoder banks. Touch a control to select its bank. The red
numbers identify the active encoder assignments on the panel.

The top row follows the original Tuning, Cutoff, Resonance, Env Mod,
Decay, and Accent order. Each window shows the sounding value. A red mark
beside a dial follows automation while the pointer shows the stored sound.
Tap the rising ramp or the square pulse to change waveform. Attack,
Overdrive, and Muffler sit beside the BASS OUT scope.
Drag cutoff or resonance to move continuously, or hold **SHIFT** for fine
adjustment. Turning a physical encoder uses the FM-1's native detents.

| Bank | Encoder 1 | Encoder 2 | Encoder 3 | Encoder 4 |
| --- | --- | --- | --- | --- |
| Filter | Cutoff | Resonance | Env Mod | Decay |
| Voice | Tuning | Attack | Accent | Overdrive |
| Switches | Saw / square | Muffler off / I / II | | |

Play the selected bass line with keys, pads, or MIDI. Overlapping notes
slide, and velocities of 100 or higher accent a note. Releasing the latest
note returns to the previous held note. The VIBE octave buttons transpose
the keys.

### Monosynth

On channel 2, hold **SHIFT**, turn **A** three clicks right from the 303,
and release **SHIFT**. Press **PLAY** to hear the high line through a
square wave with slow pulse-width modulation (PWM). Each Monosynth has
its own copy of the low or high pattern bank. Edits to the 303 stay with
the 303.

On **F2 SOUND**, tap a page or cycle through the three with **F5 PAGE**.
Drag a fader or turn its numbered encoder. The green trace on TONE shows
the voice after its amplifier. The envelope pages show the contour being
edited.

| Page | B | 1 | 2 | 3 | 4 |
| --- | --- | --- | --- | --- | --- |
| TONE | Sine, triangle, saw, or square | Cutoff | Filter envelope depth | Shape or PWM amount | PWM rate |
| AMP ENV | Waveform | Attack | Decay | Sustain | Release |
| VCF ENV | Follow amp or independent | Attack | Decay | Sustain | Release |

Turn the square wave's PWM rate to **OFF** to set a fixed pulse width
with **3**. Other waveforms keep their shape control and disable the rate
until you return to square. On **VCF ENV**, **FOLLOW AMP** makes both
pages edit the same amp envelope. Switch back to **INDEPENDENT** to
recover the previous filter contour.

Overlapping keys and sequencer slides change pitch immediately and keep
the envelopes running. Use the 303 for a glide between pitches.
Velocity controls the level of a Monosynth note.

### Polysynth

From a 303, hold **SHIFT**, turn **A** four clicks right, and release
**SHIFT**. On **F2 SOUND**, play up to six keys together. Each pitch gets
its own oscillator, four-pole filter, and two envelopes. The six lamps
beside the scope show the pitches with open gates. Release tails keep
ringing after their lamps go dark. The newest six distinct pitches win.
Release a key to bring back an older key you are still holding.

The three pages use the same encoders as Monosynth. Polysynth starts
with a saw and a longer release. Its patch is independent of Monosynth.

For a one-finger chord, hold **SHIFT** on SOUND and turn **B** one click
left from **POLY**. **MIN11** plays a minor eleventh across all six voices.
Try a C to hear C, E-flat, G, B-flat, D, and F. Turn **SHIFT+B** right one
click to get back to independent keys. You can also tap the mode display
to cycle through POLY, MAJ, MIN, MAJ7, MIN7, 7, and MIN11.

Chord mode harmonizes factory notes, older single-note patterns, and
roots toggled on the grid. **REC** and **NOTES** audition and store the
exact keys you play, including single notes. Turning **SHIFT+B** leaves
these voicings intact. The selected track's sequencer takes over again
when you release the last live key.

### Hoover

From a 303, turn **SHIFT+A** five clicks right and release **SHIFT**.
Play up to six notes. Try a low octave and raise **PITCH ENV** for
a wider sweep. Turn **B** or tap a numbered button to recall DOMINATOR,
FAST HOOVER, WHAT THE, or TWIN PEAK. The six red lamps show open gates.
The chorus spreads the sound across the stereo outputs.

Tap a tab or press **F5 PAGE** to change banks. Drag a fader or use its
numbered encoder. The envelope pages replace the scope with the contour.

| Page | 1 | 2 | 3 | 4 |
| --- | --- | --- | --- | --- |
| MAIN | Cutoff | Pitch envelope | PWM | Chorus |
| ENV TIME | T1 | T2 | T3 | T4 |
| ENV LEVEL | L1 | L2 | L3 | Resonance |
| DCO | Pulse | Saw | Sub wave | Sub level |
| MOD | High-pass filter | Filter envelope | PWM rate | Noise |

### Guitar

From a 303, hold **SHIFT**, turn **A** six clicks right, and release
**SHIFT**. Turn **B** or tap the preset name to choose **9PM** for a
glassy attack, **NYLON** for a softer pluck, or **HOOKY** for fretless
bass. Each pickup pole lights for one held pitch. Play up to six keys
in any register. The poles show voices in the synth, independent of
physical string tunings.

Guitar starts with **GTR COMP** enabled. It adds 9 dB of makeup gain,
compresses above -18 dBFS at 2:1, and limits each strip to -7 dBFS
before the regular inserts. Press **K4** and tap **GTR COMP** to compare
the original pluck. For more grit, tap **DRIVE**, enable with **F5**,
and raise the drive while backing off the output level. The compressor
switch belongs to the strip and only affects Guitar.

Tap **WAVE** or **BEND**, or press **F5 PAGE**. Turn the numbered
encoders or drag the chrome knobs vertically. Hold **SHIFT** for finer
drags. A blue dot marks a change from the preset.

| Page | 1 | 2 | 3 | 4 |
| --- | --- | --- | --- | --- |
| WAVE | Depth | Delay | Rise | Return |
| BEND | Delay | Rise | Hold | Return |

Set **DEPTH** to +2 semitones on WAVE, then play a new note. The
string waits for the delay, rises a whole tone, holds, and returns.
BEND shows that contour. Negative depths bend down. At the factory
depth of zero, the line is flat. Changes affect the next pluck.
In the sequencer, tie one note to another for a slide. Tied chords
keep their shared pitches ringing and pluck the new notes.

### SuperSaw

From a 303, hold **SHIFT**, turn **A** seven clicks right, and release
**SHIFT**. Turn **B** to choose **SUPER SAW**, **WIDE PAD**, or **PLUCK**.
Each of the six voices plays a center saw and three pairs of side saws.
The six lamps show held pitches. The cyan line shows the actual output
of the instrument. The faint lines illustrate detune and mix.

On **TONE**, drag the two sliders to spread the side saws and set their
level. Drag the chrome knobs vertically to change cutoff and resonance.
Press **F5 PAGE** or tap a tab to edit either envelope. The display
shows the selected contour as you edit.

| Page | 1 | 2 | 3 | 4 |
| --- | --- | --- | --- | --- |
| TONE | Detune | Mix | Cutoff | Resonance |
| AMP ENV | Attack | Decay | Sustain | Release |
| FILTER ENV | Attack | Decay | Sustain | Release |

### MIDI and CV/gate

To sequence an external synth, select a melodic channel with **A** and press
**F1 OUT**. The footer shows **OUT 1** through **OUT 4**.
Press **PLAY**, then select another channel. The connected pattern keeps
driving the output. A live key on that track takes over until release,
then its pattern resumes. Changing channel releases the departing track's
live keys. The mixer fader and mute affect the internal audio, so you can
listen to the external synth on its own. **STOP** releases the output.
The output starts disconnected at each initialization.

The plugin sends notes on MIDI channel 1 at their frame in the audio block.
Route that MIDI track to a synth or MIDI-to-CV interface. Legato changes
overlap the old and new MIDI notes. Retriggers release the old note first.
The VIBE pitch jack spans 0 V at C2 (MIDI 36) to 5 V at C7 (96), at 1 V/octave.
Out-of-range notes still go to MIDI and lower the CV gate. A slide keeps the
gate high. A retrigger leaves it low across a callback boundary because the
SDK exposes the jack as a level. The Playground rear panel shows pitch and gate.

### Drums

On either kit, **B** selects a voice, **F5 HIT** auditions it, and
**SHIFT+B** sets its gain. Each voice has a pad and a level control on the
display. The 808 has kick tone and decay, plus snare tone and snappy on
encoders 1 through 4. The 909 has kick, snare, and clap decay on encoders
1 through 3 and the selected voice's gain on encoder 4.

### Sync with Ableton Link

Join a Link session in the VIBE network settings. A DAW or a MIDI clock
can provide the same host timeline. The rack follows the beat at the
start of each audio block, including fractional tempos. The encoder
readout rounds to whole BPM. After a seek, each lane rejoins on the next
sixteenth at its own loop position.

PLAY requests a start on the session's next bar. STOP requests a stop
and silences local held keys. Turn encoder 4 in SEQ to request a tempo
change. These requests affect other Link participants. A DAW or MIDI
clock can ignore them. Without a timeline, PLAY and STOP work locally.
On clock loss a running local transport restarts from its downbeat.

### Write a pattern

On the first 303, press **F6 SEQ**, then **F5 TOOLS**. Tap **NEW** twice
to start an empty 16-step loop in the current slot. Press **REC** while
stopped and play a few keys. Each note advances one sixteenth. Turn **1**
to skip a rest. Press **REC** again to finish, then **PLAY**.

Hold **SHIFT** and tap the first note to select it. Tap **ACCENT** and
**SLIDE** to emphasize the attack and glide into the next step. Try
**SHIFT+3** one click left for a 15-step bass line against the drums.
Turn **A** to channel 4, tap the closed hat row (**CH**), and drag a
hit up or down to change its velocity. The rest of the kit keeps playing.

| In SEQ | Action |
| --- | --- |
| 1 or left/right | Move the cursor independently of playback. |
| 2 or a bar tab | Show another bar. Each bar has 16 steps. The melodic grid reads left to right, one beat per row. Each drum row is a separate voice. |
| B | Change the note pitch, or choose the pitch for the next empty step. On a kit, select a voice. |
| Pads 1-16 or tap a cell | Add or remove a hit. Pads use strike velocity. Hold SHIFT to select without toggling. Press DATA or ENTER to toggle at the cursor. |
| 3 | Set velocity. Hold a pad and turn 3, or drag a cell vertically, for a single undoable gesture. |
| K2 / K3 | Toggle accent or slide on a melodic track. Velocities of 100 and up are marked accented. A slide holds through to the next step. |
| SHIFT+2 | Set a note gate from 1 to 8 ticks per step. Moving the gate turns off slide. |
| SHIFT+3 | Set this pattern's loop length in sixteenths, from 1 to the original slot length (up to 64). SHIFT+tap a bar tab to end the loop at that bar. |
| 4 / SHIFT+4 | Set tempo (30-300 BPM) or global shuffle (0% straight to 100% triplet swing). |
| K4 | Undo the most recent edit on this channel while its slot is selected. |

**LEN** shows the step count. Shortening a loop leaves the later notes
available for editing. Extend it to hear them again. Pattern changes
show **QUEUED** until the next shared downbeat, even with different loop
lengths. Edits take effect when playback next reaches the step.

### Record and overdub

Press **REC** or tap its indicator in SEQ. While stopped, keys and MIDI
write at the cursor and advance. During playback, each attack sounds live
and writes its velocity to the sixteenth most recently reported by audio.
The edit plays on the next pass. New melodic notes start with a 6/8 gate.
Set the gate and slide separately after recording. Held duration and
timing within a step are not recorded.

While overdubbing a kit, pads 1-6 play its six voices. If a new pattern
is queued, you can audition notes while you wait for the bar. Recording
resumes when that pattern starts. **STOP**, leaving SEQ, or changing
channel disarms recording.

### Record and edit a chord

On Polysynth, Hoover, Guitar, or SuperSaw, open **F6 SEQ** and arm
**REC**. While stopped, hold one key and add the others in any order.
Release the last key to
advance one step. During playback, all attacks in the same sixteenth
form one chord, even if you release a key before pressing the next.
The first attack on a new pass replaces the old chord. **K4** undoes
the whole take on that step.

The grid shows the lowest pitch and a count of additional notes. Select
a step with **1** or **SHIFT+tap**, then press **F6 NOTES**. Recording
disarms so you can edit one step at a time.

| In NOTES | Action |
| --- | --- |
| Pads, step ribbon, or 1 | Move to a step without erasing it. |
| Keyboard or MIDI | Add a pitch or replace its velocity. **SHIFT+key** removes just that pitch. |
| 2 or tap a note | Select a pitch. The cards run from low to high. |
| B | Move the selected pitch. The selection follows it across other notes. |
| 3 or vertical drag | Adjust the selected velocity. |
| DATA or ENTER | Remove the selected pitch or add a note in the first empty position. You can also tap **ADD** or **REMOVE**. |
| SHIFT+2 / K3 | Set the shared gate or toggle a tie. Ties hold common pitches into the next step. |
| F6 GRID | Return to the grid. B now transposes the whole voicing and 3 changes its velocities together. |

Each of these instruments stores up to six distinct pitches per step.
**CHORD FULL** leaves the recorded notes intact. Copy, paste,
rotate, duplicate, and transpose keep pitches and velocities together.
If the destination has too few voices, paste leaves it unchanged.

### Edit a range

Tap **MARK** at one end and turn **1** or **SHIFT+tap** the other end.
The highlighted range is inclusive. Tap **MARK** again to deselect.
Without a mark, lane operations cover the selected voice in the visible
bar. **SHIFT+1** rotates it, and **SHIFT+B** transposes a melodic line.

Open **F5 TOOLS** and tap a tool, or turn **1** and press **DATA**.

| Tool | Action |
| --- | --- |
| COPY / PASTE | Copy the range or lane, then fill only gaps from the destination cursor to the bar edge. Copy between drum voices or between melodic tracks, including 303 to Monosynth. |
| SHIFT+PASTE | Transfer accent and slide between existing notes, keeping destination pitches, gates, and rests. |
| RAMP | Interpolate velocity between the first and last hit. Rests count toward the distance and stay silent. |
| CLEAR / RESTORE | Clear the range or lane, or return just the selected cell to the factory performance. |
| DUPLICATE | Copy the entire bar of notes, including all drum voices, over the next bar. Extend the loop if needed and move to that bar. |
| NEW / RESET | Press twice to blank this slot, including 303 automation, or restore its original performance and length. Both actions support undo. |

### Save

Stop playback and press **SHIFT+REC** in SEQ. Look for **SAVED**. The
host's save event also writes `sequencer.bin`. The next startup restores
the four instrument assignments, up to 512 patterns and loop lengths,
the selected slot for each bank, tempo, and shuffle. Playback starts
stopped. Mixer levels, sounds, chord modes, output routing, solo, arp,
LFO, effects, undo, and the clipboard are outside the sequencer save.

WGQ1 through WGQ6 projects still load. WGQ1 restores its original 64
patterns on the factory rack. A bank needs saving when assigned, edited,
or set to a nondefault slot. SuperSaw banks need WGQ7. Guitar banks and
Hoover steps with five or six pitches need at least WGQ6, including
edits outside the active loop. Otherwise
the firmware keeps writing WGQ5 for Hoover or explicitly voiced steps,
WGQ4 for other Polysynth banks, WGQ3 for Monosynth, and WGQ2 for the
original instruments. Earlier firmware cannot open WGQ7. Keep a copy
of your project before saving it in the new version.

## Test downloads and releases

Open a successful [firmware run][ci] and extract the Actions artifact
once. Load the raw Wasm in Playground and keep the inner ZIP intact for
the plugin. They come from the same build.

Configure crates.io Trusted Publishing for `wavegraph-audio/wavegraph`,
workflow `release-vibefm.yml`, and environment `publish`. A manual run
builds a test candidate without publishing. Select `registry_check` to
test the unpacked crate against published dependencies.

In the release commit, bump the version in `wavegraph-vibefm/Cargo.toml`
and `firmware.json` together and update `Cargo.lock`. Push a new
`wavegraph-vibefm/v<VERSION>` tag on the tested commit. The workflow
repeats the tests and verifies the ZIP against the Wasm. Once the crate
is on crates.io, it releases both files on GitHub with SHA256SUMS and a
Sigstore provenance bundle. Prerelease versions stay marked as prereleases.

## Build

The crate includes the startup cue renderer for native builds and tests.
Use a WaveGraph checkout for the firmware profile, build script, and
bundle licenses. Run these commands from the repository root with Rust
1.100.1, Zig 0.13.0, and the `zip` command.

```sh
rustup toolchain install 1.100.1 --profile minimal --target wasm32-unknown-unknown
git clone https://github.com/Vibe-FM-SDK/vibe-fm-sdk.git ../vibe-fm-sdk
git -C ../vibe-fm-sdk checkout --detach bf4b58f8d85a8ead9baae9d456412a438deaa630
RUSTUP_TOOLCHAIN=1.100.1 VIBE_SDK_DIR=../vibe-fm-sdk ./wavegraph-vibefm/build.sh
```

The build writes `wavegraph-vibefm.wasm` and `wavegraph-vibefm.zip` to
`target/vibefm/`. Set `ZIG` to choose a Zig executable or
`CARGO_TARGET_DIR` to change the build directory. The pinned compiler
accepts Wasm atomics with an unstable-feature warning. VIBE's audio and
display flows share memory.

Run the Rust tests and the SDK checker (Node.js and WABT) from the
repository root.

```sh
cargo test --locked -p wavegraph-vibefm
node ../vibe-fm-sdk/tools/vibe-check.mjs target/vibefm/wavegraph-vibefm.wasm \
    --manifest wavegraph-vibefm/firmware.json
```

## Implementation and credits

The `vibefm` crate builds SDK 31 and owns the host callbacks. Its in-place
startup lets the rack release existing notes before reusing its voice and
snapshot storage. MIDI, pitch, and gate have one writer on the audio flow.

The instrument crates supply the voices, parameter bindings, factory sounds,
voice identities, and faceplate colors. VIBEFM maps its encoders, screen,
and SDK events onto those controls. The audio callback renders the four
strips through `wavegraph-fx`'s channel mixer. The `wavegraph-sequencer`
clip cursor merges edits with the original `wavegraph-patterns` MIDI.
Untouched steps retain their factory event timing and controller changes.

The 303 descends from theotherson's CHOMPI x0x. The 909's closed hi-hat,
open hi-hat, and ride are CC0 samples by Kevin B. (Fugue State Audio).
The [upright vacuum](assets/upright.svg) is a CC0 Pinhead silhouette.
VIBEFM uses square 56- and 28-pixel coverage masks and adds panel colors.
The factory banks include arrangements of *Acid Trip* and *Devil Fish*
by verytired. The ZIP includes the [notices](NOTICES), cymbal dedication,
SDK license, and font licenses.

## License

The Rust code is licensed under either of

- [Apache License, Version 2.0][apache]
- [MIT License][mit]

at your option.

See [Implementation and credits](#implementation-and-credits) and the
[distribution notices](NOTICES) for the samples, artwork, patterns,
fonts, and SDK.

### Contribution

Unless you explicitly state otherwise, you license any contribution you
intentionally submit for inclusion in this work (as defined in the Apache-2.0
license) under both licenses above, without additional terms or conditions.

[firmware-badge]: https://img.shields.io/github/v/release/wavegraph-audio/wavegraph?filter=wavegraph-vibefm%2Fv*&label=firmware&sort=date
[firmware]: https://github.com/wavegraph-audio/wavegraph/releases?q=%22wavegraph-vibefm%2Fv0%22
[docs-badge]: https://img.shields.io/badge/docs-play-blue
[docs]: #play
[ci-badge]: https://github.com/wavegraph-audio/wavegraph/actions/workflows/wavegraph-vibefm.yml/badge.svg?branch=main&event=push
[ci]: https://github.com/wavegraph-audio/wavegraph/actions/workflows/wavegraph-vibefm.yml
[chat-image]: https://img.shields.io/badge/discord-join_chat-blue.svg
[chat-link]: https://discord.gg/bq8NYQWzm5
[playground]: https://play.thefirmwarehub.com/
[plugin]: https://thefirmwarehub.com/convert/#plugdl
[apache]: https://github.com/wavegraph-audio/wavegraph/blob/main/wavegraph-vibefm/LICENSE-APACHE
[mit]: https://github.com/wavegraph-audio/wavegraph/blob/main/wavegraph-vibefm/LICENSE-MIT
