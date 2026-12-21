mod history;
use super::{BeatClock, BeatFx, Message};
use history::History;
use wavegraph_core::sample::I24;
use wavegraph_core::{Port, Process, ProcessContext};
use wavegraph_delay::DelayLine;

/// Mono digital delay with a wet-only Q23 output and a caller-owned PCM16 line.
/// A time change crossfades two taps over 64 frames. Faster edits are coalesced
/// into the next fade. Changing the wet level or muting never clears the line.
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
    }

    /// Set the repeat interval in audio frames, clamped to the available history.
    /// A running echo crossfades to the new tap.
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

        let stored = Self::feedback_sample(input, echo, self.feedback);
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
        if self.enabled {
            // PCM16 to Q23 is x256, and the return gain is wet/128.
            I24::new_unchecked(echo * 2 * i32::from(self.wet))
        } else {
            I24::default()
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
