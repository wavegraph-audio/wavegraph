//! Signal models for the bass drum and snare circuits.

use wavegraph_core::{
    Port, Process, ProcessContext,
    sample::{FromSample, pcm16_from_f32},
};
use wavegraph_voices::percussion::{Clock, LfsrNoise, RoundedTriangle, Strike, SweptTone};

pub(crate) fn filter_step(clock: Clock, hz: f32) -> f32 {
    // A one-pole RC filter retains Fs*tau/(1+Fs*tau) of the gap to its
    // input. Close the remaining fraction with tau = 1/(2*pi*hz).
    1.0 / (1.0 + clock.hz() / (core::f32::consts::TAU * hz))
}

/// The wet branch of the rack's parallel drum drive.
///
/// Connect one dry signal to the input and add the output back to that
/// signal before its fader. The stock 909 uses the kick. The return alone
/// fits in PCM16, even when the [sum](BassDrum::parallel_drive) would clip.
/// This is a WaveGraph rack effect, separate from the modeled drum circuit.
#[derive(Clone, Copy, Debug)]
pub struct Drive;

impl Drive {
    /// Clip at 1/16 of PCM16 full scale (32,768 / 16 = 2,048) and amplify
    /// that branch by four. The return is bounded by 8,192 in either direction.
    #[must_use]
    #[inline]
    pub fn wet(dry: i16) -> i16 {
        dry.clamp(-2_048, 2_048) << 2
    }

    #[inline]
    pub(crate) fn mix(dry: i16, driven: bool) -> i32 {
        // Keep up to 32,768 + 8,192 counts until the fader and the other
        // voices have had a chance to attenuate or cancel the peak.
        let wet = if driven { Self::wet(dry) } else { 0 };
        i32::from(dry).saturating_add(i32::from(wet))
    }
}

impl<M, S: Copy + FromSample<i16>> Process<M, S> for Drive
where
    i16: FromSample<S>,
{
    fn inlets(&self) -> &[Port] {
        &[Port::Signal]
    }

    fn outlets(&self) -> &[Port] {
        &[Port::Signal]
    }

    fn process(&mut self, cx: &mut ProcessContext<'_, '_, M, S>) {
        for (out, &dry) in cx.outputs[0].iter_mut().zip(cx.inputs[0]) {
            *out = S::from_sample(Self::wet(i16::from_sample(dry)));
        }
    }
}

/// Pitch-swept, waveshaped kick with a separate short noise attack.
///
/// ## From the bass drum circuit to the dry stem
///
/// On the [voicing board][bd-circuit], a trigger switches Q11 across the
/// oscillator's timing capacitor C12, discharging it for a repeatable
/// start. The integrator then ramps one way and a comparator reverses the
/// ramp at each limit. The pitch envelope sets the ramp rate. It starts
/// steep, then flattens as the envelope discharges, so each cycle takes
/// longer. Two opposed diodes conduct near the triangle's peaks, rounding
/// the tone toward a sine. A separate branch mixes pulse and noise through
/// R11 and R12. VR4 (Attack) sets how much of that short transient joins
/// the pitched body. See
/// [Robin Whittle's description of the stock circuit][bd-tune].
///
/// Here [`SweptTone`] owns the oscillator phase and two envelopes. A
/// [`RoundedTriangle`] applies a cubic to the triangle in place of solving
/// the diode currents. The attack branch becomes bipolar [`LfsrNoise`]
/// multiplied by a falling gain, `click`. Its fixed initial level replaces
/// the Attack pot and it omits the separate pulse. These time constants and
/// gains describe WaveGraph's voicing. On the hardware, BD Tune varies
/// the pitch envelope's **decay time**.
/// [`KickTuneHz`](crate::Setting::KickTuneHz) changes the **resting pitch**
/// while the 10.7 ms bend time stays fixed.
///
/// ## Follow one stock kick at 48 kHz
///
/// Count frames from the strike, with `n = 0` for the first sample. Given a
/// time constant `tau` in seconds, each frame retains a fraction
/// `d(tau) = 48_000 * tau / (1 + 48_000 * tau)` of the preceding envelope
/// value. The instantaneous pitch in Hz is
/// `49.5 * (1 + 5.35 * d(0.0107)^n)`. The noise gain falls much faster,
/// as `0.17 * d(0.0014)^n`.
///
/// | Time after strike | Oscillator pitch | What reaches the dry output |
/// | --- | ---: | --- |
/// | First frame | 314.3 Hz | The high start of the pitch sweep and the strongest click. |
/// | 10.7 ms | 147 Hz | The noise gain is below 0.0001. The tone still has its full envelope. |
/// | 49 ms | 52.2 Hz | The 2,352-frame hold has elapsed. The body begins its 70 ms decay. |
/// | 119 ms | 49.5 Hz | One decay time after the hold, the level is about 0.368. |
///
/// [`SweptTone::next_frame`] subtracts the 0.06 envelope floor before
/// scaling the oscillator. The dry voice reaches silence near 246 ms.
/// Striking earlier restarts the phase, hold, bend, and click envelope.
/// The noise register keeps its place, so a repeat hit retraces the pitch
/// sweep with a different attack waveform. [`Self::parallel_drive`] is
/// applied downstream by the rack.
///
/// [bd-circuit]: https://www.firstpr.com.au/rwi/tr-909/TR-909-Sound-Mods.pdf#page=12
/// [bd-tune]: https://www.firstpr.com.au/rwi/tr-909/TR-909-Sound-Mods.pdf#page=3
#[derive(Clone, Copy, Debug)]
pub struct BassDrum {
    tone: SweptTone,
    noise: LfsrNoise,
    click: f32,
    hold_frames: u32,
    click_decay: f32,
}

impl BassDrum {
    const FLOOR: f32 = 0.06;

    /// Construct for a rational graph clock, returning `None` for a zero clock.
    #[must_use]
    pub fn new(numerator: u32, denominator: u32) -> Option<Self> {
        Some(Self::from_clock(Clock::new(numerator, denominator)?, 1.0))
    }

    pub(crate) fn from_clock(clock: Clock, decay: f32) -> Self {
        Self {
            tone: SweptTone::new(
                crate::controls::STOCK_KICK_HZ / clock.hz(),
                clock.decay(0.070 * decay),
                clock.decay(0.0107),
            ),
            noise: LfsrNoise::new(0x8469_f235),
            click: 0.0,
            hold_frames: clock.frames(0.049),
            click_decay: clock.decay(0.0014),
        }
    }

    pub(crate) fn set_decay(&mut self, clock: Clock, decay: f32) {
        self.tone.set_amp_decay(clock.decay(0.070 * decay));
    }

    pub(crate) fn set_frequency(&mut self, clock: Clock, hz: f32) {
        self.tone.set_frequency(hz / clock.hz());
    }

    /// Retrigger the oscillator and its pitch, attack and volume envelopes.
    pub fn trigger(&mut self) {
        self.tone.trigger(Strike {
            bend: 5.35,
            hold_frames: self.hold_frames,
        });

        self.click = 0.17;
    }

    /// Mix a parallel overdrive into a dry kick for the rack's drum bus.
    ///
    /// For a dry PCM16 sample `x`, the rack mixes
    /// `x + 4 * clamp(x, -2048, 2048)`. A quiet part of the tail is multiplied
    /// by five. On louder peaks the driven branch runs out of headroom and
    /// adds harmonics, while the dry branch carries the full attack.
    /// The sum stays in PCM16 units in a wide accumulator. The original
    /// sample can feed a sidechain detector at its dry level.
    ///
    /// [Hear the same stock kick dry and driven][drive-audio]. The first
    /// two strikes are dry and the last two add this parallel path.
    ///
    /// [drive-audio]: https://raw.githubusercontent.com/wavegraph-audio/wavegraph/main/instruments/wavegraph-909/media/kick-drive.flac
    #[must_use]
    #[inline]
    pub fn parallel_drive(dry: i16) -> i32 {
        Drive::mix(dry, true)
    }

    pub(crate) fn stop(&mut self) {
        self.tone.stop();
    }

    pub(crate) fn is_active(&self) -> bool {
        self.tone.is_active(Self::FLOOR)
    }

    /// Render the next mono PCM frame.
    #[inline]
    pub fn next_frame(&mut self) -> i16 {
        let Some(tone) = self.tone.next_frame(Self::FLOOR) else {
            return 0;
        };

        // Sum the rounded oscillator and the current attack sample, then
        // discharge the click envelope for the next frame.
        let signal = tone + self.click * self.noise.next_frame();
        self.click *= self.click_decay;

        pcm16_from_f32(signal * 12_000.0)
    }
}

/// Two tuned drum oscillators with separate low- and high-pass snare noise.
///
/// ## From two oscillators and Snappy to one strike
///
/// In [Roland's service notes, p. 6][sd-service], the snare trigger
/// synchronizes two triangle oscillators. In the lower voice, Q44
/// discharges C69 and the comparator sets the initial direction of travel.
/// The upper voice has a different timing capacitor (C71). IC35 briefly
/// increases their charging rates, so both pitches fall together after a
/// strike. The noise that stands in for snare wires follows two other
/// paths. IC39a passes high frequencies, and IC39b passes low frequencies.
/// Separate voltage-controlled gain stages shape these branches.
///
/// WaveGraph starts two [`RoundedTriangle`] oscillators together. Their
/// resting frequencies are 172 and 272 Hz. On the first frame `bend = 0.55`,
/// so the shells start near 267 and 422 Hz. Both approach their resting
/// pitches as `bend` decays with a 7 ms time constant. The upper shell's
/// gain includes `body` twice. When `body` falls to half strength, the
/// lower shell plays at half its initial gain and the upper at one quarter.
/// This lets the low shell outlast the brighter attack.
///
/// Roland shared a noise generator across voices. Here the snare owns an
/// [`LfsrNoise`] and two one-pole filters. [`Self::next_frame`] combines
/// their outputs at a fixed ratio under one `snap` envelope. The filter
/// frequencies, relative levels, and decays are model settings. The
/// original's separate Snappy gain stages and accent voltages are condensed
/// into this fixed-strength strike. A new hit resets both oscillator phases
/// and all three envelopes, but picks up the noise and filter states from
/// the preceding hit.
///
/// [sd-service]: https://notebook.zoeblade.com/Downloads/Documentation/Roland/TR-909_service_notes.pdf#page=6
#[derive(Clone, Copy, Debug)]
pub struct SnareDrum {
    shells: [RoundedTriangle; 2],
    noise: LfsrNoise,
    low: f32,
    high_cut: f32,
    low_step: f32,
    high_step: f32,
    body: f32,
    snap: f32,
    bend: f32,
    body_decay: f32,
    snap_decay: f32,
    bend_decay: f32,
}

impl SnareDrum {
    /// Construct for a rational graph clock, returning `None` for a zero clock.
    #[must_use]
    pub fn new(numerator: u32, denominator: u32) -> Option<Self> {
        Some(Self::from_clock(Clock::new(numerator, denominator)?, 1.0))
    }

    pub(crate) fn from_clock(clock: Clock, decay: f32) -> Self {
        let mut voice = Self {
            shells: [172.0, 272.0].map(|hz| RoundedTriangle::new(hz / clock.hz())),
            noise: LfsrNoise::new(0x9352_6a7d),
            low: 0.0,
            high_cut: 0.0,
            low_step: filter_step(clock, 1_100.0),
            high_step: filter_step(clock, 3_900.0),
            body: 0.0,
            snap: 0.0,
            bend: 0.0,
            body_decay: 0.0,
            snap_decay: 0.0,
            bend_decay: clock.decay(0.007),
        };
        voice.set_decay(clock, decay);
        voice
    }

    pub(crate) fn set_decay(&mut self, clock: Clock, decay: f32) {
        // The kit scales both amplitude time constants together. Keeping
        // the 7 ms pitch transient fixed preserves the attack on short hits.
        self.body_decay = clock.decay(0.036 * decay);
        self.snap_decay = clock.decay(0.048 * decay);
    }

    /// Retrigger the shells and snare-wire noise envelopes.
    pub fn trigger(&mut self) {
        for shell in &mut self.shells {
            shell.reset();
        }

        self.body = 1.0;
        self.snap = 1.0;
        self.bend = 0.55;
    }

    pub(crate) fn stop(&mut self) {
        self.snap = 0.0;
    }

    pub(crate) fn is_active(&self) -> bool {
        self.snap >= 0.00002
    }

    /// Render the next mono PCM frame.
    #[inline]
    pub fn next_frame(&mut self) -> i16 {
        if !self.is_active() {
            return 0;
        }

        // Both filters see the same noise bit. A low-pass follows a
        // fraction of (raw - state). Subtract the 3.9 kHz low-pass from
        // raw for the bright branch, then blend in the 1.1 kHz low-pass.
        let raw = self.noise.next_frame();
        self.low += self.low_step * (raw - self.low);
        self.high_cut += self.high_step * (raw - self.high_cut);
        let wires = 0.65 * (raw - self.high_cut) + 0.35 * self.low;

        // Scale both phase steps by the same pitch ratio. The outer body
        // gain below leaves the upper oscillator with a body-squared envelope.
        let pitch = 1.0 + self.bend;
        let shell =
            self.shells[0].next_frame(pitch) + 0.57 * self.body * self.shells[1].next_frame(pitch);
        let signal = 0.56 * self.body * shell + 0.48 * self.snap * wires;

        // Advance the shell, wire, and pitch envelopes after mixing this frame.
        self.body *= self.body_decay;
        self.snap *= self.snap_decay;
        self.bend *= self.bend_decay;

        pcm16_from_f32(signal * 10_400.0)
    }
}
