# wavegraph-controller

[![crates.io][crate-badge]][crate]
[![docs.rs][docs-badge]][docs]
[![Build status][ci-badge]][ci]
[![Project Chat][chat-image]][chat-link]

Allocation-free protocols for external WaveGraph control surfaces. Controller
mappings consume complete MIDI messages and produce actions for the player.
The host opens MIDI ports, delivers actions and sends feedback from the
player's actual state. The default build uses `no_std` and requires no
allocator. The optional `midir` feature opens native desktop MIDI ports.

## Add a DJFM controller

Create one file per model in `wavegraph-controller/mappings/<brand>/<model>.toml`.
Start with [the Mix Ultra file](mappings/hercules/djcontrol-mix-ultra.toml),
replace the advertised names, and keep only the controls you can map.
Cargo discovers the files and compiles them into the firmware. There is
no registration list. Rebuild and flash DJFM after editing a mapping.

This example maps the left and right Play buttons and their lamps.
On MIDI channel 2, note 7 arrives as `91 07 7F` in hexadecimal. The same
address lights the left Play button when the player starts deck A.

```toml
ble_names = ["Example Controller"]
repair_leds = true

[notes]
play = { channels = [2, 3], note = 7, led = true }
```

- Give each BLE name once. DJFM compares the whole name, ignoring
  punctuation, spaces, and ASCII case. Give aliases in the same file.
- Use channels 1 through 16, left deck first. Note and CC numbers run
  from 0 through 127. Decimal and hexadecimal (`0x07`) both work.
- Under `[master]`, use one `channel` with `note` for `select` or `back`,
  or `cc` for `browse` or `crossfader`. Under `[cc]`, use a pair of
  `channels` and a single `cc`. Map only coarse values on 14-bit faders.
- Under `[notes]`, map shifted actions separately. Give `hot_cues` and
  `clear_cues` up to eight `notes` in the same physical order, and
  `fx_pads` up to four. Both MIDI release encodings work on either layer.
- Set `led = true` only for writable Play, Cue, Sync, hot cue, and FX pad
  lamps. Off sends velocity 0. The optional top-level `led_on` defaults
  to 127. Keep hardware mode lamps under the controller's control.
- Set `repair_leds = true` if a controller can miss a write. DJFM then
  resends one current lamp value after 40 ms of quiet. The default is
  false. Changes, reconnects, packet gaps, and selecting a pad bank
  still refresh the relevant lamps with repair disabled.

The current vocabulary assumes two decks with matching note and CC
numbers on distinct channels, seven-bit absolute controls, signed
seven-bit wheel and browser deltas, and the Mix Ultra's jog resolution
(248 ticks per turn). Other encodings need a decoder change first.

Run `cargo test --locked -p wavegraph-controller` from the workspace
root. The build rejects conflicting names and addresses. Verify the
controls, releases, and LEDs on both decks before reporting a model as
working.

## Monitor a Hercules over USB

From the workspace root, start the monitor with the controller plugged in or
unplugged. No music folder or audio device is needed.

```sh
cargo run --locked -p wavegraph-controller --features midir --example hercules-monitor
```

Switch on the **DJControl Mix Ultra** and connect it with a USB data cable.
Use one connection to the controller at a time. The monitor prints its port
name on connect and disconnect and keeps listening after it is unplugged.
While waiting, it lists the MIDI inputs macOS can see whenever that list changes.
Press Play and turn or touch either jog wheel. Each line contains the MIDI
timestamp in microseconds and all the message bytes in hexadecimal. Known
controls also get a label. For example, `[B2, 09, 7F]  Deck B jog ring -1`
is one backward tick on the right deck's outer ring. Ctrl-C exits.

## Hercules DJControl Mix Ultra

The player mapping covers the browser encoder, Load, Play, Cue, Shift+Cue,
both jog wheels, both tempo and channel-volume faders, and the crossfader.
The wheels report touch and release plus signed top and ring movement on
each Shift layer. Cue reports both button edges for momentary auditioning.
Shift+Play reports a separate Stutter press to retrigger the main cue.
The filter, three EQ knobs per deck, and all five faders report absolute
seven-bit positions. The mapping ignores the fine adjustments in paired
CCs and keeps Shift+High separate from the EQ. Crossfader 0 selects
deck A and 127 selects deck B. Each deck has independent Play and Cue LEDs.
The FX selector reports a press on deck note 0x11. Its lamp indicates
the hardware pad mode. Use the FX pads for software feedback.
Pass each `pad_mode_press` to `ButtonLights::refresh_pads` so the
bank receives fresh lamp values when it becomes visible, even if the
previous send succeeded while that bank was hidden. Use `fx_release`
to finish a hold gesture with either MIDI release encoding.
In HOT CUE mode, the eight pad presses select slots A–H and Shift+pad clears
the corresponding slot. Both layers report `Control::HotCueRelease` for the
same slot, so an audition can end even if Shift changed while the pad was
held. `mix_ultra::hot_cue_led` lights an occupied pad on
its deck’s performance-pad channel. The other pad modes have separate addresses.

### Bind buttons and drive their lamps

Build a fresh `mix_ultra::Buttons` from the player state on input and on
each feedback tick. Registration lights a button and accepts its presses.
Use `indicate` to show a value on a button that still works when dark.
The four FX pads share one selection per side. A held cue can release
even after its binding disappears.

```rust
use wavegraph_controller::{
    Control, Deck, buttons::Rate,
    mix_ultra::{ButtonLights, Buttons, FxPad, Input},
};

let mut buttons = Buttons::default();
let left = &mut buttons[Deck::A];
left.play.register().blink(Rate::Slow);
left.cue.register();
left.hot_cues[0].indicate(false);
left.fx = Some(FxPad::One);

assert_eq!(buttons.decode([0x91, 7, 127]),
           Some(Input::Control(Control::PlayPause(Deck::A))));
assert_eq!(buttons.decode([0x92, 7, 127]), None);
assert_eq!(buttons.decode([0x96, 0x22, 127]),
           Some(Input::FxPad(Deck::A, FxPad::Three)));

// Keep one sender for the connection. Here the link accepts four messages.
let mut lights = ButtonLights::default();
let ticks = 25; // 250 ms on the shared 100 Hz clock
assert_eq!(lights.apply(&buttons, ticks, 4, |_message| true), 4);
```

Return `false` from the callback if the MIDI output is full. Only accepted
messages enter the cache. Call `invalidate` after reconnecting to restore
all lamps, including dark pads. Each host chooses its own sending budget
and framing. The two- and four-hertz blink rates need only on/off messages.

### Route individual MIDI messages

A desktop or mobile MIDI callback can pass its message directly to
`mix_ultra::decode`. A USB-MIDI 1.0 host first unwraps the four-byte event
packets in a bulk transfer. Route by device and virtual cable before updating
the player. This example routes a deck A Play press and encodes the LED response.

```rust
use wavegraph_controller::{Control, Deck, mix_ultra, usb_midi};

let (cable, message) = usb_midi::decode([0x09, 0x91, 0x07, 0x7f]).unwrap();
assert_eq!(mix_ultra::decode(&message), Some(Control::PlayPause(Deck::A)));

// After playback starts, send this on the matching output cable.
let led = mix_ultra::play_led(Deck::A, true);
assert_eq!(usb_midi::encode(cable, led), Some([0x09, 0x91, 0x07, 0x7f]));
```

The FM-1 needs a BSP USB host driver to enumerate the controller and transfer
these packets. Its existing USB-MIDI device driver exposes the FM-1 to a computer.
See the [desktop app](https://github.com/wavegraph-audio/wavegraph/tree/main/wavegraph-dj) for the system MIDI adapter.

[crate-badge]: https://img.shields.io/crates/v/wavegraph-controller?logo=rust
[crate]: https://crates.io/crates/wavegraph-controller
[docs-badge]: https://docs.rs/wavegraph-controller/badge.svg
[docs]: https://docs.rs/wavegraph-controller/
[ci-badge]: https://github.com/wavegraph-audio/wavegraph/actions/workflows/wavegraph-controller.yml/badge.svg?branch=main&event=push
[ci]: https://github.com/wavegraph-audio/wavegraph/actions/workflows/wavegraph-controller.yml
[chat-image]: https://img.shields.io/badge/discord-join_chat-blue.svg
[chat-link]: https://discord.gg/bq8NYQWzm5
