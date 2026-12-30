//! Allocation-free shared effects for signed Q23 WaveGraph patches.
//!
//! Route independent post-fader [`ChannelMixer`] sends through a [`Reverb`]
//! and a [`Delay`]. Add their wet-only returns to the dry mix. Each processor
//! keeps its state across graph edits.
#![no_std]
#![cfg_attr(
    not(all(target_os = "none", feature = "fm1-ram-code")),
    forbid(unsafe_code)
)]
#![deny(unsafe_code)]

mod beat;
#[cfg(any(feature = "fm1-ram-code", test))]
mod coefficients;
mod delay;
mod dj_filter;
mod ducker;
mod eq;
mod insert;
mod limiter;
mod master;
mod mixer;
pub use beat::{BeatClock, BeatDivision, BeatFx, StepPattern};
pub use delay::Delay;
pub use dj_filter::DjFilter;
pub use ducker::SidechainDucker;
pub use eq::{EqControls, ThreeBandEq};
pub use insert::{
    Chorus, ChorusControls, FILTER_PATTERNS, FilterMode, FilterPattern, Flanger,
    ModulationControls, ModulationControls as FlangerControls,
    ModulationControls as PhaserControls, PatternFilter, PatternFilterControls, Phaser, Saturator,
    SaturatorControls, Scatter, Slicer, SlicerControls,
};
pub use limiter::Limiter;
pub use master::{Dynamics, MasterBus, MasterControls};
pub use mixer::{ChannelMixer, MixerMessage};

#[cfg(feature = "fm1-ram-code")]
use coefficients::{octave_ratio, prewarp};
#[cfg(not(feature = "fm1-ram-code"))]
use libm::{exp2f as octave_ratio, tanf as prewarp};
use wavegraph_core::sample::I24;
use wavegraph_core::{Port, Process, ProcessContext};

/// Fixed scratch storage for a short mono, Schroeder-style reverb (17,048 bytes).
/// Delay lengths are tuned for the FM-1's approximately 44.1 kHz sample rate.
#[allow(
    clippy::arithmetic_side_effects,
    reason = "Compile-time delay-line lengths"
)]
pub const REVERB_SAMPLES: usize = 743 + 877 + 1009 + 1153 + 173 + 307;

/// Control messages delivered on the effect nodes' first inlet.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Message {
    /// Send amount for the first instrument, 0..=128.
    SendA(u8),
    /// Send amount for the second instrument, 0..=128.
    SendB(u8),
    /// Reverberation decay, 0..=127.
    Decay(u8),
    /// Digital delay time in milliseconds, limited by the caller's delay line.
    TimeMs(u16),
    /// Set echo spacing or modulation period from the master tempo and shared beat division.
    BeatTime(BeatClock),
    /// Anchor a modulation cycle to the transport phase (Q0.32) at this frame.
    BeatPhase(u32),
    /// Digital delay feedback in percent, clamped to 95. Zero gives one echo.
    Feedback(u8),
    /// Use a moving tap with a pitch glide instead of crossfading echo taps.
    Spiral(bool),
    /// Select a detector signal inlet on a sidechain insert. Inlet 0 keys from the program.
    SidechainKey(u8),
    /// Percentage of the insert's maximum gain reduction, 0..=100.
    SidechainDepth(u8),
    /// Low-shelf corner frequency, clamped to 40..=1000 Hz.
    SidechainHz(u16),
    /// Wet return level, 0..=128; dry audio is never attenuated here.
    Wet(u8),
    /// Saturator controls.
    Saturator(SaturatorControls),
    /// Three-band channel EQ controls.
    Eq(EqControls),
    /// Phaser controls.
    Phaser(PhaserControls),
    /// Parallel-tap chorus controls.
    Chorus(ChorusControls),
    /// Flanger controls.
    Flanger(FlangerControls),
    /// Resonant pattern filter and envelope settings.
    PatternFilter(PatternFilterControls),
    /// Sixteen-step amplitude gate controls.
    Slicer(SlicerControls),
    /// Replace the pass/rest mask of a rhythmic gate.
    StepPattern(StepPattern),
    /// Trigger the pattern filter envelope at this sample offset, with strength 0..=127.
    FilterTrigger(u8),
    /// Enable the effect. Disabling mutes a return or bypasses an insert.
    Enabled(bool),
}

/// A two-input, one-output send bus. The caller owns the dry mix separately.
#[derive(Clone, Copy, Debug, Default)]
pub struct SendMixer {
    a: u8,
    b: u8,
}

impl SendMixer {
    /// Create a silent send bus. Set its per-instrument gains with messages.
    #[must_use]
    pub const fn new() -> Self {
        Self { a: 0, b: 0 }
    }

    fn control(&mut self, message: Message) {
        match message {
            Message::SendA(level) => self.a = level.min(128),
            Message::SendB(level) => self.b = level.min(128),
            _ => {}
        }
    }
}

#[allow(
    clippy::arithmetic_side_effects,
    reason = "Two Q23 samples at max gain 128 sum to a signed i32 before shifting."
)]
impl Process<Message, I24> for SendMixer {
    fn inlets(&self) -> &[Port] {
        &[Port::Signal, Port::Signal]
    }

    fn outlets(&self) -> &[Port] {
        &[Port::Signal]
    }

    fn process(&mut self, cx: &mut ProcessContext<'_, '_, Message, I24>) {
        let mut events = cx.events.iter().peekable();
        for frame in 0..cx.frames {
            while events.peek().is_some_and(|e| e.frame == frame) {
                self.control(events.next().expect("peeked event").message);
            }
            let a = cx.inputs[0][frame].inner() * i32::from(self.a);
            let b = cx.inputs[1][frame].inner() * i32::from(self.b);
            cx.outputs[0][frame] = pcm((a + b) >> 7);
        }
        if cx.frames == 0 {
            for e in cx.events {
                self.control(e.message);
            }
        }
    }
}

#[derive(Debug)]
struct Line<'a, T> {
    samples: &'a mut [T],
    index: usize,
}

impl<'a, T> Line<'a, T> {
    fn new(samples: &'a mut [T]) -> Self {
        Self { samples, index: 0 }
    }

    #[allow(
        clippy::arithmetic_side_effects,
        reason = "The cursor is within the ring"
    )]
    fn remaining(&self) -> usize {
        self.samples.len() - self.index
    }

    #[allow(
        clippy::arithmetic_side_effects,
        reason = "The caller limits the span to the remaining samples"
    )]
    fn take(&mut self, count: usize) -> &mut [T] {
        let start = self.index;
        let end = start + count;
        self.index = if end == self.samples.len() { 0 } else { end };
        &mut self.samples[start..end]
    }
}

/// One shared mono reverb processor with a 100%-wet output.
///
/// The six delay lines borrow caller-owned storage. Construct this once,
/// outside the audio interrupt, and call it exactly once per audio block.
/// This is deliberately a small room/plate-like starting point, not a
/// reproduction of the DEP-5 or of the larger 303/Dattorro reverb.
#[derive(Debug)]
pub struct Reverb<'a>(Room<'a, i32>);

/// The same reverb using three bytes per signed Q23 delay sample.
#[derive(Debug)]
pub struct PackedReverb<'a>(Room<'a, [u8; 3]>);

// Retain the existing word-aligned API for clients with ample RAM.
// Both storage layouts run the same processor, including live edits.
macro_rules! room {
    ($name:ident, $tap:ty) => {
        impl<'a> $name<'a> {
            /// Borrow and clear exactly [`REVERB_SAMPLES`] signed delay samples.
            #[must_use]
            pub fn new(storage: &'a mut [$tap; REVERB_SAMPLES]) -> Self {
                Self(Room::new(storage))
            }

            /// Silence the tank immediately while preserving decay and wet level.
            pub fn clear(&mut self) {
                self.0.clear();
            }
        }

        impl Process<Message, I24> for $name<'_> {
            fn inlets(&self) -> &[Port] {
                self.0.inlets()
            }

            fn outlets(&self) -> &[Port] {
                self.0.outlets()
            }

            fn process(&mut self, cx: &mut ProcessContext<'_, '_, Message, I24>) {
                self.0.process(cx);
            }
        }
    };
}

room!(Reverb, i32);
room!(PackedReverb, [u8; 3]);

trait Tap: Copy + Default {
    fn encode(value: i32) -> Self;
    fn decode(self) -> i32;
}

impl Tap for i32 {
    fn encode(value: i32) -> Self {
        value
    }

    fn decode(self) -> i32 {
        self
    }
}

// Every write has passed through clamp_pcm. The high byte contains
// only sign extension. Put the other three at the top of an i32 and
// shift arithmetically to recover the sign without unaligned loads.
impl Tap for [u8; 3] {
    fn encode(value: i32) -> Self {
        let [a, b, c, _] = value.to_le_bytes();
        [a, b, c]
    }

    fn decode(self) -> i32 {
        let [a, b, c] = self;
        i32::from_le_bytes([0, a, b, c]) >> 8
    }
}

#[derive(Debug)]
struct Room<'a, T> {
    combs: [Line<'a, T>; 4],
    lowpass: [i32; 4],
    diffusion: [Line<'a, T>; 2],
    feedback: i32,
    wet: u8,
    enabled: bool,
    excited: bool,
}

impl<'a, T: Tap> Room<'a, T> {
    fn new(storage: &'a mut [T; REVERB_SAMPLES]) -> Self {
        storage.fill(T::default());
        let (c0, rest) = storage.split_at_mut(743);
        let (c1, rest) = rest.split_at_mut(877);
        let (c2, rest) = rest.split_at_mut(1009);
        let (c3, rest) = rest.split_at_mut(1153);
        let (a0, a1) = rest.split_at_mut(173);
        Self {
            combs: [Line::new(c0), Line::new(c1), Line::new(c2), Line::new(c3)],
            lowpass: [0; 4],
            diffusion: [Line::new(a0), Line::new(a1)],
            feedback: feedback(80),
            wet: 64,
            enabled: true,
            excited: false,
        }
    }

    /// Silence the tank immediately while preserving decay and wet level.
    fn clear(&mut self) {
        if self.excited {
            for line in self.combs.iter_mut().chain(&mut self.diffusion) {
                line.samples.fill(T::default());
                line.index = 0;
            }
            self.lowpass.fill(0);
            self.excited = false;
        }
    }

    fn control(&mut self, message: Message) {
        match message {
            Message::Decay(level) => self.feedback = feedback(level.min(127)),
            Message::Wet(level) => self.wet = level.min(128),
            Message::Enabled(enabled) => self.enabled = enabled,
            _ => {}
        }
    }

    #[allow(
        clippy::arithmetic_side_effects,
        clippy::cast_possible_truncation,
        reason = "Four Q23 taps fit in i32. The Q23 × Q15 feedback fits Q23 after shifting."
    )]
    // SAFETY: the FM-1 linker and startup place this DSP loop in executable SRAM.
    #[cfg_attr(
        all(target_os = "none", feature = "fm1-ram-code"),
        allow(unsafe_code),
        unsafe(link_section = ".data.wavegraph_audio"),
        inline(never)
    )]
    fn render(&mut self, mut input: &[I24], mut output: &mut [I24]) {
        if !self.excited {
            // Rotating empty delay lines leaves their future response unchanged.
            if input.iter().all(|s| s.inner() == 0) {
                output.fill(I24::default());
                return;
            }
            self.excited = true;
        }
        let gain = if self.enabled { i32::from(self.wet) } else { 0 };
        while !input.is_empty() {
            // Only a ring wrap splits the loop. All six taps for a frame stay local.
            let count = self
                .combs
                .iter()
                .chain(&self.diffusion)
                .fold(input.len(), |count, line| count.min(line.remaining()));
            let mut combs = self.combs.each_mut().map(|line| line.take(count));
            let mut diffusion = self.diffusion.each_mut().map(|line| line.take(count));
            let (samples, rest) = input.split_at(count);
            let (out, rest_out) = output.split_at_mut(count);
            for (frame, (sample, out)) in samples.iter().zip(out).enumerate() {
                let drive = sample.inner() / 8;
                let mut sum = 0;
                for (taps, lowpass) in combs.iter_mut().zip(&mut self.lowpass) {
                    let delayed = taps[frame].decode();
                    sum += delayed;
                    *lowpass = (delayed + *lowpass) >> 1;
                    let echo = ((i64::from(*lowpass) * i64::from(self.feedback)) >> 15) as i32;
                    taps[frame] = T::encode(clamp_pcm(drive + echo));
                }
                let mut wet = sum >> 2;
                for taps in &mut diffusion {
                    let delayed = taps[frame].decode();
                    let next = clamp_pcm(wet + (delayed >> 1));
                    taps[frame] = T::encode(next);
                    wet = clamp_pcm(delayed - (next >> 1));
                }
                *out = I24::new_unchecked((wet * gain) >> 7);
            }
            input = rest;
            output = rest_out;
        }
    }
}

// Q15 feedback stays below unity, including at maximum decay.
#[allow(
    clippy::arithmetic_side_effects,
    reason = "Maximum Q15 feedback is 31890, below unity"
)]
fn feedback(decay: u8) -> i32 {
    23_000 + i32::from(decay) * 70
}

fn clamp_pcm(value: i32) -> i32 {
    I24::from_pcm_i32(value).inner()
}

fn pcm(value: i32) -> I24 {
    I24::from_pcm_i32(value)
}

impl<T: Tap> Process<Message, I24> for Room<'_, T> {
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
        let mut start = 0;
        for event in cx.events {
            self.render(
                &cx.inputs[0][start..event.frame],
                &mut cx.outputs[0][start..event.frame],
            );
            self.control(event.message);
            start = event.frame;
        }
        self.render(
            &cx.inputs[0][start..cx.frames],
            &mut cx.outputs[0][start..cx.frames],
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use wavegraph_core::Event;

    #[test]
    fn independent_sends_and_sample_offset_control() {
        let mut mixer = SendMixer::new();
        let one = [I24::new_unchecked(1024); 4];
        let two = [I24::new_unchecked(2048); 4];
        let mut out = [I24::default(); 4];
        let events = [
            Event {
                frame: 0,
                port: 0,
                message: Message::SendA(128),
            },
            Event {
                frame: 2,
                port: 0,
                message: Message::SendB(64),
            },
        ];
        mixer.process(&mut ProcessContext {
            frames: 4,
            inputs: &[&one, &two],
            outputs: &mut [&mut out],
            events: &events,
            emit: &mut |e| Err(e),
        });
        assert_eq!(out.map(I24::inner), [1024, 1024, 2048, 2048]);
    }

    #[test]
    fn full_scale_sends_saturate_after_the_sum() {
        let mut mixer = SendMixer::new();
        let a = [I24::MIN, I24::MAX, I24::MIN, I24::MAX];
        let b = [I24::MIN, I24::MAX, I24::MAX, I24::MIN];
        let mut out = [I24::default(); 4];
        mixer.process(&mut ProcessContext {
            frames: 4,
            inputs: &[&a, &b],
            outputs: &mut [&mut out],
            events: &[Message::SendA(128), Message::SendB(128)].map(|message| Event {
                frame: 0,
                port: 0,
                message,
            }),
            emit: &mut Err,
        });
        assert_eq!(
            out.map(I24::inner),
            [I24::MIN.inner(), I24::MAX.inner(), -1, -1]
        );
    }

    #[test]
    fn impulse_creates_tail_and_muting_preserves_state() {
        let mut storage = [0; REVERB_SAMPLES];
        let mut reverb = Reverb::new(&mut storage);
        let mut input = [I24::default(); 128];
        let mut output = [I24::default(); 128];
        input[0] = I24::new_unchecked(1 << 21);
        let mut tail_seen = false;
        let first = [Event {
            frame: 0,
            port: 0,
            message: Message::Decay(110),
        }];
        for block in 0..40 {
            let events = if block == 0 { &first[..] } else { &[][..] };
            reverb.process(&mut ProcessContext {
                frames: 128,
                inputs: &[&input],
                outputs: &mut [&mut output],
                events,
                emit: &mut |e| Err(e),
            });
            if block > 0 {
                tail_seen |= output.iter().any(|v| v.inner() != 0);
            }
            input.fill(I24::default());
        }
        assert!(tail_seen, "an impulse should reach the wet output");
        let mute = [Event {
            frame: 0,
            port: 0,
            message: Message::Enabled(false),
        }];
        reverb.process(&mut ProcessContext {
            frames: 128,
            inputs: &[&input],
            outputs: &mut [&mut output],
            events: &mute,
            emit: &mut |e| Err(e),
        });
        assert!(output.iter().all(|sample| sample.inner() == 0));
    }

    #[test]
    fn reverb_matches_the_reference_across_ring_wraps_and_live_edits() {
        let mut storage = [0; REVERB_SAMPLES];
        let mut reverb = Reverb::new(&mut storage);
        let mut compact = [[0; 3]; REVERB_SAMPLES];
        let mut packed = PackedReverb::new(&mut compact);
        let mut noise = 123_u32;
        let mut digest = 0xcbf2_9ce4_8422_2325_u64;
        for block in 0..40 {
            let input: [_; 257] = core::array::from_fn(|_| {
                noise = noise.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                if (5..26).contains(&block) {
                    I24::new_unchecked(noise.cast_signed() >> 8)
                } else {
                    I24::default()
                }
            });
            let mut output = [I24::MAX; 257];
            let event = match block {
                3 => Some(Message::Decay(127)),
                11 => Some(Message::Enabled(false)),
                15 => Some(Message::Enabled(true)),
                22 => Some(Message::Wet(128)),
                30 => Some(Message::Decay(0)),
                _ => None,
            }
            .map(|message| Event {
                frame: 109,
                port: 0,
                message,
            });
            reverb.process(&mut ProcessContext {
                frames: input.len(),
                inputs: &[&input],
                outputs: &mut [&mut output],
                events: event.as_slice(),
                emit: &mut Err,
            });
            let mut actual = [I24::MIN; 257];
            packed.process(&mut ProcessContext {
                frames: input.len(),
                inputs: &[&input],
                outputs: &mut [&mut actual],
                events: event.as_slice(),
                emit: &mut Err,
            });
            assert_eq!(actual, output);
            for sample in output {
                for byte in sample.inner().to_le_bytes() {
                    digest = (digest ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3);
                }
            }
        }
        // Bit-exact output of the original four-comb, two-allpass implementation.
        assert_eq!(digest, 0xd4cf_bf88_e54b_0343);
    }
}
