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
use wavegraph_delay::{FixedKarplusStrong, ResampledString, StringPitch};
use wavegraph_voices::VoiceState;

// Both lengths describe the same H harmonics. The short loops store the
// finished pluck so four simultaneous key presses only copy one cycle each.
struct Cycle<const N: usize, const H: usize, const S: usize> {
    #[cfg(feature = "compact")]
    full: [[f32; 3]; H],
    #[cfg(not(feature = "compact"))]
    full: [f32; N],
    #[cfg(feature = "compact")]
    short: [i16; S],
    #[cfg(not(feature = "compact"))]
    short: [f32; S],
    weight: f32,
}

struct Pick {
    root: Cycle<110, 1, 28>,
    body: Cycle<188, 3, 47>,
    edge: Cycle<224, 3, 56>,
    air: Cycle<224, 6, 56>,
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
        // Keep the partials close to integer multiples on the bass.
        // A slight stretch in the upper bands gives a held fifth some
        // motion without detuning its two fundamentals.
        (Tone::Bass, _) => (&BASS, [1., 1.00004, 1.00016, 1.0005]),
    }
}

/// With x in [0,1], require a cubic to start at zero, end at one,
/// and have zero slope at both ends. The first two coefficients vanish
/// and solving a+b=1 and 2a+3b=0 gives 3x^2 - 2x^3.
fn rise(t: f32, start: f32, end: f32) -> f32 {
    // Most envelope segments have not started or have already settled.
    // Both flat sections are exact and need no division.
    if t <= start {
        return 0.;
    }
    if t >= end {
        return 1.;
    }
    let x = (t - start) / (end - start);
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

impl<const FULL: usize, const H: usize, const S: usize> Cycle<FULL, H, S> {
    fn excite<const N: usize>(&self, gain: f32, stretch: f32) -> ResampledString<N> {
        // The constructor permits only the two matching layouts. The long
        // string keeps its original feedback average. The short string
        // uses the weight derived when resampling its pluck in build.rs.
        let weight = if N == FULL { 0.5 } else { self.weight };
        #[cfg(feature = "compact")]
        let pick = if N == FULL {
            let mut samples = [0.; N];
            crate::excitation::excite(&mut samples, &self.full);
            samples
        } else {
            // Convert ticks from units of 2^-17 back to linear amplitude.
            core::array::from_fn(|i| f32::from(self.short[i]) / 131_072.)
        };
        #[cfg(not(feature = "compact"))]
        let pick = core::array::from_fn(|i| {
            if N == FULL {
                self.full[i]
            } else {
                self.short[i]
            }
        });

        // Set the band's pitch ratio once per pick. A slide changes the
        // shared fundamental while retaining the four relative tunings.
        FixedKarplusStrong::pluck_weighted(&pick, gain, weight)
            .and_then(|string| string.resample(stretch))
            .expect("stable string recipe")
    }
}

/// Cycles per output frame and the four linear gains. A voice owns the
/// interpolation clock so a host block boundary never changes the sound.
#[derive(Clone, Copy, Debug, Default)]
struct Controls {
    cycles: f32,
    root: f32,
    body: f32,
    edge: f32,
    air: f32,
}

#[derive(Debug, Default)]
struct Ramp {
    current: Controls,
    delta: Controls,
    // Count both endpoints. Zero invalidates the prediction, one leaves
    // just the shared endpoint, and larger counts can advance in place.
    // A separate bool here let the embedded compiler put the optional
    // bank's discriminant deep inside the first voice and copy the
    // remaining voices through another stack temporary during setup.
    points: u8,
}

impl Ramp {
    // For endpoints a and b separated by n frames, frame j uses
    // a + j (b - a) / n. Aim at a fresh endpoint each time so any
    // rounding in the previous span is corrected by the new slope.
    fn start(&mut self, a: Controls, b: Controls, n: u8) {
        let scale = 1. / f32::from(n);
        self.current = a;
        self.delta = Controls {
            cycles: (b.cycles - a.cycles) * scale,
            root: (b.root - a.root) * scale,
            body: (b.body - a.body) * scale,
            edge: (b.edge - a.edge) * scale,
            air: (b.air - a.air) * scale,
        };
        self.points = n + 1;
    }

    #[inline(always)]
    fn next(&mut self) -> Controls {
        let out = self.current;
        self.current.cycles += self.delta.cycles;
        self.current.root += self.delta.root;
        self.current.body += self.delta.body;
        self.current.edge += self.delta.edge;
        self.current.air += self.delta.air;
        self.points -= 1;
        out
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
    ramp: Ramp,
    root: ResampledString<R>,
    body: ResampledString<B>,
    edge: ResampledString<H>,
    air: ResampledString<H>,
}

impl<const R: usize, const B: usize, const H: usize> Voice<R, B, H> {
    // The FM-1 uses full-length strings for Slide. In compact builds,
    // give them the same control clock as the short Poly strings so a
    // steady lead need not evaluate the pitch and gain curves every frame.
    const INTERPOLATE_CONTROLS: bool = R == 28 || cfg!(feature = "compact");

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
            ramp: Ramp::default(),
            root: ResampledString::silent().expect("at least two slots"),
            body: ResampledString::silent().expect("at least two slots"),
            edge: ResampledString::silent().expect("at least two slots"),
            air: ResampledString::silent().expect("at least two slots"),
        }
    }

    pub fn pick(&mut self, key: u8, velocity: u8, params: Params) {
        self.refresh();
        self.state = VoiceState::Held(key);
        self.picked_key = key;
        self.slide_offset = 0.;
        self.age = 0;
        self.end = 0;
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
            Tone::Bass => {
                // For a small loss L per trip, (1-L)^(f t) is roughly
                // exp(-L f t) at f Hz. Aim for exp(-0.32 t), about 3 dB
                // per second, so a stopped low string can ring underneath
                // the next pick. Invert f = 440 * 2^((key-69)/12) once
                // per pick. The filter adds some loss of its own. Bound
                // the fit outside the bass register and damp upper bands
                // three times faster. Slides keep the picked damping.
                let octaves = (69. - f32::from(key)) / 12.;
                let loss = ((0.32 / 440.) * libm::expf(octaves * core::f32::consts::LN_2))
                    .clamp(0.001, 0.012);
                (1. - loss, 1. - 3. * loss)
            }
        };
        self.root = pick.root.excite(root, r1);
        self.body = pick.body.excite(other, r2);
        self.edge = pick.edge.excite(other, r3);
        self.air = pick.air.excite(other, r4);
    }

    /// Change the destination without disturbing the vibrating strings.
    pub fn slide(&mut self, target: u8) {
        if let VoiceState::Held(old) = self.state {
            self.refresh();
            // Pitch is target + offset, both in semitones. Equating the
            // pitches either side of a key change gives offset' = offset
            // + old - target. Keep the residual even on a fast reversal.
            self.slide_offset += f32::from(old) - f32::from(target);
            self.state = VoiceState::Held(target);
        }
    }

    pub fn release(&mut self, frames: u32) {
        if let VoiceState::Held(key) = self.state {
            self.refresh();
            self.state = VoiceState::Released(key);
            self.end = self.age + frames;
        }
    }

    /// A new event can change a control before the next scheduled update.
    pub fn refresh(&mut self) {
        self.ramp.points = 0;
    }

    pub fn next(&mut self, rate: f32, wheel: f32, slide_decay: f32) -> f32 {
        let target = match self.state {
            VoiceState::Idle => return 0.,
            VoiceState::Held(key) | VoiceState::Released(key) => key,
        };

        // Keep feedback, fractional reads, and note-off at audio rate.
        let c = if Self::INTERPOLATE_CONTROLS && self.ramp.points > 1 {
            self.ramp.next()
        } else {
            self.controls(target, rate, wheel, slide_decay)
        };
        if self.end != 0 {
            self.age += 1;
            if self.age >= self.end {
                self.state = VoiceState::Idle;
            }
        } else if (self.age as f32) < rate * 5. {
            // The longest bend finishes after 4 s. Freeze only the envelope
            // clock after 5 s so the strings and live wheel can run forever.
            self.age += 1;
        }

        // One articulation frame supplies the fundamental in cycles per
        // output frame and four linear gains. The graph routes the string
        // outputs through those gains after feedback, so fading a band
        // leaves its vibration intact.
        let frame = || c;
        let pitch = |c: Controls| StringPitch::from_cycles(c.cycles);
        let root_gain = |x: f32, c: Controls| x * c.root;
        let body_gain = |x: f32, c: Controls| x * c.body;
        let edge_gain = |x: f32, c: Controls| x * c.edge;
        let air_gain = |x: f32, c: Controls| x * c.air;

        // Preserve the left-to-right sum before applying pick velocity.
        let sum = |a: f32, b: f32, c: f32, d: f32| a + b + c + d;
        let velocity = |x: f32| self.level * x;
        include!(concat!(env!("OUT_DIR"), "/voice.rs"))
    }

    fn controls(&mut self, target: u8, rate: f32, wheel: f32, slide_decay: f32) -> Controls {
        let t = self.age as f32 / rate;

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
        let base = f32::from(target) + self.slide_offset + bend + wheel;
        let sliding = self.slide_offset != 0.;
        if sliding {
            self.slide_offset *= slide_decay;
            if self.slide_offset.abs() < 0.000_01 {
                self.slide_offset = 0.;
            }
        }

        let at = |frame: u32| {
            Controls::at(
                self.tone,
                self.picked_key,
                base,
                frame as f32 / rate,
                rate,
                self.end,
            )
        };
        // A slide can reverse on any frame, and the shortest programmable
        // bend lasts just 1 ms. Evaluate both directly. For the ordinary
        // pluck the fastest shape is the 4 ms attack. At 44.1 kHz, 16
        // frames span 0.36 ms. Shorten the interval at lower rates.
        if !Self::INTERPOLATE_CONTROLS || sliding || self.bend.depth != 0. {
            return at(self.age);
        }
        // An uninterrupted span has already reached the start of the
        // next one. A new event invalidates that prediction immediately.
        let here = if self.ramp.points != 0 {
            self.ramp.current
        } else {
            at(self.age)
        };
        let n = if rate >= 40_000. {
            16
        } else if rate >= 20_000. {
            8
        } else {
            4
        };
        // After 20 ms the 4 ms gate and 17 ms root onset are complete.
        // The remaining gain transitions take at least 35 ms. A fourfold
        // longer span still covers less than 1.5 ms at 44.1 kHz.
        let n = if t >= 0.02 { n * 4 } else { n };
        self.ramp.start(here, at(self.age + u32::from(n)), n);
        self.ramp.next()
    }
}

impl Controls {
    // Share the envelope computation between all string layouts.
    #[inline(never)]
    fn at(tone: Tone, key: u8, base: f32, t: f32, rate: f32, end: u32) -> Self {
        // A fingered bass starts on the played pitch. For the two picked
        // guitars, add a sharp transient with a 9 ms time constant and
        // relax three cents after the attack. Twelve semitones double f.
        let pitch = if tone == Tone::Bass {
            base - 69.
        } else {
            let tuning = if tone == Tone::Glass { 0.048 } else { -0.04 };
            base - 69. + tuning + 0.33 * libm::expf(-t / 0.009) - 0.03 * rise(t, 0.068, 0.198)
        };
        // On single-precision targets libm's exp2f uses software f64.
        // The equivalent 2^x = exp(x ln 2) stays in hardware precision.
        // The bounded MIDI range keeps the result normal.
        let ratio = if cfg!(feature = "compact") {
            libm::expf(pitch * (core::f32::consts::LN_2 / 12.))
        } else {
            libm::exp2f(pitch / 12.)
        };
        let f = (440. * ratio).min(rate * 0.5);

        // The final 42 ms damp only this string. Fade each group as its
        // highest partial reaches the last 10% below Nyquist. Muted strings
        // keep advancing so a downward slide can bring them back.
        let mute = if end == 0 {
            1.
        } else {
            let stop = end as f32 / rate;
            1. - rise(t, stop - 0.042, stop)
        };
        let gate = rise(t, 0., 0.004) * mute;
        let [r1, r2, r3, r4] = recipe(tone, key).1;
        let audible = |highest: f32| 1. - rise(highest * f, 0.45 * rate, 0.5 * rate);
        if tone == Tone::Bass {
            // On a fretless neck a vibrating string can graze the board
            // beside the stopping finger. Approximate the resulting
            // "mwah" by swelling harmonics 2-7 after the fingertip lets
            // go. The middle bands peak at 95 ms and recede by 440 ms.
            // The brief upper-band scrape fades as the root takes over.
            // This shapes the spectrum without bending or repicking.
            let bloom = rise(t, 0.008, 0.095) - rise(t, 0.095, 0.44);
            // A pickup samples the string at a fixed distance from the
            // bridge. As a finger shortens the vibrating length, some
            // partials move away from a node at the pickup. Fit this
            // change by ear: ease back the fifth around F3 (53) and let
            // it sing near C4 (60). Latch the color to the picked key.
            let edge =
                1. - 0.68 * (1. - rise(f32::from(key), 53., 60.)) * rise(f32::from(key), 45., 53.);
            return Self {
                cycles: f / rate,
                root: gate * audible(r1) * rise(t, 0., 0.009),
                body: gate * audible(4. * r2) * (0.76 + 0.48 * bloom),
                edge: gate * audible(7. * r3) * edge * (0.68 + 0.99 * bloom),
                air: gate * audible(13. * r4) * (1.65 - 1.39 * rise(t, 0.004, 0.045)),
            };
        }

        // Keep the original pick's body response through every slide.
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

        // Give the upper nylon notes a short accent that decays to 91%
        // by 49 ms, then let the strings ring.
        let accent = if tone == Tone::Nylon && key >= 72 {
            0.91 + 0.61 * (1. - rise(t, 0.012, 0.049))
        } else {
            1.
        };
        let gain = |highest: f32| gate * accent * audible(highest);
        Self {
            cycles: f / rate,
            root: gain(r1) * lift * swell * rise(t, 0., 0.017),
            body: gain(4. * r2) * damp * rise(t, 0., 0.012),
            edge: gain(7. * r3) * bright,
            air: gain(13. * r4) * bright,
        }
    }
}

#[test]
fn a_muted_band_keeps_vibrating_until_its_gain_returns() {
    // Feed two identical picks the same pitch. Listen to just the upper
    // string of one voice while the other is completely muted. Choosing a
    // nonintegral tick spacing exercises the interpolation history too.
    let pick = || {
        let mut voice = Voice::<28, 47, 56>::silent();
        voice.pick(69, 100, Params::NINE_PM);
        voice
    };
    let mut muted = pick();
    let mut reference = pick();
    let closed = Controls {
        cycles: 1. / 64.,
        ..Controls::default()
    };
    let open = Controls { air: 1., ..closed };
    muted.ramp.start(closed, closed, 32);
    reference.ramp.start(open, open, 64);
    let read = |v: &mut Voice<28, 47, 56>| v.next(48_000., 0., 1.);
    for _ in 0..32 {
        assert_eq!(read(&mut muted), 0.);
        read(&mut reference);
    }

    // Restoring gain must expose exactly the same decayed waveform,
    // including its phase at the first audible frame.
    muted.ramp.start(open, open, 32);
    let mut heard = false;
    for _ in 0..32 {
        let sample = read(&mut reference);
        heard |= sample != 0.;
        assert_eq!(read(&mut muted), sample);
    }
    assert!(heard);
}

#[cfg(all(test, feature = "compact"))]
#[test]
fn full_length_lead_tracks_the_per_frame_reference() {
    use crate::{GuitarVoices, Message};

    // Compare the opening A4 of the FM-1 lead with the same strings
    // forced to evaluate every control at the current frame. Invalidate
    // only the prediction, leaving the ring buffers and phases intact.
    let mut lead = GuitarVoices::<1>::new(44_118).expect("FM-1 rate");
    let mut reference = GuitarVoices::<1>::new(44_118).expect("FM-1 rate");
    let pick = Message::NoteOn {
        note: 69,
        velocity: 108,
    };
    lead.apply(pick);
    reference.apply(pick);
    let mut energy = 0.;
    let mut error = 0.;
    for frame in 0..32_768 {
        let mut a = [0_f32];
        let mut b = [0_f32];
        reference.voices[0].refresh();
        lead.render(&mut a);
        reference.render(&mut b);
        if frame == 0 {
            assert_eq!(lead.voices[0].ramp.points, 16);
        }
        energy += b[0] * b[0];
        error += (a[0] - b[0]) * (a[0] - b[0]);
    }
    // An energy ratio below 10^-5 puts the RMS difference more than
    // 50 dB below this note, including the attack.
    assert!(error < 1e-5 * energy, "{error} vs {energy}");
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
