//! The TR-909 hand clap's noise filter and two amplitude envelopes.

use crate::analog::Clock;
use wavegraph_core::sample::pcm16_from_f32;
use wavegraph_voices::percussion::{BandPass, LfsrNoise};

/// Four bursts of filtered noise over a single, darker decay.
///
/// ## From the noise generator to the level control
///
/// On the [TR-909 schematic], shift-register noise enters the multiple-feedback
/// band-pass around IC26b through R208. The sound then takes two paths. In the
/// direct path, a train of control pulses drives the BA662A voltage-controlled
/// amplifier (IC30). Q38 and the density trimmer shape the control current so
/// the amplifier opens sharply, then closes between pulses. The other path
/// lets filtered noise decay through IC26a. IC28a sums them. That second path
/// supplies the impression of room sound from the start of the strike.
/// [Whittle's circuit notes] describe both paths on the stock board.
///
/// With an ideal low-impedance noise source, the resistance seen at the input
/// capacitor junction is `R = R208 || R209` (47 kOhm in parallel with
/// 10 kOhm). The feedback resistance `Rf = R207` is 150 kOhm. For the
/// equal capacitors `C = C42 = C43 = 4.7 nF`, using ohms and farads gives
///
/// ```text
/// f0 = 1 / (2 * pi * C * sqrt(R * Rf)) = 963 Hz
/// Q  = sqrt(Rf / R) / 2                = 2.13 (approximately)
/// ```
///
/// WaveGraph feeds its own frame-clocked [`LfsrNoise`] through a [`BandPass`]
/// set to 963 Hz and Q = 2.14. The linked filter derives its two-integrator
/// update. Subtracting a 1,250 Hz low-pass (`direct_low`) from the band gives
/// the direct path its bright edge. A 430 Hz low-pass (`tail_filter`) passes
/// the darker part to the tail. These cutoffs and gains are voicing choices.
/// Multiplying the two signals by envelopes approximates the VCA gains and
/// omits control-current feedthrough and density-trimmer adjustment.
///
/// ## Follow one strike
///
/// The four-burst timing approximates the transients in [AudioRealism's
/// individual-output recordings]. At 44.1 kHz, 10.7 ms rounds to 472 frames.
/// [`trigger`](Self::trigger) opens the direct envelope on frame 0. It reopens
/// at full level on frames 472 and 944. The 2.2 ms decay leaves less than 1%
/// of each peak before the next one, so each opening makes a distinct attack.
/// On frame 1416 the direct envelope reopens to 0.60 and decays more slowly
/// (18 ms at stock decay). The dark tail starts at 0.32 on frame 0 and decays
/// throughout (95 ms at stock decay). These durations are time constants.
///
/// A second strike on frame 600 restarts the burst schedule. The next burst
/// after that strike lands at 1072, replacing the one due at 944. The noise
/// register and filters retain their state, so the same envelope can expose
/// a different stretch of noise on each strike.
///
/// [TR-909 schematic]: https://www.firstpr.com.au/rwi/tr-909/TR-909-Sound-Mods.pdf#page=13
/// [Whittle's circuit notes]: https://www.firstpr.com.au/rwi/tr-909/TR-909-Sound-Mods.pdf#page=8
/// [AudioRealism's individual-output recordings]: https://audiorealism.se/TR-909-SamplePack.html
#[derive(Clone, Copy, Debug)]
pub struct HandClap {
    filter: BandPass,
    direct_low: f32,
    tail_filter: f32,
    direct_filter_step: f32,
    tail_filter_step: f32,
    noise: LfsrNoise,
    direct: f32,
    tail: f32,
    burst_decay: f32,
    body_decay: f32,
    tail_decay: f32,
    burst_spacing: u32,
    until_burst: u32,
    bursts_left: u8,
    hit_frames: u32,
    remaining: u32,
}

impl HandClap {
    /// Set the graph clock to `numerator / denominator` frames per second.
    /// Returns `None` for a zero clock.
    #[must_use]
    pub fn new(numerator: u32, denominator: u32) -> Option<Self> {
        Some(Self::from_clock(Clock::new(numerator, denominator)?, 1.0))
    }

    pub(crate) fn from_clock(clock: Clock, decay: f32) -> Self {
        let rate = clock.hz();

        let mut voice = Self {
            filter: BandPass::new(rate, 963.0, 2.14),
            direct_low: 0.0,
            tail_filter: 0.0,
            direct_filter_step: clock.filter_step(1_250.0),
            tail_filter_step: clock.filter_step(430.0),
            noise: LfsrNoise::new(0xa924_6d3b),
            direct: 0.0,
            tail: 0.0,
            burst_decay: clock.decay(0.0022),
            body_decay: 0.0,
            tail_decay: 0.0,
            burst_spacing: clock.frames(0.0107),
            until_burst: 0,
            bursts_left: 0,
            hit_frames: 0,
            remaining: 0,
        };

        voice.set_decay(clock, decay);
        voice
    }

    pub(crate) fn set_decay(&mut self, clock: Clock, decay: f32) {
        // Scale the final burst and the tail together. A live edit keeps the
        // current amplitudes and counts the frames already played toward the new limit.
        let elapsed = self.hit_frames.saturating_sub(self.remaining);
        self.body_decay = clock.decay(0.018 * decay);
        self.tail_decay = clock.decay(0.095 * decay);
        self.hit_frames = clock.frames(0.04 + 0.96 * decay).max(4);
        if self.remaining != 0 {
            self.remaining = self.hit_frames.saturating_sub(elapsed);
        }
    }

    /// Restart both envelopes on the next frame, keeping the filter and noise state.
    /// The same strike can be sent as a `()` message on inlet 0.
    pub fn trigger(&mut self) {
        self.direct = 1.0;
        self.tail = 0.32;
        self.bursts_left = 3;
        self.until_burst = self.burst_spacing;
        self.remaining = self.hit_frames;
    }

    pub(crate) fn stop(&mut self) {
        self.remaining = 0;
    }

    pub(crate) fn is_active(&self) -> bool {
        self.remaining != 0
    }

    /// Render one signed 16-bit frame. The noise and filters advance only while
    /// a strike is active. The voice sleeps once its frame budget expires.
    #[inline]
    #[allow(
        clippy::arithmetic_side_effects,
        reason = "Counters decrement only above zero."
    )]
    pub fn next_frame(&mut self) -> i16 {
        if !self.is_active() {
            return 0;
        }
        self.remaining -= 1;

        // The first peak was set by trigger(). Reopen only the direct path at
        // each subsequent deadline. The last peak starts the longer body decay.
        if self.bursts_left > 0 {
            if self.until_burst == 0 {
                self.bursts_left -= 1;
                self.direct = if self.bursts_left == 0 { 0.60 } else { 1.0 };
                self.until_burst = self.burst_spacing;
            }
            self.until_burst -= 1;
        }

        // Both branches hear the same band of noise. For cutoff f and sample
        // rate Fs, each smoothing step is a = 2*pi*f / (Fs + 2*pi*f).
        // Subtracting the first smoothed signal leaves its high-pass residual.
        let band = self.filter.next_frame(self.noise.next_frame());
        self.direct_low += self.direct_filter_step * (band - self.direct_low);
        self.tail_filter += self.tail_filter_step * (band - self.tail_filter);

        let output = self.direct * (band - self.direct_low) + self.tail * self.tail_filter;

        // Apply this frame's gains before decaying them for the next sample.
        // For a time constant t in seconds, each multiplier is Fs*t / (1 + Fs*t).
        self.direct *= if self.bursts_left == 0 {
            self.body_decay
        } else {
            self.burst_decay
        };
        self.tail *= self.tail_decay;

        pcm16_from_f32(output * 16_000.0)
    }
}
