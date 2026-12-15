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

struct Pick {
    root: [f32; 110],
    body: [f32; 188],
    edge: [f32; 224],
    air: [f32; 224],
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
    last: f32,
    next: f32,
    phase: f32,
}

impl<const N: usize> Band<N> {
    fn silent() -> Self {
        Self {
            string: FixedKarplusStrong::pluck(&[0.; N], 0.).expect("at least two slots"),
            ticks_per_cycle: 0.,
            last: 0.,
            next: 0.,
            phase: 0.,
        }
    }

    fn excite(&mut self, cycle: &[f32; N], gain: f32, stretch: f32) {
        // Copy exactly one cycle. Once primed, feed zero so all later
        // motion comes from the filtered wave returning through the delay.
        self.string = FixedKarplusStrong::pluck(cycle, gain).expect("stable string recipe");
        self.last = self.string.tick(0.);
        self.next = self.string.tick(0.);
        self.phase = 0.;

        // The feedback average contributes half a tick of delay.
        // Speed up this group's clock by its fitted stretch ratio.
        self.ticks_per_cycle = (N as f32 + 0.5) * stretch;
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
        let partial = highest * self.ticks_per_cycle / (N as f32 + 0.5) * f;
        out * (1. - rise(partial, 0.45 * rate, 0.5 * rate))
    }
}

#[derive(Debug)]
pub(super) struct Voice {
    pub state: VoiceState,
    age: u32,
    end: u32,
    level: f32,
    tone: Tone,
    bend: Contour,
    root: Band<110>,
    body: Band<188>,
    edge: Band<224>,
    air: Band<224>,
}

impl Voice {
    pub fn silent() -> Self {
        Self {
            state: VoiceState::Idle,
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

    pub fn release(&mut self, frames: u32) {
        if let VoiceState::Held(key) = self.state {
            self.state = VoiceState::Released(key);
            self.end = self.age + frames;
        }
    }

    pub fn next(&mut self, rate: f32, wheel: f32) -> f32 {
        // Only the slow control envelopes use wall time. Freeze their
        // clock after the longest possible 4 s bend and body response.
        // The strings and live wheel continue running indefinitely.
        let t = self.age as f32 / rate;
        let (key, mute) = match self.state {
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

        // Twelve semitones double frequency. Add a sharp pick transient
        // with a 9 ms time constant and relax three cents after the attack.
        // Bound the clock at Nyquist even for an octave bend on MIDI 127.
        let tone = self.tone;
        let tuning = if tone == Tone::Glass { 0.048 } else { -0.04 };
        let pitch =
            f32::from(key) - 69. + tuning + self.bend.at(t) + wheel + 0.33 * libm::expf(-t / 0.009)
                - 0.03 * rise(t, 0.068, 0.198);
        let f = (440. * libm::exp2f(pitch / 12.)).min(rate * 0.5);

        // The four loop lengths are independent. Each group's highest
        // harmonic sets the frequency where that group starts rolling off.
        let root = self.root.sample(f, rate, 1.);
        let body = self.body.sample(f, rate, 4.);
        let edge = self.edge.sample(f, rate, 7.);
        let air = self.air.sample(f, rate, 13.);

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
