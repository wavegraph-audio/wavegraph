# wavegraph-303

[![crates.io][crate-badge]][crate]
[![docs.rs][docs-badge]][docs]
[![Build status][ci-badge]][ci]
[![Project Chat][chat-image]][chat-link]

A heap-free, `no_std` bass voice for WaveGraph, modeled on the Roland TB-303.

## Follow a note

**[Take Saw and Square's circuit tour][tour]** for a high level introduction to
the TB-303's circuitry where you can hear each stage beside its waveform and
follow the 303 from bass-guitar accompaniment to Chicago house.

Start at the oscillator and waveform switch (1) on Limor Fried's x0xb0x,
a DIY recreation of the TB-303. The diode ladder (2) filters the note,
and the accent circuit (3) sweeps its cutoff. The BA662A (4) sets the
note's level before the volume control and output mixer (5).

[<img src="images/tour-mainboard.svg" width="720" alt="Five numbered stops on the enlarged analog voice circuit, with the complete x0xb0x mainboard at left for orientation.">][board]

[Full mainboard schematic][board] · [I/O schematic][io] · [Editable mainboard CAD][cad] ·
[Original Roland circuit, p. 5][schematic]

### Oscillator and waveform switch

Pitch voltage sets the discharge current through C33. On a slide, C35
lets pitch approach the next note gradually. Q28 buffers the resulting
sawtooth. Q8 shapes a pulse from the same ramp. The switch feeds one of
them through R62 and C17 to Q12. WaveGraph derives both from a single
phase accumulator. [Pitch and slide circuit][pitch] · [Oscillator math][oscillator]

![Q28 feeds the saw contact directly and the pulse contact through Q8. The common contact feeds R62, C17, and the filter.][waveform]

### Diode ladder and resonance

Four capacitors bridge the two rails. Increasing the bias current lets
them charge faster and raises cutoff. Resonance returns some of the
filtered signal to Q12. Tadao Kikumoto's team limited that feedback so
the stock filter could ring strongly without sustaining a tone on its
own. WaveGraph places four digital poles from the coupled ladder's
response. [Kikumoto's design account][kikumoto] · [Pole frequencies][poles] ·
[Feedback, ringing, and model limits][ringing]

![Q12 drives the ladder. C18 is 18 nF, and C19, C24, and C26 are 33 nF each. The output is the voltage across C26.][ladder]

![Filter output for saw and square at 25% and 100% resonance. The short burst after each waveform edge rings longer at full resonance.][scope]

These traces show the same 30 ms of the third accented C2 in each take,
before the VCA, on a common amplitude scale. The saw resets once per
cycle. The square excites the filter twice, once at each edge.
[Hear these settings][listen-resonance] · [Scope tap points and units][recipe]

### Accent and cutoff

The resonance knob has a second section. At high resonance its wiper
picks up the charge on C13 and feeds the cutoff summing node at Q10
through R72. A closely spaced accent can arrive before C13 drains. The
model preserves that state between gates, so successive accents can sweep
higher at a constant pitch. [Circuit timing and three-note experiment][envelopes]

![Two sections share one shaft. One controls audio feedback. The other connects the accent pulse and C13 to filter cutoff.][accent]

### Filter pickup and BA662A

Q21 senses the voltage across C26. Q19 buffers its output. Audio from
C14 and the resonance wiper meets at the BA662A input. A separate control
current sets the chip's transconductance. The renderer scales the filtered
sample by the amplitude envelope, accent gain, and a fixed 0.265 trim.
[Filter pickup and gain][vca] · [Inside the BA662A and its factory grades][ota]

![Q21 and Q19 drive the two paths to the BA662A audio input. Gate and accent supply gain-control current. Pin 8 feeds C38 and the volume control.][pickup]

| The BA662A on an x0xb0x board | Inside the package |
| --- | --- |
| [![David A. Riggs's photo of the BA662A on his x0xb0x][vca-photo]][vca-photo] | [![The control-current mirror feeds a differential pair. The board converts its output current to a voltage for the chip's buffer.][ota-diagram]][ota-diagram] |

### Volume, mixer, and output

VR8 feeds the Q34/Q33 mixer, where external MIX IN joins the synth. R161
and C56 carry the mixed signal to the line jack. The headphone amplifier
takes a separate feed. WaveGraph hands the voice to the host and offers
a post-VCA [Muffler][muffler] and [overdrive][drive]. The clean tap is
after the Muffler and before overdrive. [Output math and tap locations][output] ·
[I/O, power reference, and headphone circuits][io-detail]

![VR8 and MIX IN feed the same summing node. Q33 drives the line output through R161 and C56 to J7, with a parallel feed to the headphone amplifier.][mixer]

### Follow the wiring in WGL

The three patches in [tb303.wg](tb303.wg) follow the same note through
the digital model. A build script compiles the connections into Rust.

* `Tb303Contours` sends the filter decay to the accent circuit. C13's
  charge sweeps the cutoff while a separate smoothed gain boosts the
  VCA. When the VCA falls silent, the contours can keep running alone.
* `Tb303Voice` connects glide, oscillator, filter drive, diode ladder,
  bass compensation, AC coupling, and VCA in one sample loop. Cutoff
  updates every fourth frame. Each frame holds the oscillator sample
  through two ladder ticks so the first tick feeds back into the second.
* `Tb303Output` takes the clean signal after the Muffler. The same sample
  feeds the overdrive. Both paths apply the outlet gain last.

## Play and control the model

[Play a timed Rust patch][instrument], [render the tour recordings][recipe],
or explore the [factory sounds][presets], [automation][performance],
[faceplate controls][ui], [TB-03 MIDI mapping][tb03], and [stereo plate
reverb][reverb]. Local rustdoc is available with
`cargo doc -p wavegraph-303 --all-features --open`.

## Credits and license

Tadao Kikumoto led Roland's TB-303 project. In his account of its
development he credits Hisanori Matsuoka with the computer program and
Yoshiro O-e with the sound generator. [Kikumoto's development notes][team]

The board drawings follow [Limor Fried's x0xb0x design][x0x-schematic]
under its [MIT design-file license][x0x-license]. The chip drawing follows
[Open Music Labs' electrical reconstruction][ota-source]. David A. Riggs's
[BA662A photograph][vca-source] is [CC BY-SA 2.0][vca-license].

The bass voice and plate reverb are adapted from [CHOMPI x0x][upstream-dsp].
The Rust code is distributed under the [MIT License][license].
WaveGraph develops this crate without affiliation with, sponsorship by,
or endorsement from Roland Corporation.

[tour]: https://wavegraph.org/303/
[listen-resonance]: https://wavegraph.org/303/#resonance
[board]: images/x0xb0x-mainboard.svg
[io]: images/x0xb0x-ioboard.svg
[pitch]: images/tour-pitch.svg
[waveform]: images/x0xb0x-waveform-selection.svg
[ladder]: images/x0xb0x-diode-ladder.svg
[scope]: images/tour-resonance.svg
[accent]: images/x0xb0x-accent-sweep.svg
[pickup]: images/x0xb0x-filter-to-vca.svg
[mixer]: images/x0xb0x-mix-output.svg
[io-detail]: images/tour-io.svg
[kikumoto]: https://futuremusic.com/2022/11/revisiting-the-roland-tb-303-origin-story/
[team]: https://rc-808.com/episodes-of-the-mid-o-series/
[ringing]: https://wavegraph.org/303/rustdoc/wavegraph_303/struct.VoiceParams.html#why-the-stock-filter-rings
[recipe]: https://wavegraph.org/303/rustdoc/wavegraph_303/#reading-the-saw-and-square-scopes
[poles]: https://wavegraph.org/303/rustdoc/wavegraph_303/struct.VoiceParams.html#from-the-schematic-to-four-poles
[cad]: https://github.com/x0xb0x/x0xb0x.github.io/blob/1910f746d2d8758f2651596b00c08f76c847c926/assets/media/x0xb0x/mainboard.sch
[ota-diagram]: images/BA662A-ota.svg
[ota]: https://wavegraph.org/303/rustdoc/wavegraph_303/struct.VoiceParams.html#inside-the-ba662a
[ota-source]: https://www.openmusiclabs.com/wiki/x0xb0x/#ba662-internal-wiring
[output]: https://wavegraph.org/303/rustdoc/wavegraph_303/struct.Tb303.html#from-the-volume-control-to-the-output
[oscillator]: https://wavegraph.org/303/rustdoc/wavegraph_303/struct.VoiceParams.html#oscillator-and-glide
[envelopes]: https://wavegraph.org/303/rustdoc/wavegraph_303/envelopes/index.html#why-repeated-accents-squelch-harder
[vca]: https://wavegraph.org/303/rustdoc/wavegraph_303/struct.VoiceParams.html#from-the-filter-to-the-vca
[muffler]: https://wavegraph.org/303/rustdoc/wavegraph_303/enum.Muffler.html
[drive]: https://wavegraph.org/303/rustdoc/wavegraph_303/struct.Tb303.html#method.overdrive
[reverb]: https://wavegraph.org/303/rustdoc/wavegraph_303/reverb/
[instrument]: https://wavegraph.org/303/rustdoc/wavegraph_303/struct.Tb303.html#playing-a-timed-patch
[presets]: https://wavegraph.org/303/rustdoc/wavegraph_303/presets/
[performance]: https://wavegraph.org/303/rustdoc/wavegraph_303/struct.Performance.html
[ui]: https://wavegraph.org/303/rustdoc/wavegraph_303/ui/
[tb03]: https://wavegraph.org/303/rustdoc/wavegraph_303/tb03/
[schematic]: https://www.synfo.nl/servicemanuals/Roland/ROLAND_TB-303_SERVICE_NOTES.pdf#page=5
[x0x-schematic]: https://github.com/x0xb0x/x0xb0x.github.io/blob/1910f746d2d8758f2651596b00c08f76c847c926/assets/media/x0xb0x/mainboard_beta.png
[x0x-license]: https://github.com/x0xb0x/x0xb0x.github.io/blob/1910f746d2d8758f2651596b00c08f76c847c926/pages/ladyada.net/make/x0xb0x/download.html#L78-L113
[vca-photo]: images/BA662A-x0xb0x.jpg
[vca-source]: https://www.flickr.com/photos/driggs/29857255/
[vca-license]: https://creativecommons.org/licenses/by-sa/2.0/
[upstream-dsp]: https://github.com/theotherson/chompi-x0x/tree/40ec807728d4f5fbc9324d1bf41f76fb75f58854/code/src/x0x
[license]: https://github.com/wavegraph-audio/wavegraph/blob/main/instruments/wavegraph-303/LICENSE
[crate-badge]: https://img.shields.io/crates/v/wavegraph-303?logo=rust
[crate]: https://crates.io/crates/wavegraph-303
[docs-badge]: https://docs.rs/wavegraph-303/badge.svg
[docs]: https://docs.rs/wavegraph-303/
[ci-badge]: https://github.com/wavegraph-audio/wavegraph/actions/workflows/wavegraph-303.yml/badge.svg?branch=main&event=push
[ci]: https://github.com/wavegraph-audio/wavegraph/actions/workflows/wavegraph-303.yml
[chat-image]: https://img.shields.io/badge/discord-join_chat-blue.svg
[chat-link]: https://discord.gg/bq8NYQWzm5
