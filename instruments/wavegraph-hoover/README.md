# wavegraph-hoover

[![crates.io][crate-badge]][crate]
[![docs.rs][docs-badge]][docs]
[![Build status][ci-badge]][ci]
[![Project Chat][chat-image]][chat-link]

A heap-free synthesizer modeled on Roland's Alpha Juno family.
Play a short note and the pitch swoops up and dives straight back down.
Hold the same key and you find out where the note was trying to land.

`Hoover::new(&tuning)` keeps the four-voice FM-1 bank. VIBEFM uses
`HooverVoices::<6>::new(&tuning)` for six independent keys in poly mode.
Each bank shares one PWM clock, noise source, and stereo chorus. The
per-key gain stays the same, so leave headroom for larger chords.

## What the...

**Watch [Mixed Signals, *How a joke sound defined 90s rave*][video].**
Jump to [the Alpha Juno at 2:48][alpha], [the records at 4:18][rave],
or [Eric Persing's discovery at 7:16][mixed].

In 1985, [Roland's Alpha Junos][family] put six voices behind a single
editing dial. On the Alpha Juno-1, choose Memory, bank 8, number 6.
Between "oooh SCARY" and "Synth Toms" sits [**M86, What the**][tones].
[Eric Persing] had joined Roland as a demonstrator in 1984 and went on
to become its [chief sound designer][bio]. He remembers finishing the
brass and electric piano sounds, then slipping in a joke for the engineers.
What do you call a noise like that?

The Alpha Juno-2 added a longer, touch-sensitive keyboard. In February
1986, [Julian Colbeck's review][review] singled out "What The" and "Oooops"
as comic relief. That year Roland put the synth in a rack as the MKS-50.
Look for [tone b86][rack] or [hear it alongside a faster Hoover][listen].

### Two ways to play the unplayable

**[Second Phase, Mentasm (1991)][mentasm].** Mundo Muzique wanted to make
music out of that supposedly useless sound. He bent the pitch of an Alpha
Juno-1 riff in Master Tracks Pro on a Macintosh. At Joey Beltram's studio
the Mac wouldn't sync with the MPC60, so they sampled the entire loop into
a Casio FZ-1. [Muzique remembers][mundo] moving the sampler's filter and LFO
as they recorded. That huge sweep at the drop is the Casio at work.

**[Human Resource, Dominator (1991)][dominator].** On an Alpha Juno-2,
[Human Resource][human] pushed the sub oscillator and turned up the chorus
until it sounded like another oscillator. The pitch envelope made an
ordinary melody almost impossible. Hearing *Mentasm* encouraged them to
keep trying. In a rehearsal room they plugged the Juno into a Marshall
JCM 800. Hearing it roar like a guitar convinced them to put it on a record.

To British ears the sweep sounded like a vacuum cleaner switching on and
off. Years later, while programming the JP-8000, [Persing got a request][jp]
from Europe. Could he make a Hoover? He went online to find out what one
was and recognized his own patch.

## Four times, three levels

On a conventional ADSR, the attack goes up and the decay comes down.
On the Alpha, **you get to choose which way the second stage goes**.
Give each of three moves a time and a destination. Stay at the last level
until key-up. Let go at any point and the fourth move takes you to silence
from wherever you are.

![ADSR falls to sustain. What The rises twice. Dominator overshoots. Twin Peak dips and rises again.][contours]

The dots are L1, L2, and L3 on a scale of 0 to 127. For an ADSR, put L1 at
the peak and both L2 and L3 at sustain. Lower L1 below L2 and the decay
becomes a second attack. The drawings give each stage equal space to
compare shapes. To hear the actual timing, render
[the same A3 through all four WaveGraph presets][example].

```sh
cargo run -p wavegraph-hoover --example hoover-envelopes --release --locked > hoover-envelopes.wav
```

| Start | Preset | Listen for |
| --- | --- | --- |
| 0:00 | What The | The [factory settings][factory] take about 5.64 seconds to reach the top on WaveGraph's clock. |
| 0:10 | Fast Hoover | Same levels, same oscillator settings. Shorter times get you there in 45.5 ms. |
| 0:14 | Dominator | The stab lets go near the peak. Hold the key and the pitch falls about five semitones onto A3. |
| 0:18 | Twin Peak | On the held note at 0:19, listen for a second swell without a retrigger. |

The last three examples pair a sixteenth note at 120 BPM with a two-second
hold. Try changing just the 125 ms gate. [Count the frames to the peak][timing]
and [see how that level becomes a pitch][pitch]. These are WaveGraph
performances. The model uses an approximate clock and its own voicing.

## Follow a note

Watch [Estuera program the Hoover at 5:19][program], then follow the
same controls into the code.

1. [One oscillator makes three waves][dco]. Pulse-width modulation moves
   the edges of a pulse and cuts two moving windows into a sawtooth. A
   pulse two octaves down supplies the weight.
2. [One envelope moves three controls][env]. As it rises, the oscillator
   speeds up, the filter opens, and the note gets louder. In Dominator,
   level 87 is already in tune. The climb to 127 takes it past the key.
3. [The filter and amplifier][filter] shape each voice. Listen to What The
   with resonance at zero. The pitch and moving waveforms already give
   it much of its bite.

## Two loops in one patch

[hoover.wg][wiring] has two entry points. Follow a four-note chord
through `Hoover`. The instrument records up to 32 frames of PWM and
noise, lends that slice to every active key, then sends the sum to
one stereo chorus. Advancing the PWM separately for each key would make
the sweep speed depend on the number of notes you play.

Inside the bank, `HooverVoice` runs one fused sample loop per key.
A single envelope level drives pitch, cutoff, and amplitude. The
pulse, saw, and sub read the same phase. The resonant filter keeps
the previous sample for feedback. When a key reaches L3, pitch and
cutoff stay fixed until the next control change or release, so the
compiler calculates them once per span. The waveform and filter
continue to change each sample.

[wiring]: https://github.com/wavegraph-audio/wavegraph/blob/main/instruments/wavegraph-hoover/hoover.wg

## Modeling the chorus

The voices meet in the [MKS-50's stereo chorus][schematic]. Each MN3101
clock drives an MN3009 delay line. As one clock speeds up, the other
slows down. The shortening delay makes its copy of the note go sharp.
The other goes flat. The dry note holds the center. WaveGraph reads two
taps from a shared history.
[Follow a single pulse through both returns][chorus] or [recover left and
right from the mid and side signals][stereo].

## Playing on the FM-1

Select HOOVER. ALGORITHM recalls Dominator, Fast Hoover, What The, and
Twin Peak. The four knobs set cutoff, pitch sweep, PWM depth, and chorus
rate. Set chorus to zero to hear the dry voice. In unison all four voices
restart together, each about 6 dB quieter to leave room for the attack.

On ENV, turn or press SELECT to cycle through the [Alpha controls][panel].

| Page | Knobs 1 to 4 |
| --- | --- |
| TIME | T1, T2, T3, T4 |
| LVL | L1, L2, L3, resonance |
| DCO | Pulse, saw, sub waveform, sub level |
| MOD | High-pass setting, filter envelope depth, PWM rate, noise level |

At PWM rate zero, depth sets a fixed width. Use a clean strip for stereo
headphones and USB. Channels 3 and 4 start with empty insert slots. Channels
1 and 2 keep their 303 inserts when reassigned. Serial inserts and active
Beat Flanger, Slicer, or Pattern Filter use the mono fold, as does the sampler
clipboard. Faders and the stereo master still apply to both channels.

## Further listening and credits

- [Marc Acardipane, 15:24][ace] identifies the Hoover in Ace the Space's
  *9 Is a Classic* (1992).
- [Boochow] breaks down the oscillator. [JC-303] also offers an Alpha Juno
  oscillator. WaveGraph implements its own signal path.
- The scope emblem is a 16 x 32 reduction of [Anonymous's public-domain vacuum cleaner][icon].

## License

The Rust code is licensed under either of

- [Apache License, Version 2.0][apache]
- [MIT License][mit]

at your option.

### Contribution

Unless you explicitly state otherwise, you license any contribution you
intentionally submit for inclusion in this work (as defined in the Apache-2.0
license) under both licenses above, without additional terms or conditions.

[crate-badge]: https://img.shields.io/crates/v/wavegraph-hoover?logo=rust
[crate]: https://crates.io/crates/wavegraph-hoover
[docs-badge]: https://docs.rs/wavegraph-hoover/badge.svg
[docs]: https://docs.rs/wavegraph-hoover/
[ci-badge]: https://github.com/wavegraph-audio/wavegraph/actions/workflows/wavegraph-hoover.yml/badge.svg?branch=main&event=push
[ci]: https://github.com/wavegraph-audio/wavegraph/actions/workflows/wavegraph-hoover.yml
[chat-image]: https://img.shields.io/badge/discord-join_chat-blue.svg
[chat-link]: https://discord.gg/bq8NYQWzm5
[apache]: https://github.com/wavegraph-audio/wavegraph/blob/main/instruments/wavegraph-hoover/LICENSE-APACHE
[mit]: https://github.com/wavegraph-audio/wavegraph/blob/main/instruments/wavegraph-hoover/LICENSE-MIT
[family]: https://rolandcorp.com.au/blog/roland-synth-chronicle-1973-2014
[tones]: https://cdn.roland.com/assets/media/pdf/JUNO-1_OM.pdf#page=53
[Eric Persing]: https://www.musicradar.com/news/tech/spectrasonics-eric-persing-talks-omnisphere-2-sound-design-and-more-616236
[review]: https://www.worldradiohistory.com/UK/Sounds/80s/86/Sounds-1986-02-15.pdf#page=30
[rack]: https://cdn.roland.com/assets/media/pdf/MKS-50_OM.pdf#page=71
[listen]: https://www.synthmania.com/mks-50.htm
[bio]: https://www.spectrasonics.net/company/other/ep-roland.php
[video]: https://www.youtube.com/watch?v=Pkh2KaFy5M0
[alpha]: https://www.youtube.com/watch?v=Pkh2KaFy5M0&t=168s
[rave]: https://www.youtube.com/watch?v=Pkh2KaFy5M0&t=258s
[program]: https://www.youtube.com/watch?v=UwbngUE1dAU&t=319s
[mixed]: https://www.youtube.com/watch?v=Pkh2KaFy5M0&t=436s
[mentasm]: https://joeybeltram-rs.bandcamp.com/album/mentasm-1991
[mundo]: https://daily.redbullmusicacademy.com/2014/05/key-tracks-mundo-muzique-on-mentasm/
[dominator]: https://music.apple.com/us/song/dominator-extended-mix/1173863125
[human]: https://www.rige.net/news/221
[jp]: https://www.musicradar.com/music-tech/synths/whats-a-hoover-sound-designer-eric-persing-didnt-know-hed-created-a-classic-roland-synth-preset-until-he-was-asked-to-make-it-again
[contours]: https://raw.githubusercontent.com/wavegraph-audio/wavegraph/main/instruments/wavegraph-hoover/images/contours.svg
[example]: https://github.com/wavegraph-audio/wavegraph/blob/main/instruments/wavegraph-hoover/examples/hoover-envelopes.rs
[factory]: https://llamamusic.com/mks50/Alpha_HS_APR_Patch_Sample_Printout.PDF
[timing]: https://docs.rs/wavegraph-envelopes/latest/wavegraph_envelopes/linear/struct.Timing.html#catch-the-sweep-just-before-its-peak
[pitch]: https://docs.rs/wavegraph-hoover/latest/wavegraph_hoover/struct.Patch.html#how-one-contour-plays-three-parts
[dco]: https://docs.rs/wavegraph-hoover/latest/wavegraph_hoover/struct.HooverVoices.html#one-oscillator-three-waves
[env]: https://docs.rs/wavegraph-hoover/latest/wavegraph_hoover/struct.Patch.html#four-times-three-levels
[filter]: https://docs.rs/wavegraph-hoover/latest/wavegraph_hoover/struct.HooverVoices.html#the-filter-and-amplifier
[schematic]: https://www.kiwitechnics.com/downloads/Kiwi-2/Roland%20MKS-50%20Service%20Manual.pdf#page=9
[chorus]: https://docs.rs/wavegraph-fx/latest/wavegraph_fx/struct.Chorus.html#method.mks50
[stereo]: https://docs.rs/wavegraph-hoover/latest/wavegraph_hoover/struct.HooverVoices.html#method.process_mid_side
[panel]: https://cdn.roland.com/assets/media/pdf/JUNO-1_OM.pdf#page=22
[ace]: https://www.youtube.com/watch?v=-INotoOMGqs&t=924s
[Boochow]: https://blog.boochow.com/article/hoover-for-nts1.html
[JC-303]: https://midilab.co/docs/dsp/jc303/
[icon]: https://openclipart.org/detail/13321/vacuum-cleaner-upright
