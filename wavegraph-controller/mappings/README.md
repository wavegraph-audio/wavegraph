# DJFM controller mappings

Each Bluetooth LE MIDI controller has its own file here. DJFM selects
it by the name the controller advertises. The FM-1 handles audio and
keeps its USB port free for a music drive.

| Controller | Hardware status | What to try |
| --- | --- | --- |
| [Hercules DJControl Mix Ultra](hercules/djcontrol-mix-ultra.toml) | Tested except LOOP | Browser, Load, jog wheels, mixer, eight hot cues, FX pads, and LOOP pads |
| [Hercules DJControl Mix](hercules/djcontrol-mix.toml) | Untested | Four hot cues per deck, both layers of pad lamps, and the Filter/Bass switch |
| [Pioneer DJ DDJ-200](pioneer-dj/ddj-200.toml) | Untested | Eight hot cues per deck, three-band EQ, filter, and SHIFT + platter search |
| [AlphaTheta DDJ-FLX2](alphatheta/ddj-flx2.toml) | Untested | On each deck, press SHIFT + BEAT SYNC, then pad 1 for Hot Cue mode |

**Have one of these?** [Ask for test firmware or report results in #515](https://github.com/wavegraph-audio/wavegraph/issues/515).
Use the [hardware checklist](../../wavegraph-djfm/README.md#untested-controller-mappings)
to report what works. A partial report helps too.

## Add your controller

1. Record its exact Bluetooth name and find the manufacturer's MIDI
   chart. A MIDI monitor can also show the status, number, and value
   for each press, release, knob turn, and SHIFT combination. Check
   both decks. USB and Bluetooth messages can differ.
2. Create `wavegraph-controller/mappings/<brand>/<model>.toml` using
   lowercase names and hyphens. Copy a similar file or start with the
   example below. Link your chart in a comment and flag any estimates.
3. Start with Play and Cue. Omit controls you haven't identified. Cargo
   discovers the files and compiles them into DJFM during the build.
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
| `[notes]` | `play`, `cue`, `sync`, `load`, `touch`, `stutter`, `rewind`, `shift_touch`, `hot_cue_mode`, `loop_mode`, `fx_mode` | `channels`, `note` |
| `[notes]` | `hot_cues`, `clear_cues`, `loop_pads`, `fx_pads`, `fx_selectors`, `other_modes` | `channels`, `notes` |
| `[cc]` | `volume`, `filter`, `low`, `mid`, `high`, `tempo`, `ring`, `top`, `shift_ring`, `shift_top` | `channels`, `cc`, optional `aliases` |

- Bind SHIFT + Play to `stutter` and SHIFT + Cue to `rewind`. Give
  `hot_cues` and `clear_cues` up to eight notes in matching physical
  order. Use up to four `fx_pads` for the knob and two to four optional
  `fx_selectors` for independent effect selection. A Note Off or a
  zero-velocity Note On releases a held cue even if SHIFT changed.
- Give `loop_pads` one to eight notes in physical order. Bind the bank
  selector to `loop_mode` so the host repaints the active loop when the
  bank becomes visible. Leave the mode lamp under hardware control.
- Map just the coarse CC of a 14-bit fader. One number applies to both
  decks. A pair gives separate numbers, as in
  `filter = { channels = [7, 7], cc = [0x17, 0x18] }`. Use `aliases`
  for extra CCs with the same meaning on each deck, such as the DDJ
  rim bend with Vinyl off.
- Enable `led = true` for a writable `play`, `cue`, `sync`, `hot_cues`,
  `clear_cues`, `loop_pads`, `fx_pads`, or `fx_selectors` binding. The lamp
  follows that input address.
  Set it on both cue banks if the shifted pads need separate writes.
  Use `led_on = 126` inside a binding to override its velocity in the
  mapped recipe. Other recipes override just the pads. The limit is 54
  writable addresses across both decks.

## Set controller options

Put these keys before the first table. Only `ble_names` is required.

| Key | Default | Meaning |
| --- | --- | --- |
| `ble_names` | Required | List every advertised name. Matching ignores punctuation, spaces, and ASCII case. |
| `ble_unit_numbers` | `false` | Accept a numbered suffix from `_1` through `_16` as well. |
| `jog_encoding` | `"twos_complement"` | One step backward/forward sends 127/1. Use `"centered"` for 63/65 with rest at 64. |
| `jog_ticks_per_turn` | `248` | Sum the decoded steps over one full turn. Each message may contain several steps. |
| `reverse_tempo` | `false` | Enable when the fast end sends 127. |
| `led_on` | `127` | Default lit velocity, 1 through 127. |
| `led_method` | `"mapped"` | Pad recipe. Use `"mapped"` to keep each binding's velocity. Other choices are `"grouped_127"`, `"alternate_127"`, `"note_off_0"`, `"note_off_64"`, `"on_first"`, `"velocity_1"`, and `"velocity_126"`. |
| `led_gap_ms` | `0` | Zero sends bursts of up to four writes. Choose 10, 20, or 40 for single writes that many milliseconds apart. |
| `led_writes` | `"changes"` | Send changes only, repaint the affected bank with `"all_pads"`, or schedule a second write of each changed pad with `"repeat"` after 40 ms of quiet. |
| `led_dwell_ms` | `500` | Test pattern only. Use 0 for manual stepping, or 250, 500, or 1000 for automatic steps. |
| `repair_changed_pads` | `false` | Give recently changed pads first use of the idle repair budget. |
| `repair_interval_ms` | Off | Minimum quiet time before resending one lamp, in milliseconds (1 to 65535). DJFM rounds up to the next feedback poll. |

Replace the former `repair_leds = true` with `repair_interval_ms = 40`
to retain its cadence. Remove `repair_leds = false` entirely.
Changes, reconnects, packet gaps, and pad bank selection still update
the relevant lamps with repair disabled. Other protocols, such as a
required startup exchange or relative controls with another encoding,
need decoder or transport work. Please include a MIDI trace in #515.

## Check your file

From the repository root, run these checks with stable Rust.

```sh
cargo test --locked -p wavegraph-controller
cargo test --locked -p wavegraph-djfm
```

The build checks names, channels, addresses, pad counts, and lamp
settings. With the [FM-1 build environment](../../wavegraph-fm1/README.md#build-and-flash),
run `./wavegraph-djfm/build.sh` or `./wavegraph-djfm/build-browser.sh`
for USB playback and Bluetooth MIDI. This is the default player. There
is no separate controller image. The panel-only demo uses
`./wavegraph-djfm/build-demo.sh`. Rebuild after
each edit and flash the resulting firmware to the **FM-1**. Include
your model, firmware version, test results, and any missing controls
when you submit the file. Mark untested mappings as such.
