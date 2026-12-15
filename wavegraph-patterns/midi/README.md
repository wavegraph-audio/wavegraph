# Factory MIDI clips

TR-808 pattern **01 (Acid Groove)** plays one cowbell with the open hat on the last
sixteenth of bar four, just before the loop returns to the downbeat.
Pattern **02 (Undertow)** plays one on the & of four in bar one, with
the 909 open hat. **04 (Negative Space)** waits until the second bar,
answering the backbeat one sixteenth later on the e of four.

In **Undertow**, the 909 ride doubles the first two offbeat hats of bar two
and the 808 clap joins the snare on beat two. In **03 (Jack Track)** the 808
clap lands on the last sixteenth of beat two. **Negative Space** has one
909 ride on the & of three in bar two.

The upper 303's **01** clip adds Saturator Shape on beat two of bar four.
Local CC 20 rises on the B–E slide and returns to zero before the final G.
A value of 0 follows knob 4, and 127 adds the full Shape range. This
controller acts on a Saturator in slot 1 of that strip and stays local to
the FM-1. Notes, slides and synth CCs still go to USB MIDI.

Sampler pattern 01 holds C4 for the full four bars. On the FM-1, AMEN BRK
loops twice during that note. SPEED GAR, TWO STEP, and LOOSE BRK each
loop four times at the current tempo (122 BPM by default). The other fifteen
sampler patterns play D-minor phrases against the factory 303s.

Selecting MIN7 STAB recalls the sixteen companion clips in `house-m7/`. Pattern 01
answers the stock bassline with syncopated Dm7 and Am7 stabs. Its layered D/A
hit adds the ninth and eleventh. Patterns 02–16 use D, G and A roots so all
four recorded chord tones stay in D natural minor. A running lane switches
banks on the next bar. Panel keys, MIDI and recorded edits remain chromatic.

Several factory clips adapt the **Acid Trip** and **Devil Fish** demo songs from
**AfterBirth AB-3389**, copyright © 2026 verytired, under the MIT license.
The editable MIDI files carry the credit and license in their copyright
metadata. The firmware includes the same notice in upper flash. [Notice](NOTICE.txt) · [AfterBirth source revision][afterbirth]

The complete upstream song saves are checked in as
[acid-trip.song.json](afterbirth/acid-trip.song.json) and
[devil-fish.song.json](afterbirth/devil-fish.song.json). Both are verbatim
copies from `public/songs/` at the source revision above. The factory build
reads the arranged MIDI clips.

Each entry below is an AfterBirth pattern number. In slot 07 the arrow marks
the change from bar one to bar two.

| WaveGraph slot | Song | Low 303 | High 303 | 808 | 909 |
| --- | --- | --- | --- | --- | --- |
| 05 | Acid Trip | D1 | D1 | D1 | D2 |
| 06 | Acid Trip | D2 | D2 | D2 | D3 |
| 07 | Acid Trip | D5 → D3 | D3 → D1 | D1 → D2 | D4 → D5 |
| 08 | Devil Fish | B1 with B2 on open hats | B1 | B2 | B1 |

To recover a drum part, select the song, machine and slot above. Each
machine has 32 patterns in A1–A8 through D1–D8 order (B1 is index 8,
D1 is 24). Each row in `grid` is one lane with one boolean per sixteenth.
The saves use the following row order. Older saves omit trailing rows.

| Machine | Drum lanes in file order |
| --- | --- |
| AB-808 | BD, SD, CH, OH, CP (all five rows present in both saves) |
| AB-909 | BD, SD, LT, HT, RS, CP, CH, OH, CR, MT, RD, AC, FL (Devil Fish ends at CR) |

AC and FL set accent and flam for the step. AfterBirth appends new lanes
to preserve these indices even when the panel displays the drums in a
different order. [Upstream drum layout][drums]

For example, from this directory, read the one-based snare steps for
Acid Trip's 808 D2 (WaveGraph slot 06, also the second bar of slot 07):

```sh
jq '.patterns["AB-808"][25].grid[1] | [to_entries[] | select(.value) | .key + 1]' afterbirth/acid-trip.song.json
# [8, 11, 16]
```

Both 303s move up two semitones. An upstream accent becomes MIDI velocity 115.
A slide joins the current step to the following sounding step if they are
adjacent, with CC 102 on the destination and a one-tick note overlap for
different pitches. In **Devil Fish**, AfterBirth's dynamic bank switching
reads B2 on steps 3, 7, 11 and 15 of the low 303. Slot 08 bakes those notes
into the clip so it can play independently of the selected 909 pattern.
[Acid Trip score][acid] · [Devil Fish score][devil]

In slots 05–08 the FM-1 plays the 808 clap rhythm on its snare, with softer ghost hits for
the separate snare line. The 909 uses a quiet snare for the rimshot. The
monosynth picks notes from the low line, the Super Saw extends the upper
answer an octave higher, and the organ stabs and wavetable pads are WaveGraph
arrangements in D minor. The master transport sets the tempo. The 303 knobs
remain playable throughout these clips.

Slots 09–16 are one bar apiece. Each row can play as a four-machine rack or
supply a different phrase for a single channel. The entries below identify
every AfterBirth part used in these slots. “Original” means a new WaveGraph
part. All six companion banks have their own WaveGraph arrangements.

| Slot | Name | Low 303 | High 303 | 808 | 909 |
| --- | --- | --- | --- | --- | --- |
| 09 | Cold Start | A1 | A1 | A1 | Acid Trip D1 |
| 10 | Fourth Floor | Acid Trip D4 | Original | Original | Acid Trip D6 |
| 11 | Half Step | Devil Fish B3/B4 | Original | Original | Devil Fish B3 |
| 12 | Snare Pressure | Devil Fish B1 | Original | Original | Devil Fish B2 |
| 13 | Ride In | Original | Original | Original | Acid Trip D7 |
| 14 | Side Street | Original | Original | Original | Original |
| 15 | Back Room | Original | Original | Original | Original |
| 16 | Last Train | Original | Original | Original | Original |

The A1 startup parts occur in both saves. The 909 in Cold Start plays the
kick-only D1. Fourth Floor voices the source's low tom as a quieter kick
and its high tom as a quieter snare. Half Step takes the four offbeat notes
from B4, as in the open-hat-triggered section of Devil Fish, against the
909's kickless B3 break. Snare Pressure plays B1 without bank switching
against the B2 snare fill. Ride In gives the D7 crash to the ride.
The new 808 parts use its clap and cowbell directly.

[afterbirth]: https://github.com/verytired/afterbirth/tree/7ea95d9676a757d240378e504446624c9d671cab
[acid]: https://github.com/verytired/afterbirth/blob/7ea95d9676a757d240378e504446624c9d671cab/scripts/acid-trip.mjs
[devil]: https://github.com/verytired/afterbirth/blob/7ea95d9676a757d240378e504446624c9d671cab/scripts/devil-fish.mjs
[drums]: https://github.com/verytired/afterbirth/blob/7ea95d9676a757d240378e504446624c9d671cab/src/drums.ts
