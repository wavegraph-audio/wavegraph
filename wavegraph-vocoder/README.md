# wavegraph-vocoder

[![crates.io][crate-badge]][crate]
[![docs.rs][docs-badge]][docs]
[![Build status][ci-badge]][ci]
[![Project Chat][chat-image]][chat-link]

Change the tempo of a stereo recording and transpose it independently.
This `no_std` crate works on stereo PCM16 without a heap. Each stream
owns its phase history and overlap. Streams processed in sequence can
share the same `Workspace` and FFT plan.

## Choose a window

| Import | FFT frames | Output frames per hop | History | Input frames from the cursor |
| --- | ---: | ---: | ---: | ---: |
| `wavegraph_vocoder` | 1,024 | 256 | 320 | 1,344 |
| `wavegraph_vocoder::long` | 2,048 | 512 | 640 | 2,688 |

Both profiles use the same `Rates` type. At 44.1 kHz the short window
needs about 30.5 ms of audio from the cursor. The long window doubles
that requirement and halves the spacing between frequency bins.
The first four hops build overlap. At equal sample rates this takes
about 23 ms or 46 ms of output time at 44.1 kHz.

## Process a buffered track

The caller owns the playhead. `Rates::new(tempo, semitones)` accepts
0.88x through 1.12x and integer shifts from -2 through +2 semitones.
Use zero semitones for key lock. The following example plays 8% faster
and raises the key by one semitone.

```rust
use wavegraph_vocoder::{HOP, INPUT_FRAMES, Input, MARGIN, PhaseVocoder, Rates, Software, Workspace};

let rates = Rates::new(1.08, 1).expect("supported tempo and key");
let mut stream = PhaseVocoder::new();
let mut scratch = Workspace::new();
let mut fft = Software::new();

// The first MARGIN frames are silence before the track. A streaming
// player can assemble each window directly from a decoded ring buffer.
let mut track = [[0_i16; 2]; INPUT_FRAMES + 8 * HOP];
track[MARGIN..].fill([1000, -1000]);
let mut cursor = 0_u64;
let mut output = [[0; 2]; HOP];

for _ in 0..6 {
    // The whole part selects the source frame. The low 16 bits keep
    // fractional progress across hops, including the four warmup hops.
    let frame = u32::try_from(cursor >> 16)?;
    let window = Input {
        pcm: track[usize::try_from(frame)?..].first_chunk().expect("buffered input"),
        frame,
        fraction: u16::try_from(cursor & 0xffff)?,
        rates,
    };
    if stream.process(&mut scratch, &mut fft, window)? {
        let written = stream.render(&mut output);
        assert_eq!(written, HOP);
    } else {
        // A DJ deck can play its dry path here and fade in on first_output().
        output.fill([0; 2]);
    }
    cursor += u64::from(rates.source_step()) * u64::try_from(HOP)?;
}
# Ok::<(), Box<dyn std::error::Error>>(())
```

Read each hop in one call or several. `render` returns the number of
frames written and leaves the rest of the destination untouched. A new
`process` replaces any unread frames. Call `reset` on a seek, a track
change, or a break in the source stream. Pad only at a known track
boundary. If the decoder falls behind, wait for actual samples or play
the dry signal while priming again.

## How the two clocks work

Let T be the requested tempo multiplier and P = 2^(semitones/12).
At equal sample rates, one output frame consumes T source frames.
The vocoder stretches those T frames into P intermediate frames.
The final filter reads at P frames per output frame, so transposing
a note leaves the transport speed unchanged.

The engine uses [Laroche and Dolson's identity phase locking](https://doi.org/10.1109/89.759041).
It locates peaks in the combined spectral power of both channels and
applies each peak's rotation to the surrounding bins on both sides of
the stereo image. Opposite-polarity signals still contribute to the
peak detector. The onset detector aligns sharp attacks across overlapping
windows. Dense percussion can still mask sustained tones.

## Bring your own hardware

`process` accepts any `wavegraph_fft::PackedRealFft<f32>` with the
profile's `BINS` slots. `Software` binds a radix-2 plan to a compile-time
table. To use another plan, bind it to its scratch with `PackedRealPlan`
or to a device with `ac791n::PackedRealEngine`. Both channels share the
same transform. If either direction fails, the stream discards its
overlap and returns the original FFT error.

Phase arithmetic is independent of the FFT. `process` and `process_with`
use `Libm`. Implement `PhaseMath` and call `process_with_math::<M, _>` to
override any of the three scalar operations. Both `process_with` and
`process_with_math` report completed stages to a timing callback.
Use `render` for the 64-tap fractional-delay filter or `render_with` for
a custom filter or sample format.

WaveGraph DJFM uses the short profile. It passes the exact Q16
transport and sample-rate steps to `Rates::from_q16`, alternates
decks every 128 DAC frames, and retains the FM-1's FFT, COPEX, and
stereo FIR. The portable crate has no dependency on the board.

## License

The Rust code is licensed under either of

- [Apache License, Version 2.0][apache]
- [MIT License][mit]

at your option.

### Contribution

Unless you explicitly state otherwise, you license any contribution you
intentionally submit for inclusion in this work (as defined in the Apache-2.0
license) under both licenses above, without additional terms or conditions.

[crate-badge]: https://img.shields.io/crates/v/wavegraph-vocoder?logo=rust
[crate]: https://crates.io/crates/wavegraph-vocoder
[docs-badge]: https://docs.rs/wavegraph-vocoder/badge.svg
[docs]: https://docs.rs/wavegraph-vocoder/
[ci-badge]: https://github.com/wavegraph-audio/wavegraph/actions/workflows/wavegraph-vocoder.yml/badge.svg?branch=main&event=push
[ci]: https://github.com/wavegraph-audio/wavegraph/actions/workflows/wavegraph-vocoder.yml
[chat-image]: https://img.shields.io/badge/discord-join_chat-blue.svg
[chat-link]: https://discord.gg/bq8NYQWzm5
[apache]: https://github.com/wavegraph-audio/wavegraph/blob/main/wavegraph-vocoder/LICENSE-APACHE
[mit]: https://github.com/wavegraph-audio/wavegraph/blob/main/wavegraph-vocoder/LICENSE-MIT
