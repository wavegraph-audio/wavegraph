//! How a gate, an accent, and a slide shape a 303 note.
//!
//! On the original instrument, the main envelope sweeps the voltage-controlled
//! filter (VCF), and a second envelope controls the voltage-controlled amplifier
//! (VCA). An accent selects a short main-envelope decay and sends some of that
//! envelope to both the VCA and the filter's accent circuit. The accent
//! circuit can remember the previous note, as the repeated-accent example
//! below shows. See the [Roland schematic, p. 5].
//!
//! WaveGraph follows the [CHOMPI x0x voice] in representing these paths with
//! four normalized quantities in [`Envelopes`]. `filter` and `amplitude` are
//! the main and volume envelopes, `capacitor` stores the accent sweep, and
//! `accent_gain` smooths the extra VCA gain. The software time constants
//! describe the behavior of this model. In particular, the VCA accent is a
//! gain multiplier, while the hardware adds an envelope to its control current.
//!
//! # What a gate changes
//!
//! A fresh note sets `filter` to one and starts the VCA attack from its current
//! amplitude. A slide from an open gate carries both states into the new note.
//! Either kind of note can select or clear the accent. Note-off closes the VCA
//! gate. The filter envelope continues falling, and the accent circuit can
//! carry charge across the gap before the next note.
//!
//! Each envelope advances once per output frame. For a target `t`, a time
//! constant `tau` in seconds, and a sample rate `F` in Hz, the ideal update is
//! `y += (t - y) * (1 - exp(-1 / (F * tau)))`. After one time constant the
//! remaining distance to the target is about 37% of the starting distance.
//! The code computes the coefficient once for a span of constant controls.
//!
//! | State | Target and timing |
//! | --- | --- |
//! | Filter | Decays toward zero. The decay control sets the time to about 1%. Accented notes use 200 ms regardless of the decay control. |
//! | Amplitude | Attacks toward 1.05 with [`VoiceParams::attack_s`], stops at 1, then decays with a 1.34 s time constant while held. Closing the gate selects a 4 ms release time constant. |
//! | Accent capacitor | Follows the filter envelope on an accented note and zero on a plain note. A rise uses 12 ms. A fall uses `80 + 350 * resonance` ms, so high resonance retains more charge between accents. |
//! | Accent gain | Slews toward `1 + 0.9 * accent` on an accented note and unity otherwise, with a 2 ms time constant. |
//!
//! # From envelope level to sound
//!
//! [`EnvelopeLevels::vca_gain`] is the product of the amplitude envelope and
//! the accent gain. The filter path adds the main and accent sweeps in octaves
//! before converting to Hz. Ignoring numeric approximation and the 5 to
//! 16,000 Hz clamp, the target is
//!
//! ```text
//! cutoff = (1.6 * cutoff_hz) * 2^(env_oct * filter + 3 * accent * capacitor)
//! ```
//!
//! For example, a fresh plain note at 500 Hz, with two octaves of envelope and
//! no residual accent, starts with a target near 3,200 Hz and settles near
//! 800 Hz. The 1.6 factor is CHOMPI's calibration of the ladder's frequency
//! scale. On the hardware, turning ENV MOD changes both the sweep depth and
//! the bias at Q10, which shifts the base cutoff. In this model, `env_oct`
//! scales the sweep and the base term stays fixed. See [Roland's explanation
//! of VCF envelope modulation, p. 8].
//!
//! The audio renderer samples the target every fourth output frame.
//! [`Envelopes::advance`] reports the target at the end of the requested span.
//!
//! # Why repeated accents squelch harder
//!
//! A single accent at full resonance gives the quick rise and fall in cutoff
//! that Robin Whittle calls a *wow*. In [Saw and Square's three C2s], listen
//! for the chirping resonance above the steady bass. As the resonant peak
//! moves up and back down, it picks out different harmonics of the same note.
//!
//! Whittle's [single- and repeated-accent diagrams] show what happens when
//! the next accent arrives on the falling side of that curve. The next
//! two sweeps reach successively higher peaks, which Whittle likens to
//! a creature crying out more insistently.
//!
//! On the [schematic][Roland schematic, p. 5], follow the accented envelope
//! from the accent pot VR7 through diode D24 and the 47 kOhm resistor R46
//! to the second section of the resonance pot VR4. Its wiper feeds the
//! cutoff summing node at Q10 through R72 (100 kOhm). The same shaft moves
//! the wiper that sets [audio feedback](crate::VoiceParams#why-the-stock-filter-rings).
//! At low resonance, the accent wiper picks up much of the envelope pulse
//! directly. At high resonance, it picks up the voltage on the 1 uF capacitor
//! C13. The capacitor takes time to charge and discharge. Another pulse
//! arriving before it has drained starts the next sweep from a higher level.
//! Whittle identifies this as the stock TB-303 response under [Sweep Speed
//! Normal] in the Devil Fish manual (pp. 4-5).
//!
//! In [`Envelopes`], a fresh accent refills `filter` but preserves `capacitor`.
//! The model uses the same 12 ms charging time at every resonance setting.
//! Resonance acts on the discharge time, reaching 430 ms at maximum. Each
//! accented gate asks the VCA for the same extra gain while its accent
//! setting is held constant. What accumulates here is a *cutoff* contribution,
//! `3 * accent * capacitor` octaves. At full accent, each additional third
//! of a unit of charge doubles the target cutoff within its frequency limits.
//! A later accent climbs a shorter distance from a higher starting level
//! and still reaches a higher peak. At regular spacing the peaks approach a
//! repeatable height as each pulse replaces the charge lost since the last
//! one. The hardware pot's changing blend of direct and smoothed pulse is a
//! detail the model omits.
//!
//! The FM-1 envelope preview plots one plain note followed by three accents
//! 96 ms apart. ENV MOD is zero so the VCF trace shows the cutoff movement
//! from the accent alone. Read the ACC trace for that contribution in octaves.
//!
//! ![FM-1 preview with VCF, ACC, and VCA traces for one plain note and three accents][FM-1 envelope preview]
//!
//! The example below uses the same 56 ms accented gates, then lengthens the
//! 40 ms rests to four seconds so the capacitor can drain. At full accent
//! and resonance, the short rests give peaks of about 1.84, 2.24, and 2.37
//! octaves. With long rests each strike peaks near 1.84 octaves.
//!
//! ```rust
//! use wavegraph_303::{VoiceParams, envelopes::Envelopes};
//!
//! fn sweep_peaks(rest_ms: usize) -> [f32; 3] {
//!     let params = VoiceParams {
//!         resonance: 1.0,
//!         accent: 1.0,
//!         env_oct: 0.0,
//!         ..VoiceParams::default()
//!     };
//!     let mut env = Envelopes::new(48_000.0);
//!     let mut peaks = [0.0_f32; 3];
//!
//!     for peak in &mut peaks {
//!         env.note_on(true, false);
//!         for _ in 0..56 {
//!             *peak = peak.max(env.advance(&params, 48).accent_octaves);
//!         }
//!
//!         env.note_off();
//!         let _ = env.advance(&params, rest_ms * 48);
//!     }
//!     peaks
//! }
//!
//! let [first, second, third] = sweep_peaks(40);
//! assert!(first < second && second < third);
//!
//! let isolated = sweep_peaks(4_000);
//! assert!(isolated.iter().all(|peak| (peak - first).abs() < 0.001));
//! ```
//!
//! # Preview a legato accent change
//!
//! A display can use its own [`Envelopes`], applying gate events and changes
//! to the effective [`VoiceParams`] at the same frame offsets as playback.
//!
//! ```rust
//! use wavegraph_303::{VoiceParams, envelopes::Envelopes};
//!
//! let params = VoiceParams::default();
//! let mut env = Envelopes::new(48_000.0);
//! env.note_on(true, false);
//! let accented = env.advance(&params, 960); // 20 ms
//! assert!(accented.accent_octaves > 0.0);
//!
//! env.note_on(false, true); // Slide to a plain note while the gate is open.
//! assert_eq!(env.advance(&params, 0), accented);
//! let sliding = env.advance(&params, 960);
//! assert!(sliding.accent_octaves < accented.accent_octaves);
//! ```
//!
//! [Roland schematic, p. 5]: https://www.synfo.nl/servicemanuals/Roland/ROLAND_TB-303_SERVICE_NOTES.pdf#page=5
//! [Roland's explanation of VCF envelope modulation, p. 8]: https://www.synfo.nl/servicemanuals/Roland/ROLAND_TB-303_SERVICE_NOTES.pdf#page=8
//! [Saw and Square's three C2s]: https://wavegraph.org/303/#c13
//! [single- and repeated-accent diagrams]: https://www.firstpr.com.au/rwi/dfish/303-unique.html
//! [Sweep Speed Normal]: https://www.firstpr.com.au/rwi/dfish/Devil-Fish-Manual.pdf#page=5
//! [FM-1 envelope preview]: https://raw.githubusercontent.com/wavegraph-audio/wavegraph/1087a7264f099efa449892826f6ced840676ca60/wavegraph-fm1/assets/tb-303-accent-sweep.png
//! [CHOMPI x0x voice]: https://github.com/theotherson/chompi-x0x/blob/40ec807728d4f5fbc9324d1bf41f76fb75f58854/code/src/x0x/voice.h#L158-L265

use crate::{
    VoiceParams,
    dsp::{clamp, fast_exp2, tau_to_coef},
};

/// Control signals at one instant in the 303 voice.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct EnvelopeLevels {
    /// Ladder cutoff target in Hz, including the main envelope and accent sweep.
    pub cutoff_hz: f32,
    /// Contribution of the accent sweep to the filter cutoff, in octaves.
    pub accent_octaves: f32,
    /// Amplitude envelope multiplied by the smoothed accent gain, before output trim.
    pub vca_gain: f32,
}

/// The 303's filter, accent, and amplitude state.
///
/// Use [`Self::note_on`] and [`Self::note_off`] to change the gate, then
/// [`Self::advance`] to observe the levels after a given number of audio frames.
#[derive(Clone, Copy, Debug)]
pub struct Envelopes {
    sample_rate: f32,
    hold: f32,
    release: f32,
    accented_decay: f32,
    accent_charge: f32,
    accent_glide: f32,
    filter: f32,
    amplitude: f32,
    capacitor: f32,
    accent_gain: f32,
    pub(super) gate: bool,
    attacking: bool,
    accent: bool,
    filter_decay_coefficient: CachedCoefficient,
    attack_coefficient: CachedCoefficient,
    accent_drain_coefficient: CachedCoefficient,
}

/// One control-rate coefficient. Keys are the raw scalar inputs, so callers
/// editing public `VoiceParams` directly get the same invalidation as messages.
#[derive(Clone, Copy, Debug)]
pub(super) struct CachedCoefficient {
    key: f32,
    value: f32,
}

impl CachedCoefficient {
    pub(super) const EMPTY: Self = Self {
        key: f32::NAN,
        value: 0.0,
    };

    #[inline]
    pub(super) fn get(&mut self, key: f32, calculate: impl FnOnce() -> f32) -> f32 {
        if self.key != key {
            self.update(key, calculate);
        }
        self.value
    }

    // Parameter changes stay outside the FM-1's SRAM sample renderer. The
    // cache hit only compares the key and reads the existing coefficient.
    #[inline(never)]
    fn update(&mut self, key: f32, calculate: impl FnOnce() -> f32) {
        self.value = calculate();
        self.key = key;
    }
}

pub(super) struct Coefficients {
    filter_decay: f32,
    attack: f32,
    accent_drain: f32,
    accent_gain: f32,
}

/// The two accent paths keep different memories. C13 stores charge for
/// the filter sweep while the VCA gain follows the current accent switch.
#[derive(Clone, Copy)]
pub(super) struct Accent {
    capacitor: f32,
    gain: f32,
}

/// One instant shared by the cutoff sampler and the audio-rate VCA.
#[derive(Clone, Copy)]
pub(super) struct Contours {
    filter: f32,
    amplitude: f32,
    accent: Accent,
}

impl Envelopes {
    /// Start discharged at the given positive sample rate in Hz.
    #[must_use]
    pub fn new(sample_rate: f32) -> Self {
        Self {
            sample_rate,
            hold: tau_to_coef(1.34, sample_rate),
            release: tau_to_coef(0.004, sample_rate),
            accented_decay: tau_to_coef(0.2 / 4.6, sample_rate),
            accent_charge: tau_to_coef(0.012, sample_rate),
            accent_glide: tau_to_coef(0.002, sample_rate),
            filter: 0.0,
            amplitude: 0.0,
            capacitor: 0.0,
            accent_gain: 1.0,
            gate: false,
            attacking: false,
            accent: false,
            filter_decay_coefficient: CachedCoefficient::EMPTY,
            attack_coefficient: CachedCoefficient::EMPTY,
            accent_drain_coefficient: CachedCoefficient::EMPTY,
        }
    }

    /// Open the gate. A legato slide changes accent without retriggering.
    pub fn note_on(&mut self, accent: bool, slide: bool) {
        self.accent = accent;
        if !(slide && self.gate) {
            self.filter = 1.0;
            self.attacking = true;
        }
        self.gate = true;
    }

    /// Close the VCA gate and begin its release on the next frame.
    ///
    /// The most recent accent selection still applies. Its capacitor can keep
    /// charging while the decaying filter envelope exceeds the stored level.
    pub fn note_off(&mut self) {
        self.gate = false;
    }

    /// Advance only the control signals, returning their levels after `frames` samples.
    /// Passing zero reads the current levels. Hold `params` constant over
    /// this span and split the call wherever a note or control changes.
    #[must_use]
    pub fn advance(&mut self, params: &VoiceParams, frames: usize) -> EnvelopeLevels {
        let coefficients = self.coefficients(params);
        // A zero-frame observation reads the stored voltages without
        // charging C13 or starting the next step of the amplitude attack.
        let mut levels = Contours::new(self.filter, self.amplitude, self.accent_state());
        for _ in 0..frames {
            levels = self.step(&coefficients);
        }

        EnvelopeLevels {
            cutoff_hz: levels.cutoff_hz(params, params.base_octaves()),
            accent_octaves: levels.accent_octaves(params),
            vca_gain: levels.amplify(1.0),
        }
    }

    pub(super) fn reset(&mut self) {
        self.capacitor = 0.0;
        self.amplitude = 0.0;
        self.filter = 0.0;
        self.accent = false;
        self.gate = false;
    }

    // Below -160 dB the released VCA contributes less than one Q23 count.
    pub(super) fn silent(&self) -> bool {
        !self.gate && self.amplitude < 1.0e-8
    }

    pub(super) fn advance_silence(&mut self, p: &VoiceParams, frames: usize) {
        // A closed VCA can still leave charge for the next accent. At maximum
        // accent, 1e-6 of capacitor level adds only 3e-6 octaves (0.00036 cent).
        // Check the filter too because it can still feed charge into the capacitor.
        if self.capacitor > 1.0e-6 || (self.accent && self.filter > 1.0e-6) {
            let coefficients = self.coefficients(p);
            for _ in 0..frames {
                self.step(&coefficients);
            }
        }
    }

    pub(super) fn coefficients(&mut self, p: &VoiceParams) -> Coefficients {
        let sample_rate = self.sample_rate;
        Coefficients {
            // DECAY specifies a time to about 1%, so exp(-time/tau) = 0.01
            // gives tau = time / ln(100). The reference rounds ln(100) to 4.6.
            filter_decay: if self.accent {
                self.accented_decay
            } else {
                self.filter_decay_coefficient
                    .get(p.decay_s, || tau_to_coef(p.decay_s / 4.6, sample_rate))
            },
            attack: self
                .attack_coefficient
                .get(p.attack_s, || tau_to_coef(p.attack_s, sample_rate)),
            // Resonance slows the drain of the accent sweep capacitor.
            accent_drain: self.accent_drain_coefficient.get(p.resonance, || {
                tau_to_coef(0.08 + 0.35 * p.resonance, sample_rate)
            }),
            accent_gain: if self.accent {
                1.0 + 0.9 * p.accent
            } else {
                1.0
            },
        }
    }

    #[cfg(test)]
    pub(super) fn invalidate_coefficients(&mut self) {
        self.filter_decay_coefficient = CachedCoefficient::EMPTY;
        self.attack_coefficient = CachedCoefficient::EMPTY;
        self.accent_drain_coefficient = CachedCoefficient::EMPTY;
    }

    #[inline]
    fn step(&mut self, c: &Coefficients) -> Contours {
        let env = self;
        let rates = || c;
        include!(concat!(env!("OUT_DIR"), "/contours.rs"))
    }

    #[inline]
    pub(super) fn decay(&mut self, c: &Coefficients) -> f32 {
        // The filter capacitor loses the same fraction of its remaining
        // charge each frame. The accent path reads the new voltage.
        self.filter -= self.filter * c.filter_decay;
        self.filter
    }

    #[inline]
    pub(super) fn amplitude(&mut self, c: &Coefficients) -> f32 {
        // Aim above one so the exponential attack reaches full level in a
        // finite time. Clamp there and start the slower held-note decay.
        if self.gate {
            if self.attacking {
                self.amplitude += (1.05 - self.amplitude) * c.attack;
                if self.amplitude >= 1.0 {
                    self.amplitude = 1.0;
                    self.attacking = false;
                }
            } else {
                self.amplitude -= self.amplitude * self.hold;
            }
        } else {
            self.amplitude -= self.amplitude * self.release;
        }
        self.amplitude
    }

    #[inline]
    pub(super) fn accent(&mut self, envelope: f32, c: &Coefficients) -> Accent {
        // The diode path charges or drains according to the difference in
        // levels. Even on a held accent, the falling filter envelope can
        // cross below the capacitor and move it onto the slower drain curve.
        let input = if self.accent { envelope } else { 0.0 };
        let rate = if input > self.capacitor {
            self.accent_charge
        } else {
            c.accent_drain
        };
        self.capacitor += (input - self.capacitor) * rate;

        // A slide can switch accent mid-note. Slew its gain to avoid a click.
        self.accent_gain += (c.accent_gain - self.accent_gain) * self.accent_glide;
        self.accent_state()
    }

    fn accent_state(&self) -> Accent {
        Accent {
            capacitor: self.capacitor,
            gain: self.accent_gain,
        }
    }
}

impl Contours {
    pub(super) fn new(filter: f32, amplitude: f32, accent: Accent) -> Self {
        Self {
            filter,
            amplitude,
            accent,
        }
    }

    fn accent_octaves(&self, p: &VoiceParams) -> f32 {
        3.0 * p.accent * self.accent.capacitor
    }

    pub(super) fn cutoff_hz(&self, p: &VoiceParams, base_octaves: f32) -> f32 {
        let octaves = base_octaves + p.env_oct * self.filter + self.accent_octaves(p);
        // The ladder caps its target to keep the resonant peak below the top of the band.
        clamp(fast_exp2(octaves), 5.0, 16_000.0)
    }

    pub(super) fn amplify(&self, sample: f32) -> f32 {
        // Keep these as two products. Multiplying the control levels
        // together first changes the rounding of the audio sample.
        sample * self.amplitude * self.accent.gain
    }
}

impl VoiceParams {
    pub(super) fn base_octaves(&self) -> f32 {
        micromath::F32Ext::log2(self.cutoff_hz * 1.6)
    }
}
