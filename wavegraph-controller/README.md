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

## Add a controller

[WaveGraph DJ](../wavegraph-dj/README.md#midi-controllers) and
[DJFM](../wavegraph-djfm/README.md#bluetooth-le-midi-controllers) share one
TOML file per model in `mappings/<brand>/<model>.toml`. The
[mapping guide](mappings/README.md) lists the available models, hardware
status, supported controls, and steps for adding and testing a definition.

## Monitor a MIDI controller

From the workspace root, start the monitor before or after connecting your
controller. No music folder or audio device is needed.

```sh
cargo run --locked -p wavegraph-controller --features midir --example controller-monitor
```

Connect one supported controller to the system MIDI service. Use a USB
data cable or a Bluetooth MIDI connection. While waiting, the monitor
lists visible inputs whenever the list changes. If multiple supported
inputs are present, disconnect the others, including duplicate connections
to the same device. The monitor prints port changes and keeps listening
after a disconnect.

Press Play and move a jog wheel. Each line shows the timestamp in
microseconds, the complete message in hex, and a label for recognized
controls. For example, on a DDJ-200, `[B0, 21, 3F]  Deck A jog ring -1`
means one backward tick on the left rim. Ctrl-C exits.

## Use a mapping

With the `midir` feature, `host::ControllerInput` passes the selected
`Mapping` to your packet handler. Use `host::scan_controller_ports`
to find a unique output with the same `ControllerId` as the open input.
On a BLE host, call `Mapping::from_ble_name` with the advertised name.
Leave unknown devices unbound.

Build `Buttons` from the same player state on input and on each feedback
tick. Registration enables a button and lights it. Use `indicate` for
buttons that work even when dark, such as empty hot cues. Releases
still reach the player after the binding disappears.

```rust
use wavegraph_controller::{
    ButtonLights, Buttons, Control, Deck, Gesture, Input, Mapping, buttons::Rate,
};

// Example packets from the DDJ-200 definition.
let mapping = Mapping::from_ble_name(b"DDJ-200_2").unwrap();
let mut buttons = Buttons::default();
buttons[Deck::A].play.register().blink(Rate::Slow);
buttons[Deck::A].hot_cues[0].indicate(false);

assert_eq!(mapping.decode(&buttons, [0x90, 11, 127]),
           Some(Gesture::Input(Input::Control(Control::PlayPause(Deck::A)))));
assert_eq!(mapping.decode(&buttons, [0x91, 11, 127]), None);

// Keep this cache for the connection. The link accepts four messages.
let mut lights = ButtonLights::default();
let ticks = 25; // 250 ms on the 100 Hz clock
assert_eq!(lights.update(mapping, &buttons, ticks, 4, |_message| true), 4);
```

Return `false` when the output is full. Only accepted messages enter
the cache. Invalidate it after reconnecting or losing packets, including
when switching controllers. Pass each `Mapping::pad_mode_press` result to
`Mapping::refresh_pads` to repaint banks that may have ignored writes
while hidden. `ButtonLights::update` also revisits unchanged lamps when
the file enables `repair_leds`. For a snapshot without automatic repairs,
use `Mapping::feedback` and `Feedback::apply`.

## Route individual MIDI messages

For simple player controls without a button layout, use
`Mapping::decode_control`. Use `Mapping::decode` for additional gestures
such as SYNC, the browser buttons, and FX pads. A USB-MIDI 1.0 host
first unwraps event packets and routes by device and cable.

```rust
use wavegraph_controller::{Buttons, Control, Deck, Mapping, usb_midi};

let mapping = Mapping::from_ble_name(b"DDJ-200").unwrap();
let (cable, message) = usb_midi::decode([0x09, 0x90, 11, 127]).unwrap();
assert_eq!(mapping.decode_control(&message), Some(Control::PlayPause(Deck::A)));

// After playback starts, frame the mapped messages for that cable.
let mut buttons = Buttons::default();
buttons[Deck::A].play.indicate(true);
let feedback = mapping.feedback(&buttons, 0);
let lit = feedback.messages().iter().find(|m| m[2] != 0).unwrap();
assert_eq!(usb_midi::encode(cable, *lit), Some([0x09, 0x90, 11, 127]));
```

DJFM uses Bluetooth MIDI for controllers and leaves the FM-1 USB port
available for a music drive. The `mix_ultra` module retains the original
single-model API for existing callers.


[crate-badge]: https://img.shields.io/crates/v/wavegraph-controller?logo=rust
[crate]: https://crates.io/crates/wavegraph-controller
[docs-badge]: https://docs.rs/wavegraph-controller/badge.svg
[docs]: https://docs.rs/wavegraph-controller/
[ci-badge]: https://github.com/wavegraph-audio/wavegraph/actions/workflows/wavegraph-controller.yml/badge.svg?branch=main&event=push
[ci]: https://github.com/wavegraph-audio/wavegraph/actions/workflows/wavegraph-controller.yml
[chat-image]: https://img.shields.io/badge/discord-join_chat-blue.svg
[chat-link]: https://discord.gg/bq8NYQWzm5
