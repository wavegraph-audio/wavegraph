# WaveGraph DJFM

Mix two records with the keys and encoders on an M-VAVE FM-1. Both records
loop after 32 bars at 128 BPM in C minor. The display, transport, effects,
and stereo mix run on the board. The records are built into the application.
The optional Hercules build connects directly to a DJControl Mix Ultra
over Bluetooth LE MIDI. Both builds play the same two built-in records.

## First mix

1. Start with MASTER low. Both records are stopped. Press PLAY to start
   **A, Silver Box**. Listen for the 303 slides over the 909 kick.
2. Turn SELECT right to focus **B, Night Shift**. Lower K3 and start B
   on a downbeat. Bring K3 up to hear the swung organ chords and 808.
3. Watch the red kick transients approach the white line from below.
   If B hits early, hold D#5 briefly to drag it back. If it hits late,
   push it with F#5. The two decks run independently.
4. When A drops its kick in bars 13 through 16, let B carry the low end.
   Turn SELECT left, press FX, and sweep K1 clockwise to take the bass
   out of A. Press SEL to punch in a half-beat echo. Return K1 to center
   when A comes back. B has its own breakdown in bars 21 through 24.

## Controls

| Bank | K1 | K2 | K3 | K4 |
| --- | --- | --- | --- | --- |
| MIX | Pitch A | Gain A | Gain B | Pitch B |
| FX | Channel A | Beat depth A | Beat depth B | Channel B |
| EDIT in FX | Channel type A | Beat type A | Beat type B | Channel type B |

- Turn SELECT toward A (left) or B (right). PLAY stops or resumes the
  focused deck. REC stops it and returns to the first downbeat.
- Pitch spans +/-8% in 0.1% steps. Gain spans 0 to 100%, starting at 70%.
  MASTER controls the final output.
- GLO hides or restores both horizontal overviews. The white playhead
  stays at row 118. The detail lanes keep their recorded amplitudes even
  at zero gain. The meters show each strip after gain and before MASTER.
  Elapsed is record time. Remaining accounts for pitch.
- FX toggles the knob bank. The outer controls sweep a low-pass filter
  on the left and a high-pass on the right, with dry in the middle.
  Reverb starts dry on the left. Leaving FX keeps both effects running.
- SEL toggles the focused deck's Beat FX. ALGORITHM steps through 1/8,
  1/4, 1/2, 1, and 2 **beats**. Changing focus leaves both platters and
  all four numbered encoders assigned to their physical decks.
- In FX, press EDIT to browse Filter or Reverb on the outside and Echo,
  Flanger, or Slicer on the inside. Press EDIT again to apply, or FX to
  cancel. Replacements start dry. Transport and timing changes stay live.
- Hold HOME to see completed LCD updates in the last roughly one-second
  window, XR (DMA releases with a gap, miss, or late write), and the peak
  mixer time since boot. A 128-frame block allows about 2,901 us.
  An idle display skips unchanged frames. Release HOME to return.
- Hold both OCT buttons for two seconds to return to M-Bootloader.

| Platter | Scrub back / forward | Drag / push |
| --- | --- | --- |
| A | F3 / G3 | F#3 / G#3 |
| B | F5 / G5 | D#5 / F#5 |

The outer two white keys on each side move at 1.25x in either direction,
even when stopped. The outer two black keys bend a playing deck by four
percentage points while held. Releasing a key restores the prior speed
and keeps the new position. Opposite directions on a pair cancel.

## Hercules DJControl Mix Ultra

Use `./wavegraph-djfm/build-hercules.sh` for the controller firmware.
Both builds render audio on CPU1 and write the same package path.
Save each image separately if comparing them.

1. Start with MASTER low. Disconnect the Mix Ultra from USB and other
   Bluetooth hosts. Boot the FM-1 and wait for **BLE SCAN** above A.
2. Turn on the controller. The FM-1 looks for the Mix Ultra name, tries
   pairing, and discovers the MIDI service. Once MIDI is ready, the
   advertised name and **Connected!** appear over the first title for
   1.5 seconds. The banner returns on reconnect. **BLE ENC** means encrypted
   MIDI is ready. **BLE OPEN** means MIDI is ready without encryption.
   Name matching alone cannot verify the controller's identity. The
   FM-1 keeps its bond in RAM until reset.
3. Move the crossfader and check the slider above B. Press PLAY on B
   with A still selected on the FM-1. B should start and its PLAY lamp
   should light. Start A from the panel and check the controller lamp.
4. Hold HOME while mixing. RX counts incoming MIDI packets. TX counts
   LED writes accepted by the radio queue. Check that GAPS (reported
   disconnects or overruns) and XR stay steady during a long jog sweep.
   CPU1 PEAK measures the longest render of a 128-frame block. XR also
   counts missed DAC deadlines on CPU0.

| Mix Ultra control | DJFM action |
| --- | --- |
| PLAY | Start or pause that deck. Press during a CUE preview to keep playing. |
| CUE | When playing, return to the marker and pause. When paused elsewhere, set the marker. At the marker, hold to audition. |
| SHIFT + CUE | Rewind and stop. Keep markers. |
| HOT CUE pads | Set an empty slot or jump to a stored position and play. SHIFT + pad clears it. |
| Platter top | Touch to stop the motor, turn to scratch, and release to resume the previous transport state. |
| Rim | Nudge up to +/-4% while playing. While paused or held, scrub at quarter speed. |
| SHIFT + platter | Search at four times normal top speed. |
| Tempo and channel faders | Set pitch within +/-8% and gain from 0 to 100%. The last control moved wins. |
| Crossfader | Both decks at full channel gain in the center. Either stop isolates one deck. |

The controller leaves SELECT, the piano keys, and the panel FX bank live.
Browse and Load are unassigned. Cue points live in RAM. The controller
lamps show play, paused at cue, and occupied pad slots.

Power off the controller while holding a platter. The FM-1 should release
touch, bend, and momentary cue previews, keep the faders in place, and
resume scanning. **LFO** lights when the crossfader is off center. Tap
it to center the mix from the FM-1. Turn the controller back on to check
reconnection and lamp refresh. If pairing fails, hold HOME to record the
error code and tap **ENV** to retry. For **BLE FAULT**, read the stage on
HOME and restart the FM-1. Panel playback remains available.

## Try it without a board

Run these commands from the workspace root with the host Rust toolchain.

```sh
cargo test --locked -p wavegraph-djfm --all-features
cargo run --locked -p wavegraph-djfm -- target/djfm-preview --frames
ffplay -f s16le -ar 44118 -ac 2 target/djfm-preview/mix.s16le
```

The host plays a 16-bar score through the same panel routing, mixer, and
240 x 240 painter. It writes a 30-second stereo take and five PPM stills
by default. Add `--features hercules` before the standalone `--` to simulate
a MIDI connection, crossfades, and a packet gap without a radio. This
adds a sixth still showing the connection banner. With
`--frames` it writes all 900 images at 30 fps. To make a
video, run the following command with FFmpeg.

```sh
ffmpeg -framerate 30 -i target/djfm-preview/frame-%04d.ppm \
    -f s16le -ar 44118 -ac 2 -i target/djfm-preview/mix.s16le \
    -vf 'scale=960:960:flags=neighbor,format=yuv420p' \
    -c:v libx264 -crf 15 -c:a aac -ar 48000 target/djfm-preview/mix.mp4
```

## Build and flash

Follow the [FM-1 toolchain setup](../wavegraph-fm1/README.md#build-and-flash).
Use the same target specification, compiler, LLVM tools, and `fm1-cli` 0.3.0.
The workspace pins `fm1` to the [running timer startup change](https://github.com/fm1-rust/fm1-rust/pull/275)
and uses the released companion crates. No local BSP changes are needed.
From the workspace root, run `./wavegraph-djfm/build.sh`. With Cargo's default output
directory, the application package is
`target/pi32v2-none/firmware/wavegraph-djfm.fwsc`.

Back up the unit before replacing the installed application. With
M-Bootloader installed, hold REC while powering on, connect USB, choose
**Firmware** in [M-Flasher][flasher], select the package, and restart.
Keep a known-good application handy. Use the same REC procedure if an
experiment stops responding.

To test the linked application in [fm1-emu][emu], prepend the 288 bytes
between the emulator's XIP base and the application's first instruction.

```sh
cd target/pi32v2-none/firmware
mkdir -p work
head -c 288 /dev/zero > djfm.xip.bin
cat wavegraph-djfm.bin >> djfm.xip.bin
FM1_LCD_TIMED=1 fm1-emu --bin djfm.xip.bin --entry 0x02000120 --ms 1750 \
    --keys '90:pot:830,200-260:PLAY,310:SELECT:+1,450-505:PLAY,575-625:GLO,690-735:FX,755-810:SEL,825:K4:-7,910:K3:+3,980:SELECT:-1,1040-1090:SEL,1100:K1:+6,1180:ALGO:-1,1210-1260:EDIT,1290:K2:+1,1400-1680:HOME' \
    --wav test.wav --snap 430,550,670,960,1200,1380,1620,1730
```

## Dedicated Linux bench

The regular build has no USB MIDI remote reset. For an isolated test unit,
run `./wavegraph-djfm/build.sh --features bench` and keep that package under
a separate name. Both builds write the same output path. Only the qualified
0x6f01 chip profile enables the BSP's copied USB MIDI path. It relies on the
same DMA assumptions as WaveGraph FM-1. Any sender on that port can start
audio, stop it, or interrupt it to enter download mode.

Use one FM-1 per host. Install M-Flasher with its Linux device rules and
SCSI generic driver. Its [stock rule][rule] uses `uaccess` for the user at
the console. On a headless box, check access as the actual runner account
to both the ALSA MIDI port and the loader's SCSI generic device. Scope
any additional permissions to the fixture. Save a backup. Install the
first bench image manually.
Once it boots, a local runner can repeat the following with the next
reviewed bench package in `DJFM_PACKAGE`.

```sh
m-flasher find
m-flasher download-mode && m-flasher firmware "${DJFM_PACKAGE}" --yes --restart
m-flasher find
amidi -l
```

Wait for the DJFM MIDI port to reappear and resolve its ALSA port name
after every reboot. Leaving download mode alone does not prove the app
booted. With MASTER at a fixed low level, record the analog output through
a separate interface. Send `amidi -p "$DJFM_PORT" -S FA` to cue and start
both decks together. Send `amidi -p "$DJFM_PORT" -S FC` to stop. Check the
recording for the first kick, advancing audio in both channels, gaps, and
clipping. The board still reads the physical mixer controls. A camera can
check the screen and HOME counters independently.

The [download request][midi] requires running firmware. Recover a wedged
unit by holding REC across a real power cycle. Before relying on a switched
hub, verify that it removes all power from this unit. A fixture can operate
REC and the power switch independently of the firmware.

## Where the sound comes from

[The build script](build.rs) synthesizes 36 beats with WaveGraph voices
at 52,428.8 Hz. Each beat occupies 12,288 bytes after low-pass filtering,
decimation by two, and signed square-root companding. A 128-entry score
per deck selects the beats. This trades source fidelity for immediate
random access, including reverse playback. The decoded samples determine
both signed peaks and the bass, mid, and treble energy colors at 32 rows
per beat. The waveforms describe the records before effects.

[The mixer](src/audio.rs) interpolates those samples at the DAC's fractional
frame clock, drives each Beat FX from the same position, and mixes the
two mono sources with slight stereo separation. [CPU0](src/firmware.rs)
scans the panel, submits completed audio, and sends changed rectangles
over SPI. A busy display coalesces refresh requests. Only accepted audio
blocks advance the displayed positions.

Both builds render on CPU1. The Hercules build needs the BSP's
`cpu1::start_with_timers` API. CPU0 takes the board and calibrates the
radio with CPU1 held. CPU0 then starts the worker using the running
TIMER4 counter and waits for the first block before starting the DAC.
The lower-priority MIDI service polls once per completed panel sweep.
It does all radio I/O outside shared locks.

[flasher]: https://github.com/jvitkauskas/m-flasher/blob/main/docs/usage.md
[midi]: https://github.com/jvitkauskas/m-flasher/blob/main/src/midi.rs
[rule]: https://github.com/jvitkauskas/m-flasher/blob/main/linux/70-m-flasher.rules
[emu]: https://github.com/joakimeriksson/fm1-emu
