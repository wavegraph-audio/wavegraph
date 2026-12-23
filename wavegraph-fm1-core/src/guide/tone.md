Play one note with [`examples/tone.rs`][source].

You can try the first two blocks with ordinary Rust. The same file also
builds a complete FM-1 app. It plays a sustained A4 in both channels,
so you can hear whether the oscillator keeps running between interrupts.

# Run the renderer on your computer

Start with a host Rust toolchain and a WaveGraph checkout. If you already
have the checkout, run just the last command from its root.

```sh
git clone https://github.com/wavegraph-audio/wavegraph.git
cd wavegraph
cargo run --locked -p wavegraph-fm1-core --example tone
```

Look for frames 0 and 128, a nonzero peak on each, and `stereo OK`.
This checks the samples in memory. It doesn't open a sound device or
simulate the other CPU. To hear the result, [build the firmware](#build-the-firmware).

# Where does the sound come from?

Open [`Tone::new` and `Tone::render`][source]. There are three pieces.

1. **A voice.** `SubtractiveVoice` owns oscillator phase, filter history, and an
   envelope. Tune it to [`FRAME_RATE`](fm1_audio::FRAME_RATE). The nominal
   24 MHz clock takes 544 ticks per sample frame. Passing both numbers
   preserves the ratio instead of rounding it to 44,100 Hz.
2. **A patch.** [`Program::decode`](wavegraph_dsp::bytecode::Program::decode)
   reads a tiny wiring diagram. In `[1, 1, 0, 0, 1]` the first byte is the
   version. The rest say to call object 0 with no signal inputs and one
   output. `bind_nodes` puts the voice in slot 0. Its output goes into
   bus 0, an array of samples. The note arrives as an event, so the
   oscillator needs no incoming signal cable.
3. **A renderer.** [`Render::render`](crate::Render::render) receives
   the absolute frame where a block begins. The event itself carries an
   offset within that block. At frame 0, send one `NoteOn` at offset 0.
   At frame 128, pass an empty event list. The same voice continues
   sounding. Sending another `NoteOn` every block would retrigger it.

The patch writes signed 24-bit samples. `I24::inner()` preserves their
scale in an `i32`. [`AudioBlock::write`](crate::AudioBlock::write) copies
the mono block to left and right. A stereo renderer can fill
[`OutputBlock`](crate::OutputBlock) directly.

# Build the firmware

Install the host packager with the ordinary Rust compiler. If you plan to
listen on your computer, install the [emulator][emu] with that compiler too.

```sh
cargo install --locked --no-default-features --version '=0.3.0' fm1-cli
cargo install --locked --git https://github.com/joakimeriksson/fm1-emu fm1-emu
```

Use the [firmware toolchain instructions][build] to install the patched
Rust and LLVM tools. In a separate shell, set these environment variables.

| Variable | What it should point to |
| --- | --- |
| `RUSTC` | The pi32v2 Rust compiler's `bin/rustc` |
| `PI32V2_BIN` | The patched LLVM directory containing `clang`, `llvm-ar`, and `ld.lld` |
| `PI32V2_TARGET` | `fm1/targets/pi32v2-none.json` in the build tools checkout |

From the WaveGraph root, run the following with the default target directory.

```sh
./wavegraph-fm1-core/build-tone.sh
```

This builds the `no_std` program, links the CPU1 startup code and stacks,
and packages the result in `target/pi32v2-none/firmware/examples/`.
Use `tone.fwsc` with [M-Flasher][flasher] for the board. The example
requests maximum digital MASTER gain and ignores the panel, so begin
with your external monitoring level low.

# Listen without a board

The batch emulator loads its image at `0x02000000`. The first byte of
`tone.bin` belongs at `0x02000120`, so prepend `0x120 = 288` zero bytes
to a separate image. From the checkout root, record half a second.

```sh
cd target/pi32v2-none/firmware/examples
head -c 288 /dev/zero > tone.xip.bin
cat tone.bin >> tone.xip.bin
fm1-emu --bin tone.xip.bin --entry 0x02000120 --ms 500 --wav tone.wav
```

Open `tone.wav`. Change `note: 69` to `note: 81` in the example, rebuild
from the checkout root, and regenerate the image and WAV. Twelve semitones
should raise the pitch one octave, from A4 to A5.

Next, [turn the example into your own app](crate::guide::project).

[source]: https://github.com/wavegraph-audio/wavegraph/blob/main/wavegraph-fm1-core/examples/tone.rs
[emu]: https://github.com/joakimeriksson/fm1-emu#on-your-computer
[build]: https://github.com/wavegraph-audio/wavegraph/blob/main/wavegraph-fm1/README.md#build-and-flash
[flasher]: https://github.com/jvitkauskas/m-flasher/blob/main/docs/usage.md
