# FM-1 audio performance

The original 303 repair below is checkpoint `b29af83`. Measurements in each
section apply to the firmware and workload named there. The
[runtime-selected audio kernels](#runtime-selected-audio-kernels) cover the
graph, keyed inserts, stereo return and Super Saw.

## Flash and playback after the Guitar repair

Both builds start from `0a6545ef5`. The byte counts below come from
`app.bin` and `assets.bin` in the packaged images. The installer reserves
the SEQ bank at `0xD6000` and aligns assets to 4 KiB. The app and assets
can spend the same free sectors. The final two columns show how far one
file could grow with the other held fixed.

| Build | App (B) | Assets (B) | Free sectors | App room (B) | Asset room (B) |
| --- | ---: | ---: | ---: | ---: | ---: |
| Standard, before | 432,252 | 421,305 | 1 | 5,732 | 4,679 |
| Standard, after | 425,796 | 387,921 | 10 | 44,956 | 42,159 |
| Firmware Hub, before | 437,848 | 421,305 | 0 | 136 | 583 |
| Firmware Hub, after | 431,404 | 387,921 | 9 | 39,348 | 38,063 |

The three 909 cymbals went from 114,181 to 99,079 bytes. WGR1 chooses
a Rice parameter for each group of 128 frames and carries the predictor
across groups. On those same takes, coding the samples directly cost
108,857 bytes, first differences 105,976, and second differences 107,326.
The chosen three-sample predictor saves another 6,897 bytes over first
differences. This only works well for sequential playback. The pitched
sampler retains independent seeks.

The four wavetable banks went from 107,712 to 89,432 bytes. All 128
WaveEdit frames are distinct. WTD1 shares harmonic cycles across frames
and codes differences using one bit width per cycle. Each lookup reads
an anchor and at most one difference, including during a frame sweep.
The installer test decodes the seven assets independently and checks the
result against the source PCM or the two generated organ digests. Rust
tests compare every wavetable point and interpolated reads with WT12.
The other two bytes of savings come from alignment.

The rest of the asset file contains 142,672 bytes of sampler clips,
21,208 of boot audio and seek offsets, 17,156 of artwork and fonts,
10,837 of factory patterns, 7,021 of notices, and 516 of tuning data.
The application savings include the cost of both decoders. The guide
shares common line prefixes, and the FM-1 effects reuse single-precision
math instead of linking double-precision helpers. The filter prewarp
sweep is monotone and within two f32 steps of `libm::tanf` at 65,536
inputs. This last change can alter the low bits of filter coefficients.

Replay the factory rack in the strict 240 MHz emulator (`3e94cf0`, timed
LCD, `Machine::run(32)`). Start playback and change channel 1 to House
Organ, then Resonant Saw and Vocal Formants. Read SAVE at 6,130 ms.

```text
1520:12,1580:12^,1840:6,1900:e6:3,2070:6^,3000:e1:2,4030:e1:1,5750:9,6300:9^
```

| Standard image | Peak render (microseconds) | Silent halves | Discarded jobs |
| --- | ---: | ---: | ---: |
| Before | 2,244 | 0 | 0 |
| First byte-oriented decoder | 3,040 | 28 | 14 |
| Aligned word loads and direct calls | 2,303 | 0 | 0 |
| Before, +20% CPU1 cost | 2,691 | 0 | 0 |
| Aligned word loads and direct calls, +20% CPU1 cost | 2,763 | 0 | 0 |

The Hub replay peaked at 2,289 microseconds. The standard 9PM replay
below peaked at 2,591 microseconds with the extra 20% CPU1 cost. Both
had zero silent halves and zero discarded jobs. These are simulated
deadlines for those patches. Hardware timing and other racks may differ.
The Hub link leaves 1,120 bytes between stacks. The largest of the four
checked CPU1 routes is Guitar Poly at 9,960 of 12,288 bytes.

## Guitar on channel 1 during playback

At `c086e5816`, the 9PM lead evaluated pitch and four band gains for every
sample. Its full-length strings now use the same control intervals as Poly
in the compact firmware build. They still advance on every sample. Slides
and programmed bends still evaluate the controls every frame.

Both standard firmware images ran in the 240 MHz strict emulator
(`3e94cf0`, timed LCD, `Machine::run(32)`). Start the factory rack, press
PLAY, hold EDIT, turn PRESETS six clicks left to Guitar, and release EDIT.
The replay used `1520:12,1580:12^,1840:6,1900:e6:-6,2070:6^,4430:9`
and read the SAVE counters at 4,820 ms.

| CPU1 cost | Peak render (microseconds) | Silent halves | Discarded jobs |
| --- | ---: | ---: | ---: |
| Standard, original | 2,516 | 0 | 0 |
| Standard, interpolated | 2,130 | 0 | 0 |
| +20%, original | 3,233 | 14 | 7 |
| +20%, interpolated | 2,556 | 0 | 0 |

The stress run charged 1.2 times the CPU1 instruction and stall cycles,
carrying fractional cycles between charges. Only the original stressed
replay lit the red dot. All four runs reported zero CPU0 overruns.

A second stress test selected Guitar first, then started the pattern
from the opening A4. The replay used
`1840:6,1900:e6:-6,2070:6^,2300:12,2360:12^,10700:9`. At 11,100 ms,
after all four bars, peak render time fell from 3,137 to 2,706 microseconds,
silent halves from 75 to zero, and discarded jobs from 37 to zero.
These are emulator measurements. The physical FM-1 can see different
cache and DMA stalls.

In a separate host comparison with compact picks, both racks started
with Guitar on channel 1 and rendered 2,800 blocks of 128 frames at
44,118 Hz. The RMS difference relative to the original was -59.3 dB
on the Guitar source and -63.6 dB on each master channel. The second
303, 808, and 909 sources matched sample for sample.

## Firmware space and render headroom after per-voice drum gains

The baseline is `8b56d9e`. Both Firmware Hub images used prefix 338,
the firmware profile, default assets and the same pi32v2 toolchain.
The optimized package has SHA-256
`6bce37ed0500a64425f1f064ad9c1413096489e20d6811af38b40c62053a1ffd`.

| Linked resource | Baseline | Optimized |
| --- | ---: | ---: |
| Application | 439,564 B | 436,188 B |
| Upper-flash assets | 401,313 B | 400,221 B |
| Whole sectors free before writable pattern storage | 0 | 1 × 4,096 B |
| Gap between the CPU1 user stack top and CPU0 supervisor stack floor | 1,504 B | 3,776 B |

The Pump Panel plate saves 1,824 bytes of SRAM. The reverb computes the
storage its caller needs at the selected rate and room size. Each fixed input
diffuser keeps exactly the delay it plays. The display saves 300 bytes of
static cell storage by keeping the character and ink arrays separate.
Two labels now carry their finished pixels in flash, eliminating the full
9×15 font and its runtime text renderer. The factory samples are unchanged.

The 808 and 909 share the float-to-PCM conversion with the existing Q23
path. The usual in-range sample takes one ordered magnitude check.
The flat master EQ still updates its two filter histories, and the long
delay writes its companded history directly. The encoder produces the same
code for all 65,536 PCM16 inputs. Ordinary track edits borrow the current
and previous settings. The arpeggiator and LFO can still transform their
own copies. FM and wavetable voices check the sounding range once per span
and continue to check for releases within that range.

### Emulator timings

The strict 240 MHz dual-core emulator (`badaa01`) ran the portable DSP path
with timed LCD transfers and `Machine::run(32)`. CPU1 renders 128 frames per job.
Times below are microseconds, rounded to the nearest whole microsecond.
The minimum ready margin is the time between worker completion and the
refill interrupt, excluding the once-per-second worker stack scan.

| Rack and input | Median worker, before → after | Peak worker, before → after | Minimum ready margin, before → after |
| --- | ---: | ---: | ---: |
| Factory rack, playing | 1,360 → 1,335 | 2,045 → 1,977 | 538 → 588 |
| Two Pump Panel 303s, 808 at maximum kick decay, six-pad bursts every 250 ms with a separate open-hat retrigger | 1,612 → 1,531 | 2,360 → 2,256 | 88 → 198 |
| Same rack and keys, bursts every 112 ms | 1,626 → 1,541 | 2,359 → 2,254 | 34 → 188 |
| Two Pump Panel 303s and two 909s, after stop and restart | 1,386 → 1,350 | 2,260 → 2,175 | 323 → 397 |
| Factory rack, stopped | 551 → 585 | 675 → 700 | 1,857 → 1,855 |

Both builds had zero refill overruns, silent halves and discarded jobs in
all five replays. The physical board and USB capture timing remain unmeasured
for this pass. Both static Super Saw assignment routes pass the 12,288-byte
CPU1 stack budget, at 8,728 bytes for native DSP and 7,692 for portable DSP.

Factory playback (278,016 stereo frames) and the dual-909 replay (286,848)
matched the baseline byte for byte. The host control sweep also matched on
all 23 graph buses over 89,600 frames at 44,118 Hz, including patch swaps,
live notes, arp and LFO edits. Separate dry-stem, drum mix and sidechain
comparisons matched at 32, 44.1 and 48 kHz.

The pad scripts drove the emulated panel by wall clock. With 250 ms between
bursts, both images registered all 238 scheduled hits. Some landed in adjacent
DMA blocks across the two images. At 112 ms the baseline registered 399 of
525 strikes and the optimized image registered 397. The touch detector saw
two 16 ms open-hat releases on the baseline and a continuous hold on the
optimized image. The resulting two additional hits in the baseline affect
its PCM and workload. Holding that pad through those two gaps in the
baseline replay matched the accepted hits in every render job. All 379,392
stereo frames then matched byte for byte, with no alignment adjustment.
The baseline peak worker time and minimum ready margin were unchanged.

## What the failure was

The previously delivered `wavegraph-fm1-303-headroom-29f2abb.fwsc` can miss
audio deadlines in the strict emulator. The original package's SHA-256 is
`6b5cb861858225e3cf147817c0b9f8b687cea85d30bf1a73a71b2eb65900c375`.
Its native firmware emits complete zero-filled DMA halves during the failure;
the affected captures do not show PCM clipping. The upper-right indicator is
defined in `src/overload.rs`: amber means a recent deadline miss, and red means
repeated misses within one second. It is not a clipping meter.

A 128-frame block at 44,118 Hz lasts approximately 2.901 ms. Worker render time
alone is not the complete deadline test: CPU0's dispatch and refill work use
part of that interval. The firmware's minimum ready margin measures the actual
remaining time more directly.

## Changes in this repair

* The 303's OD is integrated into its existing output loop. It uses three
  one-pole states and one bounded smooth clip instead of seven states and two
  clips. The 64-sample drive/bypass ramps and exact settled OD=0 bypass remain.
  This is a calibrated musical approximation, not recovered TB-03 DSP.
* Unchanged track controls and unchanged quantized LFO offsets no longer rebuild
  control events. Sequencing, live events, modulation clocks and MIDI still
  advance every block. The previous-track snapshot is copied only on change.
* The pattern player is borrowed instead of copied out and back each block.
* CPU1 uses the existing settings revision to apply retained mixer, effects,
  pattern, chord and transport settings only when they change. Recovery,
  half-gain, cues, USB sessions, MIDI collection and metering remain per block.
* Sidechain compression processes the existing strip buffer in place. It no
  longer copies each second-slot input into 32-frame scratch spans or constructs
  four separate processing contexts for a 128-frame block. Its integer
  arithmetic, self-keying, external keying and bypass transition are unchanged.
* Five independent scalar caches retain the 303's glide, envelope-decay,
  attack, accent-drain and post-filter coupling coefficients. They add 40 bytes
  per voice and preserve the original calculation and rounding. Each relevant
  public parameter is checked at every span boundary. Dynamic ladder cutoff
  updates and the existing 2x ladder processing rate are unchanged.
* Cold instrument construction and released-voice tail handling have separate
  call frames. They no longer enlarge every active voice render frame.

Pump Panel remains preset 3. Its stored controls are now
`[18, 86, 36, 45, 120, 5, 92, 24]`: saw, 500 Hz cutoff, 86% resonance,
three-octave envelope, 450 ms decay, 92% accent and 67% OD. Channel saturation,
kick-keyed sidechain and the preset's gated Echo settings remain enabled.

## Matched emulator measurements

Both original and repaired firmware use the corrected strict emulator and
the same fixed 32-instruction stepping policy. The 7-second cases start
playback at 1.8 seconds; the Pump case selects preset 3 at 2.5 seconds.
Each case includes both 303 channels and the existing drum parts.

| Workload | Image | Worst worker render | Minimum ready margin | Silent DMA halves | Discarded blocks |
| --- | --- | ---: | ---: | ---: | ---: |
| Default presets, 7 s | Original | 2919.29 us | -164.00 us | 28 | 14 |
| Default presets, 7 s | Repaired | 2511.38 us | +160.42 us | 0 | 0 |
| Pump Panel, 7 s | Original | 2918.21 us | -163.04 us | 28 | 14 |
| Pump Panel, 7 s | Repaired | 2511.67 us | +160.13 us | 0 | 0 |
| Presets and live controls, 22 s | Repaired | 2541.79 us | +80.13 us | 0 | 0 |
| Transport, arp/latch and keys, 7 s | Repaired | 2448.21 us | +188.13 us | 0 | 0 |

The 22-second case exercises every preset, both 303 channels on Pump Panel,
waveform changes and live knob edits. Every accepted replay has zero firmware
DMA overruns, zero emulator clock ticks discarded, and no clipped, repeated or
unexpected zero DMA halves during the analyzed musical passage. The original
Pump capture contains a longest zero-filled gap of 1024 frames, about 23.2 ms.

Worst render time in the matched Pump case improves by approximately 13.9%.
This is a workload-specific render-time comparison, not a claim of a 13.9%
reduction in all CPU activity. The final stress case's 80 us reserve is modest.

The extracted final FWSC package also passes a separate coarse-slice Pump
replay: no silences/discards/overruns, 2441.29 us worst worker time and
178.79 us minimum ready margin. Different inter-core stepping policies can
change cache timing; this separate sensitivity result is not mixed into the
matched comparison above.

Strict mode uses measured instruction costs, a shared flash-cache model,
timed LCD traffic and both emulated cores. It reproduces the original fault,
but it is not a cycle-perfect hardware qualification. These tests establish
improvement under their specified workloads. Actual-device playback remains
the final timing confirmation, particularly with simultaneous USB traffic or
more demanding user patches.

## Six-voice TR-808

These matched runs compare the four-voice kit at `42b08fc` with the addition
of handclap and cowbell. They use the 240 MHz strict FM-1 emulator at
`badaa012`, timed LCD transfers and 32-instruction slices. The 122 BPM factory
rack starts at 2 s with 808 kick decay at 127. From 4.2 s, strike all six
white-key pads at velocity 112 every 112 ms and retrigger the open hat
66 ms later at velocity 96. The original kit responds to the first four
pads. Both images ran to 12.8 s with zero DMA overruns, silent halves or
discarded blocks.

| 303 presets | Worst worker, four voices | Worst worker, six voices | Minimum ready margin, four voices | Minimum ready margin, six voices |
| --- | ---: | ---: | ---: | ---: |
| Factory | 2,336 µs | 2,341 µs | 229 µs | 79 µs |
| Pump Panel on both | 2,337 µs | 2,373 µs | 184 µs | 61 µs |

The 128-frame DMA period is 2,901 µs. The ready margin measures how early
the job finished relative to the expected refill. The linked 808 state grows
from 236 to 340 bytes, including 40 bytes for the cowbell and 60 for the
handclap. The standalone application used for these emulator runs grew by
1,632 bytes and left one 4 KiB flash sector free.

The Firmware Hub build includes the USB updater. With pattern-save handling
in flash, its 437,512-byte application ends 472 bytes before the next flash
sector. The assets end 1,151 bytes before the first writable pattern copy.
The linker leaves 1,504 bytes between the CPU1 stack top and the CPU0
supervisor stack floor, against a 1,024-byte minimum.

## Validation and limits

The 303, effects and FM-1 suites pass 226 tests, along with formatting and
Clippy checks. The cache regression compares exact float samples and oscillator
wrap positions across 50,580 samples at three sample rates with direct parameter
edits, resonance modulation, accents, slides, release, reset and idle restart.
The track-control regression compares complete PCM, MIDI and ordered graph
events across presets and all instrument types.

The in-place compressor and cold-tail extraction produce byte-identical
7-second and 22-second emulator audio. Adding the coefficient and settings
caches also preserves all musical PCM from playback at 1.8 seconds onward,
including transport, arp/latch and physical-key changes. The runner's UART MIDI
injection does not reach this firmware's USB-MIDI input, so the replay does not
validate USB-MIDI ingress. Host graph tests separately cover MIDI event behavior.
Faster startup moves the identical boot
cue by one 128-frame block; it is the only difference in those full captures.

The native firmware builds and the actual installer simulation validates
layout, CRCs, exact app/assets installation, idempotent reinstallation and
preservation of unrelated flash sectors. The app is 466,492 bytes; assets are
396,611 bytes; installation ends at 0xd7000, leaving 36,864 whole-sector bytes.
The static SRAM-to-stack guard is 1,664 bytes against the unchanged 1,024-byte
linker requirement. Observed free worker stack increases from 1,676 bytes in
the original Pump replay to 3,288 bytes in the final stress replay. Stack and
flash capacity are separate from the audio timing margin.

The final FWSC SHA-256 is
`655af6194c2ff1ea02537683b2bbab8dc1ab6ddf327267db6fd5dbb774d88933`.
The reproduction bundle records the runner, scripts, emulator source/patch,
image hashes, native addresses and raw timing summaries. It also contains the
original Pump Panel demo's render harness and measurement notes.

## Candidates identified at the first checkpoint

1. **Specialize settled saturator spans.** `wavegraph-fx/src/insert.rs` computes
   soft and hard curves and blends them in the per-sample `Saturator::tick`
   path. Once ramps settle, a block path can select only the required curve,
   prepare fixed gains once, and omit unnecessary fully-dry/fully-wet blending.
   Default presets actually exercise this path. Preserve signed integer
   rounding and exact transition state; compare complete output samples.
2. **Continue measured code-locality work.** `Renderer::render_graph`,
   `Node::process` and `Track::direct_events` still contain large instrument or
   control dispatch bodies. PC and shared-cache profiles should identify cold
   reassignment/recovery arms to separate. Blanket inlining is not reliable:
   an earlier candidate reduced some average work but worsened deadline misses.
   SRAM capacity and register spills must be checked together with timing.
3. **Propagate proven silence and settled bypass.** The delay, 303 and drum
   voices already have useful idle paths; the reverb still runs its combs and
   diffusers on initially empty buffers. Track whether internal delay state is
   truly silent. Muting an output is insufficient because tails must evolve
   correctly before unmuting. A sub-PCM cutoff would be a deliberate behavior
   change, not automatically an exact optimization.
4. **Apply coefficient caching selectively elsewhere.** Repeated pitch, filter
   and modulation setup in other instruments may offer similar savings. Cache
   the smallest complete set of dependencies and preserve event boundaries.
   Avoid reducing dynamic filter update rates merely to save work.
5. **Measure fused native Q23 gain/mix kernels.** At this checkpoint CPU0 used
   `fm1_audio::mix::planar_q23` with native DSP enabled. PR #121 replaced that
   addition with a direct copy of CPU1's finished stereo buses. More opportunity may
   exist in channel send mixing and insert/master arithmetic. Preserve wide
   intermediate sums, signed rounding and final-only clipping; saturating each
   partial sum would change cancellation. Merely replacing the graph's generic
   backend would do little for this routing program, which is mostly node calls.

These are candidates for measurement, not promised speedups. Approximate
nonlinear tables, lower oversampling and altered filter topology have a larger
sound tradeoff and are not the next step while exact setup/copy/kernel savings
remain available.

## Follow-up: settled saturation and the ordinary ladder path

Two additional optimizations preserve the signal-processing calculations:

* `Saturator::process_in_place` runs the original scalar kernel through any
  blend/shape transition, then selects a settled soft, hard or interpolated
  curve. Fully wet output avoids redundant interpolation; settled bypass
  returns immediately. Fixed drive and output level are prepared once per
  span. The public `tick` and generic sample-offset `Process` implementation
  remain unchanged as independent references.
* The 303 ladder checks positive stage drive and finite reciprocal once per
  internal step, then runs the same four scaled nonlinear stages. Zero,
  negative and tiny raw-API drives retain their original arithmetic in a
  separate helper. `fast_tanh`, the feedback solve, filter coefficients and
  the two-times filter rate are unchanged.

### Matched results for this round

All runs use the same corrected strict emulator and fixed32 stepping as the
checkpoint. There are zero firmware silences, discards and service overruns,
and zero discarded emulator clock ticks, in each completed candidate run.

| Workload | Checkpoint worst worker | Follow-up worst worker | Checkpoint minimum ready margin | Follow-up minimum ready margin |
| --- | ---: | ---: | ---: | ---: |
| Default presets, 7 s | 2511.38 us | 2314.71 us | +160.42 us | +350.54 us |
| Pump Panel, 7 s | 2511.67 us | 2313.50 us | +160.13 us | +350.42 us |
| Presets and live controls, 22 s | 2541.79 us | 2421.25 us | +80.13 us | +178.92 us |

The settled saturator alone improved regular playback but left the limiting
12.518-second job essentially unchanged. The ladder specialization reduces
that same job from 2523.625 us in the saturator-only candidate to 2421.250 us.
This is why the final decision uses the stress-case margin as well as the
shorter playback tests.

Relative to the original failing firmware, matched Pump worst worker time
falls from 2918.21 to 2313.50 us, approximately 20.7%. Relative to the first
repair, the minimum measured stress reserve increases from 80.125 to
178.917 us. These remain workload-specific emulator measurements, not a
guarantee for arbitrary patches or physical hardware.

The extracted follow-up FWSC passes the separate large-slice Pump check:
2320.625 us worst worker, 318.333 us minimum ready margin, zero silence,
discard, overrun and dropped-emulator-tick counts, with no clipped, repeated
or unexpected zero DMA buffers.

### Sound and control timing verification

All 229 host tests pass: 32 in the 303, 40 in effects and 157 in FM-1. Clippy
for all three packages and all targets passes with warnings denied. The
saturator differential checks compare 1,839,056 sample positions against its
original scalar implementation, including interrupted ramps, every ramp
offset, arbitrary partitions, extreme controls and Q23 rails. The ladder
oracle compares 116,736 output samples and all five changed state values,
including raw bypass and reciprocal-overflow cases at three sample rates.

The complete default and Pump emulator WAVs are byte-identical to the first
repair. The long bank replay is not entirely identical: the faster worker
accepts the Acid Pluck recall one 128-frame block earlier. Read-only native
traces establish the same settings revision and identical insert-control
bytes at audio frame 485120 in the follow-up versus 485248 in the preceding
candidate. The difference persists through the Phaser and its shared-effect
tail; it is not evidence of changed filter arithmetic. No full-bank PCM
identity claim is made. USB-MIDI ingress remains outside the validated scope.

The target 303 renderer shrinks from 5602 to 5332 bytes; its local stack
reservation falls from 336 to 240 bytes, with the same register-save area.
The overall observed worker-stack minimum remains 3288 free bytes because
another call path sets that watermark. Static SRAM guard improves from
1664 to 1920 bytes. Native app size is 467532 bytes, assets are 396611 bytes,
installation ends at 0xd8000, and 32768 whole-sector bytes remain. The actual
installer simulation passes again.

Follow-up FWSC SHA-256:
`c64784b6cc34ed268cd406ea8f28880d8c3ac8053ca3b7edde269546662997de`.

### Checking the Super Saw comparison

A separate read-only experiment uses the first repair with the same Arp
display, stopped transport, all faders64, zero sends, all eight insert slots
empty, master effects off, no Slicer or Beat Flanger, and master900. RAM
inspection confirms sixteen active sustained Super Saw voices across four
instances, each at velocity121/127. The two-303 comparison has two open gates
at notes59/65 and retains their internal OD at50% and44.4%. Thus only external
effects are disabled; the 303 OD is included.

| Current-checkpoint workload | Worst worker | Minimum ready margin | Silence halves / discards | Settled median worker, 7–8.25 s |
| --- | ---: | ---: | ---: | ---: |
| Four Super Saw instances, sixteen notes | 2888.17 us | -136.54 us | 2 / 1 | 2619.67 us |
| Two 303 instances, internal OD on | 1739.79 us | +990.33 us | 0 / 0 | 1536.79 us |

The sixteen-voice case has one onset miss; it sustains the later held-note
interval without further misses. This does not reconstruct an earlier user
patch or prove a physical-device limit. That checkpoint also omits the
optional Super Saw `pi32v2-simd` feature. The useful finding is that two 303s
with OD are comfortably below this model's deadline when the rest of the
demo workload is removed. Voice counts alone do not explain whole-patch cost.

Super Saw uses seven integer ramps per note, linear filtering, a folded
halfband decimator and shared modulation for matching voice states. The 303
instead performs up to ten rational nonlinear evaluations per output sample
inside its oversampled ladder. This explains differing per-voice costs
without implying that OD itself must be expensive.

### Follow-up on the original profiling

The 303 now caches the base-cutoff logarithm, fixed pitch increment and oscillator
gain across spans. Repeated clamped cutoff targets reuse the pole coefficients;
resonance still updates the feedback. The voice tests force fresh calculations
through notes, slides, parameter edits and transport resets for comparison.

## Pump Panel stereo return

The 303 supplies clean and driven taps from one voice. The FM-1 mixes the
parallel bass at full rate and runs one shared stereo return at one eighth
of the audio rate. All strips feed the same tank so a second Pump Panel
instance adds no delay storage. The fixed-size plate uses 5,120 floats.
Both master channels share one dynamics detector and limiter gain.

The FM-1 uses `Tb303::with_compact_ladder()` for the stock 0.75 stage drive.
Its input and first-stage clippers share a static transfer curve. The other
three stages use the stock clipper's rational transfer function with the
fixed drive folded into its coefficients. All four filter states advance
twice per sample. The overdrive ramps controls over 64 frames.
An earlier comparison against the previous square-wave build measured a stereo
difference of −83.3 dB RMS on four bars of accented cutoff sweeps at 144 BPM.
It covered the isolated 303 and its returns including the tail.
Drum stems and phaser spans have sample-for-sample
tests against the original frame methods.

On preset recall the renderer converts the edited bass knobs and initializes
replacement inserts in their slots. Unchanged blocks reuse the retained
control revision. The scope only publishes new labels after a settings or
gain change. The echo and plate continue to ring when a channel leaves the
preset. Settled tail blocks can advance the echo and plate clocks without
running the input filters at audio rate.

### Preset switching on base `45ea84320`

Each pair below ran the previously delivered square firmware and the new
`fm1-audio/dsp` firmware in the strict emulator with 32-instruction stepping.
PLAY starts the four-track factory sequence. The bank replay sweeps the seven
presets with live controls. The rapid replay turns ALGORITHM through 32 single
detents, 135 ms apart, reversing direction after every eight. Two further runs
shift those detents against the same playing sequence.

| Replay | Duration | Previous minimum ready margin | New minimum ready margin | New worst worker |
| --- | ---: | ---: | ---: | ---: |
| Factory | 7 s | 369.2 µs | 592.4 µs | 2,125.5 µs |
| Pump Panel on channel 1 | 7 s | 69.7 µs | 292.8 µs | 2,423.8 µs |
| Pump Panel on both channels, with recalls | 8.2 s | 87.8 µs | 300.3 µs | 2,405.8 µs |
| Preset bank and live controls | 22 s | -12.2 µs | 199.2 µs | 2,460.8 µs |
| Rapid ALGORITHM reversals | 10 s | 14.7 µs | 227.3 µs | 2,472.5 µs |
| Reversals shifted by 43 ms | 10 s | -53.2 µs | 55.2 µs | 2,631.6 µs |
| Reversals shifted by 89 ms | 10 s | 0.0 µs | 195.4 µs | 2,506.0 µs |

Ready margin measures how early the completed job reached the scheduled
refill target. Each 128-frame half is about 2,901 µs. The old image produced
two silent halves and discarded one job on the 43 ms offset. All seven new-image
runs recorded zero silent replacements, discarded jobs, service overruns
and dropped emulator CPU1 ticks. Physical switch timing still requires
on-device observation. The linked stack gap is 3,552 bytes.

## Runtime-selected audio kernels

The FM-1 now chooses the block DSP implementation once at boot. Known hardware
uses the paired backend. The graph, sidechain mixer, stereo return and live
instrument assignment all use that choice. The same build runs in the browser
emulator with the portable backend. The [build notes](README.md#build-and-flash)
describe which hardware and loader identities select paired instructions.

### Workloads that previously ran short of headroom

| Playback case | Where SIMD fits |
| --- | --- |
| Two 303s and two 909s, especially Pump Panel on PLAY/STOP (#133) | The 909 already accumulates its active voices directly into the block. Two matching sidechain sources now use the same clipped Q23 sum as the graph's MIX instruction. This also covers paired 808 kicks, kits, organs and monosynths. Three or four sources accumulate at full width and clip once so opposite signs can cancel. |
| Polyphonic Super Saw and chord mode (#96) | The existing kernel advances and sums the seven ramps per note. Runtime selection reaches it for newly assigned instruments, including live swaps. Both paths feed the same high-pass filter and decimator. |
| Four-voice stereo Hoover (#130) | Clean strips carry a side signal to the stereo master. One paired saturating add now adds it on the left and subtracts it on the right. Across voices or independent chorus taps there is further parallelism. Within a voice the filter and delay history constrain the order. |
| Dual 303s with OD, Pump Panel, Beat FX and the full rack (#53, #119, #121) | The half-level stereo graph uses paired transfers and signed shifts. The four-strip fader and post-fader sends are candidates for a shared full-width multiply and accumulate. Each strip rounds before summation and the dry bus reserves three bits of headroom. The 2× 303 ladder, OD filters and compressor detector each carry state into the next sample. The reverb's four comb lines can run independently, with feedback preserved within each line. |
| Wavetable or sampler over busy drums | Independent voices or already-decoded samples can run in parallel. The organ accumulates its voices before its output gain. Table interpolation, per-voice envelopes, packed sample decoding and note/choke boundaries affect how much work can be batched. A useful benchmark includes the cost of gathering the inputs. |
| CPU0 refill, scope and panel latency (#53, #69, #113, #121) | CPU0 now writes eight finished stereo frames per loop in portable Rust. Both backends benefit. The separate smoothed MASTER gain in `fm1-audio` can potentially pair left and right at the same instantaneous gain. LCD transfers, control dispatch, and cold instrument setup have different costs from sample mixing. |

### Matched measurements

The table counts retired pi32v2 instructions from entry to return in each
linked dispatch-table function. The paired-instruction model uses the signed
two-lane saturated add from the existing Super Saw kernel. Half gain uses a
paired load and store with an arithmetic shift on each lane.

| Operation | Frames | Portable | Paired |
| --- | ---: | ---: | ---: |
| Two-source clipped Q23 sum | 128 | 907 | 552 |
| Stereo side return | 64 | 1,900 | 413 |
| Half-level Q23 gain | 128 | 1,548 | 292 |

The CPU0 interleave is a separate measurement. In the strict 240 MHz
emulator, the 128-frame loop went from 6.32 to 3.27 µs with a warm cache and
from 10.07 to 8.27 µs with a cold cache. The release build on base
`bfcedc9b7` copied the completed master even with `fm1-audio/dsp` enabled.

The target-code differential covered 1,002,294 sample words, all final Super
Saw oscillator phases, clipping limits, four-byte alignment, short and odd
spans, destination bounds and the board identity checks.

### Full playback replays

Each row gives CPU1 worker time in µs as **median / maximum**. The strict
240 MHz model used a timed LCD and 32-instruction slices on `fm1-emu`
`736aded65c8e2e9d652cf595fca248734483a877`. The same panel events ran for
9.2 seconds. The measured window was 7.55–9.20 seconds, covering 568 or 569
completed 128-frame blocks.
The two new columns use the same release binary. The model enabled the DSP
board identity after USB initialization to keep traffic off the USB bus in
all runs. The paired add uses the emulator's saturating-add timing model.

| Workload | Base `bfcedc9b7` | New portable | New paired |
| --- | ---: | ---: | ---: |
| 303 / 303 / 909 / 909, PLAY/STOP/PLAY | 1,388 / 2,265 | 1,393 / 2,268 | 1,396 / 2,266 |
| Same transport with two Pump Panel 303s | 1,576 / 2,471 | 1,573 / 2,463 | 1,572 / 2,462 |
| Live swap to Super Saw, three-note chord | 1,464 / 1,759 | 1,470 / 1,759 | 1,459 / 1,742 |
| Live swap to stereo Hoover, four notes | 1,388 / 1,735 | 1,389 / 1,814 | 1,378 / 1,726 |

Against the base, the paired backend lowered the Super Saw peak by 17 µs
and the Hoover peak by 10 µs. Portable Hoover's peak rose by 78 µs while
its median rose by 1 µs. The dual-909 paired sum reduced kernel instructions.
Across the whole replay its median rose by 8 µs and its peak differed from
the base by less than 1 µs. The Pump Panel preset in that build cleared both
inserts on each 303, so its replay never invoked a two-kick compressor key or any paired
adds. The common fader/send path would also reach this workload.

All three configurations produced identical stereo PCM across the 229,504
captured frames per replay, with zero dropped emulator CPU1 ticks. Separately,
the unmodified browser emulator ran the release binary and matched the base
byte for byte across the 72,832 captured stereo frames in each of the four
replays. Physical FM-1 render time and USB-loaded headroom remain unmeasured.

The app grew by 1,136 bytes to 493,948 bytes. The 400,055-byte asset bank
starts at physical `0x7d000` in both builds. Installation ends at `0xdf000`
with 4,096 bytes of whole-sector flash space available. The installer
simulation checked both package formats and the full application and asset
payloads.

## Pump Panel with two TR-909s on `982ce13e42`

Two TB-303s and two TR-909s played the factory sequence at 122 BPM in the
240 MHz FM-1 emulator. The replays selected Pump Panel on both bass channels,
cycled all seven bass presets through the panel controls, and restarted the
transport. Each row compares the same input schedule on both images.

| Replay | Live recalls | Silent blocks, base → revised | Peak worker time, base → revised | Smallest revised ready margin |
| --- | ---: | ---: | ---: | ---: |
| 53 s | 129 | 32 → 0 | 2,809 → 2,547 µs | 57 µs |
| 29.5 s, shifted transport | 51 | 16 → 0 | 2,770 → 2,488 µs | 100 µs |

Both images recorded zero CPU0 refill overruns. The revised ladder still
advances twice per sample and updates its cutoff coefficients every four
frames. Across 345,600 frames of accented square-wave slides at 95% resonance,
the RMS difference from the base 303 was 113 dB below the clean tap and 110 dB
below the driven tap, measured before the new channel saturator. The linked
application shrank from 419,876 to 419,072 bytes.

## Live 303 preset changes after #142

On `fd7a825c69`, changing both bass channels to Pump Panel in the factory
rack could miss two consecutive 128-frame audio deadlines. Another replay
missed two while switching one channel back to Harmony with two TR-909s
running. Both failures depended on where the edit fell against the pattern.
The following runs used the same panel inputs, 122 BPM and the 240 MHz
dual-core emulator with timed LCD transfers.

| Replay | Live recalls | Silent blocks, #142 → revised | Minimum ready margin, #142 → revised |
| --- | ---: | ---: | ---: |
| Factory rack, Pump Panel reversals | 62 | 2 → 0 | −76 → +205 µs |
| Two 909s, Pump Panel reversals | 75 | 2 → 0 | −108 → +162 µs |
| Two 909s, switches through Devil Drive | 33 | 0 → 0 | +7 → +164 µs |

The 53-second bank sweep also completed 129 live recalls with zero silent
blocks and 233 µs to spare. All four replays had zero CPU0 refill overruns.
The panel now accumulates track edits until the audio worker takes the next
job. Only the edited strips need their controls copied and applied. Saturator
ramps reuse the block's gains, and the saturator and stereo return mixer
execute from SRAM. Pump Panel's echo and plate run at 5.51 kHz, saving
22,452 bytes of delay storage. The 303 oscillator, ladder and centered bass
keep their existing rates. The linked application shrank from 419,072 to
418,816 bytes.

On the same two-bar channel 1 phrase with both 909s playing, the post-insert
strip measured −13.1 LUFS for Devil Drive and −14.5 LUFS for Pump Panel.
The full stereo mix measured −9.6 and −9.8 LUFS respectively at the same
faders and master gain.

## Pump Panel during USB recording on v0.1.2

The physical FM-1 showed 20 silent halves, 10 discarded jobs and zero CPU0
overruns, then 56, 28 and zero. The worst ordinary ready margin was −380 µs.
The instrument log was `XR60 T168360 W243 G2900 DSP`. CPU0 serviced that
interrupt in 243 µs, 2,900 µs after the previous one. The worker had missed
the first check of its completion mailbox.

CPU0 now gives a current job up to one quarter of a DMA period (725 µs from
refill entry) to arrive while the other half plays. The BSP still checks the
DMA half and the time remaining before writing. When recording, CPU0 stages
the pre-MASTER stereo audio, issues the next job, then publishes the remaining
127 frames to USB. The stereo interleave runs from SRAM. A closed FIFO costs
one frame probe.

The 7.85 s replay used the factory rack at 122 BPM, PLAY at 1.8 s and two
ALGORITHM detents on channel 1 at 2.5 s. The 240 MHz dual-core emulator
serviced stereo USB IN every millisecond. At its standard instruction costs
the released firmware stayed clean. Increasing CPU1 instruction and stall
costs by 20% brought the baseline peak worker time to 2,861 µs, close to the
board. This is a sensitivity test. The virtual WL82 completes its copies
immediately and does not model physical DMA bus contention.

| CPU1 cost | USB recording | Silent halves, baseline → patched | Discarded jobs, baseline → patched |
| --- | --- | ---: | ---: |
| +20% | Closed | 30 → 0 | 15 → 0 |
| +20% | Open | 62 → 0 | 31 → 0 |
| +23% | Open | 152 → 2 | 76 → 1 |

These pairs used a local rebuild of v0.1.2 and the patched build with the
same panel input. All six runs had zero CPU0 overruns. The patched recordings
had zero USB packet underruns. In the +20% recording, 263,389 consecutive
stereo frames across the switch matched the patched recording at standard
instruction costs sample for sample.

In a 29.5 s replay at +20%, playback started before the host opened capture
at 2.4 s. Two separate detents at 2.50 and 2.57 s selected Pump Panel. Silent
halves fell from 386 to zero and discards from 193 to zero. Both captures
delivered 27,098 packets with zero USB underruns.
