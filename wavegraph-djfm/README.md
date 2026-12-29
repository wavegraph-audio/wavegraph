# WaveGraph DJFM

Mix two records with the keys and encoders on an M-VAVE FM-1. The display,
transport, effects, and stereo mix run on the board. The standalone and
Hercules images loop two built-in records after 32 bars at 128 BPM in C
minor. The [USB browser](#usb-file-browser) image starts with two empty
decks and streams MP3, AAC, FLAC, WAV, and AIFF from a FAT32 drive. The Hercules
and USB images support the DJControl Mix Ultra over Bluetooth LE MIDI.
They also include [untested controller mappings](#untested-controller-mappings).

For a desktop preview, run `cargo install --locked wavegraph-djfm`, then
`wavegraph-djfm`. It renders the stereo mix and screen images to
`djfm-preview/`. To build firmware, use a source checkout and the
[FM-1 build tools](#build-and-flash).

## First mix with the built-in records

1. Start with MASTER low. Both records are stopped. Press PLAY to start
   **A, Silver Box**. Listen for the 303 slides over the 909 kick.
2. Turn PRESETS right to focus **B, Night Shift**. Lower K3 and start B
   on a downbeat. Bring K3 up to hear the swung organ chords and 808.
3. Watch the red kick transients approach the white line from below.
   If B hits early, hold D#5 briefly to drag it back. If it hits late,
   push it with F#5. The two decks run independently.
4. When A drops its kick in bars 13 through 16, let B carry the low end.
   Turn PRESETS left, press FX, and sweep K1 clockwise to take the bass
   out of A. Press SEL to punch in a one-beat echo. Return K1 to center
   when A comes back. B has its own breakdown in bars 21 through 24.

## Controls

An illuminated function button is available on the current page.
GLO stays available on the decks and in the library. On the USB decks,
SEQ glows dimly once a track is assigned and brightly while linked.
FX blinks while its panel is open. EDIT controls key lock in MIX.
LFO lights when Key Sync is available and blinks when engaged.
When SEL controls Beat FX, it glows dimly in bypass and brightly when engaged.
PLAY/STOP shows amber when stopped and green when playing. PLAY/STOP
and REC stay dark on an empty deck. Both OCT labels stay lit for recovery.

| Bank | K1 | K2 | K3 | K4 |
| --- | --- | --- | --- | --- |
| MIX | Pitch A | Gain A | Gain B | Pitch B |
| FX | Filter | Reverb | Beat depth | Beat interval |

- Turn PRESETS toward A (left) or B (right). PLAY stops or resumes the
  focused deck. REC stops it and returns to the first downbeat.
  In DJFM, colored bars above and below the deck information show focus.
  MIX, FX, and the library show a plain A or B beside each title.
  A solid right-pointing triangle marks the focused deck even when
  both tracks are paused.
  Boxed A and B badges appear only beside the MIX meters. The focused
  badge is solid and the other is outlined.
  Starting the first deck selects it. Starting the second keeps focus.
  Stop either and focus follows the deck still running.
  Moving the controller crossfader selects A on the left or B on the
  right. Near center the current focus stays put. PRESETS can override
  the fader until it moves again. In MIX, turning SELECT on the FM-1
  changes the mix without selecting a deck. Cue previews and scratches
  also leave focus alone.
- Pitch spans +/-8% in 0.1% steps. Gain spans 0 to 100%, starting at 70%.
  MASTER controls the final output.
- GLO hides or restores both horizontal overviews. The USB browser keeps
  the playhead centered. The built-in records use a fixed white playhead
  at row 118. The detail lanes keep their recorded amplitudes even
  at zero gain. The meters show each strip after gain and before MASTER.
  Elapsed is record time. Remaining accounts for pitch.
- Press FX and turn SELECT to edit A, B, or Master. Changing the selection
  leaves the sound and transport focus alone. Each remembers its algorithm,
  interval, and depth. Press SEL to turn the selected effect on or off,
  even with a controller attached. On the USB build SEL in MIX opens the
  library.
- Choose Echo, Spiral, Flanger, or Slicer with ALGORITHM. All three units
  start at one beat. K4 doubles the interval at each step from 1/8 up to
  4 beats. Flanger also offers 8 and 16 beats. A longer sweep changes
  the modulation speed without increasing the audio buffer.
  Echo and Spiral can play a 4-beat delay down to 90 BPM. At slower
  tempos, **FIT** shows the longest subdivision that fits, up to the
  requested value. The knob retains your choice and the longer interval
  returns automatically.
  K3 sets depth in 5% steps. Lengthening the delay during a
  Spiral tail lowers the returning pitch. Shortening it raises the pitch.
  Echo crossfades between taps instead.
- Try a half-beat Echo on A and a quarter-beat Spiral on B. Both can run
  at once. Cut A's gain to hear its repeats decay. A cue or algorithm
  change on A clears its tail and leaves B running.
- Enabling Master replaces both deck effects with one effect on the mix.
  It follows A's clock while A plays, switching to a moving B if A stops,
  stalls, or is held. Turning Master off leaves both deck effects off.
  Enabling either deck effect bypasses Master. Switching between Master
  and deck effects discards the previous tails.
- K1 sweeps from low-pass through dry at center to high-pass. K2 sets
  reverb from dry at the left. Both amounts stay live on each deck.
  SELECT chooses the strip for K1 and K2. When editing Master, PRESETS
  chooses the strip for these two knobs. The deck letter above each
  insert shows its destination. K3 and K4 always follow SELECT.
  Press FM-1 FX to show or hide the panel without changing the sound.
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

## Tempo sync

Choose the deck to change with PRESETS and press SEQ on the decks, or
tap SYNC on that Hercules strip. With B selected, DJFM first tries to
match B to A's current BPM including A's pitch setting. Neither playhead
moves. Use the rim or black keys to line up beats by ear. Key lock
remains independent.

The two SYNC lamps and both rail captions on the USB decks show the link.
The FM-1 ignores tempo changes on K1 and K4 in MIX and on both controller
faders. Gain, platter, and effect controls remain active. Press either
SYNC button or SEQ again to restore both original tempo settings. Move
a displaced fader across its restored position before it takes over.

Both tracks need a BPM from the export, ANLZ, or live analysis. A link
holds those values until released. If the selected deck would need more
than +/-8% and both decks are stopped, DJFM tries the opposite direction.
For example, 120 BPM cannot reach 130 BPM at +8%, but 130 BPM can slow
to 120 BPM at -7.69%.

If neither direction works with both decks stopped, DJFM speeds up the
slower recording and slows down the faster one by the same percentage.
For example, 120 and 140 BPM meet at 129.23 BPM, about +7.7% and -7.7%.
Each deck stays within +/-8%. The tracks and focus stay in place.
If either deck is playing, only the requested direction is allowed.

If no match is possible, **SYNC UNAVAILABLE** explains the missing track,
incomplete BPM analysis, or tempo limit for one second. Both tempos stay
unchanged. Replacing a track or losing a source releases the pair.
A cue or pause keeps it.

## Untested controller mappings

The [mapping directory](../wavegraph-controller/mappings/README.md)
contains one TOML file per controller and instructions for adding a
model. The following three mappings need hardware reports. Use the
FM-1 for audio output, the master level, loading tracks, and effects.

| Controller | What to check |
| --- | --- |
| [Pioneer DJ DDJ-200](../wavegraph-controller/mappings/pioneer-dj/ddj-200.toml) | Eight hot cues per side, three-band EQ, filter, and SHIFT + platter search. Transition FX is unmapped. |
| [AlphaTheta DDJ-FLX2](../wavegraph-controller/mappings/alphatheta/ddj-flx2.toml) | Press SHIFT + BEAT SYNC, then pad 1 on each deck to select Hot Cue mode. Try the same controls as the DDJ-200. Other pad modes and Smart Fader are unmapped. |
| [Hercules DJControl Mix](../wavegraph-controller/mappings/hercules/djcontrol-mix.toml) | Select Hot Cue mode. Try all four pads per side, including their lights with SHIFT held. Check the Filter/Bass switch. |

The DDJ mappings assume 128 ticks per turn. The original Mix assumes
the same MIDI addresses over Bluetooth as over USB. A shortened Ultra
name can look like a Mix. DJFM waits at least half a second for a repeat
from the same controller before accepting the shorter name.

### Test on an FM-1

Use the [build and flash instructions](#build-and-flash) with
`./wavegraph-djfm/build-hercules.sh` for two built-in records.
No USB drive is needed. Start with MASTER low. Disconnect other
Bluetooth hosts, power the controller separately, and wait for the
green MIDI light on the FM-1.

1. Start B, then A. Move both tempo faders through center, check that
   plus speeds up, then return to center. Tap SYNC to link and again
   to unlink. Check the PLAY lamps and hold and release CUE.
2. Try the channel levels, EQ, filters, and crossfader. Nudge the rims
   while playing. Touch, turn, and release both platters. In Vinyl mode,
   pause the deck and turn the top one full revolution without SHIFT.
   Does the track move about 1.8 seconds?
3. On each deck, try the first and last hot cues. Set a cue, check its
   lamp, hold to preview from pause, release, and clear with SHIFT + pad.
4. Leave a cue set and power-cycle just the controller. Note the name in
   the **Connection lost** dialog. Check the cue light and both decks
   after reconnection.

Please post the model, revision, displayed Bluetooth name, FM-1 firmware
filename, and what worked or failed in [#515](https://github.com/wavegraph-audio/wavegraph/issues/515).
For a connection failure, a photo of the HOME diagnostics helps.

## Hercules DJControl Mix Ultra

DJFM selects the [Mix Ultra mapping](../wavegraph-controller/mappings/hercules/djcontrol-mix-ultra.toml)
by its advertised Bluetooth name. See [controller mappings](../wavegraph-controller/mappings/README.md)
for the file format and build-time checks.

Use `./wavegraph-djfm/build-hercules.sh` for the controller firmware.
All builds render audio on CPU1 and write the same package path.
Save each image separately if comparing them.

1. Start with MASTER low. Disconnect the Mix Ultra from USB and other
   Bluetooth hosts. Boot the FM-1 and look for the blinking blue light.
2. Turn on the controller. The FM-1 looks for the Mix Ultra name, tries
   pairing, and discovers the MIDI service. The light turns steady green
   when MIDI is ready. Hold HOME to check encryption and pairing details.
   The BSP uses the CPU0 radio's hardware AES for pairing, key derivation,
   and packet protection. The browser build shows **BLE HW** on an
   encrypted link after the engine reports completed operations.
   **BLE AES FAULT** means the engine failed. Restart the FM-1.
   **BLE ENC** means encrypted with no confirmed hardware activity yet.
   **BLE OPEN** means the link is unencrypted.
   A lost connection lasting a second brings up **Connection lost**.
   The blue light blinks again during reconnection.
   Name matching alone cannot verify the controller's identity. The
   FM-1 keeps its bond in RAM until reset.
3. Move the crossfader and check the slider above B. Press PLAY on B
   with A still selected on the FM-1. B should start and its PLAY lamp
   should light. Check the focus bars on B, turn PRESETS to A, then
   start A from the panel and check the controller lamp.
4. Hold HOME while mixing. RX counts incoming MIDI packets. TX counts
   LED writes accepted by the radio queue. Check that GAPS (reported
   disconnects or overruns) and XR stay steady during a long jog sweep.
   CPU1 PEAK measures the longest render of a 128-frame block. XR also
   counts missed DAC deadlines on CPU0. The rightmost light turns amber
   if a DAC deadline is missed or either reader runs dry. A second
   affected output block within one second turns it red. The light
   goes out a second after the latest miss. BUF counts each starved
   deck separately, even when both run dry in the same output block.

A red battery outline to the left of the Bluetooth light means the
FM-1 has confirmed a low battery. It clears when the panel reports
recovery. The round light on the right still reports audio dropouts.

The Mix Ultra uses `led_method = "alternate_127"`. Alternating channels
keeps explicit MIDI status bytes in a burst. With only one deck changing,
DJFM can repeat a current lamp on the other deck within the same four
writes. On both decks, the old FX selections go dark before the new ones
light at velocity 127.

A queued write can still leave a pad showing an old selection. The Ultra uses
`repair_interval_ms = 20`. Other bundled mappings use 40 ms. Omit the
field to disable periodic repair. Live changes, bank selection, and
reconnection still repaint their lamps. A live change takes priority
even if the outgoing queue refuses it. After the configured quiet time,
DJFM resends one current lamp value, including OFF. These writes advance
TX while idle. The sweep alternates MIDI status where possible so a
batched repair carries its own status byte.

On each deck select FX, tap pads 1, 3, 4, 3, and 1, then pause. Check
that only the selected pad in the top row stays lit. Cycle pads 5 to 8
and check that the bottom row follows the algorithm independently.
Switch to HOT CUE, set and clear cue 8, and check both banks again
after power-cycling only the controller.
Verify live MIDI resumes and both decks reflect the current selections.

### Controller lamp test

Build with `./wavegraph-djfm/build-browser.sh --features led-lab`.
Connect a mapped controller and press **SAVE** on the FM-1, even from
the USB checklist. Use stopped decks. The test ignores controller input
but does not stop playback. HOME or SAVE restores normal operation
and repaints the live lamps. The OCT recovery chord still works.

Select the indicated bank on both decks. The lab uses the connected
controller's first four writable pad notes on each side. FX toggles
between FX and HOT CUE when both banks are available. It never substitutes
another controller's addresses. REC restarts at pad 1 and SEL advances.

| Encoder | Choices |
| --- | --- |
| K1 | Grouped or alternating at 127, Note Off at 0 or 64, new light first, velocity 1 or 126, or the mapped velocity |
| K2 | Bursts of up to four writes, or one write every 10, 20, or 40 ms |
| K3 | Send only changes, refresh all eight pads per step, or repeat each change after at least 40 ms |
| K4 | Manual steps with SEL, or wait 250, 500, or 1000 ms after the last write |

The initial choices come from the [controller mapping](../wavegraph-controller/mappings/README.md#set-controller-options).
The Mix Ultra starts with **Alternate 127**, **Burst**, **Changes**, and
**500 ms**. K4 sets only the time between simulated gestures. Watch for
a skipped light, two lit pads, or a dark bank. Queued counts accepted
writes. Busy counts refused attempts. Neither measures delivery.
Record the best settings in the controller's TOML and rebuild.

Background repair pauses during the test. GLO chooses the repair policy
to use **after** leaving. Changed pads first spends the quiet-poll budget
on recently changed pads before resuming the sweep. Knob experiments
do not rewrite the mapping or change live playback.

| Mix Ultra control | DJFM action |
| --- | --- |
| PLAY | Start or pause that deck. Press during any cue preview to keep playing. |
| CUE | While playing, return to the main cue or the beginning and pause. While paused, set or move the cue. At the cue, hold to audition. |
| SHIFT + CUE | Rewind and stop. Keep markers. |
| SHIFT + PLAY | Retrigger the main cue, falling back to the start of the track. |
| HOT CUE pads | Set an empty pad. Hold a saved pad to preview from pause, or tap it during playback to retrigger. SHIFT + pad clears it. |
| Platter top | Touch to stop the motor, turn to scratch, and release to resume the previous transport state. |
| Rim | Nudge up to +/-4% while playing. While paused or held, scrub at quarter speed. |
| SHIFT + platter | Search a USB track at up to 9 seconds per turn. Forward motion stops at buffered audio. Built-in records use four times the normal top speed. |
| Tempo | +/-8%. Move the fader to or across the current tempo to pick it up after connection or a panel edit. |
| SYNC | Match this deck to the other BPM. Tap either SYNC to restore both tempos. |
| Channel volume | Set gain from 0 to 100%. |
| LOW, MID, HIGH | Adjust each band by +/-12 dB before the insert. The crossovers are 250 Hz and 3.2 kHz. |
| FILTER | Outside FX, turn through the current cutoff to take over. In FX, turn to add to or subtract from the selected value. |
| FX | Enable this deck's Beat FX and show its controls. Hold for 600 ms to hide the panel and keep the sound. |
| FX pad 1 | Filter (default). Turn left for low-pass or right for high-pass. Zero on the display is dry. |
| FX pad 2 | Reverb on this deck, from dry to maximum depth. |
| FX pad 3 | Beat depth on this deck. Also selects this deck in the FX pane. |
| FX pad 4 | Beat interval on this deck. Also selects this deck in the FX pane. |
| FX pad 5 | Select Echo on this deck. |
| FX pad 6 | Select Flanger on this deck. |
| FX pad 7 | Select Spiral on this deck. |
| FX pad 8 | Select Slicer on this deck. |
| Crossfader | Both decks at full channel gain in the center. Either stop isolates one deck. |

The controller leaves SELECT, the piano keys, and the panel FX bank live.
Only the browser build assigns BROWSE and LOAD. The main cue and any
held preview belong to the loaded record. From pause, hold a saved pad
to play from its marker. Releasing it pauses back at that marker. To
continue, press PLAY before letting go. With the deck already running,
tap the same pad on successive downbeats to repeat a phrase by hand.

### Saving USB cues

Setting or moving the main cue and setting or clearing a hot cue update
RAM immediately. DJFM saves the edits together in internal flash after
about three seconds of quiet output with both decks stopped. Release
the platters and piano keys, finish previews and seeks, and close the
browser and LED lab.
A new edit or an audible effect tail restarts the wait.

**SAVE** pulses while a save is available. Press it to save sooner
after the effects have faded. In a build with `led-lab`, hold HOME
while pressing SAVE. SAVE alone still opens the lab.

A write briefly mutes output and pauses controller polling. SAVE stays
steady during the write. With both decks still stopped, wait for SAVE
to go dark (dim in the lab build) before powering off. A blinking SAVE
means the write failed. Press SAVE to retry. HOME reports unsaved
edits or a RAM-only cue if there is no USB fault.

DJFM keeps the 32 most recently used recordings across drives in slot
1. It never reclaims another application's slot. A recording is matched
by FAT32 volume serial, full path ignoring ASCII case, file size, and
the first 12 bytes. Renaming a file can lose the match. Cloned drives
or replacements with the same identifying data can recall old cues.
Loading the same track twice gives each deck a snapshot. The last edit
to each marker wins at the next load. The main cue and all eight pads
can coexist, including a main cue set at the start of the track.

Existing hot cues load without a main cue. The first save after an
edit upgrades the archive. Earlier firmware cannot read the larger
record. Loading a track alone never requests a flash write.

An absent serial, unreadable store, or a cache full of unsaved or loaded
records can leave edits in RAM only. Save before editing another full
batch. Rebooting loses unsaved changes. The demo records use RAM only.

PLAY blinks at 1.25 Hz when paused or previewing. It stays solid while
playing, including when your hand holds the platter still. CUE blinks at
2.5 Hz when paused away from the main cue or with none set.
It stays solid at the main cue. During playback it lights only if a main
cue exists. Occupied pads light steadily and briefly go dark on recall.

The Mix Ultra controls its FX bank lights. Enter FX on both sides.
Try pad 3 on A and pad 4 on B to control A's depth and B's interval.
Pads 1 to 4 assign FILTER. The FM-1 fills the selected knob's entire
background in mint for A or orange for B. A thin stripe marks the other
deck's assignment, on the left for A or the right for B.

Pads 5 to 8 bring that deck into view and highlight the algorithm name
in the same color. For example, press 3 and then 8 to adjust Slicer
depth. Changing algorithms preserves the knob assignment, depth, and
bypass state of an open bank. Switching from an 8- or 16-beat Flanger
sweep to another effect sets its interval to 4 beats.

In FX, the knob edits the saved value from wherever the knob sits.
Filter, Reverb, Depth, and Beat interval cover their full range in 60 of
the 127 MIDI counts. Small turns add up across messages. After connecting,
the first knob message establishes its position. Switching pads keeps
that position.

Press SEL on the FM-1 to bypass the selected effect while keeping the
knob assignment. Check ON/OFF on the FM-1 for the actual effect state.
To leave the FX bank, tap HOT CUE or another bank on that side. This
bypasses that deck's Beat FX and returns its knob to Filter.

Press FM-1 FX to show or hide the pane independently of the sound.
Leaving the last bank closes a pane that the controller opened.
A manually opened pane stays visible. In MIX, each enabled effect appears
under its deck's meter. An M prefix under both meters identifies Master.
Disconnecting the controller leaves the mix intact.

Power off the controller while holding a platter. The FM-1 should release
touch, bend, and momentary cue previews, keep the faders in place, and
resume scanning. In MIX turn **SELECT** left toward A or right toward B. The
FM-1 and Hercules share a crossfader. From center, eight detents reach
either end. SELECT navigates in the library and chooses which Beat FX
to edit in FX. To return both channels to unity, turn SELECT back to
center or move the Hercules crossfader. Turn the controller back on
to check reconnection and lamp refresh. If pairing fails, hold HOME
to record the error code and tap **ENV** to retry. For **BLE FAULT**,
read the stage on HOME and restart the FM-1. Panel playback remains
available.

## USB file browser

Run `./wavegraph-djfm/build-browser.sh` to try the browser with or without
the Mix Ultra. Connect one FAT32 stick directly through an externally
powered OTG adapter. The FM-1 needs external power on the USB bus. Use a
512-byte sector drive with FAT32 at the start of the disk or in an MBR
partition. Hubs, GPT, and exFAT are outside this experiment. The firmware checks
for chip ID `0x6f01` and relies on the [BSP's USB host DMA requirements][usb].

USB0 detects either a powered drive or a computer. A computer connects
over USB MIDI in the background. **USB Drive** stays unchecked and
the screen still says **Connect a powered FAT32 drive**. Only a mounted
drive supplies a library. The ordinary browser answers identity queries
as `FM-1_128` and shows **Install request blocked** on START. Only the
explicit Firmware Hub build accepts updates from a computer. The
dedicated bench's remote commands are absent. The Hercules stays on BLE.
Sleep keeps USB attached. Unplugging the computer returns the port to
detection and restores the setup screen or empty decks.

The detector also runs during drive recovery. A computer can interrupt
the eight-second wait. The D+ pull-down alone is insufficient evidence
because a charger can produce it. Allow up to two seconds to configure,
bounded by the original recovery deadline. A failed attempt returns to
detection with the same pending read and decks. A configured computer
retires the drive session, so returning to a drive starts a fresh library.

The USB player and Firmware Hub builds include key lock and `phase-fir`.
Each deck keeps one Q16 playhead for both channels.
CPU1 reconstructs each stereo frame with a 64-tap fractional-delay FIR
at the queue rate. The filter reads 31 extra frames on either side of
the central pair. At incomplete edges, both channels use linear
interpolation at the same position.
The cutoff is fixed per rate. Fast forward and reverse strokes can alias.

For a diagnostic build with linear interpolation and no key lock, run
`./wavegraph-djfm/build-browser.sh --linear`. It uses the same reader and mixer.
Compare CPU1 PEAK, XR, and BUF on both builds with the same two tracks,
including a sustained backspin and +8% pitch with a forward rim bend.

### Stereo key lock

CPU1 runs a phase vocoder alongside the stereo FIR. Each new track
starts locked at zero semitones. Older build commands that pass
`--key-lock` still produce the standard USB player.

1. In MIX, turn PRESETS to focus A or B. Check for a bright EDIT button
   and a padlock beside the Camelot key. The offset sits above the key.
2. Move K1 for A, K4 for B, or the corresponding Hercules tempo fader.
   BPM and playback speed change together. At `+0` the deck aims to
   keep the original pitch. Turn ALGORITHM to transpose the focused
   locked deck by up to two semitones in either direction. The rail
   shows the transposed Camelot key. The library keeps the original.
3. Tap EDIT to hear ordinary varispeed at the same playhead.
   Re-enabling lock recalls the offset. ARP still rescans the open
   library, and ALGORITHM still selects Beat FX in the effects bank.
4. Hold HOME while both decks play. `KLAB` means the last delivered
   block used both vocoders. `KLA-`, `KL-B`, and `KL--` identify one
   or neither. Verify CPU1 stays below 2,901 us and XR and BUF stay
   flat. Test first with one deck, then with two FLACs, EQ, and FX.

For a CPU1 peak that includes a locked hop, HOME shows that block's
stage times in microseconds in place of the MIDI line while lock is
audible. F includes onset detection and both forward transforms, P tracks
and rotates peaks, I covers both inverse transforms, and O covers the
overlap and PCM conversion. FIR and mixing contribute to the total only.
Unlock both decks to see the MIDI line again.

While a deck plays with lock enabled, the refill interrupt gives the
current block up to 242 us from the start of service to arrive. A stale
block never gets extra time. The DAC clock and XR reporting stay unchanged.

Each hop places a 1,024-frame stereo window on the existing transport
clock. The decks alternate every 128 DAC frames. Both channels use the
same peak rotations. The hardware FFT and COPEX handle transforms and
phase arithmetic. A separate FIR clock sets musical pitch. See the
[DJFM adapter](src/key_lock.rs) and the shared
[wavegraph-vocoder](../wavegraph-vocoder/) engine with its
[phase tracker](../wavegraph-vocoder/src/phase.rs).
Wide attacks can mask sustained music, so the tracker holds the previous
clean spectrum for up to about 45 ms. Dense attacks may still sound rough.

Scratching plays the original audio directly. Rim nudges change tempo.
The deck also uses ordinary FIR while it primes (about 23 to 26 ms),
after a cue, or if the decoder cannot supply the full analysis window.
An FFT fault disables both locks until reboot and displays a HOME warning.

To compare the portable vocoder and WaveGraph DJ's WSOLA at both
tempo limits on the host, run the following command. It reports the
frequency of a 440 Hz tone and the timing error of a separate pulse.
This uses the software FFT and portable FIR. The mixer tests cover
the board's lane scaling, resampling banks, and alternating deck schedule.

```sh
cargo run --locked -p wavegraph-djfm --features key-lock --example compare-stretch
```

Even with both locks off this build reserves 52 KiB from the two stereo
queues for processing. Each ring holds 11,520 frames, with a 1,920-frame
history target and up to 9,600 ahead (200 ms at 48 kHz and
normal tempo). A long backspin can require an earlier USB read sooner.
The linear comparison build retains 18,176 frames per deck, with
6,144 frames of history and up to 12,032 ahead.

### Key Sync

In MIX, turn PRESETS to focus the deck you want to change. With both
tracks locked and their keys known, **LFO** lights when a compatible
shift fits the two-semitone range. Tap it to match the other deck's
current key. LFO blinks on the matched deck. Tap again to return to
`+0`. Turning ALGORITHM takes over the offset manually.

DJFM chooses the smallest pitch change from the current offset. It
accepts the same Camelot number on either ring or an immediate neighbor
on the same ring, including 12 next to 1. For example, against 10A,
an 8B recording at `+0` shifts up two semitones to 10B. A missing match
leaves LFO dark. A new estimate or a change on the other deck never
retunes the mix automatically. Key Sync leaves tempo and the crossfader
alone.

### Startup and library

The scratch and its 1.02-second animation start when the first full
splash frame reaches the LCD, even with a drive already attached.
After the splash, **Waiting for USB+Bluetooth** shows two checkboxes.
The drive checks in after FAT32 mounts and the initial listing succeeds.
Its volume label replaces USB Drive when available. The advertised name
replaces Bluetooth Controller when MIDI is ready. Once both are checked,
**Let's go!** appears for a second, then the two empty decks appear.
Press SEL or click BROWSE to open the library. Both title rows reserve
the same space on the right for the status lights and crossfader.

- For panel-only use, wait for **SEL** to pulse alongside the prompt.
  It starts bright, fades to 5/128 duty, and returns to full brightness
  every 2.56 seconds. Press during the fade to go to the decks and
  stop the radio until reboot. Release SEL and press it again to browse.
  SEL also pulses on the mix screen when both decks are empty. It stays
  lit in the library and once a track is loaded.
- **HOME** goes straight to the decks and keeps the radio active.
  While a computer owns USB0, HOME can skip the intro but the checklist
  stays up. Unplug the computer to resume drive detection. Turn PRESETS
  to choose the panel deck before or during browsing.

The file browser and both decoders use one read-only logical disk. If a
USB transfer fails, the USB task reconnects in the background. The picker
keeps its position, and the playheads keep moving while buffered audio
remains. When a queue runs dry, that deck waits at the same source position
and resumes after 3,456 samples have arrived or the reader reaches EOF.
A forward deck rebuilding that minimum after a stall gets priority over
a reverse fill or search on the other deck.

LOAD checks the selected file on the current USB drive before replacing
anything, even on an empty mixer. If the other deck holds a track, LOAD
checks both in A, B order. A paused partner counts too. This covers WAV,
AIFF, AIFF-C, MP3, native FLAC, and AAC in ADTS or M4A.

DJFM reads from the beginning of each file in deck order, using the
normal decoder and a separate history. It skips timing the header
and first packet, then times two windows of at least 3,456 source
frames each. Between packets it gives a playing deck priority.
**Deck buffering - retry LOAD** means the playing deck needs more lead.

DJFM uses the slower window's read and decode time per second of source
audio. A quiet FLAC intro can fit in the first USB read. After warm-up,
the trial decodes up to 32 consecutive FLAC packets of 32 bytes or less
before starting the windows. This can get past about three seconds of
constant audio at 44.1 kHz with 4,096-sample blocks. A longer or more
complex intro can still hide the cost of decoding a later passage.

For FLAC with enough data left, DJFM also times an 8 KiB read and uses
the remaining audio bytes and STREAMINFO sample count to estimate the
average USB cost. If the sample count is unknown, it assumes uncompressed
stereo at the file's bit depth. This USB estimate sets a minimum for the
measured cost. Adding it to a decode window would count USB reads twice.

DJFM budgets both decks at +8% even if the faders are down. One track
or the pair together can use up to 900 ms per second. The other 100 ms
are an estimated allowance for analysis, queue updates, and scheduling.
An expensive first track may leave little room for a second one.

- **Unsupported track - USB too slow** means the selection exceeds
  900 ms/s at +8%, even if the other deck is empty.
- **USB too slow beside A** or **USB too slow beside B** means the
  selection fits alone but fails alongside the named deck.

The picker keeps the old track and its cues. Try a lower-bitrate file
or a faster drive.

The trial does not publish audio or train the analyzer. Short clips
contribute only complete windows. Format errors keep their usual notices.
A pass cannot predict later bitrate peaks, retries, fragmentation,
or the extra demand of a temporary pitch bend.

The audio reader tracks two contiguous sector ranges. It first reads a
single sector. If the next sector follows, it reads through the next
four-sector boundary (eight with `usb-read8`), clipping at the device end.
The second range lets the decks alternate without discarding each
other's data. Two more slots keep isolated reads, so crossing a cluster
boundary on one deck can leave the other deck's FAT entry in cache.
The reader uses the FAT32 boot sector to find the start of the data
area. Reads before that boundary stay in the two isolated slots. Even
adjacent FAT lookups leave both audio ranges intact, and a FAT miss
between consecutive audio sectors still allows read-ahead. Only an
exact sector match can satisfy a request. This also applies to audio
turns during directory and ANLZ scans.

The cache belongs to the current USB connection. It holds ten sectors
by default (5,120 bytes) or eighteen with `usb-read8` (9,216 bytes).
Non-audio requests clear the tags. A disconnect drops the entire cache.
After a failed or interrupted read, the server replays just the requested
sector once the drive passes verification. Read-ahead can resume on the
next sequential request. After three interrupted or failed multi-sector
reads on the same logical mount, the server uses single-sector commands
and keeps both isolated cache slots. A quick reconnect keeps the count.
A new mount starts at zero.

When either playing deck has less than 200 ms left, the shorter queue
gets priority and the display waits at least 30 ms between paints.
Below 100 ms it waits at least 60 ms. Controls and audio keep their
normal cadence.

During audio reads, Service coalesces self-wakes from the polled driver.
It yields after 256 local polls or a soft budget of 250 microseconds,
whichever comes first, and explicitly requests another turn. This also
covers the command and status wrappers in IRQ mode. An armed IRQ batch
ends local polling immediately. Non-audio reads use the normal task
waker throughout. Panel and DAC interrupts and recovery deadlines remain
in effect.

The port and FAT reader share one task. If the reader asks for the next
audio sector after the port has already polled, the task can pass control
back to the port immediately. It allows up to four extra polls
(eight during a hinted PCM read), checks a 250 microsecond budget
between polls, and yields when a physical read is still pending. The two
cache ranges retain the same handoff budget at either width.

The first reconnect starts detection immediately. The BSP requires 25 ms
to settle and 100 ms of stable samples. Further storage attempts back off
50, 100, 200, then at most 400 ms each, overlapping detection. An
outstanding read has one eight-second
recovery budget, including re-enumeration and its replay. Successful
enumeration alone cannot renew that budget. Hold HOME for the last USB
fault, including faults that recovered without a dialog.

The USB task discards the physical port, bus, device, and drive on each
failure. Before continuing the logical mount it checks the capacity and
rereads up to twelve sampled sectors, including the FAT32 volume serial,
root directory, and recent data. This detects accidental swaps. Identical
clones and changes outside the sample can pass. Use a read-only library
and do not edit it during a set. A different or unidentifiable drive starts
fresh. If the connection stays down, **USB drive unavailable** appears,
the decks clear, and background probes continue. No write or LOAD is
replayed. HOME dismisses the alert and returns to the decks.

The first panel load defaults to A. The two
headers show the loaded records while you browse. LOAD checks the file
by reading up to 12 bytes, then replaces the stopped deck immediately.
You can mix any two of these stereo formats. ANLZ is optional.

| File | Sample rate | Encoding |
| --- | --- | --- |
| MP3 | 44.1 or 48 kHz | MPEG-1 Layer III |
| AAC | 44.1 or 48 kHz | AAC-LC in ADTS (`.aac`) or a nonfragmented `.m4a` or `.mp4` file |
| FLAC | 44.1 or 48 kHz | Native FLAC, up to 4608 samples per channel and 28 KiB per frame |
| WAV | 44.1 or 48 kHz | Packed 16-bit or 24-bit integer PCM, including extensible PCM |
| AIFF | 44.1 or 48 kHz | 16-bit or 24-bit integer PCM, including AIFF-C `NONE`, `twos`, and `sowt` |

All browser builds include [AAC playback](src/stream/player/aac.rs).
CPU0 decodes MP3 with software DCTs and AAC with a software FFT for
the inverse MDCT. CPU1 owns the hardware FFT for key lock. Each AAC
deck keeps its own overlap and noise history. Decoding borrows 5,120
float slots in the unused tails of the shared PCM planes.

ADTS supports one 1,024-frame block per packet and skips an optional
CRC without checking it. The [M4A reader](src/stream/player/aac/m4a.rs)
expects an initial `ftyp` and a first track with one
version-zero `mp4a` description with `esds`, one media extent,
32-bit chunk offsets, `stsz` sizes, and at most eight `stsc` runs.
Playback includes encoder priming and padding. Edit lists, encrypted
tracks, HE-AAC, and ALAC are outside this implementation.

DJFM accepts stereo recordings at 44.1 or 48 kHz. Higher rates can
starve the other deck because the player must first read the full
source stream from USB. Resample those tracks before exporting them
to your drive. For a 96 kHz AIFF, use a 48 kHz copy. Packed 16-bit and
24-bit PCM both work. Float WAV, RF64, and compressed AIFF-C are
unsupported. DJFM rounds AIFF rates to the nearest Hz before matching
the source clock.

The browser shows the filename extension. The decoder checks the bytes
when you load the track. A two-second dialog names the deck and the
reason for a rejected load. Its short label stays beside the track.
**RATE** means an unsupported or invalid sample rate. For example,
a 96 kHz file shows **Detected 96 kHz** at the bottom of the dialog.
If DJFM cannot decode the field, it shows **Invalid sample rate**.
**CHANS** requires stereo.
**BLOCK** and **PACKET** indicate the FLAC limits above. **BITS** and
**CODEC** flag unsupported PCM widths or encodings. **AAC** indicates an
unsupported AAC profile, packet, or container layout. **ERROR** means
a read or decode failed. An unsupported track leaves the other deck live.
Only a terminal USB failure or a new logical mount invalidates both assignments.

Press PLAY after the initial **READING** finishes. REC or SHIFT + CUE
returns that deck to the beginning and pauses it. At the end, the track
reopens paused. During **SEEK**, PLAY can latch a held preview and a
new recall can replace an earlier request before the decoder is ready.

The clock shows the requested time above **SEEK** on the next display
update. The cue flags and playhead move there even if the lane has no
peaks yet. The overview cursor waits for a known track length or for
playback to catch up. If the track has exported detail, DJFM reads the
sector under the new playhead first. Urgent waveform reads on the other
deck continue while the decoder searches. A new cue supersedes the old
target at a packet boundary. An active USB transfer runs to completion.

The [cue gestures](../wavegraph-dj-core/src/lib.rs) use the source frame
that reached the DAC. A buffered jump moves the read position within
that deck's ring. For longer jumps, the [reader](src/stream/player/seek.rs)
keeps packet boundaries for saved cues, restores a FAT cursor, and decodes
up to the requested frame. For MP3 it warms up the bit reservoir. For
AAC it requests up to two extra packets to rebuild the overlap and window
history. The two decks still take turns one packet at a time. A jump into an unvisited
part of a compressed file can take time. PCM can skip directly by byte
offset. All bookmarks stay in RAM.

Touch the platter to hold a playing record. Turn the top to scratch
in either direction, then release to resume. A paused deck stays paused.
Try the outer white keys for the same back-and-forth motion on the FM-1.
Rim messages bend a playing deck and move a paused one in smaller steps.
The black keys still nudge. Ordinary scratch playback is limited to two
source frames per DAC frame. SHIFT searches at five times normal speed.
Forward search stops at the last decoded sample when paused. While
playing, it leaves 3,456 frames for the motor (72 ms at 48 kHz) until
the decoder confirms EOF. Backward search can request an earlier window.
Hot cues and rewind still use absolute track positions.

The USB player targets 1,920 frames of scratch history (44 ms at
44.1 kHz or 40 ms at 48 kHz). Native FLAC and MP3 can also reuse recently
played samples until the next packet needs their space. FLAC packet
bookmarks use the memory that MP3 needs for its decoder on the same
deck, leaving both PCM rings intact. Keep scrubbing backward to request an
earlier window. Holding the reverse key or turning the unshifted platter
backward fills earlier samples into the existing ring and keeps overlapping
ANLZ rows visible. The screen keeps the last usable waveform while waiting
for a new window from the same track. Release to resume
the previous play or pause state at the new position. Reverse travel
can still pause on slow drives, long backspins beyond the recent packet
index, or MP3 decoder warmup. It stops at the start of the track.

For an MP3 backspin, DJFM measures the bytes between packet boundaries.
When they cover the 511-byte bit reservoir plus a full synthesis packet,
the reader can start closer to the requested audio. Otherwise it allows
ten warmup packets, or starts at the beginning of the track.

Discarded MP3 packets rebuild the bit reservoir without synthesizing
PCM. DJFM still decodes the last full packet before the requested
audio to restore filter history. A long MP3 cue search also skips
synthesis outside the visible history, then decodes the last two
seconds of peaks above the playhead. BPM and key estimation wait
until the seek finishes. The first jump after loading a saved cue
still has to locate packet boundaries on the drive.

The beat effects follow the recording BPM, adjusted by pitch and bend.
A sync link uses its unrounded target. Until analysis finds a tempo,
the base clock runs at 128 BPM. Implausible rates below 3 BPM use
the same fallback. Scrubbing moves the modulation phase without
retiming feedback. Pause keeps the last repeat spacing while the
tail decays. The meters and deck readouts sit on black. Adjusted BPM
and pitch are mint on A and orange on B. The Camelot key and clocks
stay white. With key lock off, the rail shows the original
key and pitch follows tempo. There is no gapless trim in this image.

| Action | FM-1 | Mix Ultra |
| --- | --- | --- |
| Crossfade A to B | Turn SELECT in MIX | Move the crossfader |
| Match the focused deck's key | LFO in MIX, tap again for +0 | Use the FM-1 |
| Open the browser | SEL in MIX | Turn or click BROWSE, or press either LOAD once |
| Choose the destination deck | Turn PRESETS, including in the picker | Use the numbered LOAD button |
| Move the highlight | Turn SELECT | Turn BROWSE |
| Enter a folder | SEL | Click BROWSE or press either LOAD |
| Load the highlighted file | SEL for the focused deck, stay in the picker | (1) for A or (2) for B, return to the decks |
| Go up | SEL on `..` | Click BROWSE on `..` or SHIFT + BROWSE |
| Return to the decks | HOME | Use HOME on the FM-1 |

The test image opens with a short scratch over filtered noise. Start
with MASTER low. The waveforms follow the same moving head as the startup
sound. Loading a track interrupts the intro.

A folder, missing file, or playing deck leaves the picker open. Hercules
LOAD returns to the decks after assignment. A later decoder error appears
on the selected deck. After a browser action fails, tap HOME
to exit, release it, and hold HOME again. A retained USB error line replaces the bottom row
of counters until reboot or the next failed action. Photograph the
whole line. No log file is written to the drive.

The first library page depends on the drive. A catalog starts on the first
artist folder, or the first song if there are no artist credits. Click
BROWSE or press SEL to open a folder. Songs inside are sorted by title.
The folder's first row, `..`, and SHIFT + BROWSE both return to the
previously highlighted artist. Uncredited songs follow the folders at
the root. Turn back to the first row for **Files**. This shortcut leaves
any real folder named Files on the drive accessible. At the root of
Files, `..` returns to the library. On a drive without a catalog the
root has no parent row.

Track titles start two pixels from the edge. The selected row pauses for one second,
then scrolls through the full line when it overflows, for example
`Feeling of the Raindrop (Original Mix) [127BPM, 4A, FLAC]`.
Unavailable fields are omitted. The picker and both deck rails use
Camelot notation. The details strip keeps the exact tempo.
DJFM keeps up to 16 recent estimates in
RAM until rescan or unmount. Files matches the full path and size. The
catalog can match only the path, and exported fields take precedence.
Estimates are hints and can change as more audio is decoded.

1. A compact WaveGraph OneLibrary snapshot named `tracks.json` in the
   drive root takes priority. The highlighted track shows artist, exact
   BPM, and key when known.
2. Without a usable snapshot, the reader looks for the separate Device
   Library at `PIONEER/rekordbox/export.pdb`. It joins each track to its
   artist and key by ID. The index holds 64 artist pages and 24 key names.
   If the artist is unavailable, DJFM tries the artist folder under
   Contents. These catalogs can differ. DJFM labels the source in use.
3. On a drive with only `PIONEER/rekordbox/exportLibrary.db`, the browser
   shows OneLibrary with a preparation hint and a working Files entry.
   A plain USB stick opens directly in its root directory.

Use the [desktop OneLibrary exporter](../wavegraph-media/README.md)
to read the native SQLCipher database. For encrypted exports supply your
database passphrase in `WAVEGRAPH_ONELIBRARY_KEY` on the host. The FM-1
never needs the passphrase. Run the following from the workspace root
with the exported volume mounted at the indicated location.

```sh
cargo run --locked -p wavegraph-media --features onelibrary-db \
    --example onelibrary_snapshot -- /Volumes/MUSIC > tracks.json
```

After a successful export, copy the resulting file to the root of that
same stick. The snapshot contains readable metadata. Refresh it after
each rekordbox export. The firmware groups and sorts before shortening
names for the LCD. ASCII case is ignored. The sort key holds up to 255
UTF-8 bytes. Longer artist names stay ungrouped. The picker scrolls one row at a time. A catalog scan
keeps six entries and their file positions plus the next six when
available. Moving beyond that cache requires another scan.

Rest on an artist, folder, or the virtual Files entry for 400 ms to
start reading ahead. DJFM checks for audio and input work between
entries. It spends at most 128 idle turns per selection and only starts
a read when each loaded deck has at least 217 ms in reserve at +12% or is at EOF.
Opening early resumes the scan. Moving away drops the preview. Long
names can end speculation early. The visible list always uses full sort
keys. Large folders and artists can still take time to open.

The reader skips playlists. The compact v1 snapshot reader supports
files up to 64 MiB and requires each track
row and the preceding partial sector to fit in 4 KiB.

Files keeps `..` first, then folders, then music files. Each group
sorts by full name, ignoring ASCII case.
The scan also keeps up to six entries ahead. If a sort key would
overflow the smaller lookahead buffer, DJFM rescans at the boundary
to preserve ordering. The player gets a turn every eight entries.
Hidden entries and macOS sidecars stay out of the list.
Long labels keep both ends of the name. The
LCD substitutes `?` for unsupported characters. Paths can be up to 1,024
UTF-8 bytes long with up to 24 levels of folders. Tap ARP to rescan a
mounted drive. Rescanning or losing the drive empties both decks. DJFM
continues checking for a drive on the mix screen.

### Scrolling waveforms and analysis

Each USB waveform scrolls upward through a centered green playhead.
Two seconds of source audio fit above it and two below, even with FX
visible. A thin horizontal line marks the start and any known end.
The centerline continues through silence and undecoded audio. Beyond
the track, the lane stays black with no centerline. A white triangle
on the left marks the main cue. Eight colors distinguish hot cues on the
right. Nearby triangles move sideways to keep their time positions exact
to the displayed bin. Pitch and bend change how fast the audio scrolls.

DJFM and the desktop app share a three-band crossover and palette.
Bass is red, midrange green, and treble ice blue. DJFM compresses the
mid signal to seven hues. The five-bit height comes from the louder
channel so opposite polarities cannot erase the peak. Both decks and
the desktop use green (`#68D84A`) for peaks without color information,
including monochrome previews. No analysis files are written to the drive.

With rekordbox PWV5 color detail, the scrolling waveform uses the
export's RGB channels mapped to the seven DJFM hues. A peak keeps its
color as you jog across it, even with playback stopped. The export and
the live crossover can assign different colors to the same sound.

Monochrome PWV3 stores intensity in its upper bits. DJFM can only
color these peaks after decoding the matching PCM. With the full
scratch history retained, the standard USB build has room for 9,600
frames ahead of the playhead, about 200 to 218 ms. Most of the two
seconds below it can stay green even on pause.
When equally tall peaks share a pixel, a measured hue wins over green
fallback. New measurements repaint the lane even if the deck is stopped.

When a catalog track may have exported detail, the centerline and
playhead appear first. The lane waits for the export, a confirmed miss,
or up to half a second after **READY**. PLAY takes priority immediately.
Live peaks and a late export use the same scale. Files mode has no
wait. Audio and the overview stay live. Returning to a cue within the
same track skips the initial wait. The display saves up to two seconds
of peaks on each side of the master cue, or at the start until a cue
is set. This preview covers only positions already displayed. It cannot
speed up audio seeking or replace missing samples.

- **Exported detail** prefers rekordbox PWV5 and falls back to PWV3.
  DJFM follows the catalog's analysis path, checking the DAT file and
  then its EXT companion for color. It validates each file before
  saving the position of the detail data. The player normally reads
  one 512-byte sector with four seconds of detail left.
  Below 200 ms of audio on either playing deck, it waits until three
  seconds of detail remain. This leaves one second to refill before
  the gap reaches the bottom of the screen. Below 64 ms, audio always
  goes first. Each sector gives the audio scheduler another turn.
  During reverse playback, losing the oldest row keeps the remaining
  export heights and their timing intact. Live peaks fill missing rows
  above the needle while the previous sector loads.
  Each pair of 150 Hz columns gives one peak in a 768-bin ring. A
  512-byte read supplies 128 color or 256 monochrome peaks. Each
  companion file is limited to 4 MiB.
- **Live detail** uses the actual decoded PCM when there is no usable detail
  window, even when a PWAV overview exists. Files mode always uses this
  path. The decoder keeps 256 peaks, one per 512 source frames. With full
  scratch history in the standard build, up to 9,600 frames remain for read-ahead
  (218 ms at 44.1 kHz or 200 ms at 48 kHz at normal speed). After a backspin,
  the display keeps peaks ahead of the returning playhead until the ring
  reuses their slots. The lower edge can still go blank for audio that has
  yet to be decoded.

The horizontal strips show PWAV when available. Otherwise an overview
fills as the track decodes. DJFM uses the declared frame count for
PCM and FLAC with a known duration. A byte-position estimate for other
files can drift with variable bitrate and large tags. This estimate
does not drive the vertical lane.

The large BPM digits follow the tempo fader. A smaller digit shows tenths.
For example, 128.50 BPM at -1.2% gives 128.50 x 0.988 = 126.958, displayed
as 127.0. Momentary nudges leave that target steady. The catalog retains
the original value. Pitch and key follow, then elapsed
source time and, with a known frame count or detail length, time remaining.
An exported BPM or key takes priority independently. A tilde on the BPM
label or before the key marks a local estimate from the average of
the left and right channels before pitch and effects.
Press PLAY to collect evidence. The tempo detector looks for a pulse
between 60 and 200 BPM after six seconds of signal and checks again
every two seconds. Key detection needs at least eight tonal windows
(about two seconds of pitched audio) and scores major and minor keys.
Silence, drums, or an ambiguous intro can leave either field blank.
Half-time and double-time readings are possible. An accepted estimate
drives Beat FX until an export supplies a more reliable tempo. A sync
link keeps the tempo captured when engaged until you unlink the decks.

CUE retains the accumulated overview and estimates. Replacing a track
or retiring its logical mount clears them. All generated data stays in SRAM.
DJFM never writes to the DJ drive. It saves USB main cues and hot cues
in internal flash while both decks are stopped.

For a hardware check, start one MP3 on A and browse for a different MP3.
Verify that LOAD 1 protects A and LOAD 2 returns to the decks with the
new title on B. Start B, crossfade between them, then pause and
rewind just B. Hold HOME and check BUF (deck blocks missing decoded
samples), XR (DAC misses), GAPS (MIDI), and CPU1 (peak mix time in
microseconds, with about 2,901 available per block).

On HOME the bottom row identifies the active decoder on each deck.
For example, **A:FC B:M-** means FLAC with full color detail on A
and MP3 with live peaks on B. **A** means AAC. **P** covers WAV and AIFF.
The suffix **C** means a complete PWV5 window, **+** means a complete
PWV3 window, **~** means partial coverage, and **-** means no rows
have arrived. **LAST USB** reports a saved fault, including one that
has already cleared. The current deck labels follow the message when
space permits.

In the browser build A and B show milliseconds of decoded audio ahead
of each playhead, or available history while holding reverse.
IN and RUN each show A+B in milliseconds per second of
source audio. Each deck gives an initial estimate after 3,456 frames,
then updates after each full second of source audio. The first full
second includes those initial frames. Loading or restarting a decoder
clears the reading until it has enough data. IN covers the reader from
request to publication, including USB waits. RUN excludes the gaps
between polls, retaining parsing, decoding, analysis, and interruptions.
The USB host runs beside the reader. Its transfer work and scheduler
delays both contribute to the gap between IN and RUN. Compare IN, the
queue leads, and changes in BUF first.
At neutral pitch a sustained IN sum above 1,000 means the two readers
cannot keep up together. A single high reading can reflect loading or
a retry. For a deck playing at +2.3%, multiply its IN value by 1.023
before adding the two costs. Compare several readings over the same passage.

**LAST LOAD** shows the last completed trial's A+B estimates in the same
units as IN, before the +8% allowance. An empty deck contributes zero.
After a refusal these numbers describe the proposed mix, while IN still
describes the tracks on the decks. Multiply the sum by 1.08 to compare
with the 900 ms/s budget. For example, 690+0 fits, as does 690+143.
At 690+144 the second track would take the pair over budget.

### Compare four and eight sectors per USB read

These optional diagnostics use the ordinary USB browser with key lock.
Build the control first and keep each image before building the other.

```sh
./wavegraph-djfm/build-browser.sh --features usb-meter
./wavegraph-djfm/build-browser.sh --features usb-read8
```

The second feature includes the same meter. It doubles both read-ahead
runs to eight sectors each. It still allows four fresh cache handoffs
per task poll and the same 250 µs soft budget. The FLAC trial drains
one configured run and keeps the timed sample at 8 KiB.

The extra 4 KiB lives in the USB future on CPU0's user stack. Only
the eight-sector diagnostic reserves 44 KiB there instead of 41 KiB.
Check the linked image with the browser stack profiles, including the
4 KiB radio startup margin, before testing a new revision. SRAM is
tight. The supervisor, CPU1 and guard reservations stay in place.

The meter accumulates completed reads with HOME closed. Opening HOME
displays the latest fresh report. Changing HOME alone replaces only the
240 × 56 header (240 × 38 without overviews), preserving the waveform lanes.
During playback, jogs and scrubs, routine header changes refresh at most
four times a second. Link, radio status, fault and LOAD changes bypass
that limit. A pending change survives until the next refresh.

Hold HOME with BLE connected or off after a LOAD trial. Two rows
replace LAST LOAD and the normal BLE or key lock timings while read
reports are fresh. Pairing and fault messages still take priority.

- **L** shows the last trial as A+B. **T** is elapsed wall ms, ending
  on the first completion at least one second after the previous report.
  **S** counts 512-byte sectors, **C** successful drive read calls and
  **U** single-sector calls.
- **D** gives total elapsed read ms from first poll through completion.
  **G** is the part of D between outer polls. An armed packet can finish
  during G. Polling, copying, interrupts and device waits can all be in
  D minus G. **M** gives the longest call rounded up to ms.
- **4=x/y/j** or **8=x/y/j** shows the configured width. For full-width
  calls, x is mean µs when starting at the end of the preceding successful
  call, y is mean µs when starting elsewhere, and j counts the latter.
  Zero can mean no samples. The first read after reconnect has no
  predecessor. **1=** means the mount disabled bursts after three
  failed or cancelled bursts. The server reports that state directly.

Counts include FAT, waveform and LOAD reads. A drive call can retry
internally. Failed calls and cancelled sessions do not publish a sample.
A call is charged to its completion interval. Skip idle or LOAD intervals.
D/T is the fraction spent in drive reads. Compare D/S and S/C over
several intervals of the same passage at the same speeds and settings.
A jump can also mean a FAT lookup or a new extent of the same file.

Compare both runs at matching playhead positions before and during
starvation. Use changes in BUF, both leads and XR to judge the result.
Lower D/S with longer M can still cost a deadline. If average latency
for adjacent full eight-sector reads approaches twice the four-sector
value, very little of the time is fixed per command. A much smaller
ratio suggests the larger reads amortize meaningful fixed overhead.
G alone cannot distinguish device delay from delayed packet service.

### Play two PCM tracks with queued reads

From the workspace root, build the opt-in USB player with key lock.

```sh
./wavegraph-djfm/build-browser.sh --features pcm-queue
```

At normal speed, stereo 16-bit PCM needs four bytes per frame. A
44.1 kHz track alongside a 48 kHz track needs 368,400 bytes/s. Two
48 kHz tracks need 384,000 bytes/s, before USB and filesystem overhead.

The decks share one slot for a second 4 KiB read. Switching decks at
a packet boundary can evict that data before the first deck uses it.
Only WAV and AIFF packets that need bytes beyond the first run can
queue a second READ(10). A header read, a seek without a known packet
range, or a FLAC, MP3, or AAC frame keeps ordinary multi-sector reads
without chaining. Both `pcm-queue` and `usb-queue` use this policy.
FAT still supplies each requested sector. A packet hint never advances
the cursor or changes sample conversion, resampling, or key lock.

This mode includes eight-sector reads, whole-command USB0 interrupts,
one queued successor, and HOME diagnostics. It uses the existing two
cache pages. Follow the queue and stack checks below before adopting
a new image. Omit the features for the standard browser.

CI builds the `wavegraph-djfm-pcm` app-only artifact with
`./wavegraph-djfm/build-browser.sh --features pcm-queue`.
For the pi32v2 toolchain and package recipe, see the `pcm` job in
[DJFM CI](../.github/workflows/wavegraph-djfm.yml). Check the linked
ELF with `bash wavegraph-djfm/tests/pcm-stack.sh "$elf" reports` using
GNU nm, jq, Rust, Stackgauge, and pi32v2 llvm-objdump. These
measurements cover selected call paths. They do not bound every
possible interrupt interleaving.

### Compare polling with USB0 interrupts

Use `fm1` 0.3.7 and `fm1-fat32` 0.3.1 or compatible later releases.
Use the same qualified drive, read width and passage for each pair of
builds. Keep the USB0 host's hardware
qualification requirements in force. Build with the project's pi32v2
toolchain, which supports evaluating conditional tasks before RTICX expands.

```sh
# Eight-sector polling control, then interrupt-driven bulk IN
./wavegraph-djfm/build-browser.sh --features usb-read8
./wavegraph-djfm/build-browser.sh --features usb-read8,usb-irq
# Four-sector polling control, then interrupt-driven bulk IN
./wavegraph-djfm/build-browser.sh --features usb-meter
./wavegraph-djfm/build-browser.sh --features usb-irq
```

An armed snapshot can be stale. Service polls the same future again
with its real waker before sleeping. The BSP checks completion and
registers the waiter under one lock. If completion beats the snapshot,
the next local poll or bounded self-wake picks it up.

IRQ 9 runs at priority 2. TIMER5 calls the watchdog on the 100 Hz
logical tick. Service and Draw stay at priority 1. EP0 and
EP1 RX take turns using the same full 2 KiB DMA arena. The other host
array grows to 4 KiB and stays CPU-only for this attachment. A 4 KiB read
uses one READ(10) and one 64-packet batch, with no task handoff in the
data phase. The IRQ copies each retired packet into CPU staging. Only
Service copies the batch into the sector cache. At the same width, both
builds reserve the same cache. IRQ builds move 2 KiB of the supervisor
stack reservation to staging, leaving 42 KiB. Verify the final image's
stack gap and startup margin for each feature combination. In addition to
the six browser paths, use `tests/stack/usb0.toml` from USB0 and
`tests/stack/usb0-watchdog.toml` from TIMER5 on the supervisor stack.

### Compare data-only and whole-command interrupts

Build the data-only control (D64) with `--features usb-read8,usb-irq`.
For C66 use `./wavegraph-djfm/build-browser.sh --features usb-command`.
This enables both features and lets USB0 advance the two wrapper
transitions of full eight-sector reads, following
[substatica’s FLUTTER](https://github.com/substatica/flutter-fm1/blob/27bcdef17658a3ef5937696aa4f95e86138a74bf/docs/DESIGN.md#L468-L511).
Service submits the command, checks status, drains the 4 KiB stage and
submits the next read. Shorter reads retain the normal path.
I and W still count data packets. The USB66 bench also counts wrapper
assists and measures pairs with the second request already prepared.

C66 takes an additional 256 bytes from the CPU0 supervisor stack,
leaving 42,752 bytes. Add the `usb0-cbw` and `usb0-csw` stack profiles
and both `usb0-watchdog-*` counterparts. Repeat the player setup and
catalog checks. The BSP supplies the standalone `usb66-stress`
example and its qualification guide in `docs/usb-dma/usb66.md`.

### Compare a queued successor with C66

Build the experiment with `./wavegraph-djfm/build-browser.sh --features usb-queue`.
Qualify `usb-queue-stress` first. The
ownership argument and read-only procedure are in the
[BSP queue notes](https://github.com/fm1-rust/fm1-rust/blob/fm1/v0.3.7/docs/usb-dma/usb66q.md).

For an eligible PCM packet, the first read must continue a cached AUDIO
run at an eight-sector boundary. The two full eight-sector reads must
fit within one confirmed FAT32 data cluster.
Both ranges must fit on the device and volume. An eight-sector cluster
cannot qualify. The queue predicts a physical read only. It never moves a
file cursor or gives the decoder credit for a predicted sector.

The two existing cache runs move out of the task frame into permanent
storage. The queued build reserves 37,120 bytes for CPU0 startup
and 41 KiB for its supervisor stack. The interrupt gets exclusive
ownership of the evicted page for the first read and fills the BSP's
usual 4 KiB stage for the second. The other run remains intact.
Service can publish the first requested sector while the second read
runs. Further requests, including hits, wait for the pair to retire.
An intervening physical transfer can evict the staged result.
Ordinary session exit withdraws interest and retains the owner
through the original deadline. Errors or timeout still end the attachment.

For this feature replace the session stack profile with
`cpu0-queue-session.toml`, and add `usb0-chain`, `usb0-victim` and their
`usb0-watchdog-*` counterparts to the C66 checks. Keep the startup
reserve and inter-stack gap checks on the exact linked image.

On queue builds HOME shows D (read wall time in ms), Q (issued pairs),
H (promoted successors), X (maximum CSW-to-CBW gap in µs), the current
read width and W (watchdog data packets). One pair counts as one call C
and 16 sectors S. A hit may occur in a later window. Compare H and Q
over a whole passage, together with BUF, XR, and reserve minima.
Expect Q to stay at zero when both decks play compressed files. During
steady PCM playback, a low H/Q ratio means many second reads went
unused. Keep C66 as the control.

Qualify on expendable media first. Compare every byte against a known
pattern across sector 4 and sector 8. Check enumeration, control retries,
unplug during each phase, reattachment, and switching to MIDI and back.
Verify EP0/EP1 DMA retirement and reset drainage on the actual board.
For the playback comparison, collect counters with HOME closed, then
repeat with the same diagnostic redraw policy on both builds.

In the second HOME row, the number after M's value is the read width.
**I** counts data packets retired by USB0 and **W** counts data packets
retired by the watchdog since the previous sample. Expect about eight
packets per sector on clean reads. A high W fraction suggests checking
interrupt delivery before interpreting throughput. G now includes useful
interrupt work. Compare D/S, the longest call M, BUF growth, XR and the
two reserves through the same section. Check data integrity, error recovery,
unplug during a read, rescan and MIDI handoff before any live use.

### Additional playback checks

Load a single rekordbox track with color detail. Confirm **C** on HOME,
then leave the deck stopped. Find a distinct peak near the bottom of
the lane. Jog it across the playhead and back. Its color should stay
the same, including after a pause and a return to a saved cue. Repeat
at 44.1 and 48 kHz. With a monochrome export (**+**), only peaks with
matching decoded audio should gain a measured hue.

With both decks stopped, sync 120 and 140 BPM. Expect 129.2 on both
displays and opposite pitch readings of +7.7% and -7.7%. Disengage
SYNC and check that both manual settings return. Start either track
at its original tempo and verify that the same request leaves both
tempos unchanged.

With B playing, load a 96 kHz AIFF on A. Check that the dialog shows
**It's not 44.1 / 48 kHz** above **Detected 96 kHz** and leaves **RATE**
beside the title. BUF and XR should stay steady. Repeat with an 88.2 kHz
WAV and a 192 kHz FLAC and verify the reported rates.

Try an AIFF and an MP3 in both load orders. Repeat with a FLAC that
starts quietly. On refusal, check LAST LOAD and verify that the previous
track and cues still work. For accepted pairs compare LAST LOAD with IN
at neutral tempo and check for dropouts at +8% on both decks.

If accepted, play two different 48 kHz stereo AIFFs at neutral tempo for a minute.
Compare the A and B leads, IN, RUN, BUF, and XR with one deck playing
and with both. Use 16-bit files first, then 24-bit files. The two
tracks together require 384,000 or 576,000 audio bytes per second,
respectively. Repeat with the same material in WAV and swap decks.

Set two distant pads on an MP3 and clear one while B plays. Stop
both decks and let a four-beat master Echo fade. Wait for SAVE to
finish without pressing it, restart, and reload the track. Check that
only the surviving pad returns. Play B and recall that pad on A before
the decoder has visited it. Check the time, the two waveforms, and
BUF. Try a second recall before A is ready. Repeat from Files without
exported analysis.

Watch BUF while opening large directories and loading tracks with
analysis. CPU1 PEAK excludes decoding and analysis on CPU0. Mix a stereo
AAC-LC M4A on A with an ADTS file on B. Try a long seek on one deck
while the other plays. Repeat with 16-bit FLAC on A and 24-bit, 48 kHz
FLAC on B. Try a four-beat Echo on A and a four-beat Spiral on B.
At 120 BPM the first repeat should arrive two seconds after a hit.
Stop A before it repeats and listen for its tail. Confirm that B
keeps running. Try 80 BPM and check that FIT shows 2. Check XR and
BUF while changing the two intervals independently. Enable Master,
then return to the deck effects and listen for stale repeats.
Check pitch at +8% with the rim
held forward. Mix a 24-bit WAV with a 24-bit AIFF and watch BUF under
the higher USB read load. Load from Files, check each moving waveform,
and verify that pausing freezes that deck's trace. Try an unsupported
file on a stopped deck and check that
the other deck continues playing. Disconnect and reconnect
the controller, then briefly reseat the same drive. After the queues
drain, playback should hold, then resume without losing the decks.
Leave it unplugged for over eight seconds and check for a single
**USB drive unavailable** alert. Insert a different drive. Neither
of the original tracks should resume.

To check a controller mapping, highlight a track and press LOAD 1.
Click BROWSE to reopen the picker, then press LOAD 2. Hold HOME without
moving any faders. The MIDI line shows the last three Note On or nonzero
CC messages, newest first. Expect `920D7F 90007F 910D7F` for full-velocity
presses. Releases do not displace the button events.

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
adds a sixth still showing the connection light. Use `--features browser`
to see `empty.ppm`, `library.ppm`, `loaded.ppm`, `browser.ppm`, and `decks.ppm`
from a FAT32 volume in memory. The extra stills show startup, MIDI history, and
connection loss in `waiting.ppm`, `mounted.ppm`, `connected.ppm`,
`midi.ppm`, and `lost.ppm`. With `--frames` it
writes all 900 images at 30 fps. To make a
video, run the following command with FFmpeg.

```sh
ffmpeg -framerate 30 -i target/djfm-preview/frame-%04d.ppm \
    -f s16le -ar 44118 -ac 2 -i target/djfm-preview/mix.s16le \
    -vf 'scale=960:960:flags=neighbor,format=yuv420p' \
    -c:v libx264 -crf 15 -c:a aac -ar 48000 target/djfm-preview/mix.mp4
```

The host tests replay the dirty rectangles sent to the LCD and check
the resulting RGB565 colors on both decks. The Linux CI job also uses
Kani to check which live bins are resident, how a measured hue combines
with a PWV3 height, whether a PWV5 peak keeps its hue across the
playhead, and how equal peaks share a pixel. To run those
checks with Kani installed, use the following command.

```sh
cargo kani -p wavegraph-djfm --bin wavegraph-djfm --features browser --harness color_checks --output-format terse
```

The PCM proof crate compiles the player's read planner against cache
tags and disk geometry. It checks that a second eight-sector read needs
a PCM packet crossing the first run, that both reads fit the same FAT
cluster, and that new cache pages respect the deck's demand. FAT mapping,
USB timing, and the physical drive are outside this model.

```sh
cd wavegraph-djfm/tests/pcm-plan
cargo test
cargo kani --lib --output-format terse
```

## Build and flash

Follow the [FM-1 toolchain setup](../wavegraph-fm1/README.md#build-and-flash).
The USB and Firmware Hub players use COPEX for key lock. They require
pi32v2 Rust 1.101.0-1 or later, which reports the AC791N's `copex`
target feature. The host tests require Rust 1.101.
Use the same target specification, compiler, LLVM tools, and `fm1-cli` 0.3.0.
DJFM uses `fm1-controls` 0.3.1 for the function buttons and `fm1` 0.3.7
for USB0 and `AsyncDisplay::write_rect_rows`. The BSP also provides
[`cpu1::start_with_timers`](https://docs.rs/fm1/0.3.7/fm1/cpu1/fn.start_with_timers.html)
for starting the audio worker after radio calibration.
From the workspace root, run `./wavegraph-djfm/build-browser.sh` for
the USB player or `./wavegraph-djfm/build.sh` for the standalone demo.
With Cargo's default output directory, the application package is
`target/pi32v2-none/firmware/wavegraph-djfm.fwsc`.

Ordinary builds use `FM-1_128`. For the same player with key lock,
the Felucca loader, and the installer, use a separate output directory.

```sh
CARGO_TARGET_DIR=target/hub ./wavegraph-djfm/build-browser.sh --firmware-hub
```

The package and MIDI identity append the numeric version to 128.
For example, 0.3.0-pre becomes `FM-1_12800300`. Set `FM1_FELUCCA_BSP`
to a local Git repository containing the pinned loader to skip fetching.
The [installation notes](INSTALL.md) describe the host's access.

Before listing a release, test the exact package on hardware. Install
from V15 and another custom firmware, query the identity after wake,
swap a playing drive for the computer with the Hercules connected,
and install another firmware from DJFM. Check recovery on a test unit.

Set the package version in `wavegraph-djfm/Cargo.toml` and update
`Cargo.lock` in the release commit. Run `release-djfm.yml` manually with
`registry_check` to test the packaged app against crates.io without
publishing. For the first release, run
`cargo publish --locked -p wavegraph-djfm` from a clean checkout of the
tested commit. Once the crate is indexed, configure Trusted Publishing
for `wavegraph-audio/wavegraph`, workflow `release-djfm.yml`, and environment
`publish`. Tag that same commit as `wavegraph-djfm/v<package version>`.

The workflow checks the published crate's commit and directory before
skipping an existing version. On subsequent tags it publishes the crate
before starting the firmware release.

Back up the unit before replacing the installed application. With
M-Bootloader installed, hold REC while powering on, connect USB, choose
**Firmware** in [M-Flasher][flasher], select the package, and restart.
Keep a known-good application handy. Use the same REC procedure if an
experiment stops responding.

### Browser stack checks

CI runs the boot test and Stackgauge against the same browser build.
The emulator models the active-low D+ pull-down result on an empty port.
The boot test requires repeated passive samples, an idle USB protocol
engine, and LCD progress beyond the splash. The normal browser reserves
41 KiB for CPU0 startup and 44 KiB for the supervisor (42 KiB with
`usb-irq`). The optional
eight-sector read diagnostic uses 44 KiB for startup as well. The second
USB role uses 4 KiB previously reserved for the supervisor, preserving
both PCM queues.
The [profiles](tests/stack) cover CPU0 radio startup, decoder setup,
catalog reads, and the CPU1 mixer handoff. See the `browser-stack` job
summary for the budgets and the `wavegraph-djfm-stack` artifact for the
individual call paths.

During radio startup, CPU0 holds the USB service future on its user
stack. Initialize the listing in place. The catalog scan, trial decoder,
and pending ANLZ paths share one scratch area. After validating the
recording path, the decks only need its cache ID for later lookups.
CI reserves 4 KiB above the measured startup route to catch regressions
in the size of the future or the calibration call chain.

The two decks initialize their decoders one after the other. The service
poll and player setup remain live during each call, so add one decoder
frame to their total. Similarly, add one catalog walk to the mounted
session. Stackgauge measures these parts separately because several call
sites reach the same callee. Verify those boundaries in the linked ELF
when updating a profile. Each supervisor path must leave 4 KiB for
dispatch, calls below the measured prologues, and interrupt nesting.
This margin does not bound every interrupt interleaving.

### Local emulation

To test the linked application in [fm1-emu][emu], prepend the 288 bytes
between the emulator's XIP base and the application's first instruction.

```sh
cd target/pi32v2-none/firmware
mkdir -p work
head -c 288 /dev/zero > djfm.xip.bin
cat wavegraph-djfm.bin >> djfm.xip.bin
FM1_LCD_TIMED=1 fm1-emu --bin djfm.xip.bin --entry 0x02000120 --ms 1750 \
    --keys '90:pot:830,200-260:PLAY,310:PRESETS:+1,450-505:PLAY,575-625:GLO,690-735:FX,755-810:SEL,825:K4:-7,910:K3:+3,980:SELECT:-1,1040-1090:SEL,1100:K1:+6,1180:ALGO:-1,1210:K2:+1,1290:K4:+1,1400-1680:HOME' \
    --wav test.wav --snap 430,550,670,960,1200,1380,1620,1730
```

## Dedicated Linux bench

The regular build has no USB MIDI remote reset. For an isolated test unit,
run `./wavegraph-djfm/build.sh --features bench` and keep that package under
a separate name. All builds write the same output path. Only the qualified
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

For the demo images [the build script](build.rs) synthesizes 36 beats
at 52,428.8 Hz. Each beat occupies 12,288 bytes after low-pass filtering,
decimation by two, and signed square-root companding. A 128-entry score
per deck selects the beats. This trades source fidelity for immediate
random access, including reverse playback. The decoded samples determine
both signed peaks and the bass, mid, and treble energy colors at 32 rows
per beat. The waveforms describe the records before effects.

The USB image omits the demo audio. The build host saves just the peak
pairs needed for the two startup traces, sharing repeated beats.
CPU0 alternates between decks using the in-tree [MP3](../codecs/wavegraph-mp3),
[AAC](../codecs/wavegraph-aac), and [FLAC](../codecs/wavegraph-flac)
decoders. They share a 28,674-byte
packet buffer and two 4,608-sample, 32-bit planes. MP3 uses 1,152 samples
per plane and borrows the next 2,304 words of the left plane for both
channels' spectral coefficients. The browser firmware selects MP3's
`compact-pow43` table and FLAC's AC791N dot product for the 32-tap LPC
kernel. The shorter predictors keep the coefficients in registers where
possible. Each standard deck queues 11,520 stereo PCM16 frames, including for
24-bit FLAC input. Both queues together occupy 90 KiB of SRAM.
The two reverb tanks use three bytes per signed Q23 sample, saving
8,524 bytes.
The queue refills in whole packets and can be partly full during normal
playback. A full reconnect takes longer than the buffered audio lasts.
The DAC task copies at most 320 stereo frames per strip into the next
CPU1 block, or 258 with `--linear`. Key lock can copy an extra 1,664
stereo frames for one deck per block. It never waits on USB.
Host previews retain the demo bank for regression tests.

Each deck keeps an independent feedback line for Echo and Spiral.
The first 421 frames use PCM16 at the DAC rate for Spiral's short
reflections. Both longer rings record the same feedback as logarithmic
8-bit samples. The 1,470-byte ring averages groups of four frames
(about 11 kHz). The 7,354-byte ring averages groups of sixteen
(about 2.76 kHz), giving the longer repeats a darker sound. One
sample in each ring provides interpolation. The two lines together
use 19,332 bytes of SRAM. Playback queues keep their full capacity.
Master reuses A's line.

[The mixer](src/audio.rs) keeps separate EQ and filter state for left
and right. A single gain ramp controls both channels. Reverb, Echo,
Spiral, and Flanger process the center signal and preserve the difference
between channels. Slicer gates both sides together. Only the built-in
mono demos use fixed panning.

[CPU0](src/firmware.rs) scans the panel, submits completed audio, and
sends one SPI window per changed rectangle. The USB image retains 57,600
palette indices. DJFM expands each row directly into the BSP's RGB565
DMA buffer. On large rectangles, the BSP transmits one half while DJFM
fills the other. A busy display coalesces refresh requests. Only accepted
audio blocks advance the displayed positions.

All builds render on CPU1. The Hercules and browser builds need the BSP's
`cpu1::start_with_timers` API. CPU0 takes the board and calibrates the
radio with CPU1 held. CPU0 then starts the worker using the running
TIMER4 counter and waits for the first block before starting the DAC.
The lower-priority MIDI service polls once per completed panel sweep.
It does all radio I/O outside shared locks.

[flasher]: https://github.com/jvitkauskas/m-flasher/blob/main/docs/usage.md
[midi]: https://github.com/jvitkauskas/m-flasher/blob/main/src/midi.rs
[rule]: https://github.com/jvitkauskas/m-flasher/blob/main/linux/70-m-flasher.rules
[emu]: https://github.com/joakimeriksson/fm1-emu
[usb]: https://github.com/fm1-rust/fm1-rust/blob/fm1/v0.3.7/fm1/src/usb_host.rs
