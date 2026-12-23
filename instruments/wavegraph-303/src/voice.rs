use crate::Waveform;
use crate::dsp::{clamp, fast_exp2, fast_tanh, midi_to_hz, tau_to_coef};
use crate::envelopes::{CachedCoefficient, Contours, Envelopes};

// Magnitudes of the four open-loop poles, in multiples of the cutoff scale.
// CHOMPI x0x takes these from Stinchcombe's small-signal model of the TB-303
// ladder, with C18 idealized to half the capacitance of C19, C24, and C26.
// The physical sections load one another. Each number describes a pole of the
// whole ladder, so a digital stage does not correspond to a single capacitor.
const STAGE_POLES: [f32; 4] = [0.128, 1.0382, 2.3254, 3.2356];

/// Voice calibration and panel settings for the TB-303.
///
/// Supply positive cutoff and ladder input gain, resonance and accent in
/// `0..=1`, and pulse width in `0.05..=0.95`. Follow one note from the
/// pitch control through the oscillator, filter, and amplifier below.
///
/// ## Oscillator and glide
///
/// On page 5 of the [Roland service notes], follow the note voltage to C35.
/// When slide is engaged, this capacitor charges through a resistance. The
/// pitch voltage approaches the new note along an exponential curve. Farther
/// along the path, the transistor pair Q26 converts pitch voltage to a current
/// that discharges the timing capacitor C33. For a nearly constant current
/// `I`, the voltage falls at `I / C33` volts per second. Q24, Q25, and Q27
/// trip at a threshold and quickly recharge C33 to start a new cycle. Twice
/// the current takes half as long to cross the same voltage range, raising
/// pitch one octave. Q28 buffers the ramp. The waveform switch selects the
/// saw or a pulse shaped from it by Q8. [The oscillator circuit analysis]
/// follows this path through the original transistors.
///
/// Here the equivalent of pitch voltage is a fractional MIDI note number.
/// A fresh note sets `pitch = target`. Sliding from an open gate preserves
/// the envelopes and closes a fraction of the remaining interval each frame.
/// For sample rate `F` in Hz and `tau = slide_s / 3`, the update is
///
/// ```text
/// glide = 1 - exp(-1 / (tau * F))
/// pitch += (target - pitch) * glide
/// frequency = 440 * 2^((pitch + tuning_st - 69) / 12)
/// ```
///
/// After [`slide_s`](Self::slide_s) seconds, about 5% of the original
/// interval in semitones remains. The oscillator adds `frequency / F` turns
/// to its phase each frame and wraps at one turn. A note changes the increment
/// while the phase continues. The model uses a rising ramp `2 * phase - 1`.
/// Subtracting a second ramp shifted by [`pulse_width`](Self::pulse_width)
/// gives two levels whose durations sum to one period and whose mean is zero.
/// At width 0.5, each level lasts half a cycle.
///
/// The sharp edge of an ideal ramp contains harmonics above Nyquist that fold
/// into the audible band when sampled. A polynomial band-limited step correction (PolyBLEP)
/// rounds the ramp on the samples bordering each wrap. Both ramps receive it,
/// so both pulse edges are corrected. `Voice::osc` scales the pulse by 0.7
/// and crossfades a change of waveform with a 1.5 ms time constant. These
/// are choices in the [CHOMPI oscillator]. The pulse width is a control in
/// the model. The original shaper's duty cycle and edge shape vary with pitch.
///
/// [The oscillator circuit analysis]: https://synth-diy.org/pipermail/synth-diy/2019-May/162806.html
/// [CHOMPI oscillator]: https://github.com/theotherson/chompi-x0x/blob/40ec807728d4f5fbc9324d1bf41f76fb75f58854/code/src/x0x/voice.h
///
/// ## Diode ladder filter
///
/// The oscillator feeds a voltage-controlled low-pass filter before the VCA.
/// On page 5 of the [Roland service notes], look for Q12 at the foot of the
/// ladder. The oscillator drives this transistor pair. Just above it, Q13 and
/// Q15 each have the base wired to the collector, so each acts as a diode.
/// Cutoff sets the bias current through these devices. Resonance returns
/// part of the filtered signal to Q12, producing a peak near cutoff.
///
/// ### How bias current sets cutoff
///
/// Consider one diode-connected transistor. Near its steady operating
/// point, its incremental conductance `g_d` tells us how much more current
/// flows for a small increase in voltage *across that same device*. For an
/// ideal junction carrying a bias current `I`, `g_d ≈ I / V_T` in amperes
/// per volt, where `V_T` is the thermal voltage (about 26 mV at room
/// temperature). At balance each leg carries about half the total ladder
/// current. Doubling that total approximately doubles every rung's
/// conductance. [Stinchcombe][Tim Stinchcombe's analysis] expresses the
/// same result as a resistance `a = 2 * V_T / I_f`, with `I_f` the total.
///
/// A capacitor obeys `C * dv/dt = i`. For a given small disturbance, doubling
/// the available signal current doubles the rate at which its voltage can
/// move. For fixed capacitances, the whole ladder's pole frequencies scale
/// with bias current. In Rust, an octave of cutoff modulation doubles the
/// target in Hz. `update_cutoff_coefficients` scales all four pole
/// frequencies by this target before clamping them. Its per-tick input
/// weights are dimensionless. The code can move the resonant peak over a
/// waveform's harmonics without computing amperes or volts.
///
/// ### From the schematic to four poles
///
/// C18 bridges the two legs just above Q12. Roland specifies 18 nF here and
/// 33 nF for each of C19, C24, and C26 farther up the ladder. The sections
/// load one another, so changing C18 moves the poles of the whole network.
/// [Tim Stinchcombe's analysis] derives the small-signal response of the
/// ladder core with the feedback loop open. He treats the bottom capacitance
/// as half the other three, equivalent to 16.5 nF here. With complex frequency
/// `s` normalized to the model's cutoff, the resulting denominator is
///
/// ```text
/// D(s) = s^4 + 2^(11/4) s^3 + 10 sqrt(2) s^2 + 2^(13/4) s + 1.
/// ```
///
/// The roots of `D(s)` are real and negative. Their approximate magnitudes are
/// the four `STAGE_POLES` values inherited from [CHOMPI's 303 voice]. At a
/// ladder cutoff of 1 kHz, for example, the four digital sections target 128,
/// 1,038, 2,325, and 3,236 Hz. Cascading those sections models the response
/// of the coupled ladder. Each digital state belongs to one factor of that
/// response, so there is no individual capacitor voltage to read out of it.
///
/// ### Why the stock filter rings
///
/// Trace the loop from C26 through Q21, Q19, and the audio section of the
/// resonance pot, VR4. Its wiper sends the signal back through C15, R67,
/// and Q18 to Q12. Near one frequency, the phase shifts around the loop
/// bring the returning signal into step with the previous cycle. Turning
/// up resonance lets more of each cycle survive the trip. A sawtooth edge
/// or pulse edge can start a ringing tone there. If the returning cycle
/// is smaller, the ringing dies away when excitation stops. Self-oscillation
/// begins when the loop can replenish the whole cycle by itself.
///
/// [Tadao Kikumoto] recalls deliberately limiting the resonance range. He
/// wanted the stock instrument to reach the squelchy setting while keeping
/// self-oscillation out of the player's range. A useful circuit comparison
/// is [Robin Whittle's Devil Fish modification]: it can double the available
/// feedback and let the filter oscillate on its own at mid and high cutoff
/// settings. The other section of VR4 shapes the [accent sweep](crate::envelopes#why-repeated-accents-squelch-harder).
/// On an accented note it moves the frequency at which the ringing is heard.
///
/// We can locate the threshold exactly in a simplified version of the
/// model above. Take the linear, continuous-time ladder at fixed cutoff
/// with unity DC gain, and use `k` for the feedback multiplier with the
/// subtraction sign used in Rust. In these normalized units,
///
/// ```text
/// y = (x - k*y) / D(s)
/// y/x = 1 / (D(s) + k)
/// ```
///
/// A sustained sinusoid with no input is possible when `D(j*w) + k = 0`,
/// with `j² = -1` and `w` the normalized angular frequency. The imaginary
/// part vanishes at `w² = 2^(13/4) / 2^(11/4) = sqrt(2)`. Substituting
/// into the real part gives `w^4 - 10*sqrt(2)*w² + 1 = 2 - 20 + 1 = -17`.
/// The critical feedback multiplier is therefore `k = 17`. After one
/// complete trip around the loop the amplitude ratio `|k / D(j*w)|` is one.
/// In Rust, `k = max_loop_gain * resonance`. The stock setting reaches
/// 16.5 at the end of the knob's travel, for an amplitude ratio of 16.5/17,
/// about 97% at the critical frequency in this ideal loop.
///
/// The threshold of 17 belongs to that four-pole calculation. The renderer
/// also has a 12 Hz high-pass in the feedback path, lower and upper limits
/// on the digital pole frequencies, and saturating stages. Its actual
/// ringing depends on cutoff and sample rate. The dimensionless value
/// 16.5 comes from [CHOMPI's full-resonance setting].
///
/// For example, excite the stock ladder at full resonance with one host
/// frame of amplitude 0.1, then feed it zero for two seconds. Measure at
/// the summed filter ticks, before the VCA, keeping the target fixed. At
/// 48 kHz host rate (96 kHz filter rate) and a 1 kHz target, the peak
/// magnitude in the last 100 ms falls below `1e-8`. At a 40 Hz target,
/// the lowest digital pole would be `0.128 * 40 = 5.12` Hz and is clamped
/// to 10 Hz. The altered filter sustains a tone near 59 Hz with a peak
/// near 0.10 in that same window. Both direct and compact stock paths show
/// it. This is a software result at a custom cutoff below the faceplate's
/// range. Measuring after the VCA would hide the filter's response as the
/// gate closes.
///
/// ### From the poles to one filter tick
///
/// The [Rust voice implementation] advances the oscillator and envelopes once
/// per host frame and samples the cutoff target every fourth frame. It takes
/// two filter ticks per frame, holding the oscillator input for both.
/// For each section frequency `f` and
/// this doubled rate `F`, `update_cutoff_coefficients` computes a trapezoidal
/// coefficient `G = h / (1 + h)` with `h = tan(pi * f / F)`. The Rust helper
/// evaluates a rational approximation to this coefficient.
///
/// `DiodeLadder::stage` advances one section. For input `x`, coefficient `G`,
/// and saved state `z`, its output is `y = z + G * (x - z)`. It stores
/// `z + 2 * G * (x - z)` for the next tick. Expand this update through all
/// four linear sections and the output becomes `y = gamma * u + sigma`.
/// Here `u` is the ladder input, `gamma` is the product of the four
/// coefficients, and `sigma` is the contribution from the four saved states.
///
/// Resonance makes that input depend on the output of the same tick.
/// In `DiodeLadder::process`, `k` is the feedback gain and `hp` holds a slow
/// average of the output. Subtracting that average gives the high-pass
/// feedback signal. Substituting the cascade output into the feedback equation
/// gives the ladder input for the current oscillator sample `x`.
///
/// ```text
/// u = x - k * (y - hp)
///   = (x + k * (hp - sigma)) / (1 + k * gamma).
/// ```
///
/// The renderer uses this linear estimate to drive the nonlinear stages.
/// Saturating curves round the input and stage peaks to approximate overload.
/// Individual transistor currents and component tolerances lie outside the
/// model. At the stock stage drive of 0.75, [`Tb303::with_compact_ladder`](crate::Tb303::with_compact_ladder)
/// combines the input and first-stage saturation into one fitted curve.
/// Its error is measured against the direct software curves.
///
/// The [FM-1 Pump Panel measurements] give an example of what that distinction
/// means in practice. Across 345,600 frames of accented square-wave slides at
/// 95% resonance, the RMS difference between software revisions was 113 dB
/// below the clean tap and 110 dB below the driven tap. How closely the
/// driven model follows the breakup of a physical TB-303 at high resonance
/// remains an open question in that comparison.
///
/// [Roland service notes]: https://www.synfo.nl/servicemanuals/Roland/ROLAND_TB-303_SERVICE_NOTES.pdf#page=5
/// [Tim Stinchcombe's analysis]: https://www.timstinchcombe.co.uk/index.php?pge=diode
/// [Tadao Kikumoto]: https://futuremusic.com/2022/11/revisiting-the-roland-tb-303-origin-story/
/// [Robin Whittle's Devil Fish modification]: https://notebook.zoeblade.com/Downloads/Documentation/RWI/Devil_Fish_owners_manual.pdf#page=5
/// [CHOMPI's 303 voice]: https://github.com/theotherson/chompi-x0x/blob/40ec807728d4f5fbc9324d1bf41f76fb75f58854/code/src/x0x/voice.h#L55-L138
/// [CHOMPI's full-resonance setting]: https://github.com/theotherson/chompi-x0x/blob/40ec807728d4f5fbc9324d1bf41f76fb75f58854/code/src/x0x/voice.h#L32
/// [Rust voice implementation]: https://github.com/wavegraph-audio/wavegraph/blob/main/instruments/wavegraph-303/src/voice.rs
/// [FM-1 Pump Panel measurements]: https://github.com/wavegraph-audio/wavegraph/blob/d282390d207bdaa3292dc9ec39e2587e3e034af8/wavegraph-fm1/PERFORMANCE.md#pump-panel-with-two-tr-909s-on-982ce13e42
///
/// ## From the filter to the VCA
///
/// Follow the two plates of C26 through coupling capacitors C25 and C27.
/// The transistor pair Q21 senses the voltage difference. Q19 buffers one
/// side of its output and drives C14. From there C21 and R121 carry audio
/// to IC15, the BA662A. A second path through C20 and R122 reaches the same
/// input from the resonance wiper. That wiper also feeds Q18 through C15
/// and R67, closing the loop back to Q12. Turning resonance therefore
/// changes both the feedback and the signal presented to the amplifier.
///
/// The filter input is the oscillator times [`ladder_in`](Self::ladder_in)
/// and the panel drive gain `10^(filter_drive_db / 20)`. Raising that gain
/// pushes the ladder farther into saturation. The voice sums the two ladder
/// ticks, divides by `ladder_in`, and applies `0.4 * (1 + bass_makeup * k)`,
/// where `k = max_loop_gain * resonance`. This restores some of the low
/// end lost as resonance rises. An optional output high-pass removes a
/// one-pole average from the signal and applies 1.25x gain.
///
/// ### Inside the BA662A
///
/// IC15 is an operational transconductance amplifier. Its audio input is
/// a *voltage difference* and its output is a *current*. In [Open Music
/// Labs' electrical reconstruction], a mirror copies the control current
/// from pin 1 into the shared emitters of the input transistor pair. Call
/// that shared current `I_tail`. A small voltage between pins 3 and 2
/// steers a little more current down one branch and a little less down the
/// other. Output mirrors deliver the difference at pin 6. For an ideal
/// matched pair near zero differential input, the relation is approximately
///
/// ```text
/// g_m = I_tail / (2 * V_T)         amperes per volt
/// i_out = g_m * (v_3 - v_2)        amperes, positive out of pin 6
/// ```
///
/// `V_T` is the transistor thermal voltage, about 26 mV at room temperature.
/// Doubling the control current approximately doubles the audio current for
/// the same small input. On the 303 board, pins 6 and 7 share a resistive
/// load that turns this current into a voltage. Pin 7 feeds the on-chip
/// buffer, and pin 8 drives C38 and the volume control.
///
/// In [the Rust renderer][Rust voice implementation], `y` is already the
/// filtered audio sample. For a fixed load `R`, small-signal voltage gain
/// is proportional to `R * g_m`. Ohms times amperes per volt gives a
/// dimensionless multiplier. Doubling `g_m` adds about 6 dB of gain for
/// the same small signal. WaveGraph works directly with this relative gain.
/// `Contours::amplify(y)` produces `y * amplitude * accent_gain`, and
/// the renderer applies a fixed `0.265` voice trim before the [`Muffler`](crate::Muffler)
/// and overdrive. The physical VCA adds accent current to the gate
/// envelope's contribution. The model multiplies by a [smoothed accent
/// boost](crate::envelopes). It uses one nominal gain response, with no
/// per-chip transconductance grade, input offset, or large-signal transfer
/// curve for the BA662A.
///
/// ### What the paint dots meant
///
/// An input offset is the small differential voltage needed to balance a
/// real pair. With the audio input silent, an offset can still produce a
/// change at the output when the envelope opens the VCA. Roland's [Jupiter-4
/// service supplement] distinguishes the lower-offset A suffix from the
/// B suffix. It also describes a separate factory test that grouped chips
/// by transconductance. Parts from the same group got the same paint color.
/// The [Jupiter-4 grade chart] runs from brown at the low end to white at
/// the high end. Matching four chips kept the portamento times of its four
/// voices together. Roland even allowed surplus graded chips in positions
/// that accepted an ungraded part.
///
/// Which dot belongs in a 303? Its [parts list] gives IC15 as `15229802`,
/// BA662(A), without a color. The [SH-101 parts list] explicitly specifies
/// a white dot on its offset-selected BA662A. [Open Music Labs' bench
/// measurements] found 30 microvolts of input offset on one chip taken
/// from a TB-303. They give no paint color or factory acceptance limit for
/// that instrument.
///
/// [Open Music Labs' electrical reconstruction]: https://www.openmusiclabs.com/wiki/x0xb0x/#ba662-internal-wiring
/// [Jupiter-4 service supplement]: https://www.synfo.nl/servicemanuals/Roland/JP-4_SERVICE_NOTES.pdf#page=26
/// [Jupiter-4 grade chart]: https://www.synfo.nl/servicemanuals/Roland/JP-4_SERVICE_NOTES.pdf#page=20
/// [parts list]: https://notebook.zoeblade.com/Downloads/Documentation/Roland/TB-303_service_notes.pdf#page=8
/// [SH-101 parts list]: https://www.manuals.fdiskc.com/tree/Roland/Roland%20SH101%20Service%20Manual.pdf#page=10
/// [Open Music Labs' bench measurements]: https://www.openmusiclabs.com/wiki/BA662/#offset-voltage
#[derive(Debug, Clone, Copy)]
pub struct VoiceParams {
    /// Base filter setting in Hz, before the 1.6x calibration and both envelope sweeps.
    pub cutoff_hz: f32,
    /// Resonance amount, from 0 to 1. Sets both [audio feedback](Self#why-the-stock-filter-rings)
    /// and the [accent sweep's discharge time](crate::envelopes#why-repeated-accents-squelch-harder).
    pub resonance: f32,
    /// Filter-envelope depth in octaves.
    pub env_oct: f32,
    /// Unaccented filter-envelope decay in seconds, measured to about 1% of peak.
    pub decay_s: f32,
    /// VCA attack time constant in seconds.
    pub attack_s: f32,
    /// Oscillator gain into the resonant filter, in dB above stock level (0 to 36).
    pub filter_drive_db: f32,
    /// Accent amount, from 0 to 1.
    pub accent: f32,
    /// Tuning offset in semitones.
    pub tuning_st: f32,
    /// Time in seconds to cross about 95% of a legato pitch interval.
    pub slide_s: f32,
    /// Oscillator waveform. The voice crossfades when this changes.
    pub waveform: Waveform,
    /// Pulse duty cycle, normally 0.05 to 0.95.
    pub pulse_width: f32,
    /// Ladder feedback gain at full resonance. Defaults to 16.5 in the
    /// [model's normalized units](Self#why-the-stock-filter-rings).
    pub max_loop_gain: f32,
    /// Drive of each stage's saturating curve. Zero leaves the stages linear.
    pub stage_drive: f32,
    /// Fraction of the low-frequency loss compensated at resonance.
    pub bass_makeup: f32,
    /// Positive gain feeding the nonlinear ladder.
    pub ladder_in: f32,
    /// Post-filter high-pass cutoff in Hz. Zero bypasses it.
    pub post_hp_hz: f32,
}

impl Default for VoiceParams {
    fn default() -> Self {
        Self {
            cutoff_hz: 500.0,
            resonance: 0.5,
            env_oct: 2.0,
            decay_s: 0.6,
            attack_s: 0.0015,
            filter_drive_db: 0.0,
            accent: 0.5,
            tuning_st: 0.0,
            slide_s: 0.06,
            waveform: Waveform::Sawtooth,
            pulse_width: 0.5,
            max_loop_gain: 16.5,
            stage_drive: 0.75,
            bass_makeup: 0.5,
            ladder_in: 0.4,
            post_hp_hz: 120.0,
        }
    }
}

/// Four digital one-pole sections sharing a resonance feedback loop.
/// The [diode ladder walkthrough](crate::VoiceParams#diode-ladder-filter)
/// explains the circuit and the small-signal model.
#[derive(Debug)]
struct DiodeLadder {
    rate: f32,
    radians_per_hz: f32,
    cutoff_hz: f32,
    mode: LadderMode,
    state: [f32; 4],
    coeff: [f32; 4],
    sigma_weights: [f32; 4],
    gamma: f32,
    feedback_recip: f32,
    hp: f32,
    hp_coef: f32,
    stage_drive: f32,
    stage_recip: f32,
}

/// Select the stage calibration once per span. The state guard needs a
/// valid prewarp interval, from 10 Hz to 0.45 times the internal rate.
#[derive(Clone, Copy, Debug)]
enum LadderMode {
    Direct,
    Checked,
    Guarded,
}

impl LadderMode {
    fn for_span(compact: bool, drive: f32, rate: f32) -> Self {
        if !compact || drive != 0.75 {
            Self::Direct
        } else if rate >= 23.0 {
            Self::Guarded
        } else {
            Self::Checked
        }
    }
}

/// Monophonic oscillator, resonant ladder, envelopes, accent circuit, and glide.
#[derive(Debug)]
pub(crate) struct Voice {
    sr: f32,
    phase: f32,
    square_mix: f32,
    pitch: f32,
    target: f32,
    ladder: DiodeLadder,
    compact: bool,
    until_cutoff: u8,
    waveform_slew: f32,
    envelopes: Envelopes,
    post_lp: f32,
    sliding: bool,
    glide_coefficient: CachedCoefficient,
    post_hp_coefficient: CachedCoefficient,
    cutoff_octaves: CachedCoefficient,
    tuned_increment: CachedCoefficient,
    oscillator_drive: CachedCoefficient,
}

// The FM-1 usually stays inside the input rails. Put the rare return off
// the straight-line path so both unrolled ticks fall through to the fit.
#[cold]
fn input_rail(x: f32) -> f32 {
    (49.0_f32 / 57.0).copysign(x)
}

// At stock drive, the input clip feeds the first stage clip with no state
// update between them. Writing T for fast_tanh, their composition is
// T(0.75 * T(x)) / 0.75. The inner clip reaches +/-1 at |x| = 3, where
// the composition reaches +/-49/57. Inside the rails, x times a rational
// function of x^2 preserves odd symmetry and a slope of one at the origin.
// stock_ladder_fits_follow_the_two_direct_clippers checks the fit against
// the two software clips to within 0.00003 over its input sweep.
#[inline(always)]
fn stock_input(x: f32) -> f32 {
    // Use the square already needed by the two polynomials. The f32 just
    // below 3 is 3 - 2^-22. Its square is more than one ulp below 9.
    let z = x * x;
    if z >= 9.0 {
        return input_rail(x);
    }

    x * (1.0 + z * (0.377_580_77 + 0.011_424_99 * z)) / (1.0 + z * (0.840_034_1 + 0.123_675_29 * z))
}

// The other stages each have one clip. Substituting 0.75 * x into fast_tanh
// and dividing by 0.75 gives x * (48 + x^2) / (48 + 9 * x^2) before the
// rail. The argument reaches 3 at |x| = 4, so the output levels off at +/-4/3.
#[inline(always)]
fn stock_stage(x: f32) -> f32 {
    if x.abs() >= 4.0 {
        (4.0_f32 / 3.0).copysign(x)
    } else {
        stock_interior(x)
    }
}

// With z = x^2 the derivative is 9*(16-z)^2 / (48+9*z)^2. The curve
// increases up to the rail, so its magnitude never exceeds 4/3 inside.
#[inline(always)]
fn stock_interior(x: f32) -> f32 {
    let z = x * x;
    x * (48.0 + z) / (48.0 + 9.0 * z)
}

impl Voice {
    /// Initialize at the host's physical sample rate, in Hz.
    #[must_use]
    pub(crate) fn new(sample_rate: f32) -> Self {
        Self {
            sr: sample_rate,
            phase: 0.0,
            square_mix: 0.0,
            pitch: 36.0,
            target: 36.0,
            compact: false,
            ladder: DiodeLadder {
                rate: 2.0 * sample_rate,
                radians_per_hz: core::f32::consts::PI / (2.0 * sample_rate),
                cutoff_hz: f32::NAN,
                mode: LadderMode::Direct,
                state: [0.0; 4],
                coeff: [0.5; 4],
                sigma_weights: [0.0; 4],
                gamma: 0.0,
                feedback_recip: 1.0,
                hp: 0.0,
                hp_coef: tau_to_coef(
                    1.0 / (2.0 * core::f32::consts::PI * 12.0),
                    2.0 * sample_rate,
                ),
                stage_drive: 0.0,
                stage_recip: 0.0,
            },
            until_cutoff: 0,
            waveform_slew: tau_to_coef(0.0015, sample_rate),
            envelopes: Envelopes::new(sample_rate),
            post_lp: 0.0,
            sliding: false,
            glide_coefficient: CachedCoefficient::EMPTY,
            post_hp_coefficient: CachedCoefficient::EMPTY,
            cutoff_octaves: CachedCoefficient::EMPTY,
            tuned_increment: CachedCoefficient::EMPTY,
            oscillator_drive: CachedCoefficient::EMPTY,
        }
    }
}

impl DiodeLadder {
    fn reset(&mut self) {
        self.state = [0.0; 4];
        self.hp = 0.0;
    }

    fn set_feedback(&mut self, k: f32) {
        self.feedback_recip = 1.0 / (1.0 + k * self.gamma);
    }

    fn set_drive(&mut self, drive: f32) {
        if drive == self.stage_drive {
            return;
        }

        self.stage_drive = drive;
        self.stage_recip = if drive > 0.0 { 1.0 / drive } else { 0.0 };
    }

    fn set_cutoff(&mut self, wc_hz: f32, k: f32) {
        // The span already applied k. Only a new cutoff can change gamma.
        if self.cutoff_hz != wc_hz {
            self.update_cutoff_coefficients(wc_hz);
            self.set_feedback(k);
        }
    }

    // SAFETY: The FM-1 startup copies this section into executable SRAM.
    #[cfg_attr(
        all(target_os = "none", feature = "fm1-ram-code"),
        allow(unsafe_code),
        unsafe(link_section = ".data.wavegraph_audio"),
        inline(never)
    )]
    fn update_cutoff_coefficients(&mut self, wc_hz: f32) {
        // At the internal rate F = 2 * sample_rate, a pole at f Hz needs
        // h = tan(pi * f / F) after bilinear prewarping. ladder_coefficient
        // approximates G = h / (1 + h), the input weight used by stage().
        // Clamp each scaled pole before prewarping, below Nyquist (F / 2).
        self.cutoff_hz = wc_hz;
        for (coeff, pole) in self.coeff.iter_mut().zip(STAGE_POLES) {
            let f = clamp(wc_hz * pole, 10.0, 0.45 * self.rate);
            *coeff = crate::dsp::ladder_coefficient(f * self.radians_per_hz);
        }

        // With the states held fixed, one linear section gives G*x + (1-G)*z.
        // Substitute this four times. The current input passes through all
        // four gains (gamma). Each old state passes through only the stages
        // downstream of it. For z0 the weight is (1-a)*b*c*d, while for z3
        // it is 1-d. Cache those weights until the cutoff changes.
        let [a, b, c, d] = self.coeff;
        let cd = c * d;
        self.gamma = (a * b) * cd;
        self.sigma_weights = [b * cd * (1.0 - a), cd * (1.0 - b), d * (1.0 - c), 1.0 - d];
    }

    fn saturate(&self, x: f32) -> f32 {
        if self.stage_drive > 0.0 {
            let y = fast_tanh(self.stage_drive * x);
            if self.stage_recip.is_finite() {
                y * self.stage_recip
            } else {
                // A subnormal drive can overflow its reciprocal.
                y / self.stage_drive
            }
        } else {
            x
        }
    }

    // One trapezoidal one-pole step. With h the prewarped pole coefficient,
    // y = z + h*(x-y). Solving for the change from the saved state gives
    // v = y-z = G*(x-z), where G = h/(1+h) is passed here as g.
    // Saving z_next = y+v carries this tick's half-step into the next one.
    // Consecutive outputs then differ by v_previous + v_current, the sum of
    // the two half-steps in the trapezoidal rule.
    fn stage(x: f32, g: f32, z: &mut f32) -> f32 {
        let v = g * (x - *z);
        let y = v + *z;
        *z = y + v;
        y
    }

    // Keep bypass and the tiny-drive division fallback outside the SRAM renderer.
    #[inline(never)]
    fn exceptional_stages(&mut self, input: f32) -> f32 {
        let a = Self::stage(self.saturate(input), self.coeff[0], &mut self.state[0]);
        let b = Self::stage(self.saturate(a), self.coeff[1], &mut self.state[1]);
        let c = Self::stage(self.saturate(b), self.coeff[2], &mut self.state[2]);
        Self::stage(self.saturate(c), self.coeff[3], &mut self.state[3])
    }

    // A single test can cover all three interstage clips in both ticks.
    // Each stage input is bounded by 4/3. For the first stage, even the
    // fitted stock_input stays below one. For t = |u| <= 3 its denominator
    // dominates its numerator by adding the following bounds after
    // multiplying the second by t^2 and the third by t^4.
    //   1 + 0.25*t^2 >= t,   0.59 + 0.089*t^2 > 0.378*t,
    //   0.12367529 - 0.089 > 3*0.01142499.
    //
    // At internal rates F >= 23 Hz, the 10 Hz floor fits below 0.45*F.
    // Thus z = (pi*f/F)^2 < 2. In tan_terms the numerator is at most
    // sqrt(2)*135135 and the denominator decreases to 22771 at z = 2.
    // This bounds g = p/(p+q) below 0.895, including rounding margin.
    //
    // Each output y = (1-g)*state + g*input is a convex combination.
    // Start the first three states inside +/-2 and all three outputs
    // stay inside +/-2 on tick one. The updated state is
    // (1-2g)*state + 2g*input. For g <= 1/2 it is still inside +/-2.
    // Otherwise its magnitude is at most 0.79*2 + 1.79*4/3 < 3.97.
    // The second tick therefore stays inside +/-4 with room for rounding.
    // Stage four only feeds the independently clipped input on the next tick.
    #[inline(always)]
    fn inside_rails(&self) -> bool {
        // Bit 30 is the high exponent bit of binary32. It is clear exactly
        // when |state| < 2. Both infinities and NaNs fail this test.
        let [a, b, c, _] = self.state;
        (a.to_bits() | b.to_bits() | c.to_bits()) & (1 << 30) == 0
    }

    // Use one copy of the two-tick kernel for the clean-tap and single-output voices.
    // SAFETY: The FM-1 startup copies this section into executable SRAM.
    #[cfg_attr(
        all(target_os = "none", feature = "fm1-ram-code"),
        allow(unsafe_code),
        unsafe(link_section = ".data.wavegraph_audio"),
        inline(never)
    )]
    fn pair(&mut self, x: f32, k: f32) -> f32 {
        match self.mode {
            LadderMode::Guarded if self.inside_rails() => {
                self.process(x, k, Some(stock_interior)) + self.process(x, k, Some(stock_interior))
            }
            LadderMode::Guarded | LadderMode::Checked => self.checked_pair(x, k),
            LadderMode::Direct => self.direct_pair(x, k),
        }
    }

    #[cold]
    #[inline(never)]
    fn checked_pair(&mut self, x: f32, k: f32) -> f32 {
        self.process(x, k, Some(stock_stage)) + self.process(x, k, Some(stock_stage))
    }

    // Keep the direct calibration path out of the FM-1's limited audio SRAM.
    #[inline(never)]
    fn direct_pair(&mut self, x: f32, k: f32) -> f32 {
        self.process(x, k, None) + self.process(x, k, None)
    }

    #[inline(always)]
    fn process(&mut self, x: f32, k: f32, stock_clip: Option<fn(f32) -> f32>) -> f32 {
        // At the start of this tick the four states are known. Their weighted
        // sum, sigma, is the linear cascade's output for zero input.
        let [a, b, c, d] = self.sigma_weights;
        let sigma = a * self.state[0] + b * self.state[1] + c * self.state[2] + d * self.state[3];

        // Estimate the feedback using the linear cascade. For ladder input u
        // and output estimate y, both equations describe the current tick.
        //   y = gamma*u + sigma
        //   u = x - k*(y-hp)
        // Substitution gives (1+k*gamma)*u = x + k*(hp-sigma). The stored
        // reciprocal supplies the division. Using the previous tick's y here
        // introduced enough delay for resonance to run away above about 6 kHz
        // in the upstream implementation.
        let output = if let Some(clip) = stock_clip {
            let u = (x + k * (self.hp - sigma)) * self.feedback_recip;

            // With u fixed, advance the nonlinear cascade. stock_input folds
            // the input and first stage clips together at the stock drive.
            let a = Self::stage(stock_input(u), self.coeff[0], &mut self.state[0]);
            let b = Self::stage(clip(a), self.coeff[1], &mut self.state[1]);
            let c = Self::stage(clip(b), self.coeff[2], &mut self.state[2]);
            Self::stage(clip(c), self.coeff[3], &mut self.state[3])
        } else {
            // Eliminating u gives (1+k*gamma)*y = gamma*(x+k*hp) + sigma.
            // Recover u from that estimate, clip the input, then apply the
            // configured drive at each stage. Both paths estimate feedback
            // before saturation, so neither solves the full nonlinear loop.
            let y_est = (self.gamma * (x + k * self.hp) + sigma) * self.feedback_recip;
            let input = fast_tanh(x - k * (y_est - self.hp));
            self.direct_stages(input)
        };

        // hp tracks the slow part of the actual output with a 12 Hz low-pass.
        // On the next tick, subtracting hp high-passes the signal fed back
        // through the resonance loop.
        self.hp += (output - self.hp) * self.hp_coef;
        output
    }

    #[inline(never)]
    fn direct_stages(&mut self, input: f32) -> f32 {
        if self.stage_drive > 0.0 && self.stage_recip.is_finite() {
            let drive = self.stage_drive;
            let reciprocal = self.stage_recip;
            let scaled = |value| fast_tanh(drive * value) * reciprocal;

            let a = Self::stage(scaled(input), self.coeff[0], &mut self.state[0]);
            let b = Self::stage(scaled(a), self.coeff[1], &mut self.state[1]);
            let c = Self::stage(scaled(b), self.coeff[2], &mut self.state[2]);
            Self::stage(scaled(c), self.coeff[3], &mut self.state[3])
        } else {
            self.exceptional_stages(input)
        }
    }
}

impl Voice {
    pub(crate) fn use_compact_ladder(&mut self) {
        self.compact = true;
    }

    /// Reset oscillator phase, gates, and envelopes as in the upstream transport reset.
    pub(crate) fn reset(&mut self) {
        self.phase = 0.0;
        self.ladder.reset();
        self.until_cutoff = 0;
        self.envelopes.reset();
        self.pitch = self.target;
        self.sliding = false;
    }

    /// Trigger a MIDI note. A slide from an open gate carries the envelopes across.
    pub(crate) fn note_on(&mut self, note: u8, accent: bool, slide: bool) {
        self.target = f32::from(note);
        self.sliding = slide && self.envelopes.gate;
        if !self.sliding {
            self.pitch = self.target;
        }
        self.envelopes.note_on(accent, slide);
    }

    /// Release the gate.
    pub(crate) fn note_off(&mut self) {
        self.envelopes.note_off();
    }

    #[cfg(test)]
    fn render_add(&mut self, p: &VoiceParams, out: &mut [f32]) {
        self.render_with(p, out, |dst, sample| *dst += sample);
    }

    pub(crate) fn skip_silence(&mut self, p: &VoiceParams, frames: usize) -> bool {
        if self.envelopes.silent() {
            self.envelopes.advance_silence(p, frames);
            return true;
        }
        false
    }

    pub(crate) fn render_with<S>(
        &mut self,
        p: &VoiceParams,
        out: &mut [S],
        mut write: impl FnMut(&mut S, f32),
    ) -> Option<usize> {
        // The panel settings are constant until the next event. Prepare each
        // coefficient once per span and reuse it when its input is unchanged.
        // Glide closes 1 - exp(-3) of the interval in slide_s seconds.
        let sample_rate = self.sr;
        let glide_rate = if self.sliding {
            self.glide_coefficient
                .get(p.slide_s, || tau_to_coef(p.slide_s / 3.0, sample_rate))
        } else {
            1.0
        };
        let envelopes = self.envelopes.coefficients(p);

        // A change of d dB scales oscillator amplitude by 10^(d/20).
        // In base two the same gain is 2^(d / (20 * log10(2))).
        let input_gain = p.ladder_in
            * self.oscillator_drive.get(p.filter_drive_db, || {
                fast_exp2(p.filter_drive_db / (20.0 * core::f32::consts::LOG10_2))
            });
        let k = p.max_loop_gain * p.resonance;
        self.ladder.set_drive(p.stage_drive);
        // A control event splits the span. Both ticks of every frame use
        // the same calibration, even while the cutoff and envelopes move.
        self.ladder.mode = LadderMode::for_span(self.compact, p.stage_drive, self.ladder.rate);

        // Resonance can change on an event boundary before the next cutoff update.
        self.ladder.set_feedback(k);

        // For a one-pole filter at f Hz, the time constant is 1 / (2*pi*f).
        // The output high-pass below subtracts this low-pass estimate.
        let post_hp = if p.post_hp_hz > 0.0 {
            self.post_hp_coefficient.get(p.post_hp_hz, || {
                tau_to_coef(
                    1.0 / (2.0 * core::f32::consts::PI * p.post_hp_hz),
                    sample_rate,
                )
            })
        } else {
            0.0
        };

        // Fixed notes share one phase increment for the span. A slide needs a
        // new one each frame because the smoothing acts on pitch in semitones.
        let base_oct = self.cutoff_octaves.get(p.cutoff_hz, || p.base_octaves());
        let note = self.target + p.tuning_st;
        let fixed_inc = self
            .tuned_increment
            .get(note, || midi_to_hz(note) / sample_rate);
        let square = f32::from(p.waveform == Waveform::Square);
        // A slice index is always smaller than usize::MAX. Keep just the
        // index live through the oscillator and both ladder ticks.
        let mut last_cycle = usize::MAX;

        // These kernels each own a different part of the voice. WGL
        // connects them and supplies the frame index only to the VCO.
        let env = &mut self.envelopes;
        let rates = || &envelopes;
        let mut glide = || {
            if self.sliding {
                self.pitch += (self.target - self.pitch) * glide_rate;
                midi_to_hz(self.pitch + p.tuning_st) / self.sr
            } else {
                fixed_inc
            }
        };

        // The countdown belongs to the voice, so a control event between
        // updates cannot move the next cutoff sample. None tells the
        // ladder to hold its coefficients without repeating the prewarp.
        let mut cutoff = |levels: Contours| {
            if self.until_cutoff == 0 {
                self.until_cutoff = 3;
                Some(levels.cutoff_hz(p, base_oct))
            } else {
                self.until_cutoff = self.until_cutoff.saturating_sub(1);
                None
            }
        };

        // Keep one phase for both waveforms. Report the latest wrap
        // relative to this span so an oscilloscope can align its trace.
        let mut vco = |inc: f32, frame| {
            self.square_mix += (square - self.square_mix) * self.waveform_slew;
            self.phase += inc;
            if self.phase >= 1.0 {
                self.phase -= 1.0;
                last_cycle = frame;
            }
            Self::osc(self.phase, inc, self.square_mix, p.pulse_width)
        };

        // Hold the driven oscillator for two ticks at twice the host
        // rate. The second tick needs the first tick's feedback state.
        // Both use the same cutoff and the downstream trim expects a sum.
        let drive = |x: f32| x * input_gain;
        let mut ladder = |x, hz| {
            if let Some(hz) = hz {
                self.ladder.set_cutoff(hz, k);
            }
            self.ladder.pair(x, k)
        };

        // Where the open-loop response is near unity and the 12 Hz
        // feedback high-pass passes the signal, linear feedback reduces
        // gain toward 1 / (1 + k). Undo the input calibration before
        // restoring part of that loss.
        let makeup = |y: f32| (y / p.ladder_in) * (0.4 * (1.0 + p.bass_makeup * k));

        // Track the slow component and subtract it for AC coupling.
        let mut coupling = |y: f32| {
            if post_hp > 0.0 {
                self.post_lp += (y - self.post_lp) * post_hp;
                1.25 * (y - self.post_lp)
            } else {
                y
            }
        };

        // Apply the VCA envelope, accent gain, and fixed voice trim.
        let vca = |y, levels: Contours| levels.amplify(y) * 0.265;
        include!(concat!(env!("OUT_DIR"), "/voice.rs"));
        (last_cycle != usize::MAX).then_some(last_cycle)
    }

    fn osc(phase: f32, inc: f32, square: f32, pw: f32) -> f32 {
        // The ideal saw rises from -1 to +1. Subtract a short correction on
        // either side of the downward jump to reduce aliases at the wrap.
        let saw = 2.0 * phase - 1.0 - Self::blep(phase, inc);
        if square < 1e-4 {
            return saw;
        }

        // A second saw wraps pw turns earlier. Subtracting cancels the slopes.
        let mut p2 = phase + pw;
        if p2 >= 1.0 {
            p2 -= 1.0;
        }
        let saw2 = 2.0 * p2 - 1.0 - Self::blep(p2, inc);

        // Away from the corrected edges, the pulse is -2*pw for 1-pw of
        // the cycle and 2*(1-pw) for pw. The two signed areas sum to zero.
        let pulse = 0.7 * (saw - saw2);

        if square > 0.9999 {
            pulse
        } else {
            saw + (pulse - saw) * square
        }
    }

    #[inline(always)]
    fn blep(t: f32, dt: f32) -> f32 {
        // Phase t is in turns and dt is one frame's advance. Only the two
        // frames straddling a wrap need a correction. Keep both lobes off
        // the fall-through path for the rest of the oscillator cycle.
        if t < dt {
            return Self::after_wrap(t / dt);
        }
        if t > 1.0 - dt {
            return Self::before_wrap((t - 1.0) / dt);
        }
        0.0
    }

    #[cold]
    fn after_wrap(t: f32) -> f32 {
        // In frames since the wrap, -(1-t)^2 vanishes at t = 1.
        t + t - t * t - 1.0
    }

    #[cold]
    fn before_wrap(t: f32) -> f32 {
        // Here t is negative. The matching (1+t)^2 vanishes at t = -1.
        t * t + t + t + 1.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Keep the original four independent saturate calls as the reference for
    // both normal scaling and the bypass/division paths.
    fn original_ladder_process(ladder: &mut DiodeLadder, x: f32, k: f32) -> f32 {
        let [a, b, c, d] = ladder.sigma_weights;
        let sigma =
            a * ladder.state[0] + b * ladder.state[1] + c * ladder.state[2] + d * ladder.state[3];
        let y_est = (ladder.gamma * (x + k * ladder.hp) + sigma) * ladder.feedback_recip;
        let input = fast_tanh(x - k * (y_est - ladder.hp));
        let a = DiodeLadder::stage(
            ladder.saturate(input),
            ladder.coeff[0],
            &mut ladder.state[0],
        );
        let b = DiodeLadder::stage(ladder.saturate(a), ladder.coeff[1], &mut ladder.state[1]);
        let c = DiodeLadder::stage(ladder.saturate(b), ladder.coeff[2], &mut ladder.state[2]);
        let output = DiodeLadder::stage(ladder.saturate(c), ladder.coeff[3], &mut ladder.state[3]);
        ladder.hp += (output - ladder.hp) * ladder.hp_coef;
        output
    }

    #[test]
    fn ladder_stage_specialization_preserves_output_and_all_states() {
        // Include both sides of reciprocal overflow among the subnormal
        // drives, signed zero, bypass, and the FM-1's fixed drive of 0.75.
        const DRIVES: [f32; 19] = [
            0.0,
            -0.0,
            -0.75,
            f32::from_bits(1),
            f32::from_bits(0x001f_ffff),
            f32::from_bits(0x0020_0000),
            f32::from_bits(0x0020_0001),
            f32::from_bits(0x007f_ffff),
            f32::MIN_POSITIVE,
            1e-30,
            0.0001,
            0.125,
            0.75,
            1.0,
            1.25,
            4.0,
            16.0,
            256.0,
            f32::MAX,
        ];
        const INPUTS: [f32; 16] = [
            -16.0,
            -3.000_001,
            -3.0,
            -2.999_999,
            -1.0,
            -f32::MIN_POSITIVE,
            -f32::from_bits(1),
            -0.0,
            0.0,
            f32::from_bits(1),
            f32::MIN_POSITIVE,
            1.0,
            2.999_999,
            3.0,
            3.000_001,
            16.0,
        ];
        let mut seed = 0x3a03_7da9_u32;
        for rate in [8000.0, 44_118.0, 96_000.0] {
            for start in 0..DRIVES.len() {
                let mut actual = Voice::new(rate).ladder;
                let mut expected = Voice::new(rate).ladder;
                for frame in 0..2048 {
                    let drive = DRIVES[(start + frame / 101) % DRIVES.len()];
                    let k = [0.0, 0.495, 4.95, 14.85, 16.5][frame / 13 % 5];
                    for ladder in [&mut actual, &mut expected] {
                        ladder.set_drive(drive);
                        if frame % 17 == 0 {
                            let cutoff =
                                [62.0, 110.0, 630.0, 2000.0, 6000.0, 16_000.0][frame / 17 % 6];
                            ladder.set_cutoff(cutoff, k);
                        } else {
                            ladder.set_feedback(k);
                        }
                        if frame % 509 == 0 {
                            ladder.reset();
                        }
                    }
                    seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                    let bytes = seed.to_le_bytes();
                    let random = f32::from(u16::from_le_bytes([bytes[2], bytes[3]]));
                    let input = if frame % 4 == 0 {
                        INPUTS[frame / 4 % INPUTS.len()]
                    } else {
                        random * (1.0 / 1024.0) - 32.0
                    };
                    let output = actual.process(input, k, None);
                    let reference = original_ladder_process(&mut expected, input, k);
                    assert!(
                        output.is_finite(),
                        "rate={rate}, drive={drive}, frame={frame}"
                    );
                    assert_eq!(output.to_bits(), reference.to_bits());
                    // These are all the state variables process can change;
                    // retaining them exactly also checks subsequent samples.
                    assert_eq!(
                        actual.state.map(f32::to_bits),
                        expected.state.map(f32::to_bits)
                    );
                    assert_eq!(actual.hp.to_bits(), expected.hp.to_bits());
                }
            }
        }
    }

    #[test]
    fn cached_coefficients_preserve_audio_and_clock_across_public_parameter_edits() {
        // Recomputing every coefficient is the original control-rate behavior.
        // Compare whole sample streams, not just cached coefficient values.
        for rate in [8000.0, 44_118.0, 96_000.0] {
            let mut cached = Voice::new(rate);
            let mut original = Voice::new(rate);
            let mut p = VoiceParams::default();
            for block in 0..180 {
                if block % 17 == 0 {
                    p.decay_s = [0.0, 0.05, 0.2, 0.6, 2.0][block / 17 % 5];
                }
                if block % 19 == 0 {
                    p.attack_s = [0.0, 0.0015, 0.060][block / 19 % 3];
                }
                if block % 23 == 0 {
                    p.slide_s = [0.0, 0.006, 0.06, 0.2][block / 23 % 4];
                }
                if block % 13 == 0 {
                    p.post_hp_hz = [0.0, 20.0, 120.0, 600.0][block / 13 % 4];
                }
                // Include continuous resonance modulation while other inputs
                // remain fixed, and return to previously cached settings.
                p.resonance = [0.0, 0.3, 0.6, 0.9, 1.0, 0.9, 0.6, 0.3][block % 8];
                p.waveform = if block % 29 >= 14 {
                    Waveform::Square
                } else {
                    Waveform::Sawtooth
                };
                for voice in [&mut cached, &mut original] {
                    match block % 30 {
                        0 => voice.note_on(36, false, false),
                        4 => voice.note_on(43, true, true),
                        8 => voice.note_on(50, false, true),
                        12 => voice.note_off(),
                        22 => voice.reset(),
                        _ => {}
                    }
                }
                p.cutoff_hz = [80.0, 500.0, 1600.0][block / 15 % 3];
                p.tuning_st = [0.0, -1.0, 0.5][block / 11 % 3];
                p.filter_drive_db = [0.0, 12.0, 36.0][block / 19 % 3];
                original.cutoff_octaves = CachedCoefficient::EMPTY;
                original.tuned_increment = CachedCoefficient::EMPTY;
                original.oscillator_drive = CachedCoefficient::EMPTY;
                original.glide_coefficient = CachedCoefficient::EMPTY;
                original.post_hp_coefficient = CachedCoefficient::EMPTY;
                original.envelopes.invalidate_coefficients();
                let frames = [1, 17, 32, 127, 128, 257][block % 6];
                let mut actual = [0.0_f32; 257];
                let mut expected = [0.0_f32; 257];
                let idle = cached.skip_silence(&p, frames);
                assert_eq!(idle, original.skip_silence(&p, frames));
                if !idle {
                    let cycle = cached.render_with(&p, &mut actual[..frames], |out, x| *out = x);
                    let reference =
                        original.render_with(&p, &mut expected[..frames], |out, x| *out = x);
                    assert_eq!(cycle, reference);
                }
                for (sample, reference) in actual[..frames].iter().zip(&expected[..frames]) {
                    assert!(sample.is_finite());
                    assert_eq!(sample.to_bits(), reference.to_bits());
                }
            }
        }
    }

    #[test]
    fn stock_clips_switch_at_the_original_rails() {
        for rail in [3.0_f32, 4.0] {
            for x in [rail.next_down(), rail, rail.next_up(), f32::MAX] {
                for signed in [x, -x] {
                    let squared = signed * signed >= rail * rail;
                    assert_eq!(signed.abs() >= rail, squared);
                    if rail == 4.0 && squared {
                        assert_eq!(stock_stage(signed), (4.0_f32 / 3.0).copysign(signed));
                    }
                }
            }
        }
    }

    #[test]
    fn stock_pair_matches_checked_ticks_at_state_and_cutoff_limits() {
        // A change back from a custom drive can leave any of the four
        // integrators outside the usual range. Only the first three matter
        // to the guard. Compare the carried state as well as the audio.
        let edge = 2.0_f32.next_down();
        for rate in [11.0, 22_050.0, 44_118.0, 96_000.0] {
            for cutoff in [5.0, 440.0, 16_000.0, 1.0e6] {
                let mut actual = Voice::new(rate).ladder;
                let mut reference = Voice::new(rate).ladder;
                let k = 4.0;
                for ladder in [&mut actual, &mut reference] {
                    ladder.set_drive(0.75);
                    ladder.mode = LadderMode::for_span(true, 0.75, ladder.rate);
                    ladder.set_cutoff(cutoff, k);
                }
                for index in 0..4 {
                    for state in [-12.0, -2.0, -edge, 0.0, edge, 2.0, 12.0] {
                        actual.state = [edge, -edge, edge, -edge];
                        actual.state[index] = state;
                        reference.state = actual.state;
                        assert_eq!(actual.inside_rails(), index == 3 || state.abs() < 2.0);
                        for x in [-32.0, 32.0, -0.5, 0.0, 0.5] {
                            let tap = actual.pair(x, k);
                            let checked = reference.checked_pair(x, k);
                            assert_eq!(tap.to_bits(), checked.to_bits());
                            assert_eq!(
                                actual.state.map(f32::to_bits),
                                reference.state.map(f32::to_bits)
                            );
                            assert_eq!(actual.hp.to_bits(), reference.hp.to_bits());
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn stock_ladder_fits_follow_the_two_direct_clippers() {
        for i in i16::MIN..=i16::MAX {
            let x = f32::from(i) / 4096.0;
            let first = fast_tanh(0.75 * fast_tanh(x)) / 0.75;
            let single = fast_tanh(0.75 * x) / 0.75;
            assert!((stock_input(x) - first).abs() < 0.000_03);
            // The folded stage curve differs only by floating-point rounding.
            assert!((stock_stage(x) - single).abs() < 0.000_000_5);
        }
        for drive in [0.0, 0.125, 0.74, 0.76, 2.0] {
            let mut a = Voice::new(44_118.0);
            let mut b = Voice::new(44_118.0);
            b.use_compact_ladder();
            let p = VoiceParams {
                stage_drive: drive,
                resonance: 0.95,
                waveform: Waveform::Square,
                ..VoiceParams::default()
            };
            for v in [&mut a, &mut b] {
                v.note_on(43, true, false);
            }
            let mut a_out = [0.0; 512];
            let mut b_out = [0.0; 512];
            a.render_add(&p, &mut a_out);
            b.render_add(&p, &mut b_out);
            assert_eq!(a_out, b_out);
        }
    }

    #[test]
    fn stage_reciprocal_matches_direct_scaling() {
        let mut voice = Voice::new(44_118.0);
        for drive in [0.0, f32::from_bits(1), 0.125, 0.75, 1.25, 4.0] {
            voice.ladder.set_drive(drive);
            for x in [-4.0, -1.0, -0.125, 0.0, 0.125, 1.0, 4.0] {
                let expected = if drive > 0.0 {
                    fast_tanh(drive * x) / drive
                } else {
                    x
                };
                let actual = voice.ladder.saturate(x);
                assert!((actual - expected).abs() <= 2e-7 * expected.abs().max(1.0));
            }
        }
    }

    #[test]
    fn feedback_reciprocal_tracks_resonance_and_cutoff_changes() {
        let mut p = VoiceParams {
            env_oct: 0.0,
            ..VoiceParams::default()
        };
        let mut voice = Voice::new(44_118.0);
        voice.note_on(36, false, false);
        voice.render_add(&p, &mut [0.0]);
        let gamma = voice.ladder.gamma;
        assert_eq!(voice.until_cutoff, 3);
        p.resonance = 0.93;
        voice.render_add(&p, &mut [0.0; 3]);
        assert_eq!(voice.ladder.gamma, gamma);
        let k = p.max_loop_gain * p.resonance;
        assert_eq!(voice.ladder.feedback_recip, 1.0 / (1.0 + k * gamma));

        // Change the loop gain on the frame that checks the same cutoff again.
        assert_eq!(voice.until_cutoff, 0);
        p.max_loop_gain = 8.0;
        voice.render_add(&p, &mut [0.0]);
        let k = p.max_loop_gain * p.resonance;
        assert_eq!(voice.ladder.gamma, gamma);
        assert_eq!(voice.ladder.feedback_recip, 1.0 / (1.0 + k * gamma));

        p.cutoff_hz = 2000.0;
        voice.render_add(&p, &mut [0.0; 4]);
        assert_ne!(voice.ladder.gamma, gamma);
        assert_eq!(
            voice.ladder.feedback_recip,
            1.0 / (1.0 + k * voice.ladder.gamma)
        );
    }

    #[test]
    fn cutoff_holds_every_fourth_contour_across_slides_and_release() {
        let rate = 24_000_000.0 / 544.0;
        let mut voice = Voice::new(rate);
        let mut preview = Envelopes::new(rate);
        let mut p = VoiceParams::default();
        voice.note_on(36, true, false);
        preview.note_on(true, false);

        // Split at every frame. A slide, resonance change, and release
        // between cutoff ticks must leave the divider in phase.
        let mut held = 0.0;
        for frame in 0..512 {
            match frame {
                121 => {
                    voice.note_on(43, false, true);
                    preview.note_on(false, true);
                }
                174 => p.resonance = 0.9,
                311 => {
                    voice.note_off();
                    preview.note_off();
                }
                _ => {}
            }

            // Standalone contours run at the audio rate. The ladder
            // samples the new target on frames 0, 4, 8, and so on.
            let levels = preview.advance(&p, 1);
            if frame % 4 == 0 {
                held = levels.cutoff_hz;
            }
            voice.render_add(&p, &mut [0.0]);
            assert_eq!(voice.envelopes.advance(&p, 0), levels, "frame {frame}");
            assert_eq!(voice.ladder.cutoff_hz, held, "frame {frame}");
        }
    }

    #[test]
    fn silent_voice_suspends_the_ladder_but_discharges_accent() {
        let p = VoiceParams::default();
        let mut voice = Voice::new(44_100.0);
        let mut block = [0.0; 128];
        assert!(voice.skip_silence(&p, block.len()));
        assert_eq!(voice.phase, 0.0);
        voice.note_on(36, true, false);
        assert!(!voice.skip_silence(&p, block.len()));
        voice.render_add(&p, &mut block);
        voice.note_off();
        assert!(!voice.skip_silence(&p, block.len()));
        for _ in 0..40 {
            voice.render_add(&p, &mut block);
        }
        let phase = voice.phase;
        let before = voice.envelopes.advance(&p, 0).accent_octaves;
        assert!(before > 0.01);
        assert!(voice.skip_silence(&p, 44_100));
        assert_eq!(voice.phase, phase);
        assert!(voice.envelopes.advance(&p, 0).accent_octaves < before / 2.0);
        voice.note_on(48, false, false);
        assert!(!voice.skip_silence(&p, block.len()));
        block.fill(0.0);
        voice.render_add(&p, &mut block);
        assert!(block.iter().any(|v| v.abs() > 0.001));
    }
}
