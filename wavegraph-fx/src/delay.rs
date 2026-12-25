mod history;
use super::{BeatClock, BeatFx, Message};
use history::History;
use wavegraph_core::sample::I24;
use wavegraph_core::{Port, Process, ProcessContext};
use wavegraph_delay::DelayLine;

/// Moving read head and return level for [`Delay::spiral`]. The delay
/// owns the whole-frame offset and all the audio, including the two short
/// feedback paths.
#[derive(Clone, Copy, Debug, Default)]
struct Spiral {
    fraction: u8,
    velocity: i16,
    gain: u8,
}

impl Spiral {
    /// A tap of age D at frame n reads position n - D. Increasing D by
    /// half a frame per sample therefore plays the history at half speed.
    /// Decreasing D at the same rate plays it at 1.5 times normal speed.
    #[allow(
        clippy::arithmetic_side_effects,
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "Age stays between the two valid taps. Only the low eight bits are fractional."
    )]
    fn glide(&mut self, age: &mut usize, target: usize) {
        if *age == target && self.fraction == 0 {
            self.velocity = 0;
            return;
        }

        // Measure the signed distance to the target in 1/256 frames.
        // The speed limit is 128 units per sample. At that speed a
        // 128-sample approach covers 64 frames, so distances past 65
        // whole frames are equivalent even with a fractional offset.
        let whole = i16::try_from(age.abs_diff(target).min(65)).expect("at most 65 frames");
        let signed = if target < *age { -whole } else { whole };
        let error = signed * 256 - i16::from(self.fraction);

        // Close 1/128 of the gap per sample near the destination, rounding
        // away from zero to land on the exact tap. Ramp up to full speed
        // over 128 samples. A reversal first brakes the previous motion.
        let speed = i16::try_from(error.unsigned_abs().div_ceil(128).min(128))
            .expect("at most half a frame");
        let wanted = speed * error.signum();
        self.velocity += (wanted - self.velocity).clamp(-1, 1);
        let step = self.velocity.clamp(error.min(0), error.max(0));

        // A signed right shift carries -1, 0 or 1 whole frame. Keeping
        // the remainder separately avoids shifting a long delay into Q8.
        let next = i16::from(self.fraction) + step;
        *age = age.wrapping_add_signed(isize::from(next >> 8));
        self.fraction = next as u8;
    }
}

/// Mono delay with a wet-only Q23 send and a caller-owned PCM16 line.
/// Echo crossfades two taps over 64 frames, coalescing faster edits into
/// the next fade. Spiral glides a single tap through the same history.
/// Changing the wet level or muting never clears the line.
#[derive(Debug)]
pub struct Delay<'a> {
    line: DelayLine<'a, i16>,
    extended: Option<(History<'a, 4>, History<'a, 16>)>,
    capacity: usize,
    flush_frames: usize,
    rate: (u32, u32),
    // Upper bound on the number of zero writes needed to empty the ring.
    tail: usize,
    time: usize,
    target: usize,
    fade_to: usize,
    fade_frame: u8,
    feedback: u8,
    wet: u8,
    enabled: bool,
    spiral_send: bool,
    head: Spiral,
}

impl<'a> Delay<'a> {
    /// Initial time in milliseconds, subject to the available storage.
    pub const DEFAULT_TIME_MS: u16 = 375;
    /// Initial feedback, as a percentage of the previous echo.
    pub const DEFAULT_FEEDBACK: u8 = 35;
    /// The feedback cap keeps repeats decaying at every setting.
    pub const MAX_FEEDBACK: u8 = 95;

    /// Clear the line and enable the return at half level. Each sample of
    /// storage supports one frame of delay. Returns `None` for an empty line
    /// or a zero sample rate.
    #[must_use]
    pub fn new(line: &'a mut [i16], rate_hz: u32) -> Option<Self> {
        Self::with_rate(line, (rate_hz, 1))
    }

    /// Construct a delay for a fractional hardware frame clock (numerator, denominator).
    /// Returns `None` for an empty line or zero clock component.
    #[must_use]
    pub fn with_rate(line: &'a mut [i16], rate: (u32, u32)) -> Option<Self> {
        if rate.0 == 0 || rate.1 == 0 {
            return None;
        }
        let line = DelayLine::new(line)?;
        let mut delay = Self {
            capacity: line.capacity(),
            flush_frames: line.capacity(),
            extended: None,
            line,
            rate,
            tail: 0,
            time: 0,
            target: 0,
            fade_to: 0,
            fade_frame: 0,
            feedback: Self::DEFAULT_FEEDBACK,
            wet: 64,
            enabled: true,
            spiral_send: false,
            head: Spiral::default(),
        };
        delay.control(Message::TimeMs(Self::DEFAULT_TIME_MS));
        Some(delay)
    }

    /// Extend the native PCM16 line with two continuously recorded, lower-bandwidth
    /// histories. Each byte covers four or sixteen frames respectively. Returns
    /// `None` unless both rings extend the preceding range.
    #[must_use]
    pub fn with_long_taps(mut self, mid: &'a mut [u8], long: &'a mut [u8]) -> Option<Self> {
        let mid = History::new(mid)?;
        let long = History::new(long)?;
        if self.line.capacity() < 16
            || mid.capacity() <= self.capacity
            || long.capacity() <= mid.capacity()
        {
            return None;
        }
        self.capacity = long.capacity();
        // Flush the partial group and the adjacent interpolation tap before skipping silence.
        self.flush_frames = self.capacity.saturating_add(2 * 16 - 1);
        self.extended = Some((mid, long));
        self.control(Message::TimeMs(Self::DEFAULT_TIME_MS));
        Some(self)
    }

    /// Discard prior audio, retaining the selected repeat time, feedback and level.
    pub fn clear(&mut self) {
        if self.tail != 0 {
            self.line.clear();
        }
        if let Some((mid, long)) = &mut self.extended {
            mid.clear();
            long.clear();
        }
        self.tail = 0;
        self.time = self.target;
        self.fade_frame = 0;
        self.head = Spiral::default();
    }

    /// Set the repeat interval in audio frames, clamped to the available history.
    /// A running echo crossfades to the new tap. [`Self::spiral`] glides to it.
    pub fn set_time(&mut self, frames: u64) {
        self.target = usize::try_from(frames)
            .unwrap_or(usize::MAX)
            .clamp(1, self.capacity);
        if self.tail == 0 {
            self.time = self.target;
            self.fade_frame = 0;
        }
    }

    #[allow(
        clippy::arithmetic_side_effects,
        reason = "u32 Hz times u16 ms fits u64"
    )]
    fn control(&mut self, message: Message) {
        match message {
            Message::TimeMs(ms) => {
                let denominator = u64::from(self.rate.1) * 1000;
                let frames =
                    (u64::from(self.rate.0) * u64::from(ms) + denominator / 2) / denominator;
                self.set_time(frames);
            }
            Message::BeatTime(clock) => self.sync(clock, None),
            Message::Spiral(active) if active != self.spiral_send => {
                // Reuse the live history so selecting Spiral can bend an
                // existing echo. Begin a fresh glide at its current tap.
                self.spiral_send = active;
                self.head = Spiral::default();
                self.fade_frame = 0;
            }
            Message::Feedback(percent) => self.feedback = percent.min(Self::MAX_FEEDBACK),
            Message::Wet(level) => self.wet = level.min(128),
            Message::Enabled(enabled) => self.enabled = enabled,
            _ => {}
        }
    }

    fn tap(&self, frames: usize) -> i32 {
        if frames <= self.line.capacity() {
            return i32::from(self.line.read(frames));
        }
        // set_time bounds the tap to the installed histories.
        match &self.extended {
            Some((mid, _)) if frames <= mid.capacity() => mid.tap(frames),
            Some((_, long)) => long.tap(frames),
            None => 0,
        }
    }

    #[allow(
        clippy::arithmetic_side_effects,
        clippy::cast_possible_truncation,
        reason = "PCM16 gains and sums fit i32. Clamp before narrowing."
    )]
    #[inline(always)]
    fn feedback_sample(input: I24, echo: i32, feedback: u8) -> i16 {
        // Truncate toward zero so even the quietest negative repeats decay to silence.
        let sample = input.inner() / 256 + echo * i32::from(feedback) / 100;
        sample.clamp(i32::from(i16::MIN), i32::from(i16::MAX)) as i16
    }

    #[allow(
        clippy::arithmetic_side_effects,
        reason = "PCM16 tap differences and Q7 gains fit i32."
    )]
    fn sample(&mut self, input: I24) -> I24 {
        const FADE: u8 = 64;
        let mut echo = self.tap(self.time);
        if self.fade_frame != 0 || self.time != self.target {
            if self.fade_frame == 0 {
                self.fade_to = self.target;
            }
            self.fade_frame += 1;
            echo += (self.tap(self.fade_to) - echo) * i32::from(self.fade_frame) / i32::from(FADE);
            if self.fade_frame == FADE {
                self.time = self.fade_to;
                self.fade_frame = 0;
            }
        }

        self.store(Self::feedback_sample(input, echo, self.feedback));
        if self.enabled {
            // PCM16 to Q23 is x256, and the return gain is wet/128.
            I24::new_unchecked(echo * 2 * i32::from(self.wet))
        } else {
            I24::default()
        }
    }

    /// Feed the native and reduced-rate rings from the same clock. A tap
    /// can then cross a rate boundary without starting an empty history.
    #[inline]
    fn store(&mut self, stored: i16) {
        self.line.write(stored);
        if let Some((mid, long)) = &mut self.extended {
            mid.push(stored);
            long.push(stored);
        }
        if stored != 0 {
            self.tail = self.flush_frames;
        } else {
            self.tail = self.tail.saturating_sub(1);
            if self.tail == 0 {
                self.time = self.target;
                self.fade_frame = 0;
            }
        }
    }

    /// Mix a pitch-bending, reverberant delay into the dry Q23 signal.
    /// Set the spacing with [`Self::set_time`]. As in the DJM-750MK2
    /// Operating Instructions, pp. 14-15, SPIRAL, changing the time bends
    /// the tail, and cutting the input leaves the effect ringing. This
    /// implementation approximates that behavior with three feedback taps.
    ///
    /// Depth controls both feedback and return, from 0 to 100 percent.
    /// The return fades to exact dry in at most 64 frames at zero depth.
    /// Pass silence at nonzero depth to hear the decay. This insert shares
    /// the echo history and uses its own level instead of send controls.
    #[allow(
        clippy::arithmetic_side_effects,
        clippy::cast_possible_truncation,
        reason = "Depth maps to 0..=128. Dry Q23 plus the scaled PCM16 tap fits in i32."
    )]
    pub fn spiral(&mut self, samples: &mut [I24], depth: u8) {
        self.fade_frame = 0;

        // Map a percentage to Q7 with rounding. A full turn takes at
        // least 128 / 2 = 64 samples, even when sent as a single event.
        let level = ((u16::from(depth.min(100)) * 128 + 50) / 100) as u8;
        for sample in samples {
            let wet = self.spiral_sample(*sample, level);
            *sample = I24::from_pcm_i32(sample.inner() + wet * 2 * i32::from(self.head.gain));
        }
    }

    /// Read one PCM16 reflection before writing the new feedback sample.
    /// Both the wet-only send and the in-place insert use the same loop.
    #[allow(
        clippy::arithmetic_side_effects,
        clippy::cast_possible_truncation,
        reason = "Interpolated PCM16, weighted sums and Q7 gain fit i32. Saturate before narrowing."
    )]
    #[inline]
    fn spiral_sample(&mut self, input: I24, level: u8) -> i32 {
        // A completely drained line has no pitch to bend. A new
        // signal starts at the requested age with a stationary tap.
        let state = &mut self.head;
        if self.tail == 0 {
            self.time = self.target;
            state.fraction = 0;
            state.velocity = 0;
        }
        state.gain = level.clamp(state.gain.saturating_sub(2), state.gain + 2);
        let gain = i32::from(state.gain);
        state.glide(&mut self.time, self.target);
        let fraction = state.fraction;

        // Interpolate neighboring PCM16 taps before this frame's
        // write. Both taps can come from the longer histories. The
        // largest difference is 65535 and the fraction is at most 255.
        let mut wet = self.tap(self.time);
        if fraction != 0 {
            let older = self.tap(self.time + 1);
            wet += (older - wet) * i32::from(fraction) / 256;
        }

        // Two prime spacings, about 6 and 9.5 ms at 44.1 kHz, spread
        // each repeat into reflections. Their paths first coincide
        // after 263 * 421 samples. Shorter native lines clamp each
        // spacing to their oldest sample, reducing the diffusion.
        let a = i32::from(self.line.read(263));
        let b = i32::from(self.line.read(421));
        let paths = 9 * wet + 4 * a + 2 * b;

        // With gain <= 128 the combined feedback is at most 15/16.
        // Divide toward zero so negative tails also die away. Keep
        // the dry signal at full precision outside the PCM16 loop.
        let dry = input.inner();
        let write = dry / 256 + paths * gain / (16 * 128);
        self.store(write.clamp(i32::from(i16::MIN), i32::from(i16::MAX)) as i16);
        wet
    }

    /// Keep this optional send outside the FM-1's SRAM-resident echo loop.
    #[inline(never)]
    #[allow(
        clippy::arithmetic_side_effects,
        reason = "Q7 gain times PCM16 fits i32. The feedback cap is 95 percent."
    )]
    fn spiral_return(&mut self, input: &[I24], output: &mut [I24]) {
        // The shared send exposes feedback in percent. Normalize
        // its 0..=95 range to the insert's 0..=128 loop control.
        // Wet remains an independent gain on the returned PCM16 tap.
        let max = u16::from(Self::MAX_FEEDBACK);
        let level = (u16::from(self.feedback) * 128 + max / 2) / max;
        let level = u8::try_from(level).expect("bounded feedback");
        let gain = if self.enabled {
            2 * i32::from(self.wet)
        } else {
            0
        };
        for (out, &sample) in output.iter_mut().zip(input) {
            *out = I24::new_unchecked(self.spiral_sample(sample, level) * gain);
        }
    }

    // SAFETY: the FM-1 linker and startup place this DSP loop in executable SRAM.
    #[cfg_attr(
        all(target_os = "none", feature = "fm1-ram-code"),
        allow(unsafe_code),
        unsafe(link_section = ".data.wavegraph_audio"),
        inline(never)
    )]
    #[allow(
        clippy::arithmetic_side_effects,
        reason = "Four PCM16 writes and a PCM16 tap scaled by at most 256 fit i32."
    )]
    fn render(&mut self, mut input: &[I24], mut output: &mut [I24]) {
        if self.tail == 0 && input.iter().all(|s| s.inner() == 0) {
            if let Some((mid, long)) = &mut self.extended {
                mid.skip_empty(input.len());
                long.skip_empty(input.len());
            }
            output.fill(I24::default());
        } else if self.spiral_send {
            self.spiral_return(input, output);
        } else if self.fade_frame == 0
            && self.time == self.target
            && self.time <= self.line.capacity()
            && let Some((mid, long)) = &mut self.extended
        {
            // A settled native tap reads only the PCM16 line. Advance it every
            // frame, but update both longer histories together at each four-frame
            // boundary. Their clocks start together, so a 16-frame boundary is
            // always a four-frame boundary too. Edits may split either window.
            let gain = if self.enabled {
                2 * i32::from(self.wet)
            } else {
                0
            };
            while !input.is_empty() {
                let count = mid.remaining().min(input.len());
                let (samples, rest) = input.split_at(count);
                let (out, rest_out) = output.split_at_mut(count);
                let mut sum = 0;
                for (&sample, out) in samples.iter().zip(out) {
                    let echo = i32::from(self.line.read(self.time));
                    let stored = Self::feedback_sample(sample, echo, self.feedback);
                    self.line.write(stored);
                    self.tail = if stored == 0 {
                        self.tail.saturating_sub(1)
                    } else {
                        self.flush_frames
                    };
                    *out = I24::new_unchecked(echo * gain);
                    sum += i32::from(stored);
                }
                mid.push_sum(sum, count);
                long.push_sum(sum, count);
                input = rest;
                output = rest_out;
            }
        } else {
            for (out, &sample) in output.iter_mut().zip(input) {
                *out = self.sample(sample);
            }
        }
    }
}

impl BeatFx for Delay<'_> {
    fn sync(&mut self, clock: BeatClock, _: Option<u32>) {
        if let Some(frames) = clock.beats.frames(clock.bpm, self.rate) {
            self.set_time(frames);
        }
    }
}

impl Process<Message, I24> for Delay<'_> {
    fn inlets(&self) -> &[Port] {
        &[Port::Signal]
    }

    fn outlets(&self) -> &[Port] {
        &[Port::Signal]
    }

    fn process(&mut self, cx: &mut ProcessContext<'_, '_, Message, I24>) {
        if cx.frames == 0 {
            for event in cx.events {
                self.control(event.message);
            }
            return;
        }
        let input = cx.inputs[0];
        let output = &mut cx.outputs[0];
        let mut start = 0;
        for event in cx.events {
            self.render(&input[start..event.frame], &mut output[start..event.frame]);
            self.control(event.message);
            start = event.frame;
        }
        self.render(&input[start..cx.frames], &mut output[start..cx.frames]);
    }
}

#[test]
fn native_feedback_matches_scalar_writes_through_retimes_and_ring_wraps() {
    let mut a = ([0; 19], [0; 13], [0; 8]);
    let mut b = a;
    let mut block = Delay::new(&mut a.0, 1000)
        .and_then(|d| d.with_long_taps(&mut a.1, &mut a.2))
        .expect("three ascending histories");
    let mut scalar = Delay::new(&mut b.0, 1000)
        .and_then(|d| d.with_long_taps(&mut b.1, &mut b.2))
        .expect("three ascending histories");

    // Start between averaging boundaries. Mute while recording, then select
    // the long tap before the fade to the middle tap has finished.
    let mut output = [I24::default(); 129];
    for delay in [&mut block, &mut scalar] {
        delay.control(Message::Feedback(95));
        delay.render(&[I24::default(); 3], &mut output[..3]);
    }
    let mut bits = 0x7fff_ffff_u32;
    for (time, frames, enabled) in [
        (1, 129, true),
        (1, 37, false),
        (32, 11, true),
        (88, 129, true),
        (88, 117, true),
        (19, 83, true),
        (19, 128, true),
    ] {
        for delay in [&mut block, &mut scalar] {
            delay.control(Message::Enabled(enabled));
            delay.set_time(time);
        }
        let input: [I24; 129] = core::array::from_fn(|_| {
            bits = bits.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            I24::new_unchecked(bits.cast_signed() >> 8)
        });
        block.render(&input[..frames], &mut output[..frames]);
        for (&sample, &out) in input[..frames].iter().zip(&output) {
            assert_eq!(out, scalar.sample(sample));
        }
        assert_eq!(block.tail, scalar.tail);
        assert_eq!(block.fade_frame, scalar.fade_frame);
    }
    assert_eq!(a, b);
}

#[cfg(test)]
mod spiral_tests {
    use super::*;

    #[test]
    fn impulse_leaves_beat_and_diffuse_returns_then_dies_out() {
        let mut line = [0; 512];
        let mut delay = Delay::new(&mut line, 44100).expect("line");
        delay.set_time(512);
        let mut x = [I24::SILENCE; 1025];
        x[0] = I24::new_unchecked(1 << 20);
        delay.spiral(&mut x, 100);

        // One direct return, then the short feedback paths. None of
        // those paths can complete two laps before the first beat ends.
        assert!(x[1..512].iter().all(|s| *s == I24::SILENCE));
        assert_eq!(x[512], x[0]);
        assert_eq!(x[512 + 263].inner(), 1 << 18);
        assert_eq!(x[512 + 421].inner(), 1 << 17);
        assert_eq!(x[1024].inner(), 9 << 16);

        // The maximum surviving level falls by at least 1/16 each lap.
        // After 200 laps even a full-scale PCM16 impulse is below one LSB.
        for _ in 0..200 {
            delay.spiral(&mut [I24::SILENCE; 512], 100);
        }
        assert_eq!(delay.tail, 0);
    }

    #[test]
    #[allow(
        clippy::arithmetic_side_effects,
        reason = "Four counts per frame in a 1024-frame ramp"
    )]
    fn moving_tap_changes_the_slope_of_a_linear_ramp_in_both_directions() {
        for (target, slope) in [(900, 2), (300, 6)] {
            let mut line = [0; 1024];
            let mut delay = Delay::new(&mut line, 44100).expect("line");
            delay.set_time(600);
            for frame in 0..1024 {
                delay.store(frame * 4);
            }
            delay.set_time(target);

            // At full glide velocity the four-count ramp advances
            // 4 * (1 - 1/2) or 4 * (1 + 1/2) counts per sample.
            let mut last = delay.spiral_sample(I24::SILENCE, 0);
            assert_ne!(delay.head.fraction, 0);
            for frame in 1..200 {
                let wet = delay.spiral_sample(I24::SILENCE, 0);
                assert!((2..=6).contains(&(wet - last)));
                if frame >= 128 {
                    assert_eq!(wet - last, slope);
                }
                last = wet;
            }
        }
    }

    #[test]
    fn glide_reaches_both_ends_through_compressed_histories() {
        let mut storage = ([0; 16], [0; 17], [0; 17]);
        let mut delay = Delay::new(&mut storage.0, 44100)
            .and_then(|d| d.with_long_taps(&mut storage.1, &mut storage.2))
            .expect("extended line");
        let x = I24::new_unchecked(1 << 16);
        delay.set_time(1);
        delay.spiral(&mut [x; 128], 50);
        for target in [256, 1] {
            delay.set_time(target);
            for _ in 0..20 {
                delay.spiral(&mut [x; 128], 50);
            }
            assert_eq!(delay.time, delay.target);
            assert_eq!(delay.head.fraction, 0);
            assert_eq!(delay.head.velocity, 0);
        }
    }

    #[test]
    fn bypass_is_exact_and_full_scale_saturates_on_both_rails() {
        let mut line = [0; 8];
        let mut delay = Delay::new(&mut line, 44100).expect("line");
        delay.set_time(1);
        let dry = I24::new_unchecked(12345);
        let mut x = [dry; 128];
        delay.spiral(&mut x, 0);
        assert_eq!(x, [dry; 128]);
        for rail in [I24::MIN, I24::MAX] {
            delay.clear();
            x.fill(rail);
            delay.spiral(&mut x, u8::MAX);
            assert_eq!(x, [rail; 128]);
            x.fill(dry);
            delay.spiral(&mut x, 0);
            assert_eq!(x[63..], [dry; 65]);
        }
    }

    #[test]
    fn shared_send_returns_only_wet_and_switches_without_erasing_history() {
        let mut line = [0; 512];
        let mut delay = Delay::new(&mut line, 44100).expect("line");
        delay.set_time(256);
        delay.control(Message::Spiral(true));
        delay.control(Message::Feedback(0));
        delay.control(Message::Wet(64));
        let mut input = [I24::SILENCE; 257];
        input[0] = I24::new_unchecked(1 << 20);
        let mut out = input;
        delay.render(&input, &mut out);
        assert_eq!(out[0], I24::SILENCE);
        assert_eq!(out[256].inner(), 1 << 19);
        delay.control(Message::Spiral(false));
        assert!(!delay.spiral_send);
        assert_ne!(delay.tail, 0);
    }
}
