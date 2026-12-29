# WaveGraph DJFM for Firmware Hub

Back up the FM-1 before switching firmware. DJFM cannot read another
instrument's projects. Use the USB-enabled black FM-1 (chip ID `0x6f01`).
The library drive stays read-only. Supported controllers use Bluetooth LE MIDI.

Each track loads with key lock on at zero semitones. In MIX, turn
PRESETS to focus a deck and tap EDIT to toggle its lock.

To keep pending hot cues, stop both decks, release the controls, and
close the browser. DJFM saves after about three seconds of quiet output.
You can also press SAVE. Wait for SAVE to go dark before switching
firmware. If it blinks, press SAVE to retry. An update discards unsaved
edits.

To change firmware, disconnect the entire powered OTG adapter and plug
the FM-1 directly into a trusted computer. The drive box stays unchecked
while MIDI is connected. Any MIDI client on that computer can start a
firmware install. This stops playback and Bluetooth. Leave power and
USB connected until the update finishes. A failed first-stage handoff
restarts DJFM. Switching back to a drive without starting an update
opens a fresh library.

The Felucca loader is MPL-2.0. Its source is the
[pinned BSP](https://github.com/hugelton/felucca-bsp/tree/1469240242ff4bd7a5d8b0fe4ea910cb3c894daa)
with the [fm1-cli loader patch](https://github.com/fm1-rust/fm1-rust/blob/0fd47d4b52fc321c1f24f2f5b61f05853111c3d0/fm1-cli/src/package/hub/loader.patch).
The release includes LICENSE-MPL, NOTICE, and LICENSE-APACHE.
