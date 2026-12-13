# WaveGraph VIBEFM

[![Play guide][docs-badge]][docs]
[![Build status][ci-badge]][ci]
[![Project Chat][chat-image]][chat-link]

Two 303 bass lines, an 808, and a 909 share a four-channel mixer and a
sample-clocked sequencer. Press **PLAY** to hear the factory rack. Turn
**A** to move between instruments on the 480 x 320 display. A large
channel number briefly appears in the upper left after a switch.

## Play

In the [VIBE FM Playground][playground], open the firmware picker,
choose **+ Load your own .wasm**, and select `wavegraph-vibefm.wasm`.
Click the device to give it keyboard focus. In the [desktop plugin or
standalone host][plugin], drop `wavegraph-vibefm.zip` onto the window.
The bundle includes the touch manifest for direct fader and dial drags.

| Control | Action |
| --- | --- |
| A | Select channel 1 through 4 on any playing page. |
| PLAY / STOP | Start the rack from the beginning or stop playback and silence held notes. The rack starts stopped. |
| F1 OUT | Connect the selected 303 track to MIDI and CV/gate. Press again on that bass track, or press on a drum track, to disconnect. |
| F2 / K1 / RETURN | Open the selected instrument's sound panel. |
| F3 / K5 | Open the mixer. Encoders 1 through 4 set the four channel levels. Tap a fader to set it or drag it to ride the level. |
| F4 | Mute or unmute the selected channel. Each mixer strip also has its own mute button. The fader setting survives mute. |
| F6 / K6 | Open the selected channel's pattern editor. |
| DATA | Select one of the channel's 16 factory patterns. During playback the change takes effect at the next bar. |
| HOME | Open the control guide. |

### Bass lines

Channels 1 and 2 have independent patches. **B** recalls an instrument
preset, including Acid House, Harmony, and Pump Panel. **F5 ROW** steps
through the encoder assignments. Touching a control also selects its row.
Drag cutoff or resonance to move continuously, or hold **SHIFT** for fine
adjustment. Turning a physical encoder uses the FM-1's native detents.

| Row | Encoder 1 | Encoder 2 | Encoder 3 | Encoder 4 |
| --- | --- | --- | --- | --- |
| Filter | Cutoff | Resonance | Env Mod | Decay |
| Voice | Tuning | Attack | Accent | Overdrive |
| Switches | Saw / square | Muffler off / I / II | | |

Play the selected bass line with keys, pads, or MIDI. Overlapping notes
slide, and velocities of 100 or higher accent a note. Releasing the latest
note returns to the previous held note. The VIBE octave buttons transpose
the keys.

To sequence an external synth, select either 303 with **A** and press
**F1 OUT**. The footer shows **OUT 1** or **OUT 2** on every page.
Press **PLAY**, then switch to the 909. The connected bass pattern keeps
driving the output. A live key on that bass takes over until release,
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

On channels 3 and 4, **B** selects a voice, **F5 HIT** auditions it, and
**SHIFT+B** sets its gain. Each voice has a pad and a level control on the
display. The 808 has kick tone and decay, plus snare tone and snappy on
encoders 1 through 4. The 909 has kick, snare, and clap decay on encoders
1 through 3 and the selected voice's gain on encoder 4.

### Patterns

The grid shows one bar of sixteenths. Each row is a beat. Turn **1** to
move the edit cursor, **2** to select a bar, **3** to disable or enable
the step, and **4** to change tempo. Push **DATA** to toggle the selected
step. On the display, tap a bar tab, then tap an occupied step to mute
or restore all strikes beginning on it.

The edit cursor and playback indicator move independently. Step mutes
leave the factory notes and controller data intact. Empty cells remain
rests. Each channel remembers its edits to all 16 patterns for the
current session.

## Build

Use Rust 1.100.1, Zig 0.13.0, and the `zip` command. From the WaveGraph
repository root, run the following commands.

```sh
rustup toolchain install 1.100.1 --profile minimal --target wasm32-unknown-unknown
git clone https://github.com/Vibe-FM-SDK/vibe-fm-sdk.git ../vibe-fm-sdk
git -C ../vibe-fm-sdk checkout --detach 1c7b938cc89b9ac505b376161244a4d4249eefec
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

The instrument crates supply the voices, parameter bindings, factory sounds,
voice identities, and faceplate colors. VIBEFM maps its encoders, screen,
and SDK events onto those controls. The audio callback renders the four
voices through `wavegraph-fx`'s channel mixer. It schedules the original
factory MIDI with `wavegraph-sequencer` and `wavegraph-patterns`.

The 303 descends from theotherson's CHOMPI x0x. The 909's closed hi-hat,
open hi-hat, and ride are CC0 samples by Kevin B. (Fugue State Audio).
The factory banks include arrangements of *Acid Trip* and *Devil Fish*
by verytired. The ZIP includes the [notices](NOTICES), cymbal dedication,
SDK license, and font licenses.

[docs-badge]: https://img.shields.io/badge/docs-play-blue
[docs]: #play
[ci-badge]: https://github.com/wavegraph-audio/wavegraph/actions/workflows/wavegraph-vibefm.yml/badge.svg?branch=main&event=push
[ci]: https://github.com/wavegraph-audio/wavegraph/actions/workflows/wavegraph-vibefm.yml
[chat-image]: https://img.shields.io/badge/discord-join_chat-blue.svg
[chat-link]: https://discord.gg/bq8NYQWzm5
[playground]: https://play.thefirmwarehub.com/
[plugin]: https://thefirmwarehub.com/convert/#plugdl
