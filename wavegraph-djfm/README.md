# WaveGraph DJFM

[![Controls guide][docs-badge]][docs]
[![Build status][ci-badge]][ci]
[![Project Chat][chat-image]][chat-link]

Mix two tracks on an M-VAVE FM-1. The [USB player](#usb-file-browser)
streams MP3, AAC, FLAC, WAV, and AIFF from a read-only FAT32 drive.
Mix from the front panel or connect a Bluetooth LE MIDI controller.
The [Hercules DJControl Mix Ultra](#hercules-djcontrol-mix-ultra) has
been tested on hardware. Three [additional mappings](#untested-controller-mappings)
are ready for testing.

For a desktop preview, run `cargo run --locked -p wavegraph-djfm` from the
workspace root. It writes a stereo mix and screen images to `djfm-preview/`.
For the USB player or the standalone demo, see
[Build and flash](#build-and-flash).

## First mix from USB

1. Start with MASTER low. Connect a [powered FAT32 drive](#usb-file-browser)
   with two stereo tracks at 44.1 or 48 kHz. To mix without a controller,
   press SEL when it pulses on the checklist.
2. Press SEL in MIX to open the library. Turn SELECT to highlight a track
   and press SEL to load it on A and return to MIX. Turn PRESETS right
   to select B, press SEL to reopen the library, choose a second track,
   and press SEL to load it.
3. Turn SELECT left to hear A. Turn PRESETS left and press PLAY. Bring
   MASTER up slowly. Turn PRESETS right and start B on a downbeat.
4. Press SEQ to [match tempos](#tempo-sync) once both BPMs are known.
   Use D#5 to drag B back or F#5 to push it ahead. Turn SELECT toward
   the center to hear both tracks, then right to finish the transition.

## Controls

An illuminated function button is available on the current page.
FX borrows the overview space for EQ and turns ENV off while open.
GLO opens the limiter. On the USB decks,
SEQ glows dimly once a track is assigned and brightly while linked.
FX stays solid when all Beat FX are off. It blinks when Beat FX is on
for A, B, or Master, even with the panel closed or the library open.
Filter and reverb work independently of the FX lamp.
GLO blinks while the limiter panel is open.
EDIT controls key lock in MIX.
LFO lights when Key Sync is available and blinks when engaged.
When SEL controls Beat FX, it glows dimly in bypass and brightly when engaged.
PLAY/STOP shows amber when stopped and green when playing. PLAY/STOP
and REC stay dark on an empty deck. OCT lights only in the file picker.
OCT- means there are rows above the screen, and OCT+ means there are
rows below it. Both stay dark when the whole list fits on one screen.

| Bank | K1 | K2 | K3 | K4 |
| --- | --- | --- | --- | --- |
| MIX | Pitch A | Gain A | Gain B | Pitch B |
| FX, upper row | Filter | Reverb | Beat depth | Beat interval |
| FX, EQ row | Low | Mid | High | |
| GLO | Limiter drive | | | |

- Turn PRESETS toward A (left) or B (right). PLAY stops or resumes the
  focused deck. REC stops it and returns to the first downbeat.
  In DJFM, colored bars above and below the deck information show focus.
  MIX, FX, GLO, and the library show a plain A or B beside each title.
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
- ENV hides or restores both horizontal overviews. Closing FX restores
  your previous ENV setting. The USB browser keeps
  the playhead centered. The built-in records use a fixed white playhead
  at row 118. The detail lanes keep their recorded amplitudes even
  at zero gain. The meters show each strip after gain and before MASTER.
  Elapsed is record time. Remaining accounts for pitch.
- Press GLO to open the master limiter. Every boot starts **DRY** at
  0 dB. Turn K1 clockwise for more level, one dB per click up to +12 dB.
  The gain reduction meter shows how much boost the limiter takes back
  on peaks. SEL switches between the boosted mix and a dry comparison
  without losing the setting. It lights brightly when active, dims in
  bypass, and goes dark at 0 dB. Turn K1 back to zero to clear the boost.
  GLO or HOME closes the panel and leaves the sound alone. The limiter
  works with either deck or master Beat FX selected.
- Press FX and turn PRESETS to choose A, B, or Master. A and B also
  select that deck for transport and EQ. Master keeps the focused deck.
  Each destination remembers its algorithm, interval, depth, and Slicer
  pattern. Changing destinations leaves the running effects alone.
- Turn SELECT right for EQ or left for the upper FX row. The lower row
  shows the focused deck and its low, mid, and high gains, including
  controller changes. K1 through K3 adjust them by 1 dB per click over
  +/-12 dB. K4 is idle on this row. There is no separate master EQ.
- On either row, press SEL to turn the selected Beat FX on or off.
  If A has Echo on and you select B with its effect off, FX keeps blinking
  and SEL dims. In the USB player, SEL opens the library from MIX.
- Choose Echo, Spiral, Flanger, or Slicer with ALGORITHM. All three units
  start at one beat. On the upper row K4 doubles the interval from 1/8 to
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
- On the upper row, K1 sweeps from low-pass through dry at center to
  high-pass. K2 sets reverb from dry at the left. Both inserts stay live
  on each deck. The letters above K1 and K2 show their destination.
  While editing Master, these inserts follow the focused deck. Press
  FX to show or hide the panel without changing the sound.
- Hold HOME to see completed LCD updates in the last roughly one-second
  window, XR (DMA releases with a gap, miss, or late write), and the peak
  mixer time since boot. A 128-frame block allows about 2,901 us.
  An idle display skips unchanged frames. Release HOME to return.
- In the library, tap OCT- or OCT+ to move back or forward one screen
  (six rows) in Files, Device Library, or OneLibrary. Turn SELECT to
  move one row at a time. Only lit directions accept a page tap.
  Paging leaves the deck keys alone.
- On a loaded USB deck in MIX or FX, tap OCT- or OCT+ to move the
  focused track down or up one semitone. Tap both to reset the offset.
  The edit takes effect on release.
- Hold both OCT buttons for two seconds on any page to return to
  M-Bootloader. The hold consumes the tap.

### Play and edit the Beat FX pattern

In FX, a bright white key follows the selected effect's clock even in
bypass. Echo and Spiral show the fitted interval when **FIT** appears.
The light follows a backspin in reverse and disappears when the deck
stops. The entire keyboard belongs to FX on both rows. Close FX to
scrub or nudge with the piano keys.

Choose Slicer with ALGORITHM. Every editable white key lights up.
A dim key is a rest, a brighter key passes audio, and the playhead
lights at full brightness. Dark keys lie outside the loop. Tap a lit
key to flip that step. Holding it doesn't repeat the edit.

| Interval in beats | Active white keys, starting at the left |
| --- | --- |
| 1/8, 1/4, or 1/2 | 2 |
| 1 | 4 |
| 2 | 8 |
| 4 | 16 |

Try K4 at four beats with K3 at 100% to hear the rests clearly. The
16 steps start with alternating passes and rests. Shorten the loop to
play and edit just its first steps. For example, at one beat you can
change steps 1 to 4. Return to four beats and steps 5 to 16 come back
exactly as you left them. A, B, and Master each keep their own pattern
in RAM across algorithm changes and bypass until power-off.

### Platter controls

| Platter | Scrub back / forward | Drag / push |
| --- | --- | --- |
| A | F3 / G3 | F#3 / G#3 |
| B | F5 / G5 | D#5 / F#5 |

Outside the FX panel, the outer two white keys on each side glow
dimly when that deck is ready.
Hold one to scrub at 1.25x, even when stopped. The active direction lights
at full brightness. The outer two black keys stay dark until used.
Hold one to bend a playing deck by four percentage points.
Releasing a key restores the prior speed
and keeps the new position. Opposite directions on a pair cancel.

## Tempo sync

Choose the deck to change with PRESETS and press SEQ on the decks, or
tap SYNC on the corresponding controller strip. With B selected, DJFM first tries to
match B to A's current BPM including A's pitch setting. Neither playhead
moves. Use the rim or black keys to line up beats by ear. Key lock
remains independent.

The two SYNC lamps and both rail captions show the link.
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

Follow the [build and flash instructions](#build-and-flash) for the USB
player. Start with MASTER low. Connect a powered FAT32 drive, disconnect
other Bluetooth hosts, power the controller separately, and wait for
the green MIDI light on the FM-1. Load one track on each deck using
the panel, then return to MIX.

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

The USB player selects a [controller mapping](../wavegraph-controller/mappings/README.md)
by advertised Bluetooth name. Each mapping supplies its own input
addresses and lamp layout. An unknown name does not select a mapping.
For this walkthrough use a [Mix Ultra](../wavegraph-controller/mappings/hercules/djcontrol-mix-ultra.toml)
and a powered FAT32 drive with two tracks.

1. Start with MASTER low. Disconnect the Mix Ultra from USB and other
   Bluetooth hosts. Boot the FM-1 and look for the blinking blue light.
2. Turn on the controller. The FM-1 matches its name, tries pairing, and
   discovers the MIDI service. The light turns steady green
   when MIDI is ready. Hold HOME to check encryption and pairing details.
   The BSP uses the CPU0 radio's hardware AES for pairing, key derivation,
   and packet protection. HOME shows **BLE HW** on an
   encrypted link after the engine reports completed operations.
   **BLE AES FAULT** means the engine failed. Restart the FM-1.
   **BLE ENC** means encrypted with no confirmed hardware activity yet.
   **BLE OPEN** means the link is unencrypted.
   A lost connection lasting a second brings up **Connection lost**.
   The blue light blinks again during reconnection.
   Name matching alone cannot verify the controller's identity. The
   FM-1 keeps its bond in RAM until reset.
3. Load a track on each deck. Move the crossfader left and check the
   slider above B. Press PLAY on B with A still selected on the FM-1.
   B should start and its PLAY lamp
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

Build with `./wavegraph-djfm/build.sh --features led-lab`.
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

### Mix Ultra controls

| Mix Ultra control | DJFM action |
| --- | --- |
| PLAY | Start or pause that deck. Press during any cue preview to keep playing. |
| CUE | While playing, return to the main cue or the beginning and pause. While paused, set or move the cue. At the cue, hold to audition. |
| SHIFT + CUE | Rewind and stop. Keep markers. |
| SHIFT + PLAY | Retrigger the main cue, falling back to the start of the track. |
| HOT CUE pads | Set an empty pad. Hold a saved pad to preview from pause, or tap it during playback to retrigger. SHIFT + pad clears it. |
| LOOP pads | During playback, tap a pad to loop from the current position. Tap the lit pad again to continue, or tap a different pad to start a new loop. |
| Platter top | Touch to stop the motor, turn to scratch, and release to resume the previous transport state. |
| Rim | Nudge up to +/-4% while playing. While paused or held, scrub at quarter speed. |
| SHIFT + platter | Search at up to 9 seconds per turn. Forward motion stops at buffered audio. |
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
Use BROWSE and LOAD to select tracks. The main cue and any held preview
belong to the loaded record. From pause, hold a saved pad
to play from its marker. Releasing it pauses back at that marker. To
continue, press PLAY before letting go. With the deck already running,
tap the same pad on successive downbeats to repeat a phrase by hand.

### Beat loops

Press LOOP on either deck. From left to right the top row selects
1/8, 1/4, 1/2, and 1 beat. The bottom row selects 2, 4, 8, and 16
beats. The active pad stays lit and the remaining clock shows the
length, for example `L 4`. Both decks can loop independently.

Time the first tap to the beat. DJFM starts at the audible position
and measures the length at the recording's BPM, using 128 BPM until
an estimate is available. Pitch changes and SYNC change playback
speed without moving the loop points. Pause, rim nudges, and changing
pad banks keep the loop. Touching the platter top, scrubbing, or
jumping to a cue exits it. SHIFT + LOOP is unmapped.

### Loading rekordbox hot cues

DJFM checks the local flash archive first. If the recording has no saved
hot cue bank, DJFM follows the analysis path from the OneLibrary snapshot
(`tracks.json`) or Device Library (`export.pdb`). It maps hot cues A
through H to the matching pads and uses the start point of each hot loop.
Memory cues stay separate. A saved main CUE alone still allows an import.
**Files** can recall a cached bank but has no analysis path to import one.

The extended list in the EXT file takes precedence over the DAT list,
even when it is empty. DJFM skips a damaged list or one that exceeds
the 7 KiB scratch space for cue tags in that file. A usable DAT still
works if the EXT is missing or invalid.

The first usable import schedules the same quiet save as a manual edit.
After that the entire bank is local. You can set or clear any pad, even
the last one. Re-exporting the same recording will leave that bank alone
while it remains cached. An empty or unusable import does not take a
cache entry. DJFM never writes to the USB drive.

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
edit or import upgrades a legacy archive. Earlier firmware that only
supports hot cues cannot read the larger record. Recalling a saved
bank leaves flash untouched.

An absent serial, unreadable store, or a cache full of unsaved or loaded
records can leave edits in RAM only. Save before editing another full
batch. Rebooting loses unsaved changes.

### Mix Ultra lamps and effects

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
FM-1 and controller share a crossfader. From center, eight detents reach
either end. SELECT navigates in the library and switches rows in FX.
To return both channels to unity, turn SELECT in MIX back to
center or move the controller crossfader. Turn the controller back on
to check reconnection and lamp refresh. If pairing fails, hold HOME
to record the error code. Outside the library, tap **ARP** (Automatic
Re-Pair) to retry a failed pairing. In the library ARP rescans the drive.
For **BLE FAULT**, read the stage on HOME and restart the FM-1. Panel
playback remains available.

## USB file browser

Connect one FAT32 stick through an externally powered OTG adapter.
The FM-1 needs external power on the USB bus. Use a
512-byte sector drive with FAT32 at the start of the disk or in an MBR
partition. DJFM does not support hubs, GPT, or exFAT. The firmware checks
for chip ID `0x6f01` and relies on the [BSP's USB host DMA requirements][usb].

USB0 detects either a powered drive or a computer. A computer connects
over USB MIDI in the background. **USB Drive** stays unchecked and
the screen still says **Connect a powered FAT32 drive**. Only a mounted
drive supplies a library. The default build answers identity queries
as `FM-1_128` and shows **Install request blocked** on START. Only the
explicit Firmware Hub build accepts updates from a computer. The
dedicated bench's remote commands are absent. Controllers stay on BLE.
Sleep keeps USB attached. Unplugging the computer returns the port to
detection and restores the setup screen or empty decks.

The detector also runs during drive recovery. A computer can interrupt
the eight-second wait. The D+ pull-down alone is insufficient evidence
because a charger can produce it. Allow up to two seconds to configure,
bounded by the original recovery deadline. A failed attempt returns to
detection with the same pending read and decks. A configured computer
retires the drive session, so returning to a drive starts a fresh library.

### Stereo key lock

Each deck keeps one Q16 playhead for both channels. CPU1 reconstructs
each stereo frame with a 64-tap fractional-delay FIR at the queue rate.
The filter reads 31 extra frames on either side of the central pair.
At incomplete edges, both channels use linear interpolation at the same
position. The cutoff is fixed per rate. Fast forward and reverse strokes
can alias.

CPU1 runs a phase vocoder alongside the stereo FIR. Each track loads
with key lock on at zero semitones.

1. In MIX, turn PRESETS to focus A or B. Check for a bright EDIT button
   and a padlock beside the Camelot key. The offset sits above the key.
2. Move K1 for A, K4 for B, or the corresponding controller tempo fader.
   BPM and playback speed change together. At `+0` the deck aims to
   keep the original pitch. Tap OCT- or OCT+ to transpose by one
   semitone at the current BPM, up to two semitones either way.
   Further tempo changes preserve the new key. The rail shows the
   transposed Camelot key. The library keeps the original.
3. Tap EDIT to hear ordinary varispeed at the same playhead.
   Tapping EDIT again recalls the offset. An OCT step while unlocked
   turns lock on and starts from the recorded key, independent of the
   fader position. Tapping both OCT buttons clears the offset without
   changing lock. In MIX, ALGORITHM still transposes a locked deck.
   In FX it selects Beat FX while OCT follows PRESETS.
4. Hold HOME while both decks play. `KLAB` means the last delivered
   block used both vocoders. `KLA-`, `KL-B`, and `KL--` identify one
   or neither. Verify CPU1 stays below 2,901 us and XR and BUF stay
   flat. Test first with one deck, then with two FLACs, EQ, and FX.

For a CPU1 peak that includes a locked hop, HOME shows that block's
stage times in microseconds in place of the MIDI line while lock is
audible. F includes onset detection and both forward transforms, P tracks
and rotates peaks, I covers both inverse transforms, and O covers the
overlap and PCM conversion. FIR and mixing contribute to the total only.
These timings and the MIDI line give way to fresh USB reports.
To see the MIDI line, pause both decks and let the last report expire.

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
cargo run --locked -p wavegraph-djfm --example compare-stretch
```

Each stereo ring holds 11,520 frames, with a 1,920-frame history target
and up to 9,600 ahead (200 ms at 48 kHz and normal tempo). A long
backspin can require an earlier USB read. Toggling key lock leaves
that allocation unchanged.

### Key Sync

In MIX, turn PRESETS to focus the deck you want to change. With both
tracks locked and their keys known, **LFO** lights when a compatible
shift fits the two-semitone range. Tap it to match the other deck's
current key. LFO blinks on the matched deck. Tap again to return to
`+0`. An OCT step takes over from the matched offset and cancels Key
Sync, just like turning ALGORITHM. Both leave tempo sync alone.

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
  It starts bright, fades to 8/128 duty, and returns to full brightness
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

### Queued USB reads and recovery

The player caches two runs of eight 512-byte sectors and two isolated
sectors (9,216 bytes in all). Sequential audio reads stop at the next
eight-sector boundary or the end of the device. DJFM also checks the
FAT32 data area so adjacent FAT lookups leave both audio runs intact.
Only an exact sector match can satisfy a request.

Full 4 KiB reads use the USB0 interrupt to advance the command, receive
64 packets, and collect status. This follows the design described in
[substatica's FLUTTER](https://github.com/substatica/flutter-fm1/blob/27bcdef17658a3ef5937696aa4f95e86138a74bf/docs/DESIGN.md#L468-L511).
Short reads and single-sector retries retain the ordinary read path.

A WAV or AIFF packet can queue a second READ(10) when it needs bytes
past the first 4 KiB. The first run must continue a cached range at
an eight-sector boundary, and both runs must fit on the device and
in one confirmed FAT32 data cluster. A cluster of eight sectors cannot
qualify. A header, a seek without a known packet range, and compressed
audio use ordinary reads. Queueing never advances a file cursor.
FAT still requests each sector by address.

The interrupt fills the replacement cache page for the first read and
the BSP's 4 KiB staging buffer for the second. The other page stays
intact. Service can publish the first requested sector while the second
read runs. Further requests wait for both commands to finish. A matching
request promotes the staged result. An intervening physical transfer
can discard it.

A non-audio request or disconnect clears the cache tags. After a failed
or interrupted read, the server retries the pending sector alone once
the drive passes verification. Read-ahead can resume on the next
sequential request. After three interrupted or failed multi-sector
reads on the same logical mount, the server uses single-sector commands
and keeps both isolated cache slots. A quick reconnect keeps the count.
A new mount starts at zero.

When either playing deck has less than 200 ms left, the shorter queue
gets priority and the display waits at least 30 ms between paints.
Below 100 ms it waits at least 60 ms. Controls and audio keep their
normal cadence.

For audio reads that need software polling, Service groups up to
256 polls within a soft budget of 250 microseconds before yielding.
Once an interrupt transfer is armed, Service polls again with its real
waker before sleeping so a completion during the handoff cannot be lost.
Non-audio reads use the normal task waker throughout.

The port and FAT reader share one task. If the reader asks for another
cached sector after the port has already polled, the task can pass
control back immediately. It allows four extra polls (eight for a known
PCM packet), checks a 250 microsecond budget between polls, and yields
when a physical read is still pending.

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

### Supported tracks

The first panel load defaults to A. Both track titles stay visible
while you browse. LOAD checks the file header and playback budget
before replacing a stopped deck. You can mix any two supported stereo
formats that fit the budget. ANLZ is optional.

| File | Sample rate | Encoding |
| --- | --- | --- |
| MP3 | 44.1 or 48 kHz | MPEG-1 Layer III |
| AAC | 44.1 or 48 kHz | AAC-LC in ADTS (`.aac`) or a nonfragmented `.m4a` or `.mp4` file |
| FLAC | 44.1 or 48 kHz | Native FLAC, up to 4608 samples per channel and 28 KiB per frame |
| WAV | 44.1 or 48 kHz | Packed 16-bit or 24-bit integer PCM, including extensible PCM |
| AIFF | 44.1 or 48 kHz | 16-bit or 24-bit integer PCM, including AIFF-C `NONE`, `twos`, and `sowt` |

CPU0 decodes MP3 with software DCTs and [AAC](src/stream/player/aac.rs)
with a software FFT for the inverse MDCT. CPU1 owns the hardware FFT for key lock. Each AAC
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
key and pitch follows tempo. DJFM does not trim encoder padding.

### Browsing and loading

| Action | FM-1 | Mix Ultra |
| --- | --- | --- |
| Crossfade A to B | Turn SELECT in MIX | Move the crossfader |
| Match the focused deck's key | LFO in MIX, tap again for +0 | Use the FM-1 |
| Open the browser | SEL in MIX | Turn or click BROWSE, or press either LOAD once |
| Choose the destination deck | Turn PRESETS, including in the picker | Use the numbered LOAD button |
| Move the highlight | Turn SELECT | Turn BROWSE |
| Enter a folder | SEL | Click BROWSE or press either LOAD |
| Load the highlighted file | SEL for the focused deck | (1) for A or (2) for B |
| Go up | SEL on `..` | Click BROWSE on `..` or SHIFT + BROWSE |
| Return to the decks | HOME | Use HOME on the FM-1 |

SEL and LOAD return to the decks when the track is assigned. Opening a
folder or refusing a load leaves the picker open. A later
decoder error appears on the selected deck. After a browser action fails,
tap HOME to exit, release it, and hold HOME again. A retained USB error
line replaces the bottom row of counters until reboot or the next failed
action. Photograph the whole line. No log file is written to the drive.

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
scratch history retained, the player has room for 9,600
frames ahead of the playhead, about 200 to 218 ms. Most of the two
seconds below it can stay green even on pause.
When equally tall peaks share a pixel, a measured hue wins over green
fallback. New measurements repaint the lane even if the deck is stopped.

While a track loads, a small spinner appears in the upper left of A's
waveform or the upper right of B's. It stops when the first waveform
window is ready or the export is unavailable. Using that deck hides
the spinner immediately, even if analysis continues. Only a new load
can bring it back.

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
  scratch history, up to 9,600 frames remain for read-ahead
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

### HOME diagnostics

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

A and B show milliseconds of decoded audio ahead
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

The meter collects successful drive reads even with HOME closed. Hold
HOME after a LOAD trial with Bluetooth connected or off. While the
latest report is less than two seconds old, two rows replace LAST LOAD
and the MIDI or key lock timings. Pairing and radio errors take priority.
Each report ends on the first completed read at least one second after
the previous report. The window includes FAT, waveform, and LOAD reads.

| Field | Meaning |
| --- | --- |
| L | Last LOAD trial, A+B in ms/s before the pitch allowance |
| T | Elapsed wall time in ms |
| S | Number of 512-byte sectors read |
| C | Successful drive calls. A queued pair counts as one call and 16 sectors. |
| U | Single-sector calls |
| D | Total read time in ms, including waits |
| Q | Pairs issued |
| H | Queued second reads promoted to the cache |
| X | Maximum gap in microseconds between the first command's status and the next command in a pair |
| Number between X and W | 8 normally, 1 after the mount has disabled bursts |
| W | Data packets serviced by the watchdog |

Compare D/T (fraction of time spent reading), D/S (ms per sector), both
decks' reserves, BUF, and XR over the same passage. Skip LOAD and idle
intervals. Compare H with Q across several reports because a hit can
arrive in a later window. With two compressed tracks Q should stay zero.
During steady WAV or AIFF playback, a low H/Q ratio means many second
reads went unused. Check interrupt delivery if W climbs.

Opening HOME updates the 240 x 56 header (240 x 38 with overviews hidden)
and leaves the waveform lanes in place. During playback, jogs, and scrubs,
routine header changes refresh at most four times a second. Link, radio
status, fault, and LOAD changes bypass that limit. A pending change
survives until the next refresh.

### USB hardware checks

Start with the BSP's [queue qualification procedure](https://github.com/fm1-rust/fm1-rust/blob/fm1/v0.3.7/docs/usb-dma/usb66q.md)
and `usb-queue-stress` on expendable media when qualifying new hardware
or a USB driver change. Check every byte against a known pattern across
sectors 4 and 8. Verify EP0 and EP1 DMA retirement, reset drainage,
enumeration, control retries, unplug during each phase, reattachment,
rescan, and switching to MIDI and back on the board.

For each firmware candidate, play the same passage with HOME closed,
then open HOME and repeat. Watch both leads, BUF, and XR during display
updates. Repeat with the library open and with effects enabled. Check
the [linked stack budgets](#player-stack-checks) for that exact build.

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

Play a 44.1 kHz stereo AIFF beside a 48 kHz AIFF at neutral tempo for a
minute. Try a second pair with both tracks at 48 kHz. Compare the A and B
leads, IN, RUN, BUF, and XR with one deck playing and with both. At 16 bits
these mixes require 368,400 and 384,000 audio bytes per second respectively,
before filesystem and USB overhead. Repeat with WAV, swap decks, and try
24-bit copies. Two 24-bit 48 kHz tracks need 576,000 bytes per second.

With both decks playing, turn MASTER down before testing GLO. Listen
for a change on opening the panel at 0 dB. There should be none.
Raise K1 to +6 dB and compare with SEL. Try +12 dB with a master Echo
tail and watch gain reduction, CPU1 PEAK, XR, and BUF. Check that the
waveforms keep moving. Close the panel and reopen it to check recall.
In the dark, watch a full GLO blink cycle and check SEL at full and
dim brightness. Record the setting and any flicker. Check that ENV
toggles the overviews independently and that restarting restores DRY.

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

To check the Mix Ultra mapping, highlight a track and press LOAD 1.
Click BROWSE to reopen the picker, then press LOAD 2. Leave both decks
paused for two seconds after reading stops, then hold HOME without
moving any faders. The MIDI line shows the last three Note On or nonzero
CC messages, newest first. Expect `920D7F 90007F 910D7F` for full-velocity
presses. Releases do not displace the button events.

## First mix with the built-in records

Run `./wavegraph-djfm/build-demo.sh` to build the standalone panel demo.
It needs no drive or controller. Two records in C minor loop after 32 bars
at 128 BPM. Use the USB player for Bluetooth MIDI and your own tracks.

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

## Try it without a board

Run these commands from the workspace root with the host Rust toolchain.

```sh
cargo test --locked -p wavegraph-djfm
cargo test --locked -p wavegraph-djfm --no-default-features
cargo run --locked -p wavegraph-djfm -- target/djfm-preview --frames
ffplay -f s16le -ar 44118 -ac 2 target/djfm-preview/mix.s16le
```

The host plays a 16-bar score through the panel routing, mixer, and
240 x 240 painter. It writes a 30-second stereo take and a selection
of PPM stills. The default preview simulates a MIDI connection,
crossfades, and a packet gap. It also shows startup, the library on
an in-memory FAT32 volume, loaded decks, and connection loss. To
preview the panel demo alone, add `--no-default-features` before the
standalone `--`.

With `--frames`, the preview writes all 900 images at 30 fps. Use FFmpeg
to combine these with the audio.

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
cargo kani -p wavegraph-djfm --bin wavegraph-djfm --harness color_checks --output-format terse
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
DJFM pins [fm1-rust#316](https://github.com/fm1-rust/fm1-rust/pull/316)
for the `fm1-controls` layer router. The workspace maps its board dependency
back to the same published `fm1` 0.3.7 used for USB0 and
`AsyncDisplay::write_rect_rows`. Before publishing DJFM, switch to a
registry release with layers and remove the temporary Git source override.
The BSP also provides
[`cpu1::start_with_timers`](https://docs.rs/fm1/0.3.7/fm1/cpu1/fn.start_with_timers.html)
for starting the audio worker after radio calibration.
From the workspace root, choose the package you need.

| Command | Package |
| --- | --- |
| `./wavegraph-djfm/build.sh` | USB player for M-Flasher |
| `./wavegraph-djfm/build.sh --firmware-hub` | Same player with the Felucca loader and USB MIDI installer |
| `./wavegraph-djfm/build-demo.sh` | Standalone panel demo with two built-in records |

`./wavegraph-djfm/build-browser.sh` remains an alias for the USB player.
Both player packages include queued USB reads, controller support, FIR
resampling, and key lock. Each build writes
`target/pi32v2-none/firmware/wavegraph-djfm.fwsc` by default. Use a
separate output directory to keep several packages.

```sh
CARGO_TARGET_DIR=target/hub ./wavegraph-djfm/build.sh --firmware-hub
```

The default player and demo use product ID `FM-1_128`.
The Hub package and MIDI identity append the numeric version to 128.
Both `0.3.0-rc.0` and `0.3.0` become `FM-1_12800300`. Set `FM1_FELUCCA_BSP`
to a local Git repository containing the pinned loader to skip fetching.
The [installation notes](INSTALL.md) describe the host's access.

Before listing a release, test the exact package on hardware. Install
from V15 and another custom firmware, query the identity after wake,
swap a playing drive for the computer with a BLE controller connected,
and install another firmware from DJFM. Check recovery on a test unit.

To set up Trusted Publishing for the first time, publish the release
candidate to crates.io without pushing a DJFM tag. A tag also starts
the firmware release, and the Hub ignores the prerelease suffix.

1. Wait for `wavegraph-fx` 0.3.1 to appear on crates.io. Run
   `release-djfm.yml` manually with `registry_check` enabled to test the
   packaged app against published dependencies.
2. From a clean checkout of the tested `0.3.0-rc.0` commit, run
   `cargo publish --locked -p wavegraph-djfm`.
3. In the crate's settings, add a GitHub trusted publisher for
   `wavegraph-audio/wavegraph`, workflow `release-djfm.yml`, and environment
   `publish`. Enable **Trusted Publishing Only**.

For each stable release, set the version in `wavegraph-djfm/Cargo.toml`
and update `Cargo.lock`. Tag the tested commit as
`wavegraph-djfm/v<package version>`. The workflow publishes the crate
before starting the firmware release. If that version already exists,
the workflow verifies its source commit and directory before proceeding.

Back up the unit before replacing the installed application. With
M-Bootloader installed, hold REC while powering on, connect USB, choose
**Firmware** in [M-Flasher][flasher], select the package, and restart.
Keep a known-good application handy. Use the same REC procedure if an
experiment stops responding.

### Player stack checks

[DJFM CI](../.github/workflows/wavegraph-djfm.yml) runs the boot test
and Stackgauge on both the default and Hub players. The emulator models
the active-low D+ pull-down on an empty port. The test requires repeated
passive samples, an idle USB protocol engine, and LCD progress past
the splash. A separate emulator test plays and pauses the demo records,
checks stereo output, and verifies that only the playing deck scrolls.
The Pages WebAssembly emulator also checks silence before PLAY and
audio after it. These checks cover functionality, not real-time speed.

The [profiles](tests/stack) cover CPU0 radio startup, decoder setup,
catalog reads, the CPU1 mixer handoff, and the USB0 interrupt and TIMER5
watchdog paths. The player reserves 37,120 bytes for CPU0 startup and
41 KiB for the supervisor. Two 4 KiB cache pages occupy permanent
storage outside the task frame. The linked image must retain at least
1 KiB between stacks.

See the `pcm-stack` job summary and the `wavegraph-djfm-browser-stack`
and `wavegraph-djfm-hub-stack` artifacts. To repeat the checks from the
workspace root, use GNU nm, jq, Rust, Stackgauge, and pi32v2 llvm-objdump
with the exact player ELF.

```sh
OBJDUMP="$PI32V2_BIN/llvm-objdump" bash wavegraph-djfm/tests/pcm-stack.sh \
    target/pi32v2-none/firmware/wavegraph-djfm reports
```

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

For the panel demo in [fm1-emu][emu], prepend the 288 bytes between the
emulator's XIP base and the application's first instruction. The
emulator calls the FM-1's SEL button `SCL` (matrix key 3).

```sh
./wavegraph-djfm/build-demo.sh
cd target/pi32v2-none/firmware
mkdir -p work
head -c 288 /dev/zero > djfm.xip.bin
cat wavegraph-djfm.bin >> djfm.xip.bin
FM1_LCD_TIMED=1 fm1-emu --bin djfm.xip.bin --entry 0x02000120 --ms 1750 \
    --keys '90:pot:830,200-260:PLAY,310:PRESETS:+1,450-505:PLAY,575-625:ENV,690-735:FX,755-810:SCL,825:K4:-7,910:K3:+3,980:PRESETS:-1,1040-1090:SCL,1100:K1:+6,1180:ALGO:-1,1210:K2:+1,1290:K4:+1,1400-1680:HOME' \
    --wav test.wav --snap 430,550,670,960,1200,1380,1620,1730
```

## Dedicated Linux bench

The regular build has no USB MIDI remote reset. For an isolated test unit,
run `./wavegraph-djfm/build-demo.sh --features bench` and keep that package under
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

For the demo, [the build script](build.rs) synthesizes 36 beats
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
channels' spectral coefficients. The player selects MP3's
`compact-pow43` table and FLAC's AC791N dot product for the 32-tap LPC
kernel. The shorter predictors keep the coefficients in registers where
possible. Each deck queues 11,520 stereo PCM16 frames, including for
24-bit FLAC input. Both queues together occupy 90 KiB of SRAM.
The two reverb tanks use three bytes per signed Q23 sample, saving
8,524 bytes.
The queue refills in whole packets and can be partly full during normal
playback. A full reconnect takes longer than the buffered audio lasts.
The DAC task copies at most 320 stereo frames per strip into the next
CPU1 block. Key lock can copy an extra 1,664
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

The [master drive](src/audio/master.rs) feeds the same stereo-linked
`wavegraph_fx::Limiter` as WaveGraph FM-1. It follows the final effects
and precedes the physical MASTER control. It leaves the deck meters
alone. A single gain follows the louder channel to preserve stereo
balance. It catches sample peaks at 0 dBFS without lookahead or added
latency, then releases with an 80 ms time constant. It does not measure
intersample peaks. Drive and bypass changes ramp over one audio block.
At steady 0 dB the original samples pass through unchanged.

[CPU0](src/firmware.rs) scans the panel, submits completed audio, and
sends one SPI window per changed rectangle. The USB image retains 57,600
palette indices. DJFM expands each row directly into the BSP's RGB565
DMA buffer. On large rectangles, the BSP transmits one half while DJFM
fills the other. A busy display coalesces refresh requests. Only accepted
audio blocks advance the displayed positions.

All builds render on CPU1. The USB player uses the BSP's
`cpu1::start_with_timers` API. CPU0 takes the board and calibrates the
radio with CPU1 held. CPU0 then starts the worker using the running
TIMER4 counter and waits for the first block before starting the DAC.
The lower-priority MIDI service polls once per completed panel sweep.
It does all radio I/O outside shared locks.

## License

The Rust code is licensed under either of

- [Apache License, Version 2.0][apache]
- [MIT License][mit]

at your option.

The USB player uses [audio codecs](https://github.com/wavegraph-audio/wavegraph/tree/main/codecs#license)
under the Mozilla Public License 2.0. The build script renders the demo's
bass line with the [MIT-licensed 303](https://github.com/wavegraph-audio/wavegraph/tree/main/instruments/wavegraph-303#credits-and-license).

### Contribution

Unless you explicitly state otherwise, you license any contribution you
intentionally submit for inclusion in this work (as defined in the Apache-2.0
license) under both licenses above, without additional terms or conditions.

[docs-badge]: https://img.shields.io/badge/docs-controls-blue
[docs]: #controls
[ci-badge]: https://github.com/wavegraph-audio/wavegraph/actions/workflows/wavegraph-djfm.yml/badge.svg?branch=main&event=push
[ci]: https://github.com/wavegraph-audio/wavegraph/actions/workflows/wavegraph-djfm.yml
[chat-image]: https://img.shields.io/badge/discord-join_chat-blue.svg
[chat-link]: https://discord.gg/bq8NYQWzm5
[flasher]: https://github.com/jvitkauskas/m-flasher/blob/main/docs/usage.md
[midi]: https://github.com/jvitkauskas/m-flasher/blob/main/src/midi.rs
[rule]: https://github.com/jvitkauskas/m-flasher/blob/main/linux/70-m-flasher.rules
[emu]: https://github.com/joakimeriksson/fm1-emu
[usb]: https://github.com/fm1-rust/fm1-rust/blob/fm1/v0.3.7/fm1/src/usb_host.rs
[apache]: https://github.com/wavegraph-audio/wavegraph/blob/main/wavegraph-djfm/LICENSE-APACHE
[mit]: https://github.com/wavegraph-audio/wavegraph/blob/main/wavegraph-djfm/LICENSE-MIT
