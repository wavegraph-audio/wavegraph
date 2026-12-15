WaveGraph FM-1 factory rave samples

All eleven audio assets are available under CC0 1.0 Universal.
https://creativecommons.org/publicdomain/zero/1.0/

horn.s16le   "DJ Airhorn" by neopolitansixth (Helm synthesizer)
https://freesound.org/people/neopolitansixth/sounds/547020/

zap.s16le    "LASRGun_Retro Laser Zap Synth_Funky Audio_Sonic Spices" by Funky_Audio
https://freesound.org/people/Funky_Audio/sounds/729389/

stab.s16le   "Synth Stab 1" by Stereo Surgeon
https://freesound.org/people/Stereo%20Surgeon/sounds/265675/

These three excerpts use the high-quality Ogg previews, mixed to mono,
high-pass filtered at 20 Hz with short fades and peak leveling. The horn
and first zap use 22,059 Hz. The G2 stab uses 14,706 Hz.

rise.ima     "Rave Rise" by WaveGraph contributors, dedicated to CC0.
An original oscillator sweep with two echoes, rendered by rise.py.
Inspired by "Pulsar City Alarm" by Adams & Fleisner and its use in
"King of the Beats" by Mantronix. Audio length 1.32 seconds.

amen.ima and amen-compact.ima
             "Amen Break: No Copyright Remake (120BPM)" by JapanYoshiTheGamer
https://freesound.org/people/JapanYoshiTheGamer/sounds/576561/
The author programmed the remake from scratch in FL Studio. Rhythm after
Gregory C. Coleman on The Winstons' "Amen, Brother". The firmware plays
the opening two bars from the Ogg preview. The next two move the backbeat
and drop a downbeat. At C4 the opening pair repeats twice over pattern 01.
The default bank uses 49,200 frames at 12,505 Hz. The original-rate packed
bank uses 96,000 at 24,400 Hz. Each 64-byte mono IMA ADPCM block starts
with its own predictor and holds 121 frames. Keep the first 407 compact
blocks or 794 original-rate blocks, ignoring the unused frames at the end.
This preserves the original attack, levels, and groove without re-encoding.

To repeat the cut from the four-bar masters in WaveGraph 0e84958da, run
these commands from the repository root.

    git show 0e84958da:wavegraph-fm1/samples/rave/amen-compact.ima | head -c 26048 > amen-compact.ima
    git show 0e84958da:wavegraph-fm1/samples/rave/amen.ima | head -c 50816 > amen.ima

speed.ima, two-step.ima, and loose.ima

These three CC0 edits use the following sources. Download the Freesound
high-quality Ogg previews to one directory using the names in the URLs.
The SHA-256 values below identify the inputs to the offline renderer.

- [djericmark, live Spaun kit](https://freesound.org/people/djericmark/sounds/724939/)
  [Ogg](https://cdn.freesound.org/previews/724/724939_8772782-hq.ogg)
  `7ea86367ef5e2a3ab9cd7f55220b5ae4724d8a6b156f4793b82066f8cab65516`
- [astro_denticle, Loose Pants v6.3b](https://freesound.org/people/astro_denticle/sounds/846944/)
  [Ogg](https://cdn.freesound.org/previews/846/846944_5338633-hq.ogg)
  `aa8e829c9baa11f0f90d221113f6114bb65422cc954bfca13f19621a569c5782`
- [Phazite Sounds v1](https://github.com/august-byrne/phazite-sounds/tree/fc8450d7f43b1bebccc4c37e674318c20ae4bc19/pack)
  supplies House 124 BPM and ten drum hits. The pinned pack's
  [source list](https://github.com/august-byrne/phazite-sounds/blob/fc8450d7f43b1bebccc4c37e674318c20ae4bc19/pack/sources.json)
  credits Phazite, Versilian Studios and contributors, and Roberto (FreePats).

**SPEED GAR** layers the first bar of the live kit over the first bar of
Phazite's House 124 BPM. The kit is labeled 133 BPM, but the two bars
occupy 170,667 frames at 48 kHz, or about 135 BPM. Use half that length
for the cut. The high-pass filter leaves space for the house kick.

**TWO STEP** is an original arrangement of Phazite drum hits. The kick
skips the backbeats. The second sixteenth in each pair lands 63% of the
way through the eighth, with the clap 3 ms ahead of the main snare.

**LOOSE BRK** keeps the first bar of Loose Pants, a constructed break.
The backbeat stays on two and four. The extra drive brings up the ghost hits.

Run with Rust and FFmpeg (prepared with 7.1.6) from the repository root.

    rustc --edition=2024 -O wavegraph-fm1/samples/rave/breaks.rs -o /tmp/wg-breaks
    /tmp/wg-breaks /path/to/oggs /path/to/phazite-sounds/pack /tmp/wg-output

Each mono file contains 179 IMA blocks (11,456 bytes). At 122 BPM a bar
lasts 240/122 seconds, so the 10,980 Hz clock plays exactly 21,600 frames.
The decoder skips the final 59 padding frames. C4 follows transport tempo
by changing playback speed. All processing is printed into the assets.


house-m7.s16le  "House m7" by WaveGraph contributors, dedicated to CC0.
Original synthesized D4 minor seventh (D, F, A, C) with FM tines,
detuned reeds, a lower D and two short echoes. No record audio was used.
house_m7.py renders the 8,000 mono PCM16 frames at 16 kHz as a WAV.
The .s16le asset is its data chunk.

lofi.py generates house-m7-lofi.ima, stab-lofi.ima and zap-lofi.ima
from the credited PCM masters with FFmpeg. It low-pass filters and
resamples to 8,000, 7,353 and 14,706 Hz respectively, then quantizes
to 10, 8 and 12 bits before encoding as 64-byte mono IMA blocks.

oh-ho.ima and diva-ooh.ima
             Producer Space / Creative Nevada Limited, Soulful House Vocals.
Source filenames:
  SHV - E minor - 125 BPM - Ohh.wav
  SHV - Ab minor - 124 BPM - Ooh 1.wav
Official catalog and CC0 clearance (verified 2026-11-29):
https://producerspace.com/
https://producerspace.com/license
Officially linked source archive:
https://archive.org/details/producer-space-cc0-sample-library
Individual WAVs are under Producer Space/Packs/Soulful House Vocals/.
The CC0 dedication applies to the recordings, including redistribution.

Original WAV SHA-256, in the same order:
2072851992a61c61dcfe37d4ac8a18b66124fed7129a7d50c621aa7f702add7e
9d10dad0c7d01040db54890a3e1b5eae42da01bffd610625612f7d9607a09a02

vocals.rs averages stereo, filters below 60 Hz and above 9.5 kHz, and resamples
to 22,050 Hz. OH HO preserves the complete two-part gesture from source
0.200000..1.424989 seconds, including its quiet lead-in, vowel transitions
and ending. It has 2 ms / 25 ms cosine edge fades and no circular crossfade.
The source peak is scaled to 16,000 before those fades; no compression,
saturation or new effects are applied. Factory playback is OneShot so a
short trigger does not cut off the second syllable.

OOH remains a sustained vowel texture. It uses phase-matched boundaries
from source 1.450023..1.993243 seconds with a 40 ms circular cosine overlap,
and a PCM peak of 16,000. Its original onset and trailing reverb are outside
the loop. Factory playback is Loop.

The original pack keys do not identify the sung roots. After IMA encoding,
OH HO's first settled vowel measures 480.4695 Hz at 22,050 Hz, using windows
centered on source 0.390..0.550 seconds. Its effective clock of 21,393 Hz
tunes that vowel to B-flat4 (MIDI 70); the rest of the phrase retains its
natural pitch movement. OOH measures 559.209 Hz, including windows across
the loop join, and uses 21,859 Hz for C-sharp5 (MIDI 73).
OH HO contains 27,011 frames / 14,336 bytes (1.263 seconds); OOH contains
11,096 frames / 5,888 bytes (0.508 seconds). Both use 64-byte mono IMA blocks,
with final-block padding excluded from playback.

To reproduce with Rust and FFmpeg, download the two original WAVs into a
directory using the filenames above, then run from the repository root:
  rustc --edition=2024 -O wavegraph-fm1/samples/rave/vocals.rs -o /tmp/wg-vocals
  /tmp/wg-vocals /path/to/source-wavs /tmp/wg-vocal-output
The tool checks the source hashes, writes IMA assets and decoded WAV previews,
and reports measured tuning, crop boundaries and sizes. Keep only the .ima
files in the firmware bank; the WAVs are for auditioning. Generated with
FFmpeg 7.1.5; another encoder version may change the IMA bytes or measured rate.
