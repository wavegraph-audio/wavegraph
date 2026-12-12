Write a desktop `.wg` patch and look up its instruments and MIDI controls.

# A four-step bass line

Save this as `bass.wg`. It plays a square-wave 303 through both speakers at half gain.

```text
node acid tb303 ch=1 wave=square steps=38!,-,45,-
gain trim acid.out 64
output left trim.out
output right trim.out
```

Run `wavegraph --check bass.wg` to validate the wiring and the instrument
options. Run `wavegraph bass.wg` to hear it. In Rust, pass the source to
[`compile`](crate::compile), then pass the compiled patch and tempo to
[`check`](crate::check). The [language reference][language] covers
aliases, instance IDs, named connections, gains, mixes, and output selection.
Each host supplies its own node catalog.

# Musical track bindings

The [3389 rack](crate::RACK_3389) declares a track on each instrument node.
Its first bass line feeds the first strip. The 909 kick drives the strip's
compressor.

```text
node acid tb303 track=1 instance=tb303.1 strip=strip1 mix=mixer.a ch=1
connect tb303.1.out strip1.in
connect tr909.1.kick strip1.key
```

`track` is the musical track's one-based project ID. `instance` names the
instrument assigned to it. The number after the dot belongs to that
instrument kind, independent of the track and MIDI channel. Here `acid.out`
and `tb303.1.out` name the same outlet. Wiring by instance ID lets you
rename `acid` or reorder the nodes without changing any cables.

`strip` names the strip that receives clip insert automation, and `mix`
names the mixer's input for this track's fader and sends. Both targets
must be in the same patch as the voice. For a mixer declared with
`instance=mixer4.1`, `mix=mixer4.1.a` selects its first input.

Use ordinary WGL connections to wire the audio. Inserting a gain between
`tb303.1.out` and `strip1.in` preserves the clip's CC20 route to the Saturator.

Use `instance` alone to name a node for wiring. For a bound track, supply
all four options (`track`, `instance`, `strip`, and `mix`). Each bound track
has its own instrument instance, strip, and mixer input. Plain instrument
nodes and existing alias-based bank APIs are also supported. Use
[`Editor::track_binding`](crate::Editor::track_binding) to resolve a saved
track ID for the current graph, or
[`Editor::instrument_binding`](crate::Editor::instrument_binding) to look
up an instrument such as `tb303.1`. Pass a track ID to
[`Editor::load_track_303_preset`](crate::Editor::load_track_303_preset)
to recall the voice, strip settings, and mixer sends together.

# Instruments

| Node | Signal outputs | Constructor options |
| --- | --- | --- |
| `tb303` | `out` | `wave=saw\|square`, `cutoff` (62–8000 Hz), `resonance` (0–1), `env` (0–6 octaves), `decay` (0.05–2 s), `attack` (0–0.06 s), `accent` and `overdrive` (0–1), `muffler=off\|1\|2` |
| `tr808` | `out`, `kick` | `kick_tone`, `kick_decay`, `snare_tone` and `snappy` (0–127) |
| `tr909` | `out`, `kick` | `decay` (0–100) |

All three accept a looping `steps` pattern of up to 64 sixteenths. A comma
advances one step, `-` is a rest and `!` raises a note's velocity from 88 to
116. A 303 plays one MIDI note (0–127) per step with a 50% gate. Drum steps
can combine hits, such as `36+42` for kick and closed hat. Both kits accept
36 (kick), 38 (snare), 42 (closed hat) and 46 (open hat). The 909 also accepts
35 (kick), 40 (snare), 44 (closed hat), 39 (clap) and 51 (ride).

Set `ch=1` through `ch=16` to receive live MIDI. All nodes assigned to the
same channel receive its commands. For remote edits to a single instrument,
declare an `instance=` ID. Remote v2 preserves the scoped alias separately
and supports up to 80 bytes for that alias, including any enclosing patches.

| Instrument | MIDI CCs |
| --- | --- |
| `tb303` | 74 cutoff, 71 resonance, 12 envelope depth, 75 decay, 73 attack, 16 accent, 17 overdrive, 18 Muffler (0–42 Off, 43–84 position 1, 85–127 position 2), 104 tuning, 70 waveform, 102 slide |
| `tr808` | 74 kick tone, 75 kick decay, 71 snare tone, 16 snappy. CCs 20–25 set kick, snare, closed hat, open hat, clap and cowbell gain. |
| `tr909` | 16 kick tuning, 17 kick decay, 18 snare decay, 19 clap decay, and 75 all three decays. CCs 20–25 set kick, snare, clap, closed hat, open hat, and ride gain. |

The six drum gains act on ringing voices as well as new strikes. A value
of 0 mutes the voice, 64 is unity, and 127 adds nearly 6 dB.

The [effects reference](crate::guide::effects) covers `strip`, `mixer4`, `reverb`,
`delay` and `master`. The [3389 rack](crate::RACK_3389) shows how to use the
isolated 909 kick as a sidechain and mix two post-fader sends back into stereo.

[language]: https://docs.rs/wavegraph-compiler/latest/wavegraph_compiler/#language
