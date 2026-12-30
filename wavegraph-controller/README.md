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

DJFM discovers one TOML file per model under `mappings/<brand>/<model>.toml`.
See the [mapping directory and authoring guide](https://github.com/wavegraph-audio/wavegraph/blob/main/wavegraph-controller/mappings/README.md)
for a minimal example, supported controls, and hardware test steps.
The desktop MIDI monitor still looks for the Mix Ultra.

Run `./wavegraph-djfm/build.sh` or `./wavegraph-djfm/build-browser.sh`
from the workspace root for USB playback with Bluetooth MIDI controllers.
The panel-only demo uses `./wavegraph-djfm/build-demo.sh`. Controller
support ships with the player and needs no separate firmware.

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
Pass incoming messages to `Mapping::refresh_pad_press` so the
bank receives fresh lamp values when it becomes visible, even if the
previous send succeeded while that bank was hidden. Use `fx_release`
to finish a hold gesture with either MIDI release encoding.
In HOT CUE mode, the eight pad presses select slots A–H and Shift+pad clears
the corresponding slot. Both layers report `Control::HotCueRelease` for the
same slot, so an audition can end even if Shift changed while the pad was
held. `mix_ultra::hot_cue_led` lights an occupied pad on
its deck’s performance-pad channel. The other pad modes have separate addresses.
In LOOP mode, the eight unshifted pads use notes 0x10 through 0x17 on
channels 7 and 8. Pressing a pad selects a loop or toggles it off.
The loop bank lights only the active pad. SHIFT and BOUNCE LOOP are separate.

### Bind buttons and drive their lamps

Build a fresh `panel::Buttons` from the player state on input and on
each feedback tick. Registration lights a button and accepts its presses.
Use `indicate` to show a value on a button that still works when dark.
The top four FX pads share one knob assignment per side. Use
`Buttons::bind_fx_selectors` to register the bottom row independently.
Use `Buttons::bind_loop_pads` to register both loop banks, passing each
deck's active zero-based pad or `None`. When `Mapping::decode` returns
`None`, check `Mapping::fx_selector_press` and `Mapping::loop_pad_press`
for these optional banks. Use `Mapping::feedback` for the complete frame.
A held cue can release even after its binding
disappears. Resolve the mapping from the advertised name when connecting.
Leave unknown devices unbound. The `mix_ultra` re-exports, fixed-model
methods, and default mapping reference remain available to Mix Ultra clients.

```rust
use wavegraph_controller::{
    Control, Deck, Gesture, Mapping, buttons::Rate,
    panel::{ButtonLights, Buttons, FxPad, Input},
};

let mapping = Mapping::from_ble_name(b"DJControl Mix Ultra").unwrap();
let mut buttons = Buttons::default();
let left = &mut buttons[Deck::A];
left.play.register().blink(Rate::Slow);
left.cue.register();
left.hot_cues[0].indicate(false);
left.fx = Some(FxPad::One);
buttons.bind_loop_pads([Some(4), None]);

assert_eq!(mapping.decode(&buttons, [0x91, 7, 127]),
           Some(Gesture::Input(Input::Control(Control::PlayPause(Deck::A)))));
assert_eq!(mapping.decode(&buttons, [0x92, 7, 127]), None);
assert_eq!(mapping.decode(&buttons, [0x96, 0x22, 127]),
           Some(Gesture::Input(Input::FxPad(Deck::A, FxPad::Three))));
assert_eq!(mapping.loop_pad_press(&buttons, [0x97, 0x11, 127]),
           Some((Deck::B, 1)));

// Keep one sender for the connection. Here the link accepts four messages.
let mut lights = ButtonLights::default();
let ticks = 25; // 250 ms on the shared 100 Hz clock
let frame = mapping.feedback(&buttons, ticks);
assert!(frame.messages().contains(&[0x96, 0x14, 127]));
assert_eq!(frame.apply(&mut lights, 4, |_message| true), 4);
```

Return `false` from the callback if the MIDI output is full. Only accepted
messages enter the cache. Call `invalidate` after reconnecting to restore
all lamps, including dark pads. Each host chooses its own sending budget
and framing. Blinking at 1.25 Hz or 2.5 Hz requires only on/off messages.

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

## License

The Rust code is licensed under either of

- [Apache License, Version 2.0][apache]
- [MIT License][mit]

at your option.

### Contribution

Unless you explicitly state otherwise, you license any contribution you
intentionally submit for inclusion in this work (as defined in the Apache-2.0
license) under both licenses above, without additional terms or conditions.

[crate-badge]: https://img.shields.io/crates/v/wavegraph-controller?logo=rust
[crate]: https://crates.io/crates/wavegraph-controller
[docs-badge]: https://docs.rs/wavegraph-controller/badge.svg
[docs]: https://docs.rs/wavegraph-controller/
[ci-badge]: https://github.com/wavegraph-audio/wavegraph/actions/workflows/wavegraph-controller.yml/badge.svg?branch=main&event=push
[ci]: https://github.com/wavegraph-audio/wavegraph/actions/workflows/wavegraph-controller.yml
[chat-image]: https://img.shields.io/badge/discord-join_chat-blue.svg
[chat-link]: https://discord.gg/bq8NYQWzm5
[apache]: https://github.com/wavegraph-audio/wavegraph/blob/main/wavegraph-controller/LICENSE-APACHE
[mit]: https://github.com/wavegraph-audio/wavegraph/blob/main/wavegraph-controller/LICENSE-MIT
