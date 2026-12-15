//! One pick seeds four strings. The stored history carries phase and
//! brightness through pitch changes. The resampling clock only decides
//! how fast to advance that history.
//!
//! See Karplus and Strong, [Digital Synthesis of Plucked-String and Drum
//! Timbres](https://users.soe.ucsc.edu/~karplus/papers/digitar.pdf#page=3),
//! "Plucked-String Algorithm", p. 44. The grouped partials, envelope,
//! and moving read clock here are additions.
#![allow(
    clippy::cast_precision_loss,
    clippy::arithmetic_side_effects,
    reason = "Ring lengths, bounded envelope ages, and rates are all below 2^24."
)]

use crate::{Bend, Params, Tone};
use wavegraph_delay::FixedKarplusStrong;
use wavegraph_polysynth::VoiceState;

// Both representations describe H harmonics over the same N string ticks.
struct Cycle<const N: usize, const H: usize>(
    #[cfg(feature = "compact")] [[f32; 3]; H],
    #[cfg(not(feature = "compact"))] [f32; N],
);

struct Pick {
    root: Cycle<110, 1>,
    body: Cycle<188, 3>,
    edge: Cycle<224, 3>,
    air: Cycle<224, 6>,
}

include!(concat!(env!("OUT_DIR"), "/picks.rs"));

/// Fit the clock of each group to its harmonic spacing. For example,
/// at about 441 Hz the sixth partial sits near 2656 Hz, so its clock
/// ratio is 2656 / (6 * 441), or roughly 1.0035. These deliberately
/// small offsets give the metallic sound a slowly moving overtone mix.
fn recipe(tone: Tone, key: u8) -> (&'static Pick, [f32; 4]) {
    const NYLON: [f32; 4] = [1., 1.0002, 1.0005, 1.0009];
    match (tone, key) {
        (Tone::Glass, 0..=65) => (&GLASS_LOW, [1., 1.0006, 1.0015, 1.0026]),
        (Tone::Glass, 74..) => (&GLASS_HIGH, [1., 1.0005, 1.0018, 1.0036]),
        (Tone::Glass, _) => (&GLASS_MID, [1., 1.0008, 1.0035, 1.0082]),
        (Tone::Nylon, 0..=65) => (&NYLON_LOW, NYLON),
        (Tone::Nylon, 66..=70) => (&NYLON_MID, NYLON),
        (Tone::Nylon, _) => (&NYLON_HIGH, NYLON),
    }
}

/// With x in [0,1], require a cubic to start at zero, end at one,
/// and have zero slope at both ends. The first two coefficients vanish
/// and solving a+b=1 and 2a+3b=0 gives 3x^2 - 2x^3.
fn rise(t: f32, start: f32, end: f32) -> f32 {
    let x = ((t - start) / (end - start)).clamp(0., 1.);
    x * x * (3. - 2. * x)
}

/// Endpoints in seconds, relative to the note's pick.
#[derive(Debug)]
struct Contour {
    start: f32,
    top: f32,
    down: f32,
    home: f32,
    depth: f32,
}

impl From<Bend> for Contour {
    fn from(b: Bend) -> Self {
        // Sum the stage lengths in integer milliseconds before conversion
        // so a change in the rise time moves both later boundaries together.
        let top = b.delay_ms + b.rise_ms;
        let down = top + b.hold_ms;
        let home = down + b.return_ms;
        Self {
            start: f32::from(b.delay_ms) / 1000.,
            top: f32::from(top) / 1000.,
            down: f32::from(down) / 1000.,
            home: f32::from(home) / 1000.,
            depth: f32::from(b.depth),
        }
    }
}

impl Bend {
    /// Build a plot of the automatic bend. Input is the fraction of the
    /// complete gesture, from zero to one. Output is signed semitones.
    pub fn curve(self) -> impl Fn(f32) -> f32 {
        let contour = Contour::from(self.bounded());

        // The clock starts at the pick and ends when the string returns
        // to pitch. Use the same two ramps the oscillator follows.
        move |fraction| contour.at(fraction * contour.home)
    }
}

impl Contour {
    fn at(&self, t: f32) -> f32 {
        // Subtracting the second ramp cancels the first after the return.
        self.depth * (rise(t, self.start, self.top) - rise(t, self.down, self.home))
    }
}

/// Consecutive string outputs bracket a fractional playback position.
#[derive(Debug)]
struct Band<const N: usize> {
    string: FixedKarplusStrong<N>,
    ticks_per_cycle: f32,
    stretch: f32,
    last: f32,
    next: f32,
    phase: f32,
}

impl<const N: usize> Band<N> {
    fn silent() -> Self {
        Self {
            string: FixedKarplusStrong::pluck(&[0.; N], 0.).expect("at least two slots"),
            ticks_per_cycle: 0.,
            stretch: 0.,
            last: 0.,
            next: 0.,
            phase: 0.,
        }
    }

    fn excite<const FULL: usize, const H: usize>(
        &mut self,
        cycle: &Cycle<FULL, H>,
        gain: f32,
        stretch: f32,
    ) {
        // For a wave at w radians/tick, the weighted average with previous
        // weight a passes squared amplitude 1 - 4a(1-a) sin²(w/2). At
        // harmonic h, w = 2 pi h / period. Matching the low-frequency
        // loss of the full string (a = 1/2, period P = FULL + 1/2) gives
        // 4a(1-a) / (N+a)² = 1/P². On the short loops a is about 0.016,
        // so use N for N+a on the first pass and take the smaller root.
        // This matches decay best for the low partials. Near Nyquist the
        // small-angle approximation and linear interpolation lose accuracy.
        let period = FULL as f32 + 0.5;
        let weight = if FULL == N {
            0.5
        } else {
            let ratio = N as f32 / period;
            0.5 * (1. - libm::sqrtf(1. - ratio * ratio))
        };

        // Generate only this band's initial cycle. Once picked, the string
        // itself carries the vibration, so oscillator errors cannot build
        // up over the duration of the note.
        #[cfg(feature = "compact")]
        let samples = {
            let mut samples = [0.; FULL];
            crate::excitation::excite(&mut samples, &cycle.0);
            samples
        };
        #[cfg(not(feature = "compact"))]
        let samples = &cycle.0;

        // Sample the same excitation at equal fractions of a cycle. The
        // full loops keep every sample. The short loops are about 1/4 as
        // long, with at least 56 ticks for the highest (13th) harmonic.
        #[allow(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "For the short loops, 0 <= j * P / (N+a) < FULL - 1."
        )]
        let pick = core::array::from_fn(|j| {
            if FULL == N {
                return samples[j];
            }
            let x = j as f32 * (period / (N as f32 + weight));
            let i = x as usize;
            samples[i] + (samples[i + 1] - samples[i]) * (x - i as f32)
        });

        // The filter adds about a ticks at low frequencies. Match the
        // playback clock to that period so the shortened loop stays in tune.
        self.string =
            FixedKarplusStrong::pluck_weighted(&pick, gain, weight).expect("stable string recipe");
        self.last = self.string.tick(0.);
        self.next = self.string.tick(0.);
        self.phase = 0.;

        self.ticks_per_cycle = (N as f32 + weight) * stretch;
        self.stretch = stretch;
    }

    #[inline]
    fn sample(&mut self, f: f32, rate: f32, highest: f32) -> f32 {
        // At f cycles/s and P ticks/cycle, move P*f/rate ticks per frame.
        // Interpolate at the current fractional tick, advancing the feedback
        // for every crossed tick, even those between two output frames.
        let out = self.last + (self.next - self.last) * self.phase;
        self.phase += self.ticks_per_cycle * f / rate;
        while self.phase >= 1. {
            self.phase -= 1.;
            self.last = self.next;
            self.next = self.string.tick(0.);
        }

        // As the highest harmonic approaches Nyquist, fade its whole group
        // across the last 10% of the passband. Keep advancing muted groups
        // so the wheel can bend back into range. This limits obvious foldover
        // at the cost of darkening very high notes. It isn't a brickwall filter.
        let partial = highest * self.stretch * f;
        out * (1. - rise(partial, 0.45 * rate, 0.5 * rate))
    }
}

#[derive(Debug)]
pub(super) struct Voice<const R: usize, const B: usize, const H: usize> {
    pub state: VoiceState,
    picked_key: u8,
    slide_offset: f32,
    age: u32,
    end: u32,
    level: f32,
    tone: Tone,
    bend: Contour,
    root: Band<R>,
    body: Band<B>,
    edge: Band<H>,
    air: Band<H>,
}

impl<const R: usize, const B: usize, const H: usize> Voice<R, B, H> {
    pub fn silent() -> Self {
        Self {
            state: VoiceState::Idle,
            picked_key: 0,
            slide_offset: 0.,
            age: 0,
            end: 0,
            level: 0.,
            tone: Tone::Glass,
            bend: Params::NINE_PM.bend.into(),
            root: Band::silent(),
            body: Band::silent(),
            edge: Band::silent(),
            air: Band::silent(),
        }
    }

    pub fn pick(&mut self, key: u8, velocity: u8, params: Params) {
        self.state = VoiceState::Held(key);
        self.picked_key = key;
        self.slide_offset = 0.;
        self.age = 0;
        self.level = f32::from(velocity) / 100.;
        self.tone = params.tone;
        self.bend = params.bend.into();

        // Low-frequency amplitude after m trips is roughly gain^m.
        // Keep the fundamental longer than the bright bands. Nylon
        // loses more per trip, especially on the high strings.
        let (pick, [r1, r2, r3, r4]) = recipe(self.tone, key);
        let (root, other) = match self.tone {
            Tone::Glass => (0.9996, 0.9984),
            Tone::Nylon => (0.9967, 0.9953),
        };
        self.root.excite(&pick.root, root, r1);
        self.body.excite(&pick.body, other, r2);
        self.edge.excite(&pick.edge, other, r3);
        self.air.excite(&pick.air, other, r4);
    }

    /// Change the destination without disturbing the vibrating strings.
    pub fn slide(&mut self, target: u8) {
        if let VoiceState::Held(old) = self.state {
            // Pitch is target + offset, both in semitones. Equating the
            // pitches either side of a key change gives offset' = offset
            // + old - target. Keep the residual even on a fast reversal.
            self.slide_offset += f32::from(old) - f32::from(target);
            self.state = VoiceState::Held(target);
        }
    }

    pub fn release(&mut self, frames: u32) {
        if let VoiceState::Held(key) = self.state {
            self.state = VoiceState::Released(key);
            self.end = self.age + frames;
        }
    }

    pub fn next(&mut self, rate: f32, wheel: f32, slide_decay: f32) -> f32 {
        // Only the slow control envelopes use wall time. Freeze their
        // clock after the longest possible 4 s bend and body response.
        // The strings and live wheel continue running indefinitely.
        let t = self.age as f32 / rate;
        let (target, mute) = match self.state {
            VoiceState::Idle => return 0.,
            VoiceState::Held(key) => {
                if t < 5. {
                    self.age += 1;
                }
                (key, 1.)
            }
            VoiceState::Released(key) => {
                let end = self.end as f32 / rate;
                self.age += 1;
                if self.age >= self.end {
                    self.state = VoiceState::Idle;
                }
                (key, 1. - rise(t, end - 0.042, end))
            }
        };

        // The first audible slide takes over from the automatic bend.
        // Wait until this frame so a round trip between samples leaves
        // the original note alone. In semitones the current pitch is
        // target + offset + bend. Moving the bend into the offset keeps
        // that pitch continuous and lets the glide settle on the key.
        let bend = if self.bend.depth == 0. {
            0.
        } else if target == self.picked_key {
            self.bend.at(t)
        } else {
            self.slide_offset += self.bend.at(t);
            self.bend.depth = 0.;
            0.
        };

        // Advance the remaining interval after reading this frame. Scaling
        // an offset toward zero avoids rounding tiny steps away at high
        // MIDI notes. Settle within 0.001 cent to avoid subnormal tails.
        let base = f32::from(target) + self.slide_offset;
        if self.slide_offset != 0. {
            self.slide_offset *= slide_decay;
            if self.slide_offset.abs() < 0.000_01 {
                self.slide_offset = 0.;
            }
        }

        // Twelve semitones double frequency. Add a sharp pick transient
        // with a 9 ms time constant and relax three cents after the attack.
        // Bound the clock at Nyquist even for an octave bend on MIDI 127.
        let tone = self.tone;
        let tuning = if tone == Tone::Glass { 0.048 } else { -0.04 };
        let pitch = base - 69. + tuning + bend + wheel + 0.33 * libm::expf(-t / 0.009)
            - 0.03 * rise(t, 0.068, 0.198);
        // On single-precision targets libm's exp2f uses software f64.
        // The equivalent 2^x = exp(x ln 2) stays in hardware precision.
        // Even at the MIDI extremes the exponent is less than 5 in
        // magnitude, well within the normal range of expf.
        let ratio = if cfg!(feature = "compact") {
            libm::expf(pitch * (core::f32::consts::LN_2 / 12.))
        } else {
            libm::exp2f(pitch / 12.)
        };
        let f = (440. * ratio).min(rate * 0.5);

        // The four loop lengths are independent. Each group's highest
        // harmonic sets the frequency where that group starts rolling off.
        let root = self.root.sample(f, rate, 1.);
        let body = self.body.sample(f, rate, 4.);
        let edge = self.edge.sample(f, rate, 7.);
        let air = self.air.sample(f, rate, 13.);

        // Keep the original pick's body response through every slide.
        // Switching recipes at the target key would also jump in level.
        let key = self.picked_key;

        // Let the fundamental swell into the bend. The envelope runs
        // 5% faster per semitone above A4, limited to 0.8..1.25 so
        // its time cannot run backwards on the low keys.
        let u = t * ((f32::from(key) - 69.) * 0.05 + 1.).clamp(0.8, 1.25);
        let swell = if tone == Tone::Glass {
            1. - 0.29 * rise(u, 0.02, 0.093) + 0.99 * rise(u, 0.155, 0.31)
                - 0.81 * rise(u, 0.43, 0.61)
                + 0.55 * rise(u, 0.655, 0.765)
        } else {
            1.0
        };

        // A 22 ms burst of treble leads the other bands into the note.
        let bright = 1. + 0.08 * libm::expf(-t / 0.022) - 0.22 * rise(t, 0.035, 0.08);

        // Round the tail after the pick. Leave the top of the bend
        // slightly brighter than its return to the starting pitch.
        let damp = 1. - 0.18 * rise(u, 0.072, 0.139) - 0.24 * rise(u, 0.4, 0.595);

        // The pick crosses the string before the body has had time
        // to respond. Let the bright part lead by a few milliseconds.
        // The D carries a little further through the return bend.
        let lift = if key == 74 && tone == Tone::Glass {
            1. + 0.36 * rise(t, 0.29, 0.43)
        } else {
            1.
        };

        // Bring the low groups into the initial pick over 12 to 17 ms.
        let voice = lift * swell * root * rise(t, 0., 0.017)
            + damp * body * rise(t, 0., 0.012)
            + bright * (edge + air);

        // Smooth the pick over 4 ms. Give the upper nylon notes a short
        // accent that decays to 91% by 49 ms, then let the strings ring.
        let gate = rise(t, 0., 0.004) * mute;
        let accent = if tone == Tone::Nylon && key >= 72 {
            0.91 + 0.61 * (1. - rise(t, 0.012, 0.049))
        } else {
            1.
        };
        self.level * voice * gate * accent
    }
}

#[test]
fn a_slide_takes_over_at_the_current_bend_and_ends_at_the_played_key() {
    use crate::{GuitarVoices, Message};

    // At 48 kHz there are 48 frames per ms. The two 9PM ramps reach
    // half their depth at 317 and 553 ms. Include a delayed bend that
    // hasn't started yet and a note already bent all the way to B4.
    for (ms, depth, bend) in [(180, 2, 0.), (317, 2, 1.), (400, 2, 2.), (553, -2, -1.)] {
        let mut g = GuitarVoices::<1>::new(48_000).expect("audio rate");
        let mut params = Params::NINE_PM;
        params.bend.depth = depth;
        g.apply(Message::Program(params));
        let pick = Message::NoteOn {
            note: 69,
            velocity: 100,
        };
        g.apply(pick);
        for _ in 0..ms * 48 {
            g.render(&mut [0_f32]);
        }

        // The distance from B4 at the transition is A4 + bend - B4.
        // After one frame the glide has decayed by one sample's factor.
        g.apply(Message::Slide {
            note: 71,
            velocity: 1,
        });
        g.render(&mut [0_f32]);
        let voice = &g.voices[0];
        assert!((voice.slide_offset - (bend - 2.) * g.slide_decay).abs() < 0.000_01);
        assert_eq!(voice.bend.depth, 0.);

        // Returning to A4 stays under finger control. The next actual
        // pick gets its own copy of the unmodified program.
        g.apply(Message::Slide {
            note: 69,
            velocity: 100,
        });
        g.render(&mut [0_f32]);
        assert_eq!(g.voices[0].bend.depth, 0.);
        g.apply(pick);
        assert_eq!(g.voices[0].bend.depth, f32::from(depth));
    }
}

#[test]
fn reversing_a_slide_preserves_the_fractional_pitch_at_every_rate() {
    use crate::{GuitarVoices, Message};

    for rate in [8_000, 44_100, 48_000, 192_000] {
        let mut g = GuitarVoices::<1>::new(rate).expect("audio rate");
        let slide = |note| Message::Slide {
            note,
            velocity: 100,
        };
        g.apply(slide(60));
        g.apply(slide(72));
        assert_eq!(g.voices[0].slide_offset, -12.);

        // One time constant into the octave, 12 / e semitones remain.
        // A reversal here starts 12 - 12 / e semitones above the root.
        for _ in 0..rate / 50 {
            g.render(&mut [0_f32]);
        }
        let remaining = g.voices[0].slide_offset;
        assert!((remaining + 12. / core::f32::consts::E).abs() < 0.001);
        g.apply(slide(60));
        assert_eq!(g.voices[0].slide_offset, 12. + remaining);
        for _ in 0..3 * rate / 50 {
            g.render(&mut [0_f32]);
        }
        assert!((g.voices[0].slide_offset - (12. + remaining) * libm::expf(-3.)).abs() < 0.002);
    }
}
