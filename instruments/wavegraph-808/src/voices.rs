//! Persistent voice state, from a trigger pulse to a dry PCM16 stem.

use core::f32::consts::TAU;
use wavegraph_core::sample::{FromSample, pcm16_from_f32};
use wavegraph_core::{Port, Process, ProcessContext};
use wavegraph_voices::percussion::{BandPass, DampedResonator, LfsrNoise};

// Limit the driven resonator state to the strength of one fully accented hit.
const PULSE_LIMIT: f32 = 1.25;

#[derive(Clone, Copy, Debug)]
pub(super) struct Clock(f32);

impl Clock {
    #[allow(
        clippy::cast_precision_loss,
        reason = "Coefficients use single-precision Hz."
    )]
    pub(super) fn new(numerator: u32, denominator: u32) -> Option<Self> {
        let hz = numerator as f32 / denominator as f32;
        (1_000.0..=384_000.0).contains(&hz).then_some(Self(hz))
    }

    fn decay(self, seconds: f32) -> f32 {
        // Backward Euler for da/dt = -a/tau. With t = Fs*tau frames per time
        // constant, each sample retains t/(1+t) of the previous amplitude.
        1.0 - 1.0 / (1.0 + self.0 * seconds)
    }

    fn resonator(self, hz: f32, seconds: f32) -> DampedResonator {
        // Convert Hz to radians per sample. Cap the nominal step below the
        // constant-pitch stability boundary of 2 at the lowest sample rates.
        DampedResonator::new((TAU * hz / self.0).min(1.75), self.decay(seconds))
    }

    fn lowpass(self, hz: f32) -> f32 {
        // One-pole RC low-pass: advance this fraction of the distance between
        // the input and the stored low-pass value each sample.
        let omega = TAU * hz;
        omega / (self.0 + omega)
    }
}

pub(super) fn unit(value: u8) -> f32 {
    f32::from(value.min(127)) * (1.0 / 127.0)
}

impl super::Tr808 {
    pub(super) fn set_amplitude(&mut self, voice: super::Voice, amplitude: f32) {
        use super::Voice;
        let level = match voice {
            Voice::Kick => &mut self.kick.level,
            Voice::Snare => &mut self.snare.level,
            Voice::ClosedHat => &mut self.closed.level,
            Voice::OpenHat => &mut self.open.level,
            Voice::Clap => &mut self.clap.level,
            Voice::Cowbell => &mut self.cowbell.level,
        };
        *level = amplitude;
    }
}

/// A pulse-excited bass drum whose tail can carry into the next strike.
///
/// ## From the bridged-T network to a ringing body
///
/// The original kick starts with a trigger pulse. Around IC12, a bridged-T
/// network containing capacitors C41 and C42 selects a frequency. Positive
/// feedback keeps it ringing after the trigger ends. The Decay pot VR6
/// changes the feedback. At the attack, transistor Q43 briefly bypasses
/// R165, raising the resonant frequency. Roland gives about 4 ms for that
/// switch. The passive Tone network shapes the outgoing transient. See
/// the [service notes, pp. 5-7][bd-service] and the [annotated schematic
/// in Werner, Abel, and Smith, Fig. 1][bd-analysis].
///
/// WaveGraph represents the body with one [`DampedResonator`]. A strike of
/// strength `s` adds to its driven state, limited to `[-1.25, 1.25]`, and
/// leaves its other state intact. Decay chooses a time constant
/// `tau = 0.042 + 0.245 * (Decay / 127)` seconds. At sample rate `Fs`,
/// the body retains `d = Fs*tau / (1 + Fs*tau)` per sample. At ordinary
/// audio rates one time constant leaves about 37% of the ringing amplitude.
/// This is why the tail is still audible after the knob's nominal time.
///
/// [`next_frame`](Self::next_frame) advances the resonator at a nominal
/// `51 * (1 + bend)` Hz. A strike sets `bend = 2.6 * s`. It also adds a
/// separate click starting at `s * (0.035 + 0.32 * tone)`, where `tone` is
/// the normalized knob position. The bend and click decay with 4 ms and
/// 1.2 ms time constants. These are model parameters. A continuous bend
/// stands in for the frequency switch, and Tone varies the click amplitude.
/// The circuit's delayed retrigger pulse and leakage through R161 have no
/// separate terms in the update.
///
/// ## Why the second kick can get softer
///
/// A settled 51 Hz wave takes about 19.6 ms per cycle. Move a second hit by
/// half that time and it meets the old tail at nearly the opposite phase.
/// Listen for the low note *after* the click. At 48 kHz, with factory Tone,
/// unity output, Decay 127, and velocity 80, these are the dry model's peak
/// absolute PCM16 samples from 30 ms up to 60 ms after the **last** strike.
///
/// | Strikes | Peak magnitude |
/// | --- | ---: |
/// | One strike | 8,840 |
/// | Two strikes, 90 ms apart | 14,853 |
/// | Two strikes, 100 ms apart | 3,976 |
///
#[doc = include_str!("../media/kick-retriggers.svg")]
///
/// [Listen to the comparison][bd-audio]. The recording plays the single
/// strike, the 90 ms pair, then the 100 ms pair at the same output gain.
/// Restoring the pitch transient on every hit still leaves the body's
/// phase intact. This example reproduces the tail measurement.
///
/// ```
/// use wavegraph_808::BassDrum;
///
/// fn tail_peak(gap_ms: Option<u32>) -> u16 {
///     let mut kick = BassDrum::new(48_000, 1).unwrap();
///     kick.set_decay(127);
///     kick.trigger(80);
///
///     if let Some(ms) = gap_ms {
///         for _ in 0..48 * ms {
///             kick.next_frame();
///         }
///         kick.trigger(80);
///     }
///
///     for _ in 0..48 * 30 {
///         kick.next_frame();
///     }
///     (0..48 * 30)
///         .map(|_| kick.next_frame().unsigned_abs())
///         .max()
///         .unwrap()
/// }
///
/// // Allow two PCM counts for floating-point rounding.
/// assert!(tail_peak(None).abs_diff(8_840) <= 2);
/// assert!(tail_peak(Some(90)).abs_diff(14_853) <= 2);
/// assert!(tail_peak(Some(100)).abs_diff(3_976) <= 2);
/// ```
///
/// [bd-service]: https://notebook.zoeblade.com/Downloads/Documentation/Roland/TR-808_service_notes.pdf#page=5
/// [bd-analysis]: https://dafx.de/paper-archive/2014/dafx14_kurt_james_werner_a_physically_informed,_ci.pdf#page=2
/// [bd-audio]: https://raw.githubusercontent.com/wavegraph-audio/wavegraph/main/instruments/wavegraph-808/media/kick-retriggers.flac
#[derive(Clone, Copy, Debug)]
pub struct BassDrum {
    clock: Clock,
    body: DampedResonator,
    bend: f32,
    click: f32,
    bend_decay: f32,
    click_decay: f32,
    tone: f32,
    level: f32,
    active: bool,
}

impl BassDrum {
    /// Construct at a rational sample rate between 1 and 384 kHz.
    #[must_use]
    pub fn new(numerator: u32, denominator: u32) -> Option<Self> {
        Some(Self::from_clock(Clock::new(numerator, denominator)?))
    }

    pub(super) fn from_clock(clock: Clock) -> Self {
        let controls = super::Controls::INITIAL;
        Self {
            clock,
            body: clock.resonator(51.0, Self::decay_seconds(controls.kick_decay)),
            bend: 0.0,
            click: 0.0,
            bend_decay: clock.decay(0.004),
            click_decay: clock.decay(0.0012),
            tone: unit(controls.kick_tone),
            level: 1.0,
            active: false,
        }
    }

    fn decay_seconds(value: u8) -> f32 {
        0.042 + 0.245 * unit(value)
    }

    /// Adjust the brightness of the attack pulse.
    pub fn set_tone(&mut self, value: u8) {
        self.tone = unit(value);
    }

    /// Adjust the body's decay time constant from 42 to 287 ms.
    pub fn set_decay(&mut self, value: u8) {
        self.body
            .set_decay(self.clock.decay(Self::decay_seconds(value)));
    }

    /// Set the dry voice level (127 is unity).
    pub fn set_level(&mut self, value: u8) {
        self.level = unit(value);
    }

    /// Excite the resonator at its current phase with a MIDI velocity.
    pub fn trigger(&mut self, velocity: u8) {
        self.excite(unit(velocity));
    }

    pub(super) fn excite(&mut self, strength: f32) {
        if strength > 0.0 {
            // The old body keeps ringing. Only the attack controls restart.
            self.body.excite(strength, PULSE_LIMIT);

            self.bend = strength * 2.6;
            self.click = strength * (0.035 + 0.32 * self.tone);
            self.active = true;
        }
    }

    /// Whether the drum is ringing.
    #[must_use]
    pub fn is_active(&self) -> bool {
        self.active
    }

    /// Silence the resonator and attack.
    pub fn stop(&mut self) {
        self.body.stop();
        self.bend = 0.0;
        self.click = 0.0;
        self.active = false;
    }

    /// Render one signed PCM16 sample.
    #[inline]
    pub fn next_frame(&mut self) -> i16 {
        if !self.active {
            return 0;
        }

        // Read one bent body sample and add the click at its present level.
        let sample = self.body.next_frame(1.0 + self.bend) + self.click;
        self.bend *= self.bend_decay;
        self.click *= self.click_decay;

        // Both resonator states must be small. A zero crossing alone is loud
        // again a quarter-cycle later.
        if self.body.is_quiet(0.00006) {
            self.stop();
        }

        pcm16_from_f32(sample * (16_000.0 * self.level))
    }
}

/// A snare head made from two ringing tones, with a separate snare-wire sound.
///
/// ## Head and wires
///
/// In the original, a pulse excites two bridged-T resonators. Tone mixes the
/// two pitches. A parallel path passes white noise through a high-pass filter
/// and a voltage-controlled amplifier (VCA). Q47 generates the decaying
/// control envelope and Q48 gates the noise. Snappy sets how much of that
/// rasp joins the pitched head. [Roland service notes, pp. 5 and 7][sd-service].
///
/// The two [`DampedResonator`]s here ring at nominally 180 and 330 Hz,
/// with 44 and 33 ms decay time constants. Both receive the same pulse and
/// retain their phase. With Tone normalized to `t`, the head sample is
/// `(1 - t) * low + t * high`. Turning Tone brings a different resonance
/// forward while each resonator keeps its tuning.
///
/// A seeded [`LfsrNoise`] supplies the wires. Subtracting its one-pole
/// low-pass output from the raw sample removes low frequencies (nominal
/// cutoff 1.9 kHz). A strike restarts the 60 ms wire envelope. Snappy scales
/// only this path. The final PCM16 mix weights head and wire by 6,700 and
/// 7,100 before the voice level. These frequencies, times, and gains are
/// WaveGraph's voicing. The original noise source and transistor VCA are
/// represented by a bit sequence and a decaying multiplier.
///
/// [sd-service]: https://notebook.zoeblade.com/Downloads/Documentation/Roland/TR-808_service_notes.pdf#page=5
#[derive(Clone, Copy, Debug)]
pub struct SnareDrum {
    shells: [DampedResonator; 2],
    tone: f32,
    snappy: f32,
    level: f32,
    noise: LfsrNoise,
    low: f32,
    low_step: f32,
    wires: f32,
    decay: f32,
}

impl SnareDrum {
    /// Construct at a rational sample rate between 1 and 384 kHz.
    #[must_use]
    pub fn new(numerator: u32, denominator: u32) -> Option<Self> {
        Some(Self::from_clock(Clock::new(numerator, denominator)?))
    }

    pub(super) fn from_clock(clock: Clock) -> Self {
        Self {
            shells: [clock.resonator(180.0, 0.044), clock.resonator(330.0, 0.033)],
            tone: unit(super::Controls::INITIAL.snare_tone),
            snappy: unit(super::Controls::INITIAL.snappy),
            level: 1.0,
            noise: LfsrNoise::new(0xb27a_c189),
            low: 0.0,
            low_step: clock.lowpass(1_900.0),
            wires: 0.0,
            decay: clock.decay(0.060),
        }
    }

    /// Balance the lower and upper drum resonances.
    pub fn set_tone(&mut self, value: u8) {
        self.tone = unit(value);
    }

    /// Set the snare-wire noise level independently of the body.
    pub fn set_snappy(&mut self, value: u8) {
        self.snappy = unit(value);
    }

    /// Set the dry voice level (127 is unity).
    pub fn set_level(&mut self, value: u8) {
        self.level = unit(value);
    }

    /// Excite both shells and the wires with a MIDI velocity.
    pub fn trigger(&mut self, velocity: u8) {
        self.excite(unit(velocity));
    }

    pub(super) fn excite(&mut self, strength: f32) {
        if strength > 0.0 {
            for shell in &mut self.shells {
                shell.excite(strength, PULSE_LIMIT);
            }

            self.wires = strength;
        }
    }

    /// Whether the snare is ringing.
    #[must_use]
    pub fn is_active(&self) -> bool {
        self.wires > 0.0
    }

    /// Silence both pitched and noise components.
    pub fn stop(&mut self) {
        for shell in &mut self.shells {
            shell.stop();
        }
        self.wires = 0.0;
        self.low = 0.0;
    }

    /// Render one signed PCM16 sample.
    #[inline]
    pub fn next_frame(&mut self) -> i16 {
        if !self.is_active() {
            return 0;
        }

        // Subtract this low-pass state below to recover the high-frequency noise.
        let noise = self.noise.next_frame();
        self.low += self.low_step * (noise - self.low);

        // Tone crossfades the heads. Snappy independently raises the wires.
        let low = self.shells[0].next_frame(1.0);
        let high = self.shells[1].next_frame(1.0);
        let shell = low + self.tone * (high - low);
        let wire = (noise - self.low) * self.wires * self.snappy;

        self.wires *= self.decay;
        if self.wires < 0.00004 {
            self.stop();
        }

        pcm16_from_f32((6_700.0 * shell + 7_100.0 * wire) * self.level)
    }
}

/// A handclap made by opening the same filtered noise several times.
///
/// ## Four attacks and a tail
///
/// In the [Roland voicing diagram, p. 7][hc-service], white noise passes
/// through the 1 kHz band-pass at IC21. Two VCAs receive that signal. The
/// sawtooth envelope opens one in quick succession, like hands clapping a
/// little out of time. A separate envelope labeled *REVERB* shapes the other
/// VCA and supplies the diffuse sound behind those attacks.
///
/// Here a [`BandPass`] at a nominal 1 kHz and Q of 1.8 colors [`LfsrNoise`].
/// One trigger starts a burst immediately and schedules three more at intervals
/// of `round(0.010 * sample_rate)` frames. Each burst restores the envelope
/// to the strike strength and decays with a 2.5 ms time constant. A second
/// envelope starts once, at 24% of the strike strength, and decays over a
/// 72 ms time constant. Each frame is `band * (burst + tail)` before scaling.
/// The tail comes from continuing noise passing through an open envelope.
/// Those four digital attacks approximate the original envelope generator.
///
/// [hc-service]: https://notebook.zoeblade.com/Downloads/Documentation/Roland/TR-808_service_notes.pdf#page=7
#[derive(Clone, Copy, Debug)]
pub struct HandClap {
    filter: BandPass,
    noise: LfsrNoise,
    burst: f32,
    tail: f32,
    strength: f32,
    burst_decay: f32,
    tail_decay: f32,
    spacing: u32,
    until_burst: u32,
    bursts_left: u8,
    level: f32,
}

impl HandClap {
    /// Construct at a rational sample rate between 1 and 384 kHz.
    #[must_use]
    pub fn new(numerator: u32, denominator: u32) -> Option<Self> {
        Some(Self::from_clock(Clock::new(numerator, denominator)?))
    }

    #[allow(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "Ten milliseconds at the supported sample rates fits in u32."
    )]
    pub(super) fn from_clock(clock: Clock) -> Self {
        Self {
            filter: BandPass::new(clock.0, 1_000.0, 1.8),
            noise: LfsrNoise::new(0x81c4_703b),
            burst: 0.0,
            tail: 0.0,
            strength: 0.0,
            burst_decay: clock.decay(0.0025),
            tail_decay: clock.decay(0.072),
            spacing: (clock.0 * 0.010 + 0.5) as u32,
            until_burst: 0,
            bursts_left: 0,
            level: 1.0,
        }
    }

    /// Set the dry voice level (127 is unity).
    pub fn set_level(&mut self, value: u8) {
        self.level = unit(value);
    }

    /// Start the burst train at the given MIDI velocity.
    pub fn trigger(&mut self, velocity: u8) {
        self.excite(unit(velocity));
    }

    pub(super) fn excite(&mut self, strength: f32) {
        if strength > 0.0 {
            self.strength = strength;
            self.burst = strength;
            self.tail = 0.24 * strength;

            // The first burst is already audible. Schedule the three repeats.
            self.bursts_left = 3;
            self.until_burst = self.spacing;
        }
    }

    /// Whether the clap is sounding.
    #[must_use]
    pub fn is_active(&self) -> bool {
        self.tail > 0.0
    }

    /// Silence the bursts and their tail.
    pub fn stop(&mut self) {
        self.burst = 0.0;
        self.tail = 0.0;
        self.bursts_left = 0;
        self.filter.clear();
    }

    /// Render one signed PCM16 sample.
    #[inline]
    #[allow(
        clippy::arithmetic_side_effects,
        reason = "The burst counter and spacing are positive here."
    )]
    pub fn next_frame(&mut self) -> i16 {
        if !self.is_active() {
            return 0;
        }

        // Reload only the fast envelope at each burst boundary. The tail
        // continues underneath all four attacks.
        if self.bursts_left != 0 {
            if self.until_burst == 0 {
                self.burst = self.strength;
                self.bursts_left -= 1;
                self.until_burst = self.spacing;
            }
            self.until_burst -= 1;
        }

        let band = self.filter.next_frame(self.noise.next_frame());
        let sample = pcm16_from_f32(band * (self.burst + self.tail) * (13_000.0 * self.level));

        self.burst *= self.burst_decay;
        self.tail *= self.tail_decay;
        if self.tail < 0.00004 {
            self.stop();
        }

        sample
    }
}

/// Six free-running square waves heard through three different drum voices.
///
/// ## One metal source for the hats and cowbell
///
/// Instead of starting a cymbal oscillator on every hit, the original 808
/// keeps a bank of Schmitt-trigger oscillators running. The hats take a mix of
/// six square waves. The cowbell takes two of them. The service procedure
/// sets the periods of the cowbell pair to 1.85 ms and 1.25 ms, about
/// 540.5 Hz and 800 Hz. See the [voicing diagram, p. 7][metal-voices] and
/// [cowbell frequency adjustment, p. 14][metal-tuning].
///
/// Each oscillator here stores a 32-bit fraction of a turn. A frequency
/// `f` advances the phase by approximately `2^32 * f / sample_rate` per
/// frame, with a ceiling of 0.49 turns per frame. Overflow wraps back to
/// the start of a cycle. The top bit spends half the cycle high, so reading
/// that bit produces a square wave. The six nominal frequencies are 205,
/// 369.6, 304.4, 522.7, 800, and 540.5 Hz. Fixed increments, starting phases,
/// and square edges stand in for the individual analog oscillators.
///
/// [`next_frame`](Self::next_frame) advances all six and counts the high
/// bits. Its hat mix is `0.25 * count - 0.75`, seven levels centered on zero.
/// [`cowbell_tap`](Self::cowbell_tap) then reads the last two phases at
/// that **same instant**. Their sum has only three levels, -0.5, 0, and 0.5.
/// [`HiHat`] and [`Cowbell`] apply their own filtering and envelopes.
/// [`advance`](Self::advance) skips silence in whole frames. The next
/// strike meets exactly the phase the bank would have reached if rendered.
///
/// [metal-voices]: https://notebook.zoeblade.com/Downloads/Documentation/Roland/TR-808_service_notes.pdf#page=7
/// [metal-tuning]: https://notebook.zoeblade.com/Downloads/Documentation/Roland/TR-808_service_notes.pdf#page=14
#[derive(Clone, Copy, Debug)]
pub struct Metal {
    phases: [u32; 6],
    steps: [u32; 6],
    cowbell_outlet: bool,
}

impl Metal {
    /// Construct at a rational sample rate between 1 and 384 kHz.
    #[must_use]
    pub fn new(numerator: u32, denominator: u32) -> Option<Self> {
        Some(Self::from_clock(Clock::new(numerator, denominator)?))
    }

    #[allow(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "Each positive phase step is less than half a cycle."
    )]
    pub(super) fn from_clock(clock: Clock) -> Self {
        Self {
            phases: [
                0,
                0x35a0_0000,
                0x7130_0000,
                0x89f0_0000,
                0xbe10_0000,
                0xe330_0000,
            ],
            steps: [205.0, 369.6, 304.4, 522.7, 800.0, 540.5]
                .map(|hz| ((hz / clock.0).min(0.49) * 4_294_967_296.0 + 0.5) as u32),
            cowbell_outlet: false,
        }
    }

    /// Expose the 800 and 540.5 Hz pair on a second signal outlet for a cowbell.
    #[must_use]
    pub fn with_cowbell_outlet(mut self) -> Self {
        self.cowbell_outlet = true;
        self
    }

    /// Read the bipolar mix of the two cowbell oscillators at the current frame.
    #[inline]
    #[must_use]
    #[allow(clippy::arithmetic_side_effects, reason = "Sum of two sign bits.")]
    pub fn cowbell_tap(&self) -> f32 {
        let high = u8::from(self.phases[4] >= 1 << 31) + u8::from(self.phases[5] >= 1 << 31);
        // All three tap levels are exact on signed fixed-point signal buses.
        f32::from(high) * 0.5 - 0.5
    }

    /// Advance through a silent interval without synthesizing it.
    pub fn advance(&mut self, frames: u32) {
        // Adding N phase increments in one operation gives the same residue
        // modulo 2^32 as taking N individual steps.
        for (phase, &step) in self.phases.iter_mut().zip(&self.steps) {
            *phase = phase.wrapping_add(step.wrapping_mul(frames));
        }
    }

    /// Render the metallic excitation shared by both hats.
    #[inline]
    #[allow(
        clippy::arithmetic_side_effects,
        reason = "Sum of six individual sign bits."
    )]
    pub fn next_frame(&mut self) -> f32 {
        let mut high = 0_u8;
        for (phase, &step) in self.phases.iter_mut().zip(&self.steps) {
            *phase = phase.wrapping_add(step);
            high += u8::from(*phase >= 1 << 31);
        }

        f32::from(high) * 0.25 - 0.75
    }
}

impl<M, S: FromSample<f32>> Process<M, S> for Metal {
    fn inlets(&self) -> &[Port] {
        &[]
    }
    fn outlets(&self) -> &[Port] {
        if self.cowbell_outlet {
            &[Port::Signal; 2]
        } else {
            &[Port::Signal]
        }
    }
    fn process(&mut self, cx: &mut ProcessContext<'_, '_, M, S>) {
        let (hat, bell) = cx.outputs.split_at_mut(1);
        if let Some(bell) = bell.first_mut() {
            // Advance once for both outlets so a coincident hat and cowbell
            // hear the same two oscillators in their respective mixes.
            for (hat, bell) in hat[0][..cx.frames].iter_mut().zip(bell.iter_mut()) {
                *hat = S::from_sample(self.next_frame());
                *bell = S::from_sample(self.cowbell_tap());
            }
        } else {
            for out in &mut hat[0][..cx.frames] {
                *out = S::from_sample(self.next_frame());
            }
        }
    }
}

/// Two square waves struck together and colored by a band-pass filter.
///
/// ## From the oscillator pair to the bell
///
/// The 808 sends two of its metal oscillators through separate VCAs and
/// into the cowbell band-pass. A sharp initial fall in level gives way to
/// a slower ring. The filter rounds off the square-wave edges. See the
/// [cowbell circuit description, p. 6][cb-service] and the two VCA paths
/// in the [voicing diagram, p. 7][cb-routing].
///
/// Feed [`Metal::cowbell_tap`] to [`next_frame`](Self::next_frame).
/// WaveGraph sums the pair first and applies one envelope to both pitches.
/// For strike strength `s`, the envelope starts at `0.60*s + 0.40*s`.
/// The larger term has an 8 ms time constant and the smaller one 65 ms.
/// A [`BandPass`] at nominally 1 kHz, Q of 1, filters the gated pair.
/// A retrigger restarts both envelope terms at the current oscillator phases.
/// This preserves the bright strike and longer metallic tail while treating
/// both original VCA paths as having the same gain curve.
///
/// [cb-service]: https://notebook.zoeblade.com/Downloads/Documentation/Roland/TR-808_service_notes.pdf#page=6
/// [cb-routing]: https://notebook.zoeblade.com/Downloads/Documentation/Roland/TR-808_service_notes.pdf#page=7
#[derive(Clone, Copy, Debug)]
pub struct Cowbell {
    filter: BandPass,
    strike: f32,
    tail: f32,
    strike_decay: f32,
    tail_decay: f32,
    level: f32,
}

impl Cowbell {
    /// Construct at a rational sample rate between 1 and 384 kHz.
    #[must_use]
    pub fn new(numerator: u32, denominator: u32) -> Option<Self> {
        Some(Self::from_clock(Clock::new(numerator, denominator)?))
    }

    pub(super) fn from_clock(clock: Clock) -> Self {
        Self {
            filter: BandPass::new(clock.0, 1_000.0, 1.0),
            strike: 0.0,
            tail: 0.0,
            strike_decay: clock.decay(0.008),
            tail_decay: clock.decay(0.065),
            level: 1.0,
        }
    }

    /// Set the dry voice level (127 is unity).
    pub fn set_level(&mut self, value: u8) {
        self.level = unit(value);
    }

    /// Retrigger the short strike and longer ring at the given velocity.
    pub fn trigger(&mut self, velocity: u8) {
        self.excite(unit(velocity));
    }

    pub(super) fn excite(&mut self, strength: f32) {
        if strength > 0.0 {
            self.strike = 0.60 * strength;
            self.tail = 0.40 * strength;
        }
    }

    /// Whether the cowbell is ringing.
    #[must_use]
    pub fn is_active(&self) -> bool {
        self.tail > 0.0
    }

    /// Silence the cowbell and clear the filter memory.
    pub fn stop(&mut self) {
        self.strike = 0.0;
        self.tail = 0.0;
        self.filter.clear();
    }

    /// Render one signed PCM16 sample from [the metal pair](Metal::cowbell_tap).
    #[inline]
    pub fn next_frame(&mut self, pair: f32) -> i16 {
        if !self.is_active() {
            return 0;
        }

        // Gate the pair before the filter, so the filter sees the attack edge.
        let band = self.filter.next_frame(pair * (self.strike + self.tail));

        self.strike *= self.strike_decay;
        self.tail *= self.tail_decay;
        if self.tail < 0.00004 {
            self.stop();
        }

        pcm16_from_f32(band * (27_000.0 * self.level))
    }
}

/// A closed or open hi-hat made by filtering and gating the shared [`Metal`] bank.
///
/// ## Why an open hat closes
///
/// Follow CH and OH on the [Roland voicing diagram, p. 7][hat-service].
/// Both voices take the metal oscillator mix through a common band-pass.
/// Separate envelopes control how long each VCA passes
/// that bright signal. There is also a control path *between* voices. Q22
/// and Q23 form the open-hat envelope shutoff, so a closed hit can cut short
/// a ringing open hat.
///
/// WaveGraph keeps two one-pole filters per hat. Each stores its low-pass
/// value, `low += a * (input - low)`, with
/// `a = 2*pi*5400 / (sample_rate + 2*pi*5400)`. Subtracting that value
/// from the input gives the high-pass signal fed to the next stage. The
/// pair approximates the bright passband of the original filter network.
///
/// The envelope begins at the strike strength and decays with a 19 ms
/// time constant for CH or 105 ms for OH. [`choke`](Self::choke) changes
/// the remaining envelope to a 2.5 ms time constant at its **current** level.
/// The short fade represents the shutoff. A standalone [`HiHat`] receives
/// its metal input and choke independently. The [kit](crate::Tr808::trigger)
/// connects the two voices and resolves hits on the same frame.
///
/// [hat-service]: https://notebook.zoeblade.com/Downloads/Documentation/Roland/TR-808_service_notes.pdf#page=7
#[derive(Clone, Copy, Debug)]
pub struct HiHat {
    decay: f32,
    choke_decay: f32,
    release: f32,
    envelope: f32,
    level: f32,
    lows: [f32; 2],
    low_step: f32,
}

impl HiHat {
    /// Construct a closed hat at a rational sample rate between 1 and 384 kHz.
    #[must_use]
    pub fn closed(numerator: u32, denominator: u32) -> Option<Self> {
        Some(Self::from_clock(Clock::new(numerator, denominator)?, false))
    }

    /// Construct an open hat at a rational sample rate between 1 and 384 kHz.
    #[must_use]
    pub fn open(numerator: u32, denominator: u32) -> Option<Self> {
        Some(Self::from_clock(Clock::new(numerator, denominator)?, true))
    }

    pub(super) fn from_clock(clock: Clock, open: bool) -> Self {
        let decay = clock.decay(if open { 0.105 } else { 0.019 });
        Self {
            decay,
            choke_decay: clock.decay(0.0025),
            release: decay,
            envelope: 0.0,
            level: 1.0,
            lows: [0.0; 2],
            low_step: clock.lowpass(5_400.0),
        }
    }

    /// Set the dry voice level (127 is unity).
    pub fn set_level(&mut self, value: u8) {
        self.level = unit(value);
    }

    /// Strike the hat at a MIDI velocity, leaving the metal source free-running.
    pub fn trigger(&mut self, velocity: u8) {
        self.excite(unit(velocity));
    }

    pub(super) fn excite(&mut self, strength: f32) {
        if strength > 0.0 {
            self.envelope = strength;
            self.release = self.decay;
        }
    }

    /// Quickly damp the remaining open-hat tail.
    pub fn choke(&mut self) {
        self.release = self.choke_decay;
    }

    /// Whether the envelope is running.
    #[must_use]
    pub fn is_active(&self) -> bool {
        self.envelope > 0.0
    }

    /// Silence the hat and clear its filter memory.
    pub fn stop(&mut self) {
        self.envelope = 0.0;
        self.lows = [0.0; 2];
    }

    /// Render one signed PCM16 sample from the shared metal input.
    #[inline]
    pub fn next_frame(&mut self, mut metal: f32) -> i16 {
        if !self.is_active() {
            return 0;
        }

        // Remove the low-pass component twice, passing each high-pass
        // residual to the next stage.
        for low in &mut self.lows {
            *low += self.low_step * (metal - *low);
            metal -= *low;
        }

        let sample = pcm16_from_f32(metal * self.envelope * (33_000.0 * self.level));
        self.envelope *= self.release;

        if self.envelope < 0.00005 {
            self.stop();
        }
        sample
    }
}

// Standalone children and the kit share their per-frame voice implementations.
macro_rules! drum_process {
    ($voice:ty, $inlets:expr, |$drum:ident, $cx:ident, $frame:ident| $sample:expr) => {
        impl<S: Copy + FromSample<i16>> Process<u8, S> for $voice
        where
            f32: FromSample<S>,
        {
            fn inlets(&self) -> &[Port] {
                $inlets
            }
            fn outlets(&self) -> &[Port] {
                &[Port::Signal]
            }
            fn process(&mut self, $cx: &mut ProcessContext<'_, '_, u8, S>) {
                let $drum = self;
                let mut start = 0;
                for event in $cx.events {
                    for $frame in start..event.frame {
                        $cx.outputs[0][$frame] = S::from_sample($sample);
                    }

                    // The sample at the event offset hears the new strike.
                    $drum.trigger(event.message);
                    start = event.frame;
                }

                for $frame in start..$cx.frames {
                    $cx.outputs[0][$frame] = S::from_sample($sample);
                }
            }
        }
    };
}
drum_process!(BassDrum, &[Port::Message], |drum, cx, frame| drum
    .next_frame());
drum_process!(SnareDrum, &[Port::Message], |drum, cx, frame| drum
    .next_frame());
drum_process!(HandClap, &[Port::Message], |clap, cx, frame| clap
    .next_frame());
drum_process!(HiHat, &[Port::Message, Port::Signal], |hat, cx, frame| hat
    .next_frame(f32::from_sample(cx.inputs[0][frame])));
drum_process!(
    Cowbell,
    &[Port::Message, Port::Signal],
    |bell, cx, frame| bell.next_frame(f32::from_sample(cx.inputs[0][frame]))
);
