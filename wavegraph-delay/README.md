# wavegraph-delay

[![crates.io][crate-badge]][crate]
[![docs.rs][docs-badge]][docs]
[![Build status][ci-badge]][ci]
[![Project Chat][chat-image]][chat-link]

A delay line stores the last N frames of a signal. Its taps let several
consumers read that history at different ages before one write advances
the clock. Change what you write back and the same buffer can produce an
echo, disperse a transient, or sustain a note.

This crate uses safe Rust, `no_std`, caller-owned storage, and no dependencies.
Constructors return `None` for invalid storage or parameters. All processing
is per sample, independent of the host's block size.

## Read first, then write

For a line with N slots, age 1 is the last write and age N is the oldest.
A tap at zero reads the slot about to be overwritten, a full lap ago.
Use the input itself for the dry signal. A fractional tap at k + r needs
both ages k and k + 1, so reserve the extra slot. Ages above N saturate at N.

```rust
use wavegraph_delay::DelayLine;

let mut samples = [0_i16; 3];
let mut line = DelayLine::new(&mut samples).expect("three frames");
line.write(100);
line.write(200);
line.write(300);
assert_eq!(line.read(1), 300);
assert_eq!(line.read_frac(2.5), 150.0);
line.write(400);
assert_eq!(line.read(3), 200);
```

[`DelayLine`] stores any `Copy` sample. Fractional reads accept samples
convertible to `f32` and preserve their units. For logarithmic PCM, decode
the two taps separately before interpolating. Use
[`DelayLine::from_history`] to start with an existing waveform.

## Echo and diffusion

[`CombFilter`] returns echoes at multiples of the buffer length.
[`AllpassFilter`] adds a direct path whose interference with the echoes
preserves the magnitude response for a fixed integer delay.

```rust
use wavegraph_delay::{AllpassFilter, CombFilter};

let mut echo = [0.0; 2];
let mut smear = [0.0; 3];
let mut comb = CombFilter::new(&mut echo, 0.5).expect("stable feedback");
let mut diffuser = AllpassFilter::new(&mut smear, 0.5).expect("stable feedback");
let wet = [1.0, 0.0, 0.0, 0.0, 0.0, 0.0].map(|x| diffuser.tick(comb.tick(x)));
assert_eq!(wet, [0.0, 0.0, -0.5, 0.0, -0.25, 0.75]);
```

## Pluck a string

Use [`FixedKarplusStrong<N>`][fixed-string] to keep the delay storage
inside a movable voice. With the usual two-point average, a low-frequency
wave takes about N + 0.5 ticks to return. To play at 440 Hz, advance the
string by 440 x (N + 0.5) ticks per second.

[`FixedKarplusStrong::resample`] gives the string its own playback clock.
Pass frequency divided by sample rate to [`StringPitch::from_cycles`].
It bounds the rate once, so a single pitch can drive several strings.
[`ResampledString::sample`] reads between neighboring ticks while the
feedback filter runs at every whole tick. A bend changes how quickly the
stored vibration evolves. The same initial pluck rings through the pitch
change.

```rust
use wavegraph_delay::{FixedKarplusStrong, StringPitch};

let mut pick = [0.0; 96];
pick[..2].copy_from_slice(&[1.0, -1.0]);
let string = FixedKarplusStrong::pluck(&pick, 0.99).expect("stable string");
let mut voice = string.resample(1.0).expect("nominal tuning");
let low = StringPitch::from_cycles(440.0 / 48_000.0);
let high = StringPitch::from_cycles(880.0 / 48_000.0);
let a4: [f32; 128] = core::array::from_fn(|_| voice.sample(low));
let a5: [f32; 128] = core::array::from_fn(|_| voice.sample(high));
assert_eq!(a4[0], 1.0);
assert!(a5.iter().any(|&x| x != 0.0));
```

Use [`KarplusStrong`] for a borrowed buffer and fractional tuning.

At 44,100 Hz, a period of 200.5 samples gives 44,100 / 200.5 = 219.95 Hz,
close to A3. [`KarplusStrong`] stores 200 samples and remembers the preceding
sample separately. Averaging those two neighbors contributes the half sample.
A short pulse or a burst of noise supplies the attack.

```rust
use wavegraph_delay::KarplusStrong;

let mut storage = [0.0; 200];
let mut string = KarplusStrong::new(&mut storage, 200.5, 0.99).expect("A3");
let mut pick = [1.0, -1.0].into_iter();
string.pluck(|| pick.next().unwrap_or(0.0));
let block: [f32; 256] = core::array::from_fn(|_| string.tick(0.0));
assert_eq!(&block[..2], &[1.0, -1.0]);
assert_eq!(block[200], 0.495);
```

## Listen along a string

[`Waveguide`] keeps the two directions of travel separate. A fixed end
inverts a displacement wave. Two reflections restore the original sign.
Moving the pickup changes which harmonics you hear without retuning the string.

```rust
use wavegraph_delay::Waveguide;

let mut storage = [0.0; 200];
let mut guide = Waveguide::new(&mut storage).expect("100 frames each way");
guide.advance(1.0, 0.0); // Launch a pulse from the left.
let pickup: [f32; 200] = core::array::from_fn(|_| {
    let [left, right] = guide.arrivals();
    let sample = guide.pickup(25).expect("inside the string");
    guide.advance(-left, -right);
    sample
});
assert_eq!(pickup[24], 1.0);   // 25 steps from the launch.
assert_eq!(pickup[174], -1.0); // 100 to the right end and 75 back.
```

The plate in [wavegraph-303] uses the moving and fixed allpasses. The
echo in [wavegraph-fx] owns its crossfades, beat clock, and feedback limit.
An instrument can use the same storage operations with its own tuning.

[wavegraph-303]: https://github.com/wavegraph-audio/wavegraph/blob/main/instruments/wavegraph-303/src/reverb.rs
[wavegraph-fx]: https://github.com/wavegraph-audio/wavegraph/blob/main/wavegraph-fx/src/delay.rs

## Further reading

- Karplus and Strong, [Digital Synthesis of Plucked-String and Drum Timbres](https://users.soe.ucsc.edu/~karplus/papers/digitar.pdf#page=3),
  p. 44. The plucked-string algorithm explains why averaging two samples
  on each trip changes the pitch as well as the decay.
- Smith, [Physical Modeling Using Digital Waveguides](https://www.ee.columbia.edu/~dpwe/classes/e6820-2004-01/papers/Smith92-pmudw.pdf),
  "Traveling-Wave Solution". The two delay lines represent the two
  directions in which a disturbance can travel.
- Schroeder, [Natural Sounding Artificial Reverberation](https://aes.org/publications/elibrary/elibrary-page/?id=849),
  Fig. 2. The allpass section spreads an impulse over time without the
  regularly spaced peaks of a feedback comb.

## License

The Rust code is licensed under either of

- [Apache License, Version 2.0][apache]
- [MIT License][mit]

at your option.

### Contribution

Unless you explicitly state otherwise, you license any contribution you
intentionally submit for inclusion in this work (as defined in the Apache-2.0
license) under both licenses above, without additional terms or conditions.

[crate-badge]: https://img.shields.io/crates/v/wavegraph-delay?logo=rust
[crate]: https://crates.io/crates/wavegraph-delay
[docs-badge]: https://docs.rs/wavegraph-delay/badge.svg
[docs]: https://docs.rs/wavegraph-delay/
[ci-badge]: https://github.com/wavegraph-audio/wavegraph/actions/workflows/wavegraph-delay.yml/badge.svg?branch=main&event=push
[ci]: https://github.com/wavegraph-audio/wavegraph/actions/workflows/wavegraph-delay.yml
[chat-image]: https://img.shields.io/badge/discord-join_chat-blue.svg
[chat-link]: https://discord.gg/bq8NYQWzm5
[apache]: https://github.com/wavegraph-audio/wavegraph/blob/main/wavegraph-delay/LICENSE-APACHE
[mit]: https://github.com/wavegraph-audio/wavegraph/blob/main/wavegraph-delay/LICENSE-MIT
[fixed-string]: https://docs.rs/wavegraph-delay/latest/wavegraph_delay/struct.FixedKarplusStrong.html
