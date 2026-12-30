# WaveGraph for the FM-1

[![Firmware release][firmware-badge]][firmware]
[![Controls guide][docs-badge]][docs]
[![Build status][ci-badge]][ci]
[![Project Chat][chat-image]][chat-link]

WaveGraph gives the M-VAVE FM-1 four assignable mixer channels. It opens on
the first [TB-303](../instruments/wavegraph-303/). Press PLAY to start this
four-bar acid-house arrangement at 122 BPM. Hold **HOME** for a guide to the
current controls.

On an instrument scope, **hold FX for 0.6 seconds** to open the
visualizer. The FX lamp blinks. Hold FX again to cycle through three
variations. Tap **FX** or **HOME** to return to the scope with its
control still selected. A separate FX tap there opens Beat FX.

Tap **EDIT**, then turn **ALGORITHM** to change the picture.

| Algorithm | What follows the sound |
| --- | --- |
| Feedback (default) | A glowing trace twists into Vortex, flows sideways in Ribbon, or spins in Orbit. |
| Plasma | The waveform bends bands of color across the screen. |
| Tunnel | Rings of dots pulse as they rush past you. |
| Terrain | The waveform lifts ridges that roll toward you. |

While EDIT blinks, K1 sets motion, K2 trail length, K3 size, and K4
color. Each has 16 steps on either side of the initial setting. The
labels appear for one second when you enter EDIT or change the picture.
Tap EDIT again to give ALGORITHM and K1–K4 back to the instrument.
Leaving the visualizer also ends EDIT. The algorithm and four settings
last until power-off. Each visit starts on the first variation.

The sixteen white keys select [patterns](#pattern-banks) on the focused
channel. The playing pattern flashes. Turn PRESETS to switch channels.
The channel number appears for 750 ms after the last turn.
SELECT, black keys, MIDI, and PLAY work as on the scope. Hold HOME for
help. To swap instruments, return to the scope first.

Hold **GLO** for the [momentary mixer](#momentary-mixer), even during
EDIT. K1–K4 set levels, white keys 1–4 toggle strips, and white keys
5–16 play as on the scope. Release GLO to restore the same variation
and EDIT setting with fresh trails.

Hold **HOME** and tap **SEL** to switch between the focused voice and
the post-MASTER mix. Some voices scale their trace automatically.
Plasma, Tunnel, and Terrain keep moving through rests while PLAY is
running. Once playback stops and the input goes quiet, the trails
fade to a still shape.

Available buttons stay readable in the dark. On the scope, **SEL** shines
steadily when the pattern is enabled and dims when you mute it. You
can still play the instrument and tap SEL to bring the pattern back.
In the mixer, SEL shows whether the focused strip is enabled. Hold SEL
to solo that strip. SEL then blinks in time with EDIT, 320 ms on and
320 ms off. Tap SEL to clear solo and see the original setting again.

Selected pages blink more slowly. HOME stays lit for Back, JAM, and the
guide. SEQ stays steady because the piano roll shows the active pattern.
PLAY pulses green on each quarter note and STOP is steady red. You can
press a blinking button even during the dark half of its cycle.

Why does **ALGORITHM** change presets? Think of the panel from left to right.
Start with the whole rack. **PRESETS** chooses which of the four channels you
play. One turn shows the instruments assigned to all four. On an instrument
faceplate with a sound bank, **ALGORITHM** selects that channel’s patch. One
clockwise click on Hoover takes you from Dominator to Fast Hoover. On the 303,
turn **SELECT** to a dial and **ALGORITHM** to
change its value. The four numbered knobs on the right go straight to the
instrument controls. Hold **GLO** and those same knobs become the four channel
faders. Let go and you’re back at the dial you were editing.

![The first TB-303 on startup. One clockwise PRESETS click highlights channel 2 in the list of two TB-303s, a TR-808 and a TR-909.](assets/channel-focus.png)

| Channel / MIDI input | Instrument | Factory part |
| --- | --- | --- |
| 1 | TB-303 · saw | The original sliding bassline, with cutoff, resonance and drive automation. |
| 2 | TB-303 · square | A higher answer drawn from the former M1 chords. Held-gate slides connect C to F and B to E. |
| 3 | [TR-808](../instruments/wavegraph-808/) | Syncopated bass drum, ghost snares and hat pickups between the 909 hits. |
| 4 | [TR-909](../instruments/wavegraph-909/) | Four-on-the-floor kick, backbeat snare and clap, and offbeat closed hats. |

All four patterns start enabled. To change a channel’s instrument, hold **EDIT**
on its instrument screen or in either GLO mixer view. Each channel can host
any instrument, including the [monosynth](../instruments/wavegraph-monosynth/),
[four-voice polysynth](../instruments/wavegraph-polysynth/),
[Guitar](#guitar),
[Hoover](../instruments/wavegraph-hoover/),
[two-operator FM synth](../instruments/wavegraph-fm/),
[Super Saw](../instruments/wavegraph-supersaw/),
[wavetable synth](../instruments/wavegraph-wavetable/), and
[chromatic sampler](#chromatic-sampler).
The transport starts stopped. Play the panel keys or connect a keyboard's
MIDI OUT to the FM-1's TRS MIDI IN and play on channel 1.
The standard image provides USB MIDI and stereo recording on the black FM-1
with WL82 chip ID `0x00006f01`. Select
**WaveGraph FM-1** in your DAW and enable **Track** in Ableton Live. MIDI
channels 1–4 play mixer strips 1–4. Run `fm1 log` for a round trip over both
MIDI endpoints. See [USB MIDI errata](#usb-midi-errata) for hardware coverage.

To record in Live, select **WaveGraph FM-1** as the audio input device at
44.1 kHz, enable stereo input **1/2**, then arm an audio track with that input.
The FM-1 sends 16-bit stereo PCM after the mixer and master effects. The
physical MASTER knob controls local listening volume independently of the
recording level. The Pump Panel echo alternates between left and right.
USB audio runs from the FM-1 to the computer. If the host falls behind, the
capture FIFO drops excess frames and local playback continues.

| Monosynth | 303 preset | 303 editing Muffler |
| --- | --- | --- |
| ![Green monosynth scope](assets/monosynth.gif) | ![Pump Panel with the six original dials above Overdrive, Attack, and Muffler](assets/tb-303.png) | ![Muffler highlighted in oxide red with its slider in position 2](assets/tb-303-voice.png) |

## Swap the instrument on one channel

1. On the instrument screen or in either GLO mixer view, turn **PRESETS** to
   the channel you want to change.
2. Hold **EDIT** and turn **PRESETS** immediately. A moving green dashed
   outline marks the assignment. The channel stays fixed while you browse.
3. Release **EDIT** to take the highlighted instrument immediately. PRESETS
   now moves between channels again.

To audition several instruments, keep EDIT down. Pause on a name for **200 ms**
to hear it. Play a few notes or listen to the running pattern, then turn
PRESETS again. The list closes after one second of inactivity. You can keep
browsing until you release EDIT.

![Channel 1 with the TR-808 highlighted in the instrument list, then playing the TR-808 with EDIT still held](assets/instrument-swap.png)

A short **EDIT** press from the ordinary instrument screen opens voice mode on
FM, Guitar, Hoover, Super Saw, and Wavetable, or sample-region editing on Sampler.

## Panel conventions for new pages

A **channel** is one of the four playable strips. An **instrument** is the engine
assigned to that strip, such as TB-303. A **sound** is a program within that
engine, such as Acid House or Pump Panel. Use these names in control hints so a
player can tell what will change before turning a knob.

| Control | What a new page should do |
| --- | --- |
| **PRESETS** | Move keyboard and edit focus between channels. Keep the current page when the destination supports it. In Insert FX, keep the selected slot. On a 303, show the destination’s sound before the player selects a dial. A focus change alone keeps each channel’s sound, mix and running pattern. |
| **SELECT** | Move within the page, for example to another 303 dial, insert slot, parameter bank or Beat FX. Show which item owns the knobs. On an instrument with a fixed set of controls, label its local performance role, such as transpose. |
| **ALGORITHM** | Change the selected item. With no finer selection on an instrument, this can recall a sound, choose a waveform or load a clip. On a selected 303 dial it changes that value. On a selected insert it changes that slot’s effect. Label the role with the musical noun the player needs. |
| **Knobs 1–4** | Give direct access to the values on screen. In the mixer overview they always map to channel levels 1–4. On a selected strip, name the strip and its parameters. |
| **FX** | Tap to open Beat FX from an instrument. Tap again to close either bank. The lit OCT button switches banks. SELECT stays within the current bank. Browsing pages leaves the audio alone. |
| **HOME, EDIT and GLO** | A HOME tap backs out and a HOME hold shows the current page’s guide. Keep assignment behind the explicit EDIT hold. GLO taps open the mixer from an instrument, while a held GLO gives temporary access to levels and mutes. Releasing a used hold consumes the tap. |

Show the new channel on the first PRESETS click. The stock FM-1 patch picker
inspired WaveGraph’s instrument-scope overlay. Dim the faceplate, center the four
channel rows and mark the focused row in mint with an arrow. The
list and large pale-on-charcoal channel number clear together 750 ms after the
last detent. SEQ and the other editors flash the number in the upper left on
that same timer. Beat FX and Insert FX keep the number in their tabs.
The GLO mixer overview shows focus with a mint rule beside the channel number. Keep shared
artwork in place while the destination’s controls and waveform change.

For example, turn **PRESETS** to channel 2. With its 303 faceplate open,
**ALGORITHM** recalls Pump Panel. Turn **SELECT** to Cutoff and the same
**ALGORITHM** knob now adjusts Cutoff. On the Insert FX page, select slot 2
and turn ALGORITHM to choose its effect. Turning PRESETS takes that editor to
another channel. To replace the 303 itself, hold EDIT, turn PRESETS to an
instrument, and release EDIT.

When adding a page, update its HOME guide and check the whole gesture during
playback. A musician should be able to hold a note, mix another strip and return
to the same control. Put mix-wide edits on a visibly global page.

## Controls

| Control | Action |
| --- | --- |
| PLAY/STOP | Start all enabled patterns on beat one from any page (green). Press again to release sequenced notes, silence the kit and stop (red). Live held keys keep sounding. |
| Hold FX on a scope | Open the visualizer. Hold again for the next variation. White keys choose patterns 1–16. Tap FX or HOME to return to the scope. |
| EDIT in the visualizer | Turn ALGORITHM for Feedback, Plasma, Tunnel, or Terrain. K1–K4 set motion, trails, size, and color. Tap EDIT again to edit sound. |
| LFO | Open the focused channel’s modulation page. LFO or HOME returns to the instrument. |
| SEL in LFO | Enable or bypass modulation. Each instrument starts bypassed with a 5 Hz sine at 25% depth. |
| KNOBS 1–4 in LFO | Set waveform, rate, depth and destination. Knob 4 lists the controls available on the assigned instrument. |
| SELECT in LFO | Clockwise selects tempo divisions from two bars to a sixteenth. Playback start resets the synced waveform. Counterclockwise selects 0.1–20 Hz. |
| MIDI CC1 | Bend a ringing Guitar note up to two semitones. On other instruments, set LFO depth as with knob 3. SEL remains the LFO bypass switch. |
| ARP on an instrument | Open that channel’s arpeggiator. ARP or HOME returns to the instrument. PRESETS browses channels while the editor is open. |
| SEL in ARP | Enable or bypass the displayed channel’s arpeggiator. Each channel starts bypassed. |
| KNOBS 1–4 in ARP | Set order (up, down, up/down, as played, random), rate (1/4 through 1/32, including triplets), octave range (1–4), and gate (1–100%). |
| SELECT in ARP | Turn clockwise to latch the chord. Release all keys and play a new chord to replace it. Turn counterclockwise to release unheld keys. |
| SEQ | Open the current instrument’s pattern bank. SEQ or HOME returns to its instrument. |
| Piano keys in the SEQ pattern view | The sixteen white keys select slots 1–16 from left to right. The active slot flashes. |
| REC | In SAMPLE mode, REC outside the clipboard records notes into the current sequence. With TAPE LOOP selected, REC arms or punches out an audio pass from an instrument or FX page. On SEQ, REC ends an active tape pass first, then records notes. |
| Hold EDIT on an instrument scope or in either GLO mixer view | [Swap the instrument on this channel](#swap-the-instrument-on-one-channel). Turn PRESETS, pause for 200 ms to audition, or release EDIT to keep the choice immediately. |
| EDIT on an FM, Hoover, Super Saw, or Wavetable scope | Open [Voice Mode and Chord Memory](#voice-mode-and-chord-memory). SELECT or SEL changes mode. ALGORITHM or K1 changes the chord or unison spread. K2 inverts the chord. K3 chooses a memory. Turn K4 right to learn, left to recall. |
| EDIT on the Guitar scope | Turn SELECT or tap SEL to switch between Slide and Poly. Tap EDIT or HOME to return. |
| HOME on the instrument overview | Tap to open JAM. F/G/A/B launch the four scenes. Hold HOME for the page guide. |
| REC in JAM | Record a take of scene changes. Press REC again to finish, or stop with PLAY. |
| SAVE in SEQ | Stop playback, then tap SAVE once to store kept pattern edits, scenes and the take. Reinstalling the firmware restores the factory bank. |
| EDIT in SEQ | Tap for the step editor. On kits, turn SELECT or tap a black key to choose a drum. White keys toggle its steps. Turn K4 right for PADS or left for STEP. Hold EDIT in the bank for the pattern generator. |
| KNOB 3 in drum STEP | Hold one or more white keys and turn to edit velocity. Turn with no key held to rotate the selected drum. Hold SEL and turn SELECT left to undo the last gesture. |
| KNOB 3 in melodic STEP | Set ADV to move the cursor 0 to 15 steps after each note. Zero keeps the cursor still for chords. |
| SELECT in 303 STEP | Choose the start with KNOB 1 and the length with KNOB 4. Turn SELECT right to copy. Play a key per paste, turn KNOB 3 to rotate, and turn SELECT left to finish. Hold SEL and turn SELECT left to restore the bar. |
| SEL held in the step editor | Tap a key to erase one pitch from an edited chord, rest a melody, or clear a drum. Tap an erased kit step or pad again to restore that voice's original hits. Press EDIT to undo the cursor step's unsaved changes. |
| PRESETS in SEQ | Browse channels 1–4 while staying in the sequence view. |
| OCT- / OCT+ in the pattern bank or STEP | Move one bar toward a lit arrow. The bank follows playback while running. STEP stays on the bar you choose. KNOB 2 still wraps around. |
| KNOB 4 in the pattern bank | Set the live loop length in sixteenth notes. The L readout shows the number of steps. |
| SEL in the pattern bank | Mute/unmute the displayed pattern. The other patterns and master clock continue. |
| Black keys in the pattern bank | 1 starts a new bar, 2 duplicates the visible bar, and 3 returns to the original. With playback stopped, 3 undoes the latest unsaved variation. |
| SELECT in the pattern bank | Turn right through Tempo (KNOB 3, 30–300 BPM), JAM and TAKE. Turn left to go back. |
| PRESETS encoder | Each detent focuses a channel immediately. Look for the large number in the upper left or the mint rule in the GLO mixer overview. New notes go to that channel. Held keys keep theirs. |
| Piano keys in ordinary play | At the default octave, FM Marimba plays F5 to G7, the TB-303 plays F2 to G4, and the other chromatic sounds play F3 to G5. The first six white keys trigger drums on either kit. Each pressed key lights up. |
| OCT- / OCT+ in ordinary play | Shift the keyboard by up to three octaves each way. Both labels stay visible. The shifted side blinks faster with each octave. Paging preserves this setting and held notes keep their pitch. |
| ALGORITHM encoder | Change the monosynth or polysynth waveform, load a 303 sound preset with channel inserts and Beat FX settings, load the next FM, Guitar, Hoover, or Wavetable program, or choose a sampler clip. While a 303 dial or waveform switch is selected, ALGORITHM adjusts that control. |
| SELECT encoder on the scope | Transpose the monosynth, polysynth, FM, Guitar, Hoover, Super Saw, Wavetable, or sampler by ±12 semitones, or cycle through the eight 303 knobs, Muffler, and the waveform switch. |
| Knobs 1–4 on the monosynth or polysynth scope | K1 sets the low-pass cutoff from 10 Hz to 20 kHz at six detents per octave. K2 sets filter envelope depth (0–100%). K3 varies oscillator shape (0–100%). On SQUARE, K4 sets the [pulse-width modulation rate](#monosynth-and-polysynth) from OFF to 32 Hz. |
| Knobs 1–4 on the FM synth | Modulator-to-carrier frequency ratio, modulation index, modulator envelope decay (0–10 s), and modulator feedback. Harder strikes sound brighter. |
| Knobs 1–4 on the wavetable | Set START, END, one-way TIME and scan MODE. In ENV mode knob 3 sets position attack. |
| Knobs 1–4 on the Super Saw | Set low-pass cutoff (10 Hz–20 kHz), resonance, detune and side-saw mix. |
| EDIT on the sampler | Open or close the sample region and keyboard tracking controls. |
| ENV | Open or close the focused instrument’s envelope or drum shaping page. ENV stays lit while the page is open. |
| Knobs 1–4 in monosynth, polysynth, FM, Super Saw, wavetable, or sampler ENV | Adjust attack, decay, sustain and release. Turn SELECT or press SEL to choose the envelope on FM (carrier, modulator, pitch), monosynth, polysynth, Super Saw or sampler (amp, filter), or wavetable (amp, position). |
| Knobs 1–4 on the 303 | Adjust Cutoff, Resonance, Env Mod, and Decay, including while ALGORITHM edits another knob. |
| HOME while editing a 303 control | Clear the selection. HOME is now the JAM shortcut. ALGORITHM browses sound presets again. |
| MASTER | Set the volume of the stereo mix (independent of the mixer faders). |
| Tap GLO | Open or close the four-channel mixer. From either FX bank, it opens the master FX rack. |
| Hold GLO on a scope or supported editor | Open the [momentary mixer](#momentary-mixer). Knobs 1–4 set channel levels. The first four white keys toggle the corresponding strips. Release GLO to return. |
| HOME | Tap to go back one level. Hold for 0.6 seconds to see the controls for the current page. Release to dismiss the guide and stay on the same page. |
| Tap EDIT in GLO | Open [PCM CLIPBOARD](#sample-a-chord-into-the-clipboard). Knob 3 selects SAMPLE or [TAPE LOOP](#layer-a-live-tape-loop). REC arms capture. |
| Tap SEL on the instrument scope | Mute or resume this channel's pattern, just as in the SEQ bank. Play it from the keys or either MIDI input while the other patterns continue. If this strip is soloed, the first tap clears solo. |
| Hold HOME and tap SEL on the instrument scope | Switch between the focused voice and the post-MASTER mix (DAC) without changing pattern playback. |
| Tap SEL in the GLO overview or channel edit | Toggle the focused channel’s audio, including live notes, or clear its solo. |
| Hold SEL on an instrument scope or in the mixer | Solo the focused strip after 600 ms. Its amber **S** lights in GLO and SEL blinks while the strip has focus. Tap SEL on that strip to restore the mix. |
| Knobs 1–4 in the GLO overview | Set channel faders 1–4 independently. |
| SELECT in mixer | Open channel edit and move between the four strips. The selected strip is highlighted. |
| Knobs 1–3 in channel edit | Set the fader, reverb send and delay send on the highlighted channel. |
| PRESETS in GLO overview or channel edit | Move keyboard and mixer focus to another strip. Hold EDIT to assign an instrument to the focused strip. |
| HOME in channel edit | Return to the mixer overview. Press HOME again to return to the instrument. |
| FX on an instrument | Tap to open Beat FX on the focused channel. On a scope this happens on release. OCT- opens Insert FX and OCT+ returns to Beat FX. Tap FX to return to the instrument from either bank, even with an insert selected. |
| Insert FX | Edit the channel’s two insert slots and sends. Turn SELECT to pick a slot and ALGORITHM to choose its effect. PRESETS switches channel and keeps the slot selected. For 3-BAND EQ, knobs 1–3 adjust low, mid and high by ±12 dB. Press SEL to bypass the selected effect. HOME returns to the sends, where knobs 2 and 3 set reverb and delay. |
| Knobs 1–4 with CHORUS selected | Set rate, depth, wet-path tone and wet/dry mix. Both taps fold into the mono strip. |
| Beat FX | Turn SELECT for Echo, Flanger, Slicer, or PCF. On Echo, turn ALGORITHM right for Spiral and left for Echo. PRESETS chooses the channel. Knob 1 sets the shared beat division. |
| EDIT within the FX banks | Switch between Beat FX and Insert FX. From the master rack, open Beat FX. |
| Knobs 1–4 with FLANGER selected in a channel insert slot | Set LFO rate, sweep depth, feedback and wet/dry mix. Full feedback sends 75% of the delayed signal back into the line. At 50% mix the dry signal and moving delay tap have equal weight. |
| GLO then FX, or FX then GLO | Open the global rack. SELECT highlights a device. HOME clears the highlight, then returns to the page that opened the rack. |
| FX or GLO in the global rack | FX returns to the mixer, keeping the selected strip if you entered from channel edit. GLO returns to the FX bank that opened the rack, or Beat FX if you entered from the mixer. |
| SEL in a global device or 303 insert | Toggle that device. SEL is bright when enabled and dim when bypassed. |
| ALGORITHM on the master FX overview | Turn left for half output (−6 dB) or right for full output (0 dB). If a device is selected, tap HOME first. |
| Both OCTAVE buttons | In pitch mode, press together to restore the default octave. Hold both for two seconds on any page to enter USB download mode. |

For **HOOVER**, turn PRESETS to the destination channel on the instrument screen. Hold EDIT, turn PRESETS to **HOOVER**, and release EDIT to play. Use the four knobs for cutoff, pitch sweep, PWM depth and chorus rate. Press ENV to see the shared pitch/filter/amp contour. Turn SELECT or press SEL to cycle through times T1–T4, levels L1–L3 plus resonance, DCO pulse/saw/sub waveforms plus sub level, and filter/PWM/noise settings. Dominator opens with a low wind-up and sweeps about five semitones above the played note. Hold the key to hear it settle onto pitch, or lift early to catch the rev on its way up. On the scope, ALGORITHM recalls Dominator, Fast Hoover, What The and Twin Peak in that order. To replay a Hoover chord or phrase at another pitch, [sample it into the clipboard](#sample-a-chord-into-the-clipboard).

For a stereo audition from the factory rack, assign HOOVER to channel 3 or 4. These strips start with empty insert slots. The Hoover's built-in chorus reaches the headphones and USB capture in stereo on a clean strip. The channel fader and master controls act on both returns. A serial channel insert, Beat Flanger, Slicer or Pattern Filter takes the mono sum while it processes the Hoover. The sampler clipboard, tape and reverb/delay sends also take the mono sum.

![Fast Hoover playing a chord on the FM-1 rack panel](assets/hoover.png)

To play FM, choose a channel with PRESETS on the instrument screen. Hold EDIT,
turn PRESETS to **FM SYNTH**, then release EDIT. FM starts on **04 Marimba**.
The panel keys play two octaves higher for a bright mallet sound. Press OCT−
twice from the default octave to play the lower register. REC and the step
editor store the pitch you play. Incoming MIDI and existing clips keep their
original pitches.

On the scope, turn ALGORITHM one click clockwise for **01 Tine EP**, then
continue through **02 Glass Bell**, **03 Wire Bass**, and **04 Marimba**.
Each program recalls the knob values and three envelopes. Use INDEX for
mallet brightness and DECAY for how long the strike lasts. The scope's two
numbered boxes show operator 2 feeding operator 1. In SEQ the FM starts with
sixteen voiced chord clips and has its own edits and slot selection.

Press **ENV**, then turn SELECT or press SEL to cycle through **OP1 CARRIER**
(volume), **OP2 MOD** (brightness), and **PITCH**. Knobs 1–4 set attack, decay,
sustain and release for the displayed envelope. On PITCH, ALGORITHM sets depth
in 10-cent steps from −1200 to +1200 cents. The center line is the played pitch.
Each key starts its own three envelopes. Both operators follow its pitch bend.

| Tine EP playing a chord | Pitch envelope |
| --- | --- |
| ![Tine EP with the two-operator routing and live scope](assets/fm-synth.png) | ![FM pitch envelope edited for a downward bend](assets/fm-pitch.png) |

## 303 sounds and waveform switch

With no 303 control selected, turn **ALGORITHM** to recall a sound. The readout
shows its number and name. Each channel remembers its own position in the bank;
channel 1 boots on **1 ACID HOUSE** and channel 2 on **2 HARMONY**. These retain
the previous factory voice settings and saw/square waveforms. **OVERDRIVE** controls
the post-VCA overdrive. Both run their existing saturator in slot 1
followed by sidechain compression in slot 2,
keyed from **909 KICK**, at 75% depth below 180 Hz.

| Preset | Oscillator and voice | Channel inserts, in order |
| --- | --- | --- |
| 1 · ACID HOUSE | Track 1 voice: saw, 315 Hz cutoff, 82% resonance, 50% OD. | Saturator → Sidechain |
| 2 · HARMONY | Track 2 voice: square, 707 Hz cutoff, shorter decay, 44% OD. | Saturator → Sidechain |
| 3 · PUMP PANEL | Square, 500 Hz cutoff, 86% resonance, 450 ms decay, 67% OD. Centered bass, stereo echo and plate. | Hard-knee saturator → Empty |
| 4 · REBIRTH BITE | Saw, 397 Hz cutoff, 78% resonance, 400 ms decay, 28% OD. | Hard-knee saturator → Sidechain |
| 5 · RUBBER SQR | Square, 250 Hz cutoff, 48% resonance, 260 ms decay, 8% OD. | Gentle saturator → Sidechain |
| 6 · ACID PLUCK | Square, 86% resonance, 140 ms decay, 0.75 ms attack, 17% OD. | Saturator → Phaser |
| 7 · DEVIL DRIVE | Saw, Muffler 2, 76% resonance, 420 ms decay, 78% OD. | Hard-knee saturator → Sidechain |

Recall replaces the eight voice knob values, waveform, Muffler setting, both insert types,
settings and bypass states, and the channel's Echo send, Echo grid and Slicer.
It keeps the held note, slide switch, sequence, tempo, fader, LFO
and arpeggiator settings. The shared BEATS division, Echo return, global Echo
input and Beat Flanger routing are not changed. Live knob and FX edits remain
until another recall; returning to the same preset restores its factory sound.

Acid House and Harmony keep their factory Echo sends (104/128 and 112/128).
ReBirth Bite and Rubber Sqr use lighter
continuous Echo sends. Acid Pluck echoes only the first sixteenth of each
beat at 100/128 send. Devil Drive uses downbeat echoes and a 56/128-depth
Slicer, with two short cuts in each 16-cell cycle. Its overdrive feeds a fully wet
8× hard-knee saturator at unity output. The 909 kick ducks the low end. The Slicer follows the
existing BEATS division (3/4 by default); turn it to 4 for a one-bar gate,
noting that this changes the shared Echo and Flanger timing as well.
To change these grids, press FX from the instrument and select Echo or Slicer. Echo masks apply during transport
playback; live notes use the full send. No preset forcibly opens the shared
Echo input, enables its return, or commandeers the assignable Flanger.
The bank cursor survives GLO instrument changes, alongside the channel's FX.

These are original starting points informed by [AudioRealism Bass Line 3][audio-realism]
for Reason and the ReBirth/modified-303 range in [Transisthor Bass & Rhythm][transisthor].
They do not import those products' preset files. For **PUMP PANEL**, the reference
is *Confusion (Pump Panel Reconstruction Mix)*: [Tim Taylor describes a 303
through an unidentified guitar pedal][pump-panel]. This patch puts the overdrive
after the VCA and drives a second clipping stage in the first channel insert.
The knob values are an approximation.

Select **OVERDRIVE**, then turn **ALGORITHM** to set the amount from 0–100%. All 303
presets use this post-VCA overdrive. Fully left bypasses it after a short smoothing
ramp. The standalone 303 also exposes oscillator-to-filter gain. On the analog
Devil Fish, **Overdrive** feeds the filter up to 66.6 times the stock oscillator
level. **Muffler** clips the VCA output, catching loud or accented notes first.
See Robin Whittle’s [Devil Fish manual][devil-fish], pp. 4 and 6.

To hear the **Muffler**, start on the 303 scope with no control selected.
Turn SELECT two clicks left, then turn ALGORITHM through **OFF**, **1** and **2**.
The ivory slider shows the setting on this channel. Try an accented square
phrase with OD down first. Position 1 rounds the loudest peaks. Position 2
catches more of the note and adds a firmer buzz. Both carry the bass around
the clipper. Raise OD to overdrive the resulting signal. On Pump Panel the
centered bass tap also hears the Muffler. Devil Drive recalls position 2.
The other six factory presets recall OFF.

The voicing is informed by the TB-03's first overdrive type, which Roland identifies
as a high-gain BOSS OD-2 sound. BOSS describes [OD-2 Turbo][od2] as two gain stages
that clip at the supply rails. To fit the FM-1's real-time budget, our compact
model uses a 330 Hz pre-drive high-pass, one smooth clipping stage, a 1.8 kHz
tone low-pass and 110 Hz output coupling. It runs directly inside the 303's
output loop, with smoothed drive and bypass and no separate audio-buffer pass.
These values were calibrated against 303 phrases and the previous voicing;
they are not recovered TB-03 circuit or DSP parameters. Roland's exact TB-03
algorithm is unpublished, and the other two distortion types are not modeled.
Pump Panel's original pedal is unidentified, so a TB-03-inspired voicing alone
does not establish a match to the record.

PUMP PANEL blends the 180 Hz low-passed clean voice back under the overdriven signal.
Only the overdriven signal feeds a dark stereo eighth-note echo (208 ms at 144 BPM,
27% feedback) and a Dattorro plate with 21 ms of pre-delay and a nominal
1.1-second decay. The first echo leans left and the second leans right.
The reinforced lows and each note attack stay centered. Both effects ring
after key release. The echo follows tempo edits even with the transport stopped.
Recall starts this strip's shared Echo and reverb sends at zero. Other
presets retain the reverb send. The mixer can add either shared effect
and the second insert slot is free. In the first slot, lower the saturator's
DRIVE to soften the accents or LEVEL to sit the bass farther back in the mix.
Muting the strip in GLO stops it feeding the echo and plate. Existing tails ring out.

Try Pump Panel with accented, sliding notes and sweep cutoff with knob 1.
Each turn takes control of that dial for **one second** after the last click.
Keep turning to extend the sweep. The other dials and the second 303 keep
following their patterns. When you stop, the dial rejoins the automation at
the current point in the phrase. Your edit stays as the manual setting.

For example, select Overdrive with SELECT and ride it with ALGORITHM while
turning Cutoff with knob 1. Let go of Cutoff first to hear its pattern sweep
resume while you keep shaping Overdrive. Tap SEL to mute the pattern and
play the manual settings from the keys. MIDI CC17, clip automation, and the
OVERDRIVE LFO target all address the same post-VCA amount.

The first row of dials follows the [Roland TB-03][tb03] order from Tuning
through Cutoff, Resonance, Env Mod, Decay and Accent. The four numbered
encoders map left to right to the dials above the graphite label rail.
Overdrive, Attack, and the three-position Muffler sit on the brighter silver
panel below, alongside **Bass Line**. The live scope uses the lower 240 × 144 pixels.

On the scope, all four dials take **20 clicks** from stop to stop. One
click moves 5% of the dial's travel. Cutoff follows its musical scale,
Resonance moves five percentage points, and Env Mod and Decay round to
the nearest semitone and 10 ms respectively. The next click starts from
the unrounded position.

For fine adjustments, turn the same knobs in ENV, or highlight a dial
with SELECT and turn ALGORITHM. This gives one cutoff table step, one
percentage point of Resonance, one semitone of Env Mod, or 10 ms of Decay.

From idle, turn SELECT one click clockwise for **Overdrive** or two for
**Attack**. Keep turning for Muffler, the waveform switch, and then the six
original dials. One click counterclockwise from idle goes straight to the
waveform switch below the TB-303 logo. Turn ALGORITHM left for the rising
sawtooth or right for the square wave. The heavier line marks the saved
waveform, and the display spells out **SAW** or **SQUARE** while you edit.

The control highlighted in oxide red is the ALGORITHM target. Selecting a
dial lights HOME and shows **ALG SET / HOME** below **Bass Line**.
ALGORITHM adjusts that control, and the display beside the logo shows its value
even while you turn a numbered encoder. Press HOME to finish and see the preset
number and name again. Tuning covers
±12 semitones in 10-cent steps, Attack spans 0–60 ms, Accent spans 0–100% and
Overdrive covers 0–100%.

Each cap and the waveform actuator point to their saved settings. During pattern
playback a separate red mark on each automated control follows the sequencer.
Turning a dial hides its mark until automation resumes. The marks disappear
when you play the 303 live, mute its pattern, or stop playback.
The scope opens on the selected 303’s pre-fader signal (SRC). Each sweep starts
at an oscillator phase wrap and shows 27.2 ms of filtered audio, about two
cycles of the factory bass line’s low D. The fixed time scale lets you see the
cycles draw closer together on an upward slide. Automatic
sensitivity fits each sweep to the display and stops boosting below −36 dBFS
so tails fade to a flat line. Hold HOME and tap SEL to see the master mix (DAC) at its
fixed scale.

Hold a bass note on channel one, turn PRESETS to channel two, and play the
upper voice. Each key keeps the channel it was pressed on. The 303,
Guitar in Slide, and monosynth use last-note priority. On the 303 or Guitar in Slide,
hold C and tap G repeatedly. Each press slides up and each release
slides back to C. This works across panel, USB, and TRS keys on the
same channel. Lift every key to start the next note with a fresh attack.
On the 303, velocity 100+ triggers accent.
On the FM, Hoover, Super Saw, and Wavetable synths, the latest
four physical keys take priority. Releasing a newer key restores an older
held key.

## Voice Mode and Chord Memory

Tap **EDIT** on FM, Hoover, Super Saw, or Wavetable. Turn **SELECT** or
tap **SEL** to choose a mode. Tap **EDIT** or **HOME** to return. The
scope shows the mode or chord symbol. House Organ opens in **Chord**
with **m7** selected. The other three instruments start in **Poly**.

| Mode | What one key plays | ALGORITHM or K1 | K2 |
| --- | --- | --- | --- |
| Poly | One voice | | |
| Chord | A voicing of two to four notes | Browse 24 factory shapes | Invert up or down |
| Unison | Four voices on the same note | Adjust spread from 0 to 100% | |

At 0% all four unison voices start in tune. At 50% the inner pair is
detuned about 2 cents either way and the outer pair about 7 cents.
100% doubles the frequency offsets. Turn spread during a held note to
move the pitches without restarting the envelopes. Switching modes
remembers the spread and the chord independently.

### Teach one key a chord

1. Start in **Poly**. Turn **K3** to choose a memory from **M1** to **M8**.
   Browsing leaves the current sound alone.
2. Hold C4, Eb4, G4, and Bb4. Turn **K4 right**. Look for **LEARNED** and
   the offsets `+0 +3 +7 +10`. The lowest held key sets the reference pitch,
   regardless of strike order. The notes keep sounding as you played them.
3. Lift your fingers. Turn **K4 left** to recall the slot. This selects
   **Chord** and shows **USER**. Play D4 to hear D4, F4, A4, and C5.
4. Turn **K2 right** one click. D4 moves above C5 to D5, leaving F4 in
   the bass. Turn it back to undo the inversion. The upper readout follows
   the sounding intervals. The memory row still shows the original shape.

All three modes can learn and recall. A valid take replaces the selected
memory. Hold two to four distinct pitches spanning at most two octaves on
the focused channel. Panel, USB MIDI, and TRS MIDI can play different
notes of the same chord. Duplicate pitches count once. A rejected take
keeps the previous memory. Sequencer playback and released ARP latch notes
stay out of the take.

The eight memories are shared across instruments and channels until power-off.
Learn on Hoover, switch to FM, and turn K4 left to play the same shape.
Each recall makes a copy, so replacing a slot leaves other channels alone.
SEQ SAVE writes patterns, scenes, and takes. Chord memories stay in RAM.

### Play a voicing

In **Chord**, try turning ALGORITHM left twice from **Maj** to **Rave**.
Play C4 to hear C3, C4, G4, and Eb5. Each positive K2 step moves the
lowest note above the others, and each negative step moves the highest
below them. Inversions stop at 24 semitones either side of the key.
Turning ALGORITHM or K1 starts the next factory shape in its original
position. From **USER**, one click right goes to **Maj**, one left to **5ths**.

In Chord and Unison the newest held root wins. Releasing it recalls the
previous held root and its velocity. A new voicing or inversion strikes
the chord again, even while you hold a key.
The arpeggiator and sequencer still play roots. Each root triggers the
current voicing inside the instrument. To capture the sound of the whole
chord, [sample it into the clipboard](#sample-a-chord-into-the-clipboard).

## Channel modulation

The instrument's faceplate colors carry through to its modulation and pattern
editors. Insert FX uses the shared charcoal rack, with ochre controls for
slot 1, coral controls for slot 2 and a scope at the post-insert, pre-fader tap.
Turn SELECT to highlight an insert, then ALGORITHM to browse its effect types.
Turn PRESETS to compare the same slot on another channel. Tap HOME to return to the sends.

Each channel runs its own control-rate LFO. Depth scales a bipolar sweep around the current knob setting. Changing the destination or bypassing the LFO restores that setting, including edits made during the sweep.

| Instrument | LFO destinations in knob 4 order |
| --- | --- |
| Monosynth and polysynth | Filter cutoff, filter envelope depth, oscillator shape |
| TB-303 | Pitch (±2 semitones), cutoff, resonance, env mod, decay, accent, attack, overdrive |
| TR-808 | Kick tone, kick decay, snare tone, snappy |
| TR-909 | Kick decay, snare decay, clap decay |
| Super Saw | Filter cutoff, resonance, detune, side-saw mix |
| Wavetable | Scan start, scan end, travel time (attack in envelope mode), scan mode |
| FM | Modulation index, feedback, frequency ratio, modulator decay |
| Guitar | Bend depth, delay, rise, return (sampled at the next pick) |
| Hoover | Cutoff, pitch sweep, PWM depth, chorus rate |
| Sampler | Filter cutoff, resonance, filter envelope amount, velocity-to-cutoff depth |

On the TR-808, ENV exposes the kick body and transient controls alongside snare tone and wire level. On the TR-909, knobs 1–3 adjust the modeled kick, snare and clap tails from 0–100% of their stock decay times. The factory pattern starts at 55%. Both drum pages show strike and tail activity. The 909 hats and ride play their recorded tails, and closing the hat still chokes the open hat.

On either kit, turn **SELECT** or press **SEL** in ENV to reach **VOICE LEVELS 1–3**
and **VOICE LEVELS 4–6**. Knobs 1–3 adjust the three displayed voices in pad
order. At 0 the voice is silent, 64 is unity, and 127 gives nearly 6 dB of
boost. Changes take effect while a drum is ringing.

## Monosynth and polysynth

The four scope faders follow the FM-1 encoders from left to right. K1 sets
cutoff, K2 sets filter envelope depth, K3 shapes the oscillator, and K4 sets
the pulse-width modulation (PWM) rate on the square wave. ALGORITHM moves
the waveform switch. A red lamp shows the mono gate, and four lamps show
the polysynth's occupied voices.

The polysynth assigns a monosynth voice to each of up to four notes. Hold a
chord and release one key to hear that voice enter release while the others
sustain. Both instruments use the same oscillator, four-pole low-pass filter
and [envelope controls](#vca-envelope).

Turn ALGORITHM to select sine, triangle, sawtooth or square. Knob 3 adjusts
the shape of that waveform, following the idea behind [Drift's Oscillator 1
Shape][drift]. At zero you hear the original waveform. Increasing Shape narrows
the square pulse from 50% to 12.5%, blends the saw toward a triangle, and
skews the rising and falling portions of the triangle and sine.

Try a slow sweep on a held note or chord.

1. Choose **SQUARE**. Leave K4 **OFF**, turn K3 to **100%**, and listen to
   the thin sound of a fixed 12.5% pulse.
2. Turn K4 to **1.0 Hz**. K3 now reads **PWM AMT**. Once a second the
   pulse sweeps from 50% to 12.5% and back. Turn K3 down to narrow the
   sweep. At zero the wave stays square.
3. Turn K4 up toward **32 Hz** to hear the motion become a buzz. Switch to
   sawtooth. K4 reads **SQ ONLY** and ignores turns until you return to
   square, where your previous rate comes back.

PWM leaves the channel LFO free. Try a tempo-synced sweep of **CUTOFF**
over the moving pulse. You can still use the LFO to sweep **SHAPE** with
K4 on the scope set to **OFF**. With PWM running, the same LFO route
changes the amount of pulse motion.

## Guitar

Hold **EDIT**, turn **PRESETS** to **GUITAR**, then release **EDIT**.
Guitar opens on **9PM**. Tap A4, then play A4 again and hold it.
Press B4 while A4 is down to slide up. Lift B4 to slide back to A4.
Lift both keys for a fresh pick. Strike velocity sets the level of
the pick. Pressure on a held key has no effect.

Tap **EDIT** and turn **SELECT** or tap **SEL** to switch between **Slide**
and **Poly**. Tap **EDIT** or **HOME** to return. The scope shows the current
mode and one or four voice lamps. Changing modes picks the keys still held
on that channel again. Recalling a program restores its starting mode.

**9PM** starts in **Slide**. Each strip plays one lead at a time using the
four Karplus-Strong loops in [wavegraph-guitar](../instruments/wavegraph-guitar/). Each slide
covers about 95% of the interval in 60 ms, even on the way back. Tap
faster to reverse direction mid-slide. The original pick keeps ringing
and fading.

For a wider slide, hold A4 and play E5. The interval follows the keys.
Turn **ALGORITHM** to **NYLON** for a rounder pluck. It starts in **Poly**.
Try C4, E4, G4, and B4 together, then lift just the E. Each key gets its
own attack, velocity, and release. The four most recent keys across the
panel, USB, and TRS sound together. Release a newer key to bring back an
older one. The wheel moves the whole chord. Press **PLAY** on slot 1 to
hear short and long picks.

Turn **ALGORITHM** one more click to **HOOKY** for a fretless bass.
It starts in **Slide** with the panel keys two octaves lower. Hold the
C4 key and tap G4 to slide from C2 to G2 and back. **REC** stores the
sounding notes. Playback and incoming MIDI use those pitches directly.

Switch **HOOKY** to **Poly** to let one string ring under the next.
Press A3, E4, A4, and C#5 one at a time, keeping each key down.
Lift the upper three in any order to leave just the low A ringing.

Guitar starts with 80/128 reverb send and zero Echo send on each channel.
Tap **FX**, then **OCT-** for Insert FX. If a slot is selected, tap **HOME**
to reach the sends. Adjust reverb with Knob 2 or add repeats with Knob 3.
On the scope and ENV page, **DELAY** sets the wait before the pitch bend.

| Page | ALGORITHM | Knobs 1 through 4 |
| --- | --- | --- |
| Scope | Recall 9PM, NYLON, or HOOKY | Depth, delay, rise, return |
| ENV | Bend depth, -12 to +12 semitones | Delay, rise, hold, return |

All three programs start with depth at zero. To add a timed bend, raise
depth for a rise or lower it for a fall. Timing knobs move in 5 ms
steps. Edits apply at the next pick. The ENV curve shows the full
bend. In Slide, overlap a different key to take over from the current pitch.

MIDI pitch bend spans two semitones in either direction. CC1 covers
the upward half. The most recent wheel movement offsets the pitch
immediately, including during slides and bends. CC16 through CC20 set depth,
delay, rise, hold, and return. CC74 chooses Glass (0-42), Nylon (43-84),
or Bass (85-127) without changing the voice mode. Remote clients can
address the same six controls on `guitar.1`.

## Super Saw

On the instrument screen, turn **PRESETS** to the destination channel. Hold
**EDIT**, turn **PRESETS** to **SUPER SAW**, then release **EDIT** to play it.
The strip keeps its MIDI channel, level and sends. Each assigned instance has
four independently gated voices and its own panel settings. Each note has seven
oscillators, a pitch-tracking high-pass, a resonant low-pass and both envelopes.
A seventh chord or Unison uses all 28 oscillators on that strip.

On the blue JP-8080-style panel, knob 1 (**CUTOFF**) sweeps the low-pass in
six detents per octave. Knob 2 (**RESO**) emphasizes frequencies around the
cutoff. Knob 3 (**DETUNE**) spreads the six side saws, and knob 4 (**MIX**)
sets their level around the center saw. K1 and K2 move the filter sliders,
and K3 and K4 turn the oscillator dials. The 240 × 144 scope opens
on the filtered voice (**OSC**). Hold **HOME** and tap **SEL** to see the
post-MASTER mix (**DAC**). The small display shows the channel and the held
key, or the pattern status during playback. The four-bar pattern leaves space
between sustained upper notes so the beating is audible.

Press **ENV** for the matching blue envelope editor. Turn **SELECT** or press
**SEL** to switch the amber tab between **AMP** and **FILTER**. The four knobs
edit attack, decay, sustain and release for the highlighted envelope. Each
strip remembers both contours. To hear the filter envelope, hold a low note,
lower the base cutoff to about 500 Hz, raise resonance, then lengthen FILTER
attack. Lengthening AMP release also lets you hear the filter close after key-up.

| Super Saw panel | Filter envelope |
| --- | --- |
| ![Super Saw on channel one with the four live controls](assets/supersaw.png) | ![Filter selected on the blue JP-8080 envelope editor](assets/supersaw-envelope.png) |

## Wavetable

On the instrument screen, choose the channel with **PRESETS**. Hold **EDIT**,
turn **PRESETS** to **WAVETABLE**, then release **EDIT**.
Play D4 to hear D2, F2, A2, and C3 together. Turn **SELECT** 12 clicks
clockwise to move up one octave, or tap **EDIT** and choose **Poly** for
one note per key.
**ALGORITHM** selects the four programs in the following order.

| Program | Try it |
| --- | --- |
| House Organ (default) | Play short, syncopated stabs. Turn **START** up for more key percussion or **TIME** up to stretch its 70 ms decay. |
| Analog Organ | Try the same riff with brighter octave layers. Set **START** to zero for the sustained sound alone. |
| Resonant Saw | Hold a low note and turn knob 1 (**START**) to step through the resonances. Turn knob 4 (**MODE**) one click to SMOOTH for intermediate timbres. |
| Vocal Formants | Roll a chord and let it ring. Each key starts its own sweep. Turn knob 3 (**TIME**) to slow the vowels down and knob 2 (**END**) to narrow the range. |

Both organs preserve soft strikes through velocity 32. Harder strikes
increase the level more gradually. A full strike sounds as loud as
velocity 64 on the original linear curve, about 6 dB quieter at the same
pitch. The curve applies before the channel effects and fader.

The organ pair shares transpose (-24 to +12 semitones), voice mode, and
AMP settings. Resonant Saw and Vocal Formants share their own settings,
initially **Poly** at concert pitch. Each program remembers its own scan
and position envelope while Wavetable occupies the strip.

START and END run from 0 to 127. TIME covers 50 ms to 8 s per traversal.
ONCE holds the end frame and PINGPONG returns through the same frames.
The red VALUE wheel follows the numbered encoder you turn. Its parameter
lights in the matrix. SCAN tracks the newest sounding voice. MIX shows the
blend between the two organ frames (0–99). FRAME shows the position in
either 64-frame bank (0–63). The 240 × 160 scope shows the channel's
polyphonic output with automatic gain. **HOME + SEL** switches to the master mix at fixed gain.
**PLAY** triggers one root per stab for the organ programs in Chord mode.
Other settings use the original voiced Wavetable patterns.

For a vowel that opens on each keystroke, select **Vocal Formants** and turn
knob 4 one click clockwise from **PINGPONG** to **ENV**. Knob 3 now sets
**ATTACK**. Hold a chord and turn it up to hear each note take longer to
reach END. Press **ENV**, then turn **SELECT** or press **SEL** to switch
between the strip's **AMP** envelope and the program's **POSITION** envelope.
Knobs 1–4 edit attack, decay, sustain and release on the displayed curve.
At 50% position sustain, each held key settles halfway between START and END.
Lengthen AMP release to hear the sweep return to START after key-up.

The blue face, red encoder and green readout draw on the original
[Waldorf Microwave panel][microwave]. The [instrument guide][wavetable]
covers the scan engine and the sources of all four banks.

| Vocal Formants on the scope | Wavetable position envelope |
| --- | --- |
| ![A held vocal chord on channel one](assets/wavetable.png) | ![The Microwave-blue editor with POSITION selected and sustain at 50%](assets/wavetable-envelope.png) |

[microwave]: https://waldorfmusic.com/microwave-1/
[wavetable]: ../instruments/wavegraph-wavetable/

## VCA envelope

Hold a key and turn Knob 3 to hear the sustain level change. Release the key
and turn Knob 4 to shorten or extend the tail. The graph and readouts also
respond while the keyboard is idle. Press ENV again to return to the scope.
PRESETS moves to the next channel’s ENV page. The channel label stays visible
so you can tell two copies of the same instrument apart. Each channel recalls
its own settings.

On the monosynth and polysynth, turn SELECT or press SEL to switch between
**AMP** and **FILTER**. On FILTER, turn ALGORITHM right for **AMP ADSR**.
Each voice's amp envelope then sweeps its own filter, as on the SH-01A.
Knobs 1–4 edit this shared contour from either page. Turn ALGORITHM left for
**OWN ADSR** to recall and edit the separate filter contour. Set the sweep
depth with knob 2 on the scope. To hear the difference, play a sawtooth at
a low cutoff, raise the depth, then give the filter a short decay and low
sustain while the amp holds the note.

| Knob | Parameter | Monosynth range (initial) | House Organ on Wavetable (initial) |
| --- | --- | --- | --- |
| 1 | Attack | 1.5 ms–4 s (8 ms) | 1.5 ms–4 s (4 ms) |
| 2 | Decay | 2 ms–10 s (160 ms) | 2 ms–10 s (180 ms) |
| 3 | Sustain | 0–100% (70%) | 0–100% (92%) |
| 4 | Release | 2 ms–10 s (125 ms) | 2 ms–10 s (200 ms) |

The monosynth ranges follow the [Roland SH-101][sh101]. The editor scales each
stage's width by knob position so you can see a short attack next to a long
release. The flat section shows the level held until key-up.

![FM-1 VCA envelope editor showing the curve and all four settings](assets/vca-envelope.png)

## 303 envelope preview

Press ENV on the silver 303 page. The display plays a silent reference phrase
through a separate instance of the voice’s envelopes. PLAIN marks one ordinary
strike. The three A marks are accented strikes 96 ms apart. Each vertical grid
division is 96 ms. The numbered knobs keep their assignments here. Turn SELECT
to choose a dial, Muffler or waveform switch, then ALGORITHM to edit the
value below the traces. HOME clears the selection so ALGORITHM recalls sounds.
HOME clears the selection. Press it again to return to the scope.

| Trace | What to try |
| --- | --- |
| VCF · filter cutoff (62.5 Hz–16 kHz, logarithmic) | Raise Env Mod to deepen the sweep. Decay stretches the plain strike. Accented strikes keep their short filter decay, about 200 ms to 1% in this model. |
| ACC · accent contribution to cutoff (0–3 octaves) | Select Accent and raise it with ALGORITHM, then raise Resonance with knob 2. The later accents start with charge left by the previous strike. Higher resonance slows the drain. |
| VCA · amplitude gain (0–1.9) | Select Attack and turn ALGORITHM to lengthen it. Accent also boosts the gain. |

To isolate the rounded sweep, turn Env Mod down to zero and raise Accent and
Resonance. On the original 303, some direct filter modulation remains at
minimum Env Mod.

The hardware uses a second section of the resonance pot and a 1 µF capacitor
in its accent sweep. WaveGraph approximates that branch with a 12 ms charge
time constant and an 80–430 ms drain. The preview uses the same equations as
the audio voice. [Robin Whittle’s circuit description][accent-sweep]

| Main envelope and accents | Accent sweep with Env Mod at zero |
| --- | --- |
| ![303 preview with filter decay and rising accent peaks](assets/tb-303-envelope.png) | ![303 preview with the accent sweep isolated and a 30 ms VCA attack](assets/tb-303-accent-sweep.png) |

## TR-808 instrument view

Turn PRESETS to channel three to play the factory 808. To put another 808
on any channel, choose its strip with PRESETS in GLO. Hold EDIT, turn PRESETS
to **TR-808**, then release EDIT. The strip keeps its MIDI channel, fader, sends
and sequence mute. Tap GLO to open the instrument.

The six colored switches follow the panel keys. A strike depresses the cap and lights
the lens. The lamp dims through the tail and goes dark when the voice stops.
The scope shows the pre-fader kit, and HOME + SEL switches it to the master output.
Knobs 1–4 adjust kick Tone, kick Decay, snare Tone and Snappy. Each dial shows
its current value.

| Switch | Panel key | MIDI note |
| --- | --- | ---: |
| Bass drum | F3 | 36 |
| Snare | G3 | 38 |
| Closed hi-hat | A3 | 42 |
| Open hi-hat | B3 | 46 |
| Handclap | C4 | 39 |
| Cowbell | D4 | 56 |

The factory 808 plays between the 909's hits. Short sub kicks answer the main
kick, ghost snares punctuate the bar turns, and open hats lead into the next
phrase. A closed hat chokes its ringing open partner. MIDI strike velocity
sets each voice's excitation.

![TR-808 playing with its four direct controls above the scope and six colored drum pads below](assets/tr-808.png)

## TR-909 instrument view

Select a TR-909 channel with PRESETS to see its pre-fader kit waveform. HOME + SEL
switches the trace to the final DAC mix. The orange pulse follows the transport.
The six key lamps follow this kit in either scope mode. Each lamp flashes at
the attack and glows dimly through the tail. A closed hat cuts off an open hat
immediately.

![TR-909 playing on channel 4 with its ivory faceplate, amber waveform and six drum lamps](assets/tr-909.png)

Press PLAY to watch the pattern, or trigger the lamps and voices from the
panel or either MIDI input with the transport stopped. The six physical pads keep their
assignments across octave changes. SEQ opens the drum pattern and HOME returns
to the same live view.

| Voice | Panel key | MIDI note |
| --- | --- | --- |
| Kick | F3 | 35, 36 |
| Snare | G3 | 38, 40 |
| Clap | A3 | 39 |
| Closed hat | B3 | 42, 44 |
| Open hat | C4 | 46 |
| Ride | D4 | 51 |

## Chromatic sampler

On the instrument screen, choose a channel with **PRESETS**. Hold **EDIT**,
turn **PRESETS** to **SAMPLER**, then release **EDIT** to play. A new strip starts on **AMEN BRK**.
The first four **ALGORITHM** positions are drum loops. Turn clockwise from
**AMEN BRK** through **SPEED GAR**, **TWO STEP**, and **LOOSE BRK**.
After those four breaks, the knob steps through the installed sounds
and wraps from the shared **CLIPBOARD** back to **AMEN BRK**.

| Bank | Remaining sounds in ALGORITHM order |
| --- | --- |
| Standard | RAVE RISE, OH HO, CLIPBOARD |
| [Extended](INSTALL.md#extended-sample-bank) | MIN7 STAB, RAVE RISE, AIRHORN, LASER ZAP, RAVE STAB, OH HO, OOH, CLIPBOARD |

The LCD numbers the installed sounds consecutively. The sampler still
uses each sound's original slot for its program and pattern selection.

Each strip plays four independent, velocity-sensitive sampler voices
from the panel, MIDI, or sequencer. The
LCD shows the original-speed **ROOT** key. The breaks and effects use C4
(MIDI 60), MIN7 STAB uses D4 (62), and RAVE STAB uses G2 (43). An octave up
doubles the pitch and halves the duration.

**OH HO** is a complete 1.263-second vocal cue from Producer Space's CC0
Soulful House Vocals collection. SHOT mode lets a short key press play both
syllables and their natural pitch movement, with an open filter and the
recorded dynamics intact. Its first settled vowel is tuned to B-flat4
(MIDI 70), shown as ROOT. Try F4, G4 and A4 for a lower register against the
factory D-minor mix; lower notes also lengthen the phrase. Use sequencer
triggers for rhythmic repeats, or choose GATE on the EDIT page to cut the
phrase with key release. LOOP repeats the complete phrase while held.

**OOH** (Extended) is a 0.508-second sustained vowel texture from the same CC0 pack,
with a calibrated root of C-sharp5 (73). It starts in LOOP mode, with a
circular crossfade printed into the recording, a 3 ms amplitude attack,
full sustain, 100 ms release and an open filter. Hold a key for a continuous
vowel or shorten the release on the ENV page for tighter cuts. No extra
crossfade processing runs on the FM-1. Both vocal roots are measured from
the recordings; the pack filenames describe musical keys rather than
individual sung notes.

**MIN7 STAB** (Extended) prints FM electric-piano tines, detuned reeds, a lower D and two
short echoes into one sample. Play D4 for D–F–A–C. Hold D4 and add A4 to
layer in E and G for Dm11. D3 and A3 double those two chords down an octave
using all four voices. Its factory sequence stays in the rack’s D minor key.
Pattern 01 leaves room for the 303 attacks and layers a fifth on the turnaround.

To layer chords with the standard bank, [sample a chord into the clipboard](#sample-a-chord-into-the-clipboard).
Use **WAVETABLE** on its default **House Organ** program, set **ROOT** to D4
and **LENGTH** to one beat, and press D4. The organ spends all four voices
on that minor seventh. The sampler plays the recording with one voice per
key, so you can hold D4 and add A4 to stack a second chord a fifth above it.

Kevin Saunderson describes sampling a chord, playing another chord from it
and layering the result. The source was the closing minor triad on Nitro
Deluxe’s “Let’s Get Brutal.” WaveGraph’s minor seventh is an original recording.
[Saunderson's interview](https://www.beatportal.com/articles/201936-producer-spotlight-kevin-saunderson) ·
[“Big Fun” production credits](https://djmag.com/longreads/kevin-saunderson-e-dancer-returns) ·
[Richard Harding’s harmonic analysis, pp. 161–162](https://salford-repository.worktribe.com/preview/2706131/Richard%20Harding%20-%2000560665%20-%20The%20Role%20of%20Harmony%20in%20the%20Construction%20of%20a%20Machine%20Aesthetic%20in%20Electronic%20Dance%20Music.pdf)

On the Emulator II, a voice paired a recording with its tuning, loop points,
four-pole resonant low-pass filter and separate filter and amplitude ADSRs.
Velocity could change the tone as well as the level. Engineer David Jacobs
described using a keyboard-pitched Emulator II kick alongside a DX7 and
Jupiter-6 for the bass on “West End Girls.” Here each strip remembers those
tone and region edits separately for each sample. RAVE STAB has a closing
filter sweep, and soft horn and laser strikes play darker.
[E-mu's 1985 design paper](https://quod.lib.umich.edu/cgi/p/pod/dod-idx/emulator-ii-computer-music-environment.pdf?c=icmc%3Bidno%3Dbbp2372.1985.018%3Bformat%3Dpdf) ·
[Emulator II owner’s manual](https://synthark.org/resource/emu/EmulatorII%2B_OwnersManual.pdf) ·
[1986 studio interview](https://www.muzines.co.uk/articles/track-record-the-pet-shop-boys/11054)

| Page | Knob 1 | Knob 2 | Knob 3 | Knob 4 |
| --- | --- | --- | --- | --- |
| Instrument | Filter cutoff (Hz or OPEN) | Resonance | Filter envelope depth (−48 to +48 semitones) | Velocity to filter (0–48 semitones) |
| ENV | Attack | Decay | Sustain | Release |
| EDIT | SHOT / GATE / LOOP / SLICE (Amen) | Start (%) | End (%) | Filter key tracking (0–100%) |

On **ENV**, turn **SELECT** or press **SEL** to switch between AMP and VCF.
Edits shape all sounding voices of the selected sample. Set a positive or negative **ENV AMT**
on the instrument page to hear the filter contour. At 100% key tracking the
cutoff moves an octave for every octave played. On **EDIT**, SHOT plays the
whole region after a tap, GATE releases on key-up, and LOOP repeats the region
while held. Mode and trim take effect on the next strike. On the instrument
page **SELECT** transposes live keys and **HOME + SEL** switches the scope tap.

### Play a drum loop

To replace the 909 or 808, assign **SAMPLER** to its strip, choose a break
with **ALGORITHM**, and press **PLAY** with pattern **01**. The pattern holds
C4 for four bars at full velocity. A new selection sounds on the next strike.
For a quick audition, hold C4 yourself. Release it to stop, or choose **SHOT**
on the EDIT page to play the cut once with a tap.

| Slot | Break | Bars per loop | What to listen for |
| --- | --- | --- | --- |
| 01 | AMEN BRK | 2 | Opening groove of the remake, before the late snare and dropped kick |
| 02 | SPEED GAR | 1 | Live kit and ghost notes over a four-on-the-floor kick |
| 03 | TWO STEP | 1 | Skipping kick, layered snare and clap, and swung sixteenths |
| 04 | LOOSE BRK | 1 | First bar of Loose Pants with a firm backbeat on two and four |

All four breaks start in **LOOP** mode with the filter bypassed. They follow
tempo changes in place by varying playback speed and pitch together. The
other seven recordings keep their keyboard tuning when the transport changes.

All installed CC0 sounds stream from flash. The default bank plays the
Amen remake at 12,505 Hz and the one-bar breaks at 10,980 Hz. The house
minor seventh uses 8 kHz, the rave stab 7,353 Hz and the laser zap 14,706 Hz.
Those three Extended hits use 10-, 8-, and 12-bit quantization respectively before IMA
ADPCM encoding. The airhorn uses lossless PCM1 at 22,059 Hz and the rising
siren uses its original 14,700 Hz IMA recording. The two vocals share that
64-byte IMA decoder and occupy 20,224 bytes together. Their nominal 22,050 Hz
masters use slightly adjusted playback clocks for concert-pitch tuning.
[Sample credits](samples/rave/NOTICE.txt) and [preparation](samples/rave/PREPARATION.md)

### Chop the Amen into SEQ REC

On **AMEN BRK**, press **EDIT** and turn knob **1** clockwise to **SLICE**.
**C4** plays the opening two bars once at transport tempo. The other lit white keys,
**F3 G3 A3 B3** and **D4 E4 F4 G4**, play eight cuts in source order. G3 gives
you the first backbeat and G4 the last beat of bar two. A new pad cuts off the previous
one, including the full break. Lifting a finger lets the hit finish.

Strike a chop to select it. Knobs **2** and **3** trim its start and end within
that chop. The highlighted part of the waveform follows the edit. Press **REC**
and play the lit keys to record the same pad numbers and velocities into the
current pattern. Octave and strip transpose have no effect on pad assignments.
The SEQ pattern picker keeps its normal eight bank keys.

### Sample a chord into the clipboard

1. From the Hoover instrument screen, press **GLO**, then **EDIT**. If you
   still have the factory rack, first choose a strip with **PRESETS** in **GLO**.
   Hold **EDIT**, turn **PRESETS** to **HOOVER**, and release **EDIT** to finish.
   Tap **EDIT** to open the clipboard. Check the source channel and
   instrument on the **PCM CLIPBOARD** page. You can
   turn **PRESETS** here to choose another channel before arming.
2. Knob **1** sets **LENGTH** (one beat or one, two or four bars). Knob **2**
   sets **ROOT**, the key that will replay the take at its original pitch and
   speed. The defaults are **1 BAR** and **C4**. For a short D minor stab,
   choose **1 BEAT** and **D4**.
3. With the transport stopped and the Hoover silent, press **REC**. At
   **PLAY A NOTE**, play your chord (for example, D4–F4–A4). The first sound
   from the strip starts the take. With the transport running, the screen
   shows **WAITING FOR DOWNBEAT** and capture starts on beat one of the next bar.
4. During **RECORDING**, let the selected length elapse or press **REC** to
   finish early. **READY** means the sample is playable. While waiting, you
   can change length and root or press **REC** to cancel. Once recording
   starts, knob changes apply to the next take.

**Play the take from a sampler strip**

- **Sampler already assigned.** Stay on **PCM CLIPBOARD** and turn **PRESETS**
  to the sampler channel. Press **SEL** (**USE CLIPBOARD**), then **HOME**.
- **Need a sampler.** Press **EDIT** to return to the mixer. Choose a
  different strip with **PRESETS**. Hold **EDIT**, turn **PRESETS** to
  **SAMPLER**, then release **EDIT**. Press **GLO** to open its instrument screen,
  then turn **ALGORITHM** one click counterclockwise from **AMEN BRK** to **CLIPBOARD**.

Play **D4** to hear the example chord as recorded, or **D5** to hear it an
octave higher in half the time. A sampler strip can play four copies at once.

If you see **CHOOSE ANOTHER SOURCE**, the selected sampler is playing the
clipboard itself. Turn **PRESETS** back to the Hoover, then press **REC** to arm.

The recorder takes mono audio from the instrument output, including the
Hoover’s built-in chorus when enabled. The channel inserts, fader and effect
sends come after this point. All sampler strips share one 88 KiB PCM16 take
in RAM and keep their own sample controls. A new recording replaces the old
take when capture starts. Powering off clears it. Longer takes use a lower
sample rate to fit. At 120 BPM and the factory 122 BPM, **1 BEAT** keeps the
full 44.1 kHz, **1 BAR** records at 22.1 kHz, and **2 BARS** records at 11 kHz.

### Layer a live tape loop

1. Press **GLO → EDIT** and turn **knob 3** clockwise to **TAPE LOOP**.
   Turn **PRESETS** to the drum strip and **ALGORITHM** counterclockwise for
   **STRIP**. Choose **1 BAR** with knob **1** and set the sample root with
   knob **2**. Knob **4** controls the incoming recording level.
2. Press **REC**, then **PLAY**. If already playing, REC arms the next loop
   boundary. Play the drums or let their pattern run. The first pass closes
   after the selected length and immediately plays back on its own return.
   Mute the original drum strip in GLO to hear the loop by itself.
3. Choose a 303 strip with **PRESETS**. Press **REC** to arm an overdub,
   open its **Beat FX → PCF** page and audition rhythms or sweep the cutoff.
   The previous pass keeps playing. Each lap adds what you play until you
   press **REC** again to punch out. REC works on the instrument and FX pages
   too. The recording source stays on the strip you armed.
4. **PLAY** stops or restarts the loop with the sequencer. Turn knob **3**
   back to **SAMPLE** to silence the tape return and play the layered take
   chromatically or slice it on a sampler strip. To start a fresh loop,
   stop the transport and hold **SEL** while pressing **REC** on TAPE LOOP.

**STRIP** records the instrument, both inserts, Beat Flanger, PCF and Slicer
before the fader. Turn **ALGORITHM** clockwise for **MIX** to print the live
strip levels, mutes and shared Echo and reverb returns. Both taps exclude
the tape return. The input selection latches when you arm. Lower knob **4**
to leave headroom for more layers. A silent pass preserves the old audio,
and the stored PCM saturates if layers exceed full scale.

Loops use the sequencer grid of one beat or one, two or four bars. A tempo
change speeds up or slows down a finished loop and changes its pitch.
An existing clipboard sample can seed a loop and fits its original selected
beat length, including a sample finished early. **REC** cancels an armed
pass or an unfinished first pass. Keep the tempo steady during that first
pass. Punching out of an overdub keeps the audio printed so far. If the DSP
misses a block, the overdub punches out and playback rejoins at the next
loop boundary. All layers share the same 88 KiB RAM slot and are
combined into one take. Powering off clears it.

If the source is a sampler playing this clipboard, choose another strip.
For MIX, mute that sampler strip before arming the next pass.

## Pattern banks

Press **SEQ**, turn **PRESETS** to the channel you want, and press one of the
sixteen lit white keys. They select slots 1–16 from the lowest F to the highest G, even after an octave change. The pressed key and its on-screen button
blink off and back on once to acknowledge the press. While stopped,
a selection immediately previews bar one. During playback, the grid and flashing
key follow the sounding clip. An underline and **QUEUED** identify the incoming
slot. Press another key to replace the request or the active key to cancel it.

Each channel starts its new clip at step one on the next bar line. The other
channels continue wherever they are in their phrases. This adapts ReBirth’s
independent pattern selectors to WaveGraph’s multi-bar loops. Each strip
remembers its selection for each instrument until power-off. **SEL** mutes the pattern on the
displayed channel. **OCT-** and **OCT+** step through its bars while stopped.
Each lit button points to another 16 steps. Both go dark on a one-bar pattern
or when the bank follows playback. **KNOB 2** wraps from either end. In
**STEP**, you can page even while the pattern plays. Turn **SELECT**
clockwise and use **KNOB 3** to set the master tempo. [ReBirth operation manual,
pp. 19–21][rebirth] · [TB-03 owner's manual][tb03-manual]

**Try a loop that shifts against the beat.** On the low 303, turn **KNOB 4**
in the pattern bank until the display reads **L15**. The bass now repeats
one sixteenth earlier on each pass against a 16-step drum loop. Turn right
to bring the rest of the phrase back. Dimmed steps outside the loop stay
editable. Shortening the loop behind the playhead restarts it on the next
sixteenth. The other channels and Beat FX keep their time.

The length belongs to the selected pattern on this channel, including
when you queue the next pattern. It ranges from one step to the full
factory length, up to 64 steps. **SAVE** stores note edits. Loop lengths
are live settings and reset at power-off.

| Key | Pattern | Bars | Factory rack |
| --- | --- | ---: | --- |
| F | 1 · Acid Groove | 4 | Sliding low 303 and high square answer over the four-on-the-floor 909. The 808 fills the gaps. |
| G | 2 · Undertow | 2 | Low fifth-to-seventh slides answer the high line. Backbeat claps alternate with snares and an open-hat pickup. |
| A | 3 · Jack Track | 1 | Octave bass stabs, a climbing upper voice and an extra 909 kick just before beat four. |
| B | 4 · Negative Space | 2 | An off-downbeat bass leaves room for syncopated hats and a sparser backbeat. |
| C | 5 · Acid Trip – Pulse | 1 | The low 303 jumps octaves under a sparse upper answer. The 808 plays the backbeat against a four-on-the-floor 909. |
| D | 6 · Acid Trip – Full Kit | 1 | The bass slides up from the seventh. Ghost snares, claps and offbeat open hats fill out the groove. |
| E | 7 · Acid Trip – Break | 2 | A chain of 303 slides rides over a kickless bar of sixteenth-note hats. The kick returns under a snare roll in bar two. |
| F4 | 8 · Devil Fish | 1 | The open-hat steps of the source groove lift the bass into four accented high notes. The second 303 answers above the backbeat. |
| G4 | 9 · Cold Start | 1 | The opening 303 and 808 phrases from AfterBirth ride a quarter-note 909 kick. |
| A4 | 10 · Fourth Floor | 1 | The bass moves up a fourth and the 909 answers with tom accents. |
| B4 | 11 · Half Step | 1 | Wide bass slides and offbeat octave jumps over a kickless 909 break. |
| C5 | 12 · Snare Pressure | 1 | A straight Devil Fish bassline gives the rolling 909 fill room. |
| D5 | 13 · Ride In | 1 | A downbeat ride brings in a new acid phrase. |
| E5 | 14 · Side Street | 1 | A syncopated 808 kick answers the steady 909. |
| F5 | 15 · Back Room | 1 | Offbeat rides sit against short octave slides. |
| G5 | 16 · Last Train | 1 | A descending 303 answer leads into a snare pickup. |

Slots 5–13 include parts from two demo songs by **verytired** from the MIT-licensed
AfterBirth AB-3389. Both 303 lines are transposed from C to D to sit alongside
the factory bassline. Wavetable switches to the house root phrases when an
organ program is in Chord mode. The other Wavetable settings play the voiced
wavetable clips. The polysynth stores its chord edits independently.
Guitar has its own saved edits. Its [first clip](src/sequencer/pattern.rs)
is a four-bar lead written for the FM-1. Slots 2 through 16 start from
the corresponding monosynth clips.
[Pattern sources and kit mappings](../wavegraph-patterns/midi/README.md)

The melodic grid shows note lengths. On a 303, **A** marks an accent and **S**
a note entered with slide. Three traces show the cutoff, resonance and drive
messages in the clip. The drum grid puts each voice on its own row with sixteen
steps grouped in fours. Both kits have six voice lanes. The lower strip follows
the current step. [ReDrum drum computer][redrum]

| TR-808, queued change | TR-909, pattern 8 |
| --- | --- |
| ![TR-808 playing slot 5 with slot 7 queued](assets/tr808-pattern-bank.png) | ![TR-909 playing the Devil Fish groove in slot 8](assets/tr909-pattern-bank.png) |

Live keys outside the pattern view temporarily take over their melodic channel.
Releasing them rejoins the clip at the next scheduled note. Inside the pattern
view the piano keys operate the bank. Either MIDI input still addresses its assigned
instrument. The transport, gates and controller events share the existing
audio-frame clock. Changing tempo retains the position within the step.

### Perform an arrangement

Tap **HOME** from the instrument overview to open **JAM**. From the SEQ bank
you can also turn **SELECT** past Tempo to JAM. Four scenes, A–D, remember a
pattern slot and a sequencer mute for each of the four strips. They start with
slots 1–4 respectively and all four lanes playing. Instrument assignments,
patches, mixer faders and mixer mutes stay under their usual controls.

1. In **SEQ**, use **PRESETS** to focus each strip and a white key to choose
   its pattern. **SEL** toggles that strip’s sequence. For a breakdown, leave
   the bass playing and mute the drum sequences.
2. Open **JAM**, hold **SAVE** and tap **D4** to store that combination as
   scene B. The second group of four white keys, **C4/D4/E4/F4**, stores
   scenes A–D while SAVE is held. You can do this while the transport runs.
3. Tap **F** for A and press **PLAY**. Tap **G** to queue B. The four strips
   change together on the next bar. Choose another scene before the bar line
   to replace the request. A strip keeping its slot continues through its
   multi-bar phrase. The first four white keys always mean A–D in JAM,
   regardless of keyboard octave.
4. Press **REC** in JAM. With the transport running, recording starts on the
   next bar. From stop, REC starts the transport and records from bar one.
   Launch A–D to perform a take of up to 32 bars. REC again finishes the take
   and lets the music continue. PLAY stops the transport and finishes it.
5. Turn **knob 4** right for **LOCK**. From stop, PLAY now loops the take
   from its opening combination. You can launch a scene over the replay.
   It lasts until the next recorded launch or the start of the next loop.
   Turn knob 4 left for **FREE** to leave replay. The take records scene
   launches and bar durations.
   Use the tape loop to capture audio or live FX gestures.

Turn **SELECT** right from JAM to **TAKE**. Stop playback to edit. Knob 1
selects a bar. Knob 2 moves its launch to an empty bar. Knob 3 sets A–D,
and **SEL** clears the launch so the previous scene continues. Knob 4 sets
the take length. Shortening removes events past the new end, and extending
adds empty bars. **HOME** returns to JAM.

Stop and tap **SAVE** to write the scenes, arrangement and pattern edits
together. On the next boot open JAM and turn knob 4 to LOCK to replay it.
The scenes refer to the pattern banks of the instruments currently assigned.

### Make a one-bar variation

In the **SEQ** bank, the lowest black keys work on the focused strip.
White keys still select slots. Try this on the 909 while the rack plays.

1. Tap **black 2** (DUP) to copy the bar you hear. WaveGraph queues the
   copy for the next bar. From stop, use **KNOB 2** to choose the source
   bar first. **Black 1** (NEW) makes a silent bar instead.
2. Tap **EDIT**, choose the snare with **black 2**, and tap **white 16**.
   Tap **EDIT** again to see the bank.
3. Tap **black 3** (BACK) during playback to queue the original. The fill
   stays in its own slot. To discard it, stop, select the copy, and tap
   **black 3** (UNDO). This removes all edits to that copy. Only the latest
   unsaved variation has this shortcut. Stop and **SAVE** to keep the bank.

WaveGraph searches from slot 16 down for a one-bar factory slot, skipping
the playing and requested slots, existing edits, scenes, and the take's
opening slots. Each new variation uses one working bar. If there is no room,
the selection and edits stay put.

DUP copies note attacks, velocities, and step edits to the sixteenth grid.
Factory notes take the editor's normal gate. Factory controller automation
stays with each slot. A bar with two hits on the same drum in one step or
too many pitches for a step cannot be copied.

### Generating patterns

Select a channel and slot in **SEQ**, then hold **EDIT**. The generator
shows all bars of the selected slot as miniature piano rolls or drum grids.
Each group of four columns is one beat. Press **SEL** to roll a complete
pattern. Press **PLAY** to hear it with the other three tracks, or roll while
the transport is already running.
The generator follows the slot you selected, including a slot queued for the
next bar. A roll keeps the transport in time.

| Control | Action |
| --- | --- |
| KNOB 1 | Choose the generation mode. |
| KNOB 2 or piano key | Choose any of the twelve roots. The piano LEDs mark each occurrence of the root. |
| KNOB 3 | Choose minor, major, Dorian, Phrygian, minor pentatonic or harmonic minor. |
| KNOB 4 | Set density in five-percent steps. Same Rhythm takes its hits from the current pattern. |
| SEL | Audition a fresh roll using the displayed settings. |
| EDIT | Keep the audible take and return to the bank. The step editor and REC can edit it immediately. |
| HOME | Discard the audition and return to the bank. Leaving the page or changing channels also discards it. |

**In Key** repeats a four-step motif with variations. Downbeats favor the
tonic and fifth, velocities supply accents, and adjacent 303 notes can slide.
**Chromatic** adds semitone approaches just before sounding beat notes, so a
line can go outside the selected scale and resolve back into it. **Same
Rhythm** writes a new in-key line on the occupied sixteenths of the current
pattern, including your hand edits or the last audition. It writes one note
per attack, including on a polyphonic instrument.

**Mutate** rerolls about a quarter of the steps. Repeated presses work from
the line you last heard. On the 808 and 909, **Groove** builds a kick pulse,
a backbeat and offbeat hats using the voices on that kit. **Free** draws
melodic pitches across MIDI 0–127, or rolls each drum voice independently on
every step. Only density determines the chance of a note or hit in Free.

Turning a knob sets up the *next* roll. **EDIT** always keeps the audition
you hear. Kept patterns share the 16-bar working pool with recording. Saving
makes those bars available for further edits.
If the whole take cannot fit, the generator shows **EDIT LIMIT REACHED** and
HOME brings back the previous pattern.

### Recording and step editing

Choose a pattern, then press **REC** and play the piano roll. REC blinks quickly
and the transport starts if stopped. Each strike uses the sixteenth currently
sounding on that channel, including its local bar and bank slot during a queued
change. New notes keep the panel velocity and octave or drum-pad mapping.
Press **REC** to finish the take while the loop continues. Leaving REC or
changing channels also disarms it.

Tap for a short note or hold a key across sixteenths for a single sustained
note. On the 303 or Guitar in Slide, hold the first key into the next step, play
a different pitch, then lift the second key while keeping the first down.
The loop slides back to the first pitch on the next sixteenth. Live
playing responds immediately. REC stores one pitch per sixteenth on
these two leads. In Guitar's Poly mode, REC and STEP store up to four
pitches per step. Slide plays the first saved pitch. Switching back to
Poly restores the chord unless you replaced that step in Slide.
For a chord, lift individual keys to leave just the pitches you want ringing.

REC checks which keys are down at each sixteenth. A short tap and the final
step of a hold play for three quarters of a step. Holds can cross bars within
the same pattern and end at a loop wrap or pattern change. Drum hits still
record once per strike. The existing one-to-four-bar lengths apply.

To write a drum beat, press **SEQ**, turn **PRESETS** to the TR-808 or TR-909,
and tap **EDIT**. In the pattern bank the sixteen white keys choose patterns.
In **STEP** they toggle hits on the displayed bar of the selected drum.

Turn **SELECT** clockwise to move down the kit or counterclockwise to move up.
The selection wraps at either end. You can also tap one of the lowest six
black keys in screen order. The title, highlighted row, and lit black key
show the same drum. Changing drums leaves the cursor and all hits in place.

For offbeat hats on an empty hat row, turn **SELECT** to **CL HH** or tap
black key 3 on the 808 or 4 on the 909. Tap whites **3, 7, 11, and 15**.
Tap 7 again to remove just that hat. Adding a hit while stopped auditions
it at the strike velocity. STEP waits about 9 ms for a black key struck
together with a step so the newly selected drum gets the hit.

Hold a lit white key and turn **KNOB 3** to change its velocity from 1 to
127. The hit keeps playing while you turn. A tap without a turn removes it
on release. On an empty step the same gesture adds a hit and adjusts it.
Hold several keys to adjust their velocities together. **V** shows the
velocity at the cursor. A dash means the step is empty.

With the keys up, turn **KNOB 3** right to move the selected row later,
or left to move it earlier. Hits wrap at the bar line. Velocity, MIDI pitch,
and gate move together. Other drums, the tempo, and shuffle stay put.

Hold **SEL** and turn **SELECT** left to undo the last gesture on this bar.
All velocity changes during one hold count as one action. A rotation undoes
one encoder update. Saving clears undo. **SEL** plus **EDIT** still
restores the entire cursor step to its last saved state.

Turn **KNOB 4** right for **PADS**. Turn **KNOB 1** to a step and play the
first six white keys to stack drums there. Turn **KNOB 4** left to return
to **STEP** with the same drum selected. **KNOB 2** selects the bar in both
layouts, even during playback. Press **REC** from either layout to finger-drum
a live overdub. PADS and REC respond immediately.

On melodic instruments, **KNOB 1** moves the cursor and **KNOB 2** selects
the bar. Tap a key to audition and write there. A melodic edit replaces the
factory notes at that step. Super Saw and Wavetable accept up to four
pitches per step. Factory controller automation continues through edits.

To correct one pitch in a recorded or edited chord, hold **SEL** and tap that
pitch at the cursor. Release **SEL** and play its replacement. This changes
only the displayed step. Removing the last pitch leaves a rest. On a factory
step or a monophonic instrument, **SEL** plus any key writes a rest.
On kits, hold **SEL** and tap a step or pad to clear that drum voice.
With **SEL** held, tap an erased step in STEP or an erased pad in PADS to
restore that voice's factory timing and velocities. This also works after
saving the erase.
Hold **SEL** and press **EDIT** to undo edits to that step since the last save.
The panel can hold 16 changed bars at once. Restoring all changes to a bar or
saving the bank frees that working space.

#### Entering a riff

In melodic STEP, turn **KNOB 3** to set **ADV**. The cursor starts with
advance off. Set it to 1 to type a melody, or to 4 to play the same position
on successive beats. The cursor wraps within the bar. Erasing a note leaves
the cursor in place.

On the 303, try building a bar from one beat.

1. Tap **SEQ**, then **EDIT**. Start with a four-step figure such as D2,
   rest, A2, D3. You can also copy from a factory pattern or a recording.
2. Turn **KNOB 1** to the first step. Leave **KNOB 4** at **LEN 4** and
   turn **SELECT** right. **PHRASE** outlines the next destination. The
   source stays on the clipboard even when you overwrite it.
3. Play D2, F2, G2, and A2. Each key sets the pitch of the first sounding
   note and writes four steps. The last beat is now A2, rest, E3, A3.
   Turn **KNOB 3** between keys to rotate the rhythm of subsequent copies.
4. Turn **SELECT** left. Move to step 15 and play G3 to change just the E3.
   Hold **SEL** and turn **SELECT** left to restore the entire bar as it was
   before the first paste, including any earlier unsaved edits.

Copy 1 to 16 steps within one bar. Pasting keeps rests, velocities, ties,
and slides inside the phrase. Factory notes use STEP timing with a
three-quarter-step gate on short notes. Controller automation stays in its
original position. A copy or paste cannot cross the bar line. If a pitch
would leave MIDI range, the whole paste is refused.

Undo lasts until you copy another phrase, change bars or channels, leave
STEP, or save. The pasted notes are ordinary edits. Saving stores the notes
and leaves the clipboard and undo history out of the bank.

#### Saving the bank

Stop playback and tap **SAVE** once in the SEQ bank or step editor.
**SAVED** means the entire bank has been committed. The DAC plays silence
during the write and live audio resumes afterward. Kept generator takes,
step edits and REC overdubs survive a power cycle. Each strip keeps its own
edits, including separate sampler patterns for House m7. Keep a generator
audition with **EDIT** before saving it. Power cycling discards unsaved work.
If the display says **BANK FULL** or **SAVE FAILED**, the working edits remain
available. Reinstalling the firmware restores all factory patterns.

## Live arpeggiator

Play a chord on the panel or send notes on MIDI channels 1–4 over USB or TRS. The first
step sounds on the first keypress, then follows the master BPM even with PLAY
stopped. Each step reaches both the assigned instrument and the corresponding
USB MIDI output channel with its strike velocity. The ARP page highlights
the outgoing pitch on a miniature keyboard in the instrument’s colors.

A live or latched chord takes over its own pattern lane. The clip keeps its
place and resumes when the chord is released. The other channels continue to
play. The 808 and 909 pads use their kit MIDI notes, so the arp can repeat a
single drum or alternate hits. Octave transposition can produce pitches the
local kit leaves silent. Reassigning an instrument resets that channel’s arp.

## MIDI files and USB MIDI

Each shared bank has sixteen Standard MIDI Files under [the shared MIDI directory](../wavegraph-patterns/midi/).
For example, drag `wavegraph-patterns/midi/tb303-low/01.mid` into a DAW to hear or edit the
original bassline. For import, save a clip over `01.mid` through `16.mid` in
the desired bank, then [build and flash](#build-and-flash). MIDI files are the
source for both playback and the display. The build compiles the events, pitches
and clip directory into the read-only factory image in `assets.bin`.

Export one instrument channel in SMF format 0 or 1, with PPQN timing and one to
four bars of 4/4. End-of-track determines the length, rounded up to a bar.
The compiler rounds events to 32 ticks per quarter and accepts notes and CCs.
End each note, allow at least one tick for each gate, and keep chords to four
notes. Each tick can carry up to sixteen messages, including up to six drum
strikes for a kit. The master transport supplies the playback tempo.

### Playing over TRS and USB

MIDI channels 1–4 play mixer channels 1–4, regardless of the selected strip.
The TRS input accepts notes, CCs, and Guitar pitch bend with the same mappings
as USB. Play a low C on the panel, hold a higher G on an external keyboard,
and release the G. The 303 slides back to C. Even if both keyboards play C,
releasing one leaves the other held.

CC 120 or 123 clears held and latched notes for that port and channel.
Disconnecting USB releases the host's notes. A TRS System Reset or receive
overrun clears the TRS notes on all four channels. The jack cannot detect
an unplugged cable, so release the keys before disconnecting it.

The transport uses the FM-1 tempo and ignores incoming MIDI clock and
transport commands. TRS is a live input only. REC still captures panel
performances. When USB MIDI is available, playing patterns send notes and
CCs to the host on their assigned channels. A DAW can record that output
or route it to a TB-03 or plug-in.

| 303 parameter | MIDI |
| --- | --- |
| Filter cutoff / resonance | CC 74 / 71 |
| Envelope modulation / decay | CC 12 / 75 |
| Accent level / OD / tuning | CC 16 / 17 / 104 |
| Accented note | Note-on velocity 100–127 |
| Slide | CC 102 on at 64–127. Factory slides also overlap notes for legato synths. |
| WaveGraph attack / waveform | CC 73 / 70. Waveform values 0–63 select saw and 64–127 select square. |

The factory sweeps follow the original cutoff, resonance and drive contours at
seven-bit MIDI resolution. A panel turn temporarily overrides just that
control on the local 303. The outgoing MIDI stream keeps the clip's original
automation. Other CCs
pass through to the host, including TB-03 delay time and feedback on CC 18
and 19. The FM-1’s shared delay is edited in global FX. [Roland TB-03 MIDI
implementation chart][tb03-midi]

[rebirth]: https://www.deepsonic.ch/deep/docs_manuals/propellerhead_rebirth_rb338_v2.01_manual.pdf
[tb03-manual]: https://static.roland.com/assets/media/pdf/TB-03_eng03_W.pdf
[tb03-midi]: https://static.roland.com/assets/media/pdf/TB-03_MIDI_Imple_e01_W.pdf
[redrum]: https://docs.reasonstudios.com/rackplugin12/redrum-drum-computer

## Remote control and graph discovery

The [`wr` CLI](../wavegraph-remote/README.md) controls this firmware over the
same USB MIDI connection. Install it from crates.io with
`cargo install --locked --features fm1 wavegraph-remote`, then run
`wr --fm1` for a stateful prompt or `wr --fm1 graph` to inspect the active graph.

To inspect instrument assignments with the client from this checkout, run
`cargo run --locked -p wavegraph-remote --features fm1 --bin wr -- --fm1 nodes`.
The list shows the instrument instances assigned to the four musical tracks.
The factory rack starts with `tb303.1`, `tb303.2`, `tr808.1`, and `tr909.1`.
Try `select tb303.2` to send MIDI to the second 303's channel.
Each track keeps its numbered strip and mixer input when you swap its
instrument. Swapping track one's 303 out and back creates `tb303.3`.
The other 303 keeps its ID.
Preset recalls, scene launches, and USB reconnects preserve the instances.
SEQ SAVE stores pattern edits, scenes, and the take. Power-on starts a fresh
factory rack and fresh instance counters. Older clients retain their v1
aliases such as `tb303_1` and `tb303_2` or `tb303` and `tb3032`. Use
`wr --fm1 --v1 graph` for firmware predating v2.

Use `inspect tb303.2` to see ports and controls, `set tb303.2 cutoff 315.125`
to queue a native edit, and `watch tb303.2 cutoff` to follow applied state.
After the initial read, the firmware can hold one watch request for up
to 500 ms. It checks the base value, sounding value, and owner after
audio submission. Notes, controllers, and transport keep working while
the watch waits. Other remote queries share the single request slot.
The 303, 808, 909, Guitar, and Wavetable publish their control definitions.
Other parts still expose their signal connections and MIDI assignments.
The 808, 909, Guitar, and Wavetable also respond to incoming CCs listed by `controls`.
For example, `explain tr909.1 cc 75 64` previews all three linked decays.
The 303 reserves CC18 for external delay control. Edit its Muffler by name.

`note 36`, `cc 74 90`, `play`, and `stop` send ordinary MIDI messages. MIDI Start restarts
the sequencer from the beginning, and Stop stops it; Continue is not supported.
Start/Stop use the panel's transport owner and are ignored while a save is in
progress, matching the panel's save guard.

Graph discovery returns a coherent snapshot of the nine native audio processes,
their ordered ports and the actual active signal bytecode after audio output
accepts that configuration. It includes current instrument assignment generations
and optional output trim. Internal DSP inside each native process remains opaque.
The library also exposes the snapshot and a transport-independent MIDI client
without terminal dependencies. See the [remote guide](../wavegraph-remote/README.md)
for feature flags, command syntax, protocol bounds and current limitations.

## Audio overloads and USB log

A seven-pixel dot in the upper-right corner turns amber on a missed audio
deadline and red on a second miss within one second. It disappears after one
second without a miss. The synth scope’s `V` readout is the current note velocity.

A small red battery outline appears just below the dot when the panel scanner
confirms a low battery. It stays in that position even when the dot is hidden
and disappears once the scanner confirms recovery.

On a build with USB MIDI active, hold SAVE outside SEQ while running `fm1 log` from the
[FM-1 CLI][cli] for the timing snapshot. The example
`B1 D02400 F00080 W00076 O00000000 S00000002` means CPU1 started successfully
(`B1`), peak DSP render took 2,400 µs, peak refill took 80 µs and peak
successful DMA write took 76 µs. The last two fields count BSP overruns and
silent fallback blocks in hexadecimal. Times round up to microseconds and
saturate at 99,999 µs in the USB reply. The display shows the full range.
After a CPU1 failure, a log request returns the timing snapshot even with SAVE released.
`B0` is a boot timeout, `B2` a context mismatch, `B3` a reply mismatch,
`B4` a fault and `B5` a renderer that stopped returning blocks.

Release SAVE and run `fm1 log` for recent overload events. For example,
`XR12 T4870 W3070 G2902 DMA` reports the 12th miss, 4,870 ms after boot,
with 3,070 µs of interrupt work and 2,902 µs since the previous audio IRQ.
`DMA` means the refill crossed a DMA boundary. The nominal 128-frame budget
is 2,901 µs. Timestamps have 10 ms resolution. Work and gap values saturate
at 99,999 µs. The snapshot holds the latest one or two events that fit the
USB log packet, including misses while disconnected. Repeated reads preserve
the snapshot until another miss occurs.

The graph skips the oscillator and filter work of silent keyboard parts.
Held notes, VCA release tails and both shared effects keep running when you
change presets. The 303 still discharges its accent capacitor while silent.

[cli]: https://crates.io/crates/fm1-cli

### USB MIDI errata

The black FM-1 used for the board tests played a note from Live, answered
`fm1 log` over SysEx, and reappeared in Live after unplugging and reconnecting.
The ID probe reported WL82 chip ID `0x00006f01` and loader tag `fm1`.
WaveGraph targets the FM-1 and selects the composite MIDI and audio driver by the full chip
ID. Other revisions and emulators reporting zero use the BSP's checked
startup. The BSP leaves USB detached and the instrument playable.
The application keeps these assumptions in [USB startup](src/usb_midi.rs).
The MIDI router, mixer and synths consume safe packet values.
Audio capture additionally assumes EP4 IN reads only its permanent 192-byte
arena and the copy engine completes transfers of up to 184 bytes before
staging is reused, including across suspend, reset and loader handoff.

* **USB0 write extent.** A legal 64-byte packet wrote two more CRC bytes. The
  largest observed write reached offset 1023. The hardware write-window probe
  allowed all eight boundary crossings. The BSP reserves 2048 data bytes and
  16 guard bytes per receive area. It assumes USB0 stays within its own areas
  on every packet and bus transition, including during simultaneous copies.
* **CPU access.** Redirecting EP0 mid-SETUP split one packet between two
  buffers. The driver therefore keeps endpoint addresses fixed for the entire
  boot. A separate WL82 engine transfers payloads in both directions. Rust
  reads private copies. CRC checks can drop a damaged packet. A CRC collision
  can still deliver an incorrect event.
* **Copy completion and faults.** The trusted loader must leave the copy
  engine idle. WaveGraph gives it and its IRQ to the BSP on CPU0. The driver
  assumes ordered, bounded transfers and fresh DONE only after all accesses
  retire. A failed calibration, copy timeout, bus error or changed guard
  quarantines the engine, detaches USB and panics. No further copy can reuse
  staging in that boot. WaveGraph saves the copy control/status word in
  reserved SRAM, commits a CRC-protected record before waiting for clean completion.
  An out-of-arena write can damage live Rust memory before a guard check runs. [Driver contract][usb-dma] · [Board captures][usb-captures]

The BSP reports the first copy fault and its diagnostic value. WaveGraph
saves them in 64 bytes of reserved SRAM. A clean
completion permits download mode. A stuck or errored engine stays parked with
its memory reserved. On the next warm boot the firmware displays a retained
record before activating MIDI. Power loss can erase it.

**Release decision.** The 65 physical EP1 snapshots each cover 8192 bytes.
The highest observed changed offset was 1023, inside the ordinary 2048-byte
data area. Longer-than-advertised writes and a replacement SETUP while READY
was set are real behavior. Neither observation demonstrates Rust undefined
behavior in copied MIDI. A concrete counterexample would be a write outside
the permanent allocation, a copy access to private staging after a fresh DONE
and SSYNC while CPU0 reuses it, or DMA still accessing memory reassigned by
a warm reset. No such execution has been demonstrated. The driver accepts
arbitrary initialized packet bytes, including CRC collisions, as input.

[usb-dma]: https://github.com/fm1-rust/fm1-rust/blob/a9abdfe846cef088d531fbd1882255cf68d9566c/fm1/src/usb_midi.rs#L142-L205
[usb-captures]: https://github.com/fm1-rust/fm1-rust/blob/27703c9184488987e3f4119b176394593861054d/docs/usb-dma/copied-midi.md

## Four-track mixer and effects

Press GLO to see four horizontal strips with live post-fader peak meters.
The segments rise from green through amber at −12 dBFS to red at full scale.
Each strip has a volume fader under its meter. The center tick marks unity.
Knobs 1–4 move the four faders directly in the overview. PRESETS moves the
keyboard between channels. A mint channel number and rule mark the focused strip.
Tap **SEL** to toggle its channel activator. All four start **ON** (mint).
**LIVE** means the strip is on with its pattern muted. You can play it from
the keys or either MIDI input. Tap SEL on the instrument screen or in the SEQ bank
to bring the pattern back in time with the other channels.
An **OFF** strip mutes its live and sequenced audio along with both post-fader
sends. Its pattern keeps time and existing effect tails ring out. Turning the
strip back on uses its current fader and send settings, including edits made
while muted.

Hold **SEL** for **600 ms** to hear the focused strip at its current fader
level, even if its activator is OFF. An amber **S** marks the soloed strip.
SEL blinks while that strip is focused on its instrument scope or in the mixer.
Tap SEL there to clear solo, or focus another strip and hold SEL to move
the solo. The other patterns keep playing in time. Clearing solo restores
the current activator, fader and send settings for all four strips.

Turn SELECT clockwise to edit that strip, then turn it either way to move
between strips. The highlighted row shows which strip Knobs 1–3 will edit.
All four strips use the same dark palette for every instrument assignment.

PRESETS moves focus in both the **GLO / LEVELS** overview and the **CH 1 / STRIP**
editor. To replace an instrument, hold EDIT, browse with PRESETS, and
release EDIT to finish.
Any instrument can occupy any slot, including four independent TB-303s.
The strip keeps its MIDI channel, activator, fader, inserts, and sequence
mute. Its sends follow the strip, with a separate pair for Guitar. Switching
away from Guitar restores the regular sends. Returning to Guitar recalls
that channel's last Guitar sends for the session. Reassigning a 303 also
recalls that strip’s last 303 preset.

| Factory mix (128 = unity) | 303 bass | 303 harmony | TR-808 | TR-909 |
| --- | ---: | ---: | ---: | ---: |
| Fader | 104 | 104 | 192 | 96 |
| Reverb send | 80 | 96 | 12 | 0 |
| Delay send | 104 | 112 | 0 | 0 |

**Both sends are post-fader.**
Lowering a track fader reduces the new signal it feeds to either effect.
Existing tails continue to play. Faders run from mute to about +6 dB. Sends
run from zero to unity. MASTER sets the listening volume independently.

### Momentary mixer

Hold **GLO** on the instrument scope, ENV, LFO, ARP, Insert FX, voice-mode, or
sampler editor. **GLO / LIVE MIX** appears after **350 ms**. Turning a numbered
knob or pressing one of the first four white keys while holding GLO activates
the mixer immediately, so a fader move or mute lands on the beat.

| While holding GLO | Action |
| --- | --- |
| Knobs 1–4 | Change the levels of channels 1–4. |
| First four white keys (F, G, A, B) | Toggle channels 1–4. A lit key means that channel is on. |
| SEL | Hold to solo the focused channel. Tap to clear its solo or toggle its activator. |
| Other piano keys | Play the focused instrument. Notes held before entering retain their original release. |
| PLAY/STOP | Start or stop the transport while the mixer stays visible. |
| Release GLO | Return to the same page, focused channel and selected control. |

Tap GLO on an instrument for the full mixer. Tap GLO from either FX bank, or
press GLO and FX together, to open the master rack. REC exits the momentary
mixer and performs its usual action. From SEQ, GLO opens the full mixer.

### Global effects

Press **FX** from GLO, or **GLO** from an instrument’s FX page. Both open the
same four-row rack. Turn SELECT to highlight a device and use the numbered
knobs from left to right. SEL bypasses the selected device and HOME leaves
the selection. The line across the rack separates the parallel send returns
from the two inserts applied to the whole mix. Light blue identifies reverb and
lavender identifies delay here and on each channel's sends. The EQ uses ochre,
and the compressor/limiter uses coral.

On the master rack overview, **ALGORITHM** sets post-rack output gain. Turn
left for **−6 dB** (half amplitude), or right for **0 dB** (full amplitude).
The footer shows the applied gain. From a highlighted device, tap **HOME**
once to reach the overview. The physical MASTER knob still sets listening volume.

| Device | Knob 1 | Knob 2 | Knob 3 | Knob 4 |
| --- | --- | --- | --- | --- |
| Reverb return | Decay, 0–127 | Return level | — | — |
| Delay return | Time, 5–900 ms in FREE | Feedback, 0–95% | Return level | Clock, FREE or BEAT |
| Master EQ | Low, ±12 dB | Mid, ±12 dB | High, ±12 dB | — |
| Master comp/limiter | Threshold, −36 to 0 dBFS | Ratio, 1:1–8:1 | Makeup, 0–12 dB | Ceiling, −12 to 0 dBFS |

Reverb starts at 90/127 decay and 104/128 return. Echo starts at 3/4 beat
(a dotted eighth), 43% feedback and 76/128 return. For an independent delay
time, turn Knob 4 left to FREE, then turn Knob 1 in 5 ms steps. Turn Knob 4
right to follow the master again. Knob 3 on a mixer strip sets its Echo send.

EQ starts flat with band splits at 250 Hz and 3.2 kHz. The compressor starts
at −10 dBFS, 2:1, with +1 dB makeup. Its 15 ms attack lets the front of a kick
through and its 150 ms release brings the gain back between beats. Makeup
feeds a separate sample-peak limiter with an initial −3 dBFS ceiling and
80 ms release. The GR readout shows their combined gain reduction in dB.
A 1:1 ratio leaves the limiter available on its own.

![Mixer with channel 2 focused and OFF alongside the master rack with its compressor selected](assets/glo-master-fx.png)

### Beat FX

Press **FX** on an instrument to open **Beat FX**. Echo is selected on first use.
Press **OCT-** for **Insert FX** on the left and **OCT+** for **Beat FX**
on the right. Only the available direction lights up. **EDIT** also switches
banks. Tap **FX** to close either bank in one step, even with an insert
selected. Each bank remembers its selection. **PRESETS** chooses the channel
on both pages. The mint tab identifies the active bank. Its channel number
appears at the upper left. **Knob 1 always sets BEATS.**
The large fraction at the top center is shared by every Beat FX and every
channel. The master BPM appears directly below it. At 120 BPM, 1 means
500 ms and 3/4 means 375 ms. Turn SELECT to switch effects, PRESETS to focus
a channel and HOME to return. Echo steps light in lavender. The other Beat FX
use ochre. The lime underline follows the playhead even when the step above it
is dark.

**Play the white keys like a drum machine.** Keys 1–16 address steps 1–16
in the current channel’s pattern. On Echo a lit step feeds the delay, on
Slicer it passes the channel at full level, and on PCF it triggers the filter
envelope. Each effect keeps its own pattern. On Flanger the keys play notes
and the playhead follows the continuous sweep.

The waveform at the bottom follows the selected processor. Echo shows the wet
return shared by the four sends. Close the send after a hit and you can still
see its repeats. Flanger and PCF show the focused strip immediately after
that processor. A downstream Slicer can cut the audible strip while the PCF
trace still shows the filter ringing. Slicer shows the actual output after
its gate, before the fader. Its trace spans one complete 16-step cycle, with
one peak per column. The other effects show a short audio waveform. Echo has
its own fixed display gain so you can watch quiet repeats decay. Changing
pages only moves the observation point.

![The same TB-303 on the Beat FX and Insert FX tabs.](assets/fx-banks.png)

![TR-808 Echo and TR-909 Slicer with separate indicators for programmed steps and the playhead](assets/beat-fx-drums.png)

| Effect | What BEATS measures | Knob 2 | Knob 3 | Knob 4 | SEL |
| --- | --- | --- | --- | --- | --- |
| Echo / Spiral | Spacing between repeats | Focused channel’s send | Repeat feedback | Global return | Open or close the Echo input |
| Flanger | One whole triangle sweep | Wet/dry mix | Comb feedback | Sweep width | Apply to the focused channel, or bypass there |
| Slicer | One whole 16-step pattern | Attenuation on unlit steps | — | — | Enable or bypass the focused channel |
| PCF | One whole 16-step filter rhythm | Resting cutoff | Resonance | Envelope amount | Enable or bypass the focused channel |

The selector runs from 1/16 to 4 quarter-note beats, including triplets and
dotted values. Changing tempo retimes all four effects. Flanger, Slicer and PCF lock
to song position during playback and keep cycling at the master BPM when stopped.
One Beat Flanger can be routed to any of the four strips after its insert slots.

On Echo, turn **ALGORITHM** right for **Spiral** or left for **Echo**. Both
use the same delay line, so you can switch while a repeat is ringing.
Spiral spreads each repeat into reflections. Turn **Knob 1** during a tail
to bend its pitch. Longer intervals bend down and shorter ones bend up.

In either mode, the **16 white keys** toggle the focused channel’s send steps.
Start with every step lit. Turn up **Knob 2** and turn off all but the first step
to echo the downbeat. All dry audio keeps playing and the repeats ring over
the closed steps. Stopping the sequencer suspends the step mask for live playing.
Browsing to Echo or switching algorithms leaves the delay clock alone.
Turning an Echo knob, pressing SEL, or toggling one of its send steps selects
BEAT timing for the shared delay.

For an echo throw, start with **SEND CLOSED**. Press **SEL** just before the
hit you want to catch, then press it again. The dry mix carries on and the
captured hit echoes at the displayed beat interval. Closing the send applies
to all channels and stays in effect across stop and restart. To silence the
return immediately, bypass Delay in the GLO FX rack. Pressing SEL on Echo
with the return muted reopens the send and enables the return.

For a rhythmic cut, turn **SELECT** to **Slicer**, choose a channel with
**PRESETS**, set **BEATS** to **4**, then press **SEL**. The white keys now
edit one bar of sixteenths. Lit steps pass the channel audio. Unlit steps
attenuate it by **Depth**, down to silence at 100%. The factory pattern
passes the first eight steps and cuts the last eight. Try lighting steps
1, 5, 9 and 13 alone to pass the first sixteenth of each beat. The white
cursor under the grid follows the gate. Set BEATS to **1** and the same
pattern fits inside one quarter note. Each channel keeps its own pattern,
depth and bypass, so all four can run together. Slicing takes place after
the channel inserts, Beat Flanger and PCF, before the fader and sends.

These two Slicer examples show the old FX shortcut. On the current
firmware, press **OCT-** for Insert FX and **FX** to exit.

| Punching in extra steps on a TB-303 | Holding an organ note through alternating steps |
| --- | --- |
| ![Playing 303 with Slicer enabled. White-key edits change the gates while the bottom trace follows the audio.](assets/slicer-live.gif) | ![The organ sounds through the eight lit steps. The scope below shows eight bursts separated by silence.](assets/slicer-cycle.png) |

#### Play the pattern-controlled filter

Press **PLAY**, then **FX** from the instrument. Turn **SELECT** to **PCF** and **PRESETS**
to a 303 or drum channel. Set **BEATS** to **4** for a one-bar rhythm.
Tap the first black key for **QUARTERS**, then the second for **OFFBEAT**.
With that rhythm running, tap a white key to add or remove a trigger exactly
where you want it. The notes and the other strips keep their place.

| Black keys, left to right | 1 | 2 | 3 | 4 | 5 | 6 | 7 | 8 |
| --- | --- | --- | --- | --- | --- | --- | --- | --- |
| Filter rhythm | Quarters | Offbeat | Eighths | Sixteenths | Backbeat | Tresillo | Gallop | Pickup |

Black keys 9 and 10 select **low-pass** and **band-pass**.
Turning off a step and turning it back on restores the original accent. A new
trigger on a factory rest plays at full strength. Recalling a rhythm with a black
key restores its original accents. Each channel keeps its own edits.
Key positions stay fixed across octave changes. Turn **ALGORITHM** to shorten
or lengthen the filter envelope (10–2,000 ms). Each lit step opens the filter
by its programmed accent. A wider lamp marks a stronger accent, and a dark
step lets the envelope decay. At zero envelope amount, the filter stays at
the cutoff set by knob 2. **SEL** compares the filtered and dry signal.
Each strip starts bypassed and retains its own rhythm, mode and tone settings.

### Hear Saturator Shape on the 303

Press PLAY with pattern 01 on both 303s. In bar four, listen for the upper
303 sliding from B to E and then answering on G. The slide hardens and the G
returns to the softer curve. To watch it, select channel 2, tap FX, then
OCT- for Insert FX, and turn SELECT to slot 1. Its Shape dial follows the phrase.

Both factory 303 channels have their own **SAT** in slot 1, followed by
**SIDECHAIN** in slot 2. Knobs 1–4 on the saturator set
Drive, Mix, Level and Shape. At 0% Shape the original soft knee rounds peaks.
At 100% the harder curve flattens them. Turn knob 4 to set the starting
shape, or press SEL to compare with the dry sound. The pattern adds to
your setting for one beat. The lower 303 stays on its own setting throughout.

### Hear the kick duck the bass

Select a factory 303 channel. Tap FX, then OCT- for Insert FX. Turn SELECT
to slot 2, **SIDECHAIN**. Press PLAY. Knob 1 starts
on **909 KICK**, the isolated kick before its fader. Keep it selected and
turn knob 2 from 0% to 100%. At 0% the insert keeps its makeup gain, so you
can compare depths at the same level between kicks. Listen to the bottom of
the 303 dip on each quarter and come back between hits. Knob 3 moves the shelf
up in frequency to duck more of the squelch as well. SEL compares the entire
insert, including makeup gain, with the dry 303.

With House Organ selected, try **WAVETABLE** as the key. The bass makes room for chord stabs, even
with the organ fader down. Muting its SEQ track lets its release finish and
the ducking subside. **909 KIT** includes hats and claps in the detector.
**808 KICK** and **808 KIT** select the corresponding 808 sources independently.
**MONO** follows the monosynth and **303 SELF** follows the acid line's own
accents. Only the 303 is processed. The factory setting is 75% depth at
180 Hz, with a 2 ms attack and 90 ms recovery for full-depth moves.

The Insert FX scope shows the selected strip after its inserts and Beat FX,
just before its fader and sends. It keeps the same vertical gain while you adjust
depth, bypass the compressor or switch to the send controls. To flange the
compressed bass, replace slot 1's saturator with **FLANGER** and keep slot 2's
sidechain. Each slot keeps its own delay line.

![Insert FX on the TB-303 with its saturator and sidechain compressor, alongside the TR-808’s empty insert slots. Both scopes show their own strip.](assets/channel-fx.png)

Each assigned 303 keeps its own key, depth, crossover and bypass. Named external sources sum all matching
channels before their faders. With two 909s assigned, a kick from either kit
can duck every 303. With 303 SELF selected, each 303 keys from its own signal.

## UI patterns

Tap **HOME** to back out one level. From a GLO strip this brings back all four
faders. Tap again to return to the instrument. From the SEQ tempo, recording
or step editor, HOME returns to the channel’s pattern.

Hold **HOME** for **0.6 seconds** for a compact guide to the current page.
Release it to resume on the same control. The transport and held notes
continue while the guide is visible.

**PRESETS** normally chooses the channel. In the explicit EDIT instrument
picker it chooses an instrument for the fixed channel. **ALGORITHM** chooses
a sound, waveform or sample on the instrument scope, or the effect type
for a selected slot in Insert FX. The 303’s selected control takes over ALGORITHM until HOME
clears the selection.

## Building your own FM-1 app

This firmware uses [wavegraph-fm1-core](../wavegraph-fm1-core/) for CPU1
startup, graph handoff and DAC deadlines. The instruments, MIDI, mixer and
panel tasks live here. For a smaller starting point, see the
[one-oscillator firmware](../wavegraph-fm1-core/examples/tone.rs).

The [rack graph](assets/rack/graph.wg) wires the four assignable players
through the inserts, mixer, send effects and stereo master. The build script
compiles it twice with [wavegraph-compiler](../wavegraph-compiler/), appending
either the [full-gain](assets/rack/full.wg) or [half-gain](assets/rack/half.wg)
output section. The firmware renders the selected bytecode and reports that
same graph through `wr --fm1 graph`.

## Audio timing and stack measurements

Outside SEQ, hold **SAVE** to read measurements since boot. Release it to return to the page
you were using. Press PLAY, switch between the instrument, SEQ, GLO, FX and ENV
pages, change a pattern and turn a knob before reading the display.

- **USP FREE B** and **SSP FREE B** are contiguous untouched bytes at the bottom
  of CPU0's 40 KiB user and 24 KiB supervisor stacks. The reset prefix paints both
  before Rust starts. The display scans the paint with interrupts enabled.
- **C1 FREE B** is the watermark of the 12 KiB CPU1 user stack. The worker samples
  its own painted stack and sends the result with a completed block.
- **REFILL US** is the maximum time from ALNK0 entry through a serviced refill,
  including a late return. **PLAY US** tracks the same peak while the transport
  is running. **WRITE US** shows the peak for successful DMA writes and **ALNK US** also
  includes the subsequent interrupt work. Times round up from the 24 MHz clock.
  Compare them with the 69,632-tick (2,901.3 µs) half-buffer period.
  **OVERRUNS** counts the BSP's late DMA, interrupt duration and service gap checks.
- **WORKER US** times graph rendering on CPU1. On the row above the stack
  counters, **R** is peak microseconds from CPU0 issuing a job to CPU1 being
  ready to publish it. **N** and **W** are minimum estimated microseconds left
  until the next nominal refill, on ordinary jobs and jobs that scan the stack
  watermark. CPU1 takes the timestamp before publishing. The estimate includes
  dispatch and scanning, uses CPU0's interrupt entry as the deadline anchor,
  and excludes the final mailbox send. A negative value means the worker missed
  the nominal IRQ entry. CPU0 can wait up to 725 µs while the inactive DAC half
  is still writable. **SILENCES** counts blocks that actually used the fallback.
  The cold priming job is excluded from these three measurements.

CPU0 opens the timing page when it detects a boot timeout, invalid context
or reply, CPU1 fault, or stalled renderer. One second without a current DAC
write opens **AUDIO STARVATION** even when the worker keeps returning expired
jobs. The controls remain live and a timely write clears the alarm. A silent
fallback also lights the overload dot and records a **DSP** event for USB logs. Hold both OCT buttons for two
seconds to return to the bootloader. If the panel stops responding, hold
REC while powering on to enter the bootloader directly.

To compare this firmware with the CPU0 renderer in `0f0f38b`, cold-boot each
image on the same FM-1 at the same MASTER level. Press PLAY on the factory
arrangement (two 303s, 808 and 909 at 122 BPM). Leave the default effects
enabled. Play for 32 bars, sweep the first 303's cutoff and cycle through GLO,
FX and the instrument scope at the same bars on both runs. Hold SAVE at the
end and compare **WORKER US**, **REFILL US**, **OVERRUNS**, **SILENCES** and
**DISCARDS**. The prep image exposes these fields on its LCD.

### The CPU1 render worker

CPU1 owns all four instruments, their sequencers, the mixer, sends and effects
for the lifetime of the renderer. It renders one 128-frame
block synchronously while CPU0 runs the panel, display and USB tasks under
RTICX. The board-specific startup and mailbox follow the FM-1 BSP’s [CPU1
bring-up][cpu1-probe] and [RTICX audio demo][cpu1-demo].

The mailbox assumes reliable, coherent SRAM. The BSP demo verifies each
sample of a known test waveform. WaveGraph renders arbitrary programs, so
its successful boot handshake cannot rule out the [load-dependent SRAM
misreads observed on one FM-1][cpu1-sram].

The render slot carries the exclusive reference to the graph's signal buses.
On a current completion, CPU0 reads the selected full- or half-gain pair of
master buses directly into the stereo output block. This removes the 512-byte worker PCM array and its per-block copy.
The output driver applies the physical MASTER ramp, exposes the post-gain scope
samples and copies the result into the released DMA half. This keeps the one-block
lookahead (about 2.90 ms). CPU0 publishes settings, changed chords, startup cue
and USB session to the slot. Only the core holding the slot can access its
payload. Scope and playhead updates follow a successful DMA write. Graph
edits use WaveGraph's async controller on CPU0 and the receipt names the
first frame accepted under the new revision. A separate CPU0 task waits for
the receipt, so other controls and both MIDI inputs continue while an edit is pending.
On a missed half, CPU0 retires the outgoing MIDI batch and queues All Notes
Off and slide reset for each channel. It also does this on terminal CPU1
failure. The first accepted block resends the session’s latched 303 controls,
slide and TB-03 delay settings before its own MIDI events. This also covers
an ambiguous refill where the next render begins at the adjacent logical frame.
Only accepted blocks can send new attacks. The next render advances
clip and arpeggiator clocks across skipped frames and chases clip automation.
Drums and effect tails resume from their existing DSP state.

When CPU0 services multiple DMA half releases in one interrupt, it advances
the output frame by the known number of skipped halves before selecting PCM.
If the BSP reports an ambiguous interval, CPU0 silences that refill, retires
the old job and resumes from the next logical half. The elapsed musical time
across an ambiguous interval is unknown. Neither case acknowledges an edit
on discarded PCM. A recorded DMA gap does not reveal what the DAC played
during the missed releases.

Factory-pattern and arpeggiator events retain their offsets within each block.
Live panel, USB, and TRS input update CPU0's key-state snapshot. Each panel
scan applies instrument changes and panel keys, then queued USB events, then
up to 32 TRS bytes in wire order, and finally the knobs. USB can also wake
the task between scans. TRS messages address the instrument assigned when
decoding finishes. Pressing and releasing a note within a single snapshot
interval can coalesce both edges.

[cpu1-probe]: https://github.com/fm1-rust/fm1-rust/pull/83
[cpu1-demo]: https://github.com/fm1-rust/fm1-rust/pull/84
[cpu1-sram]: https://github.com/charlesvestal/fm1-x0x/issues/10

The default build applies master output gain edits at the next available block. To exercise
the late-block fallback on the board, build with
`./wavegraph-fm1/build.sh --features late-block-probe`. In that build, press
PLAY and tap **GLO**, then **FX**, to open the master rack with no device
selected. Turn **ALGORITHM** right to establish full output and wait for the
**0 dB** footer. Hold **SAVE** and turn **ALGORITHM** one detent left for
half output. The change from full to half triggers the probe and holds
the edited job until ALNK0 writes a silent half. The worker then
returns the expired slot. On the next refill CPU0 discards it and issues a
fresh job. In an otherwise clean run **SILENCES** rises by two, **DISCARDS**
by one, and **EDIT BLOCK** is two greater than **DROP BLOCK**. Both block
numbers show the low 32 bits. **WORKER US** measures the longest render, excluding the
test gate. A DMA miss or a written fallback leaves the edit receipt pending.

For a separate dynamics comparison, build with `--features short-detector-probe`.
The master compressor then updates its target every four samples instead of
sixteen. The limiter still runs every sample. Compare the same four-track
passage, MASTER setting and page changes, checking both the sound and the
ordinary and watermark-scan margins on SAVE.

## Audio and display

Every 128-frame ALNK0 block merges frame-stamped factory pattern events with
live panel and MIDI changes in bounded per-channel queues. A swap replaces the
channel's processor at the start of a block, before its first control or note
message. The other processors and the shared returns continue with their current DSP
state. Each channel feeds the Q23 mixer, which produces dry, reverb and delay
buses. TAPE LOOP adds its playback to the dry bus before master processing.
One reverb and one mono digital delay run in parallel. The dry bus reserves
three bits of headroom for four boosted tracks. The master node restores that
gain and sums both returns and the startup cue in a widened accumulator. EQ,
compression, makeup and limiting precede output trim and the physical MASTER.
The delay uses 77,208 bytes. The first 375 ms uses native-rate PCM16, which
covers the factory 3/4-beat Echo at 122 BPM. Longer taps average every four
frames, then every sixteen beyond roughly 2 seconds, and store logarithmic
eight-bit PCM. Longer repeats therefore sound darker. The longest setting
covers four beats at 30 BPM (eight seconds).

The hot 303 preset reserves 16-fold output headroom before converting to Q23.
Its channel inserts sit between the synth and the channel fader, so both
post-fader sends hear the shaped acid line. The GLO faders and sends apply
to live and sequenced notes.
The master rack overview uses the async `EditQueue` to switch the output
gain program between blocks, with an acknowledgement once DMA accepts the
first block under that route.

Both 303 SRC scopes average five consecutive samples per pixel. A second
wrap-locked sweep can start once the first is half full, preserving the
1,200-frame time window for slides. Other scope taps capture 240 consecutive
samples and rearm on the next rising zero crossing or first attack after
silence. A silent tap publishes its flat line once.
A two-block queue feeds an async observer. Missing blocks and routing changes
start a fresh trace. The trace labels travel with the samples. The cutoff
readout follows the knob even while the scope waits for a trigger.

The splash uses [fm1-graphics] to draw a waveform on a 24-pixel grid. The
boot illustration combines two harmonics with phase modulation. The green WaveGraph title drops on the first low D
of the 750 ms acid cue, bounces on the accented A and settles on the first
909 knock. The pink FM-1 brush lettering then rises and lands on the high D and
closed hat. The firmware version from the `wavegraph-fm1` Cargo package appears
in bold white beneath the logo and stays on screen for 500 ms.
MASTER controls the cue throughout. Turning it fully down skips the rest
of the cue for that boot.

When the splash leads straight to the 303, the display replaces it from
top to bottom. The first 96 rows contain the controls. Half of the existing
1,920-pixel buffer holds four complete rows while the other half holds
the visible part of one control. Each strip includes the silver housing
between controls before it goes to the LCD. The scope follows immediately
below the divider. Subsequent updates redraw just the changed controls
and waveform regions. A picker or badge at startup keeps the ordinary
clipped redraw so the faceplate cannot overwrite it.

The monochrome UI fonts come from the public-domain X.Org misc-fixed faces in
`fm1_graphics::embedded_graphics::mono_font::ascii`. The host build packs the
upstream atlas pixels for upper flash. The firmware uses the same upstream
glyph mappings and metrics for layout.

The channel, instrument and effect pickers use Orbitron Bold, as do the
TB-303, TR-808, TR-909 and JP-8080 panels. The model marks and channel digits
are rasterized on the host at their LCD sizes. Pickers read the 12 × 16 grid
atlas directly, using the high coverage bit of each pixel for their ink mask.
Each picker draws the selected row in dark ink on mint. Other dynamic
labels use the full two-bit coverage from the same atlas.
The panel blends grayscale coverage into its RGB565 strip.
The shared masks, generator and Open Font License live in
[wavegraph-ui](../wavegraph-ui/assets/panel-type/).

The 208 × 36 title and 104 × 38 model name occupy 2,860 bytes of packed
artwork. Both draw in buffered RGB565 strips. The scope stays live while the transport is stopped. During playback, a
narrow phosphor pulse crosses the trace once per quarter note, starting at
the left edge with the kick. It follows the audio master clock across tempo
changes and clears on STOP. The live scope compares the old and new trace and
pulse in six-column strips for the basses and Super Saw, 24-column
strips for the drum kits and 12-column strips for mono and wavetable. During
channel selection, the waveform stays live behind the four-row list. When
the list and number close, the faceplate returns to full brightness with the
current sweep. A jump between notes leaves the clean rows between them alone.
A changed trace or label wakes the display, and
changes during painting coalesce into the next frame. Startup, panel, audio
and scope tasks on CPU0 each own a sender for that single redraw wake. Only
time-driven animations use a 20 ms fallback. Static pages wait for a change.
Page clears and solid bands use the BSP’s async rectangle fill. It sets one
panel window and stages the color once, then SPI1 repeats the strip while the
display task yields.
Sequencer labels and pattern buttons, drum faceplates and controls, and the
channel list use the same interrupt-driven writer.
Display DMA runs below audio and panel scanning. To change the WaveGraph
lettering, edit the [project wordmark](../assets/wavegraph-wordmark.svg) and run
`assets/render.sh` from the repository root with Inkscape and ImageMagick.
The firmware embeds the resulting 208 × 36, two-bit sprite. The FM-1
lettering has its own [source image](assets/fm1.png) and [packer](assets/pack_logo.py).

## Build and flash

Install the standard bank with the [Firmware Hub browser installer][hub] or
the standalone `.fwsc` from the [latest firmware release][firmware].
For the extended sample bank, unpack the release's `-extended.zip` and
install its `.fwsc` with M-Flasher 0.13.0 or later. **Back up first.**
The extended package can overwrite stock sounds. Both packages install
all 160 factory sequencer clips and reset saved edits. See the
[installation guide](INSTALL.md) before flashing.
The release also includes a raw `.bin` for emulators. To play it in the browser,
open the [WaveGraph browser emulator].

The [firmware workflow][ci] provides development builds as Actions artifacts.
The [CPU0 startup check](tests/cpu0-startup.toml) compares the frames
from `main` through the prologue of `initialize_graph` with the user stack.
Calls inside that function, including graph decoding, use additional space.
Check the **USP FREE B** watermark after boot and instrument changes.
Its CPU1 stack checks use the linked ELF to trace the portable and native
Super Saw assignment paths and the two Guitar mode constructors. The
profiles live in `wavegraph-fm1/tests/cpu1-*.toml`. The Guitar checks end
at each constructor's entry frame, before calls to its helper functions.
Each check compares the stack usage along its named route with the CPU1
user-stack allocation. The job uploads the analyzer's JSON reports when available.

For a local build, install the host packager with your standard Rust toolchain
before setting `RUSTC`.

```sh
cargo install --locked --no-default-features --version '=0.3.0' fm1-cli
```

Set `RUSTC` to `bin/rustc` from [pi32v2-rust 1.101.0-1] and
`PI32V2_BIN` to the `bin` directory from [pi32v2-llvm 23.1.8-6].
Use the pinned [FM-1 build tools] for the target specification and
linker wrapper. Keep both files in the checkout.
With `fm1-rust` and WaveGraph in sibling directories, run from the WaveGraph root

```sh
export PI32V2_TARGET="$PWD/../fm1-rust/fm1/targets/pi32v2-none.json"
./wavegraph-fm1/build.sh
```

The build runs `fm1 package --storage-seed WGSE:.wavegraph_factory` on the
linked ELF. Both files are written to `target/pi32v2-none/firmware/` and
contain one copy of the factory patterns in the assets and an empty edit bank keyed to their fingerprint. The packager
reports the app and asset sizes, the bank's physical range and the free space
between the assets and the bank.

The panel uses `fm1-controls` 0.3.1 for binding, color, and animation.
Host tests use `Scan::from_switches` from `fm1` 0.3.3. WaveGraph
chooses the actions for the page and feeds the quarter-note phase from
the audio clock into the BSP. PLAY requests at least three lit sweeps
in four. When an update is late, the scanner holds the transport color
so a dark PWM slot cannot stretch across several sweeps. Dim SEL uses
the BSP's fixed dim duty, independent of PLAY's pulse floor. The scanner
advances `DimPwm` every 1.1 ms while dimmed, even when the UI repeats
an image. That keeps the spacing between dim pulses even.

TIMER5 switches one column every 100 us at priority 6. The display
multiplexes eleven columns. The shift register holds the current
column until the next edge, so even steady light needs regular service.
The scanner swaps complete lamp images after column 0 starts. One
image drives columns 1 through 10 and then 0. Touch sensing can
reserve lamp slots for the velocity probes.

The scanner hands each 1.1 ms sweep to the panel task at priority 2,
alongside scope capture and below ALNK0 and USB. The column handler
and hot path through the sweep run in SRAM. One task handles gestures,
MIDI, and settings directly. If the twelve-sweep queue fills, the next
accepted sweep carries missed note releases and cancels pending holds.

A missing audio block restarts the 303 capture. Four queued 128-frame
buffers cover about 11.6 ms of scheduling jitter at 44.1 kHz. A fifth
buffer can be in use by the scope. This queue is only for observation.
Audio output never waits for the display.

On the 303, press SEQ with pattern 01 selected. The first white key
should blink. SEQ and the fourth white key from the right (D5) share
column 1 and should both stay steadily lit.

The deadline clock takes TIMER2 directly from the board, so a fast USB
timeout does not depend on the panel tick.

To build the Hub package locally, run `./wavegraph-fm1/build.sh --firmware-hub "$FM1_PRODUCT_PREFIX"`.
The script combines the three-digit project prefix with the Cargo version
(one digit for major, two each for minor and patch). Prereleases of a version
report the same numeric identity. The build fetches the pinned Felucca loader
sources, or uses a local clone supplied in `FM1_FELUCCA_BSP`. It requires Git,
tar and jq. The package carries the loader and the running instrument answers
the Hub over USB on the qualified FM-1. The ordinary build remains available
for M-Flasher. PR builds exercise the Hub format with a test identity.

Run `./wavegraph-fm1/build.sh --extended` to produce the standard pair plus
`wavegraph-fm1-extended.fwsc` and `wavegraph-fm1-extended.bin`. For the release
layout, use `./wavegraph-fm1/build.sh --extended --firmware-hub "$FM1_PRODUCT_PREFIX"`.
Both packages use the same linked executable. The Hub package carries the
update loader. The extended package uses that extra file entry for `res.bin`.

The same firmware runs on the FM-1 and in the WaveGraph browser emulator.
The default `pi32v2-simd` feature includes both audio backends. At boot,
WaveGraph selects paired instructions on the measured AC791N revision
(`CHIP_ID = 0x00006f01`) with the `AC79BLID` / `fm1` m-bootloader identity.
The hosted emulator, the QEMU application handoff, unrecognized revisions and
loaders without that identity select portable Rust. This is a board profile.
An emulator that reproduces both identifiers also needs to implement the paired
instructions. The selection applies to live instrument swaps.

The graph and two-source sidechain use the same Q23 mixing operation. The
backend also handles half-level master trim, stereo side returns and Super Saw
ramp mixing. CPU0 interleaves the finished stereo buses directly into the DAC
staging block before applying MASTER gain. The workload measurements and
remaining candidates are in [PERFORMANCE.md](PERFORMANCE.md#runtime-selected-audio-kernels).

For a scalar-only comparison with the same samples and USB configuration, run
`./wavegraph-fm1/build.sh --no-default-features --features lofi-samples,packed-cymbals,packed-samples,qualified-usb`.

The 909 reads the closed hat directly from the original PCM16 in flash.
The default groove plays it on each offbeat. Storing this short hit verbatim
costs 5,554 extra flash bytes and skips its decoder on CPU1. The open hat
and ride use lossless Rice coding in groups of 128 frames and decode one
sample at a time. The three clips occupy 104,633 bytes in total and need
no sample cache in SRAM.

The default `lofi-samples` bank stores the two-bar Amen in 26,048 bytes
and the three one-bar breaks in 11,456 bytes each. The two stabs and zap
share their 64-byte IMA block decoder. Keep the default packing for the FM-1.
For a host comparison with the 24,400 Hz Amen and lossless PCM1 hits, run
`cargo test -p wavegraph-fm1 --no-default-features --features packed-cymbals,packed-samples`.
Both Amen renders contain eight beats at 122 BPM. A host build with all
default features off uses raw PCM for the horn, zap, and both stabs.
Disabling either `lofi-samples` or `packed-samples` keeps the three hits in
the main bank so the optional recordings fit in 60 KiB.

Configure crates.io Trusted Publishing for `wavegraph-audio/wavegraph`,
workflow `release-fm1.yml`, and environment `publish`. Run the workflow
manually with `registry_check` to test the packaged sources against crates.io
before tagging. The host executable only prints a target reminder. Use a
source checkout for the firmware build.

Set the three-digit `FM1_PRODUCT_PREFIX` variable in the GitHub `publish`
environment before the first Hub release. To cut a release, update the
version in `wavegraph-fm1/Cargo.toml` and
`Cargo.lock`, then push a `wavegraph-fm1/vX.Y.Z` tag for that commit. The
[release workflow] checks the tag against the Cargo version, runs the host
tests, publishes the crate, and delegates the firmware release to the Hub's
reviewed `zvenson/fm1-build` workflow. It attests the final versioned files and
publishes them together with their SHA-256 checksums. The release job uses
GitHub's OIDC identity. The subsequent job downloads the release files and
verifies their signer, tag and source commit. For hardware installation, see
[the release instructions](INSTALL.md). After verification, the workflow starts
**Deploy wavegraph.org** on `gh-pages`. That run downloads the raw image from
the highest stable FM-1 release, verifies it, and includes it in the Pages
deployment for the [WaveGraph browser emulator]. To republish the site, run
**Deploy wavegraph.org** from the Actions tab.

The `.fwsc` package contains the application area for the hardware updater.
For [fm1-emu]'s native `fm1-live`, place the raw application at offset
0x120 within its XIP window. From the firmware output directory run

```sh
head -c 288 /dev/zero > wavegraph-fm1.xip.bin
cat wavegraph-fm1.bin >> wavegraph-fm1.xip.bin
fm1-live --bin wavegraph-fm1.xip.bin --entry 0x02000120
```

### Flash layout

Both packages install two checksummed application files. The `fm1-assets` linker script
places the factory assets on the first 4 KiB boundary after `app.bin`, including
the code and data copied into RAM at startup. The sampler and renderer read
their assets through the flash controller's XIP mapping. Before audio starts,
the sequencer unpacks the factory MIDI clips into its existing SRAM buffer
and loads committed edits. The reconstructed WGS1 bytes and the fingerprint
used for saved edits and bank sync are unchanged.

| Physical flash offsets (end exclusive) | Contents |
| --- | --- |
| `0x00000..0x04000` | Installed bootloader and unit configuration. M-Flasher preserves this area on a firmware install. |
| From `0x04000` | Application directory and `app.bin` (entry at physical `0x04120`), including the sampler manifest and wavetable directory. |
| Next sector after `app.bin`, up to `0xD6000` | The `assets.bin` file holds the 909 hats and ride, the standard samples and all sample credits, the House and Analog Organ banks, both WaveEdit banks, the boot cue and its seek table, both splash bitmaps, the display font atlases and panel lettering, and the factory patterns and their credits. |
| `0xD6000..0xDC000` | Two three-sector copies of the SEQ edits. Each copy holds an eight-byte factory identifier and up to 11,768 bytes of scenes, takes and step edits. The installer initializes the first and erases the second. |
| `0xDC000..0xED000` | Outside both payloads. A Hub update stages its loader at `0xE0000..0xE5000`. This gap also keeps the known Bluetooth pairing sectors clear. |
| `0xED000..0xFC000` | Optional `res.bin`. The five extended recordings use 57,616 bytes in fifteen 4 KiB sectors. Standard packages leave this region alone. |
| `0xFC000..0x100000` | Reserved, including the unit-specific MAC sector. |

The two files share the sectors below `0xD6000`. Growth in the application
first consumes the padding up to the next 4 KiB boundary, then moves all of
`assets.bin` by whole sectors. Assets can also use the last sector's padding.
`tests/flash-layout.mjs` reports both growth limits. They share the same
unused sectors, so adding them would count those sectors twice. Both raw
emulator images span the optional recordings. The standard image models
erased bytes there.

CPU0 checks each optional recording against the CRC-32 in the linked
manifest before audio starts. A missing, outdated, or damaged recording
leaves its original slot silent. The knob and LCD share a list of available
slots. Playback, the per-strip edits, and the clipboard use the original
slot IDs. No recording is copied into SRAM.

Each sound uses a layout suited to its playback pattern. The 909 reads
the closed hat directly. The open hat and ride play sequentially, so WGR1
can predict samples across block boundaries and restart on trigger.
Seekable chromatic samples retain PCM1.
The [wavetable directory](../instruments/wavegraph-wavetable/README.md#reading-compressed-cycles-from-flash)
supports direct phase and frame lookup without a decompressed bank in RAM.

Both packages install through the end of the SEQ bank. A first install can
overwrite stock settings or Felucca projects, samples, and presets in that range.
Keep a full flash backup to recover those data when switching firmware. Subsequent
installs write only changed sectors. M-Flasher labels the range through the end of
`assets.bin` as **FIRMWARE** on its map. When code growth moves the asset file
to a new sector, the installer may rewrite its contents. The raw emulator
`.bin` preserves the linked addresses. [M-Flasher firmware installation][flasher-install]
and [FM-1 flash layouts][flash-layout].

## License

The Rust code is licensed under either of

- [Apache License, Version 2.0][apache]
- [MIT License][mit]

at your option.

The firmware also includes [CC0 sample recordings](samples/rave/NOTICE.txt),
[MIT-licensed AfterBirth patterns](assets/NOTICE.txt), and
[Orbitron panel lettering](assets/panel-type/OFL.txt) under the SIL Open Font License.
The [installation guide](INSTALL.md#update-loader-and-boot-area) identifies the
MPL-2.0 update loader and the notices for the V15 boot area in each release.

### Contribution

Unless you explicitly state otherwise, you license any contribution you
intentionally submit for inclusion in this work (as defined in the Apache-2.0
license) under both licenses above, without additional terms or conditions.

[sh101]: https://support.roland.com/hc/en-us/articles/201921519-SH-101-Technical-Specifications
[drift]: https://www.ableton.com/en/live-manual/11/live-instrument-reference/#oscillator-1
[tb03]: https://static.roland.com/assets/media/pdf/TB-03_e02_W.pdf
[fm1-graphics]: https://crates.io/crates/fm1-graphics
[pi32v2-rust 1.101.0-1]: https://github.com/tidelands/pi32v2-rust/releases/tag/pi32v2-1.101.0-1
[pi32v2-llvm 23.1.8-6]: https://github.com/tidelands/pi32v2-llvm/releases/tag/pi32v2-23.1.8-6
[release workflow]: https://github.com/wavegraph-audio/wavegraph/actions/workflows/release-fm1.yml
[WaveGraph browser emulator]: https://wavegraph.org/fm1/
[hub]: https://thefirmwarehub.com/firmware/wavegraphfm1/
[flasher-install]: https://github.com/jvitkauskas/m-flasher/blob/018e3de02f7395f576a5b49f183102e045d09535/src/ops.rs
[flash-layout]: https://sbegueria.github.io/fm1-dev-wiki/Flash-Storage.html
[fm1-emu]: https://github.com/joakimeriksson/fm1-emu
[FM-1 build tools]: https://github.com/fm1-rust/fm1-rust/tree/13089efab3d1daa9f730ad9e0587cd8049d8c017/fm1

[accent-sweep]: https://www.firstpr.com.au/rwi/dfish/303-unique.html
[audio-realism]: https://www.audiorealism.se/uploads/4/5/5/4/45545237/abl3-operation-manual.pdf
[transisthor]: https://www.reasonstudios.com/shop/product/transisthor-bass-and-rhythm/
[pump-panel]: https://daily.redbullmusicacademy.com/2019/02/blade-303/
[devil-fish]: https://www.firstpr.com.au/rwi/dfish/Devil-Fish-Manual.pdf
[od2]: https://articles.boss.info/boss-px-1-plugout-fx-dm-2-dc-2-and-od-2-model-passes/


[firmware-badge]: https://img.shields.io/github/v/release/wavegraph-audio/wavegraph?filter=wavegraph-fm1%2Fv*&label=firmware&sort=date
[firmware]: https://github.com/wavegraph-audio/wavegraph/releases?q=%22wavegraph-fm1%2Fv0%22
[docs-badge]: https://img.shields.io/badge/docs-controls-blue
[docs]: #controls
[ci-badge]: https://github.com/wavegraph-audio/wavegraph/actions/workflows/wavegraph-fm1.yml/badge.svg?branch=main&event=push
[ci]: https://github.com/wavegraph-audio/wavegraph/actions/workflows/wavegraph-fm1.yml
[chat-image]: https://img.shields.io/badge/discord-join_chat-blue.svg
[chat-link]: https://discord.gg/bq8NYQWzm5
[apache]: https://github.com/wavegraph-audio/wavegraph/blob/main/wavegraph-fm1/LICENSE-APACHE
[mit]: https://github.com/wavegraph-audio/wavegraph/blob/main/wavegraph-fm1/LICENSE-MIT
