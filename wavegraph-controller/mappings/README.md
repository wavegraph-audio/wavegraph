# DJ controller mappings

Each controller has one file here. DJFM selects it by the advertised
Bluetooth LE name and keeps the FM-1 USB port free for a music drive.
WaveGraph DJ and the [desktop monitor](../README.md#monitor-a-midi-controller)
use the system MIDI port name. Hardware status below refers to DJFM.
Desktop support for each binding depends on the [player controls](../../wavegraph-dj/README.md#midi-controllers).

| Controller | Hardware status | What to try |
| --- | --- | --- |
| [Hercules DJControl Mix Ultra](hercules/djcontrol-mix-ultra.toml) | Tested | Browser, Load, jog wheels, mixer, eight hot cues, and FX pads |
| [Hercules DJControl Mix](hercules/djcontrol-mix.toml) | Untested | Four hot cues per deck, both layers of pad lamps, and the Filter/Bass switch |
| [Pioneer DJ DDJ-200](pioneer-dj/ddj-200.toml) | Untested | Eight hot cues per deck, three-band EQ, filter, and SHIFT + platter search |
| [AlphaTheta DDJ-FLX2](alphatheta/ddj-flx2.toml) | Untested | On each deck, press SHIFT + BEAT SYNC, then pad 1 for Hot Cue mode |

**Have one of these?** [Ask for test firmware or report results in #515](https://github.com/wavegraph-audio/wavegraph/issues/515).
The [hardware checklist](../../wavegraph-djfm/README.md#untested-controller-mappings)
works without a USB drive. A partial report helps too.

## Add your controller

1. Record its Bluetooth and system MIDI names and find the manufacturer's MIDI
   chart. A MIDI monitor can also show the status, number, and value
   for each press, release, knob turn, and SHIFT combination. Check
   both decks. USB and Bluetooth messages can differ.
2. Create `wavegraph-controller/mappings/<brand>/<model>.toml` using
   lowercase names and hyphens. Copy a similar file or start with the
   example below. Link your chart in a comment and flag any estimates.
3. Start with Play and Cue. Omit controls you haven't identified. Cargo
   discovers the files and compiles them into both players during the build.
   Controllers that use the encodings below need only a TOML file.

```toml
ble_names = ["Example Controller", "Example Controller BLE"]

[notes]
play = { channels = [2, 3], note = 7, led = true }
cue  = { channels = [2, 3], note = 6, led = true }

[cc]
volume = { channels = [2, 3], cc = 0 }

[master]
crossfader = { channel = 1, cc = 0 }
```

For example, a left Play press of `91 07 7F` in hex means Note On,
channel 2, note 7, velocity 127. The low nibble of the status counts
from zero. Add one to get the channel in the file. Use channels 1 to
16, left deck first. Note and CC numbers run from 0 to 127. Decimal
and hex (`0x07`) both work.

## Choose controls

| Table | Keys | Fields |
| --- | --- | --- |
| `[master]` | `crossfader`, `browse` | `channel`, `cc` |
| `[master]` | `select`, `back` | `channel`, `note` |
| `[notes]` | `play`, `cue`, `sync`, `load`, `touch`, `stutter`, `rewind`, `shift_touch`, `hot_cue_mode`, `fx_mode` | `channels`, `note` |
| `[notes]` | `hot_cues`, `clear_cues`, `fx_pads`, `other_modes` | `channels`, `notes` |
| `[cc]` | `volume`, `filter`, `low`, `mid`, `high`, `tempo`, `ring`, `top`, `shift_ring`, `shift_top` | `channels`, `cc`, optional `aliases` |

- Bind SHIFT + Play to `stutter` and SHIFT + Cue to `rewind`. Give
  `hot_cues` and `clear_cues` up to eight notes in matching physical
  order. Use up to four `fx_pads`. A Note Off or a zero-velocity Note On
  releases a held cue even if SHIFT changed.
- Map just the coarse CC of a 14-bit fader. One number applies to both
  decks. A pair gives separate numbers, as in
  `filter = { channels = [7, 7], cc = [0x17, 0x18] }`. Use `aliases`
  for extra CCs with the same meaning on each deck, such as the DDJ
  rim bend with Vinyl off.
- Enable `led = true` for a writable `play`, `cue`, `sync`, `hot_cues`,
  `clear_cues`, or `fx_pads` binding. The lamp follows that input address.
  Set it on both cue banks if the shifted pads need separate writes.
  Use `led_on = 126` inside a binding to override its velocity. Off
  always sends 0. Leave mode lamps to the hardware. The limit is 30
  writable addresses across both decks.

## Set controller options

Put these keys before the first table. Give at least one device name.
System MIDI accepts every Bluetooth name, so only add extra spellings to
`midi_names`. For a wired-only device, omit `ble_names`.

| Key | Default | Meaning |
| --- | --- | --- |
| `ble_names` | `[]` | Bluetooth names. Matching ignores punctuation, spaces, and ASCII case. |
| `midi_names` | `[]` | Additional names visible only to desktop MIDI, such as a manufacturer-prefixed USB port. |
| `ble_unit_numbers` | `false` | Accept a numbered suffix from `_1` through `_16` on either transport. |
| `jog_encoding` | `"twos_complement"` | One step backward/forward sends 127/1. Use `"centered"` for 63/65 with rest at 64. |
| `jog_ticks_per_turn` | `248` | Sum the decoded steps over one full turn. Each message may contain several steps. |
| `reverse_tempo` | `false` | Enable when the fast end sends 127. |
| `led_on` | `127` | Default lit velocity, 1 through 127. |
| `repair_leds` | `false` | After 40 ms of quiet, resend one current lamp value to repair a missed write. |

Changes, reconnects, packet gaps, and pad bank selection still update
the relevant lamps with repair disabled. Other protocols, such as a
required startup exchange or relative controls with another encoding,
need decoder or transport work. Please include a MIDI trace in #515.

## Check your file

From the repository root, run these checks with stable Rust.

```sh
cargo test --locked -p wavegraph-controller
cargo test --locked -p wavegraph-djfm --features controller
cargo test --locked -p wavegraph-controller --features midir
```

The build checks names, channels, addresses, pad counts, and lamp
settings. For desktop, run the monitor and check the connected port,
packet bytes, decoded actions, and reconnection. Test the lamps in the
player with an occupied hot cue and an empty one.

With the [FM-1 build environment](../../wavegraph-fm1/README.md#build-and-flash),
run `./wavegraph-djfm/build-controller.sh` for the built-in records or
`./wavegraph-djfm/build-browser.sh` for USB playback. Rebuild after
each edit and flash the resulting firmware to the **FM-1**. Include
your model, firmware version, test results, and any missing controls
when you submit the file. Mark untested mappings as such.
