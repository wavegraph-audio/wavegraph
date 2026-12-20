//! One stereo Channel FX and Beat FX rack per deck, ahead of the crossfader.

mod filter;

use crate::{
    analysis::BeatTiming,
    audio::{Pitch, SUBFRAMES},
};
use alloc::boxed::Box;
use filter::Filter;
use wavegraph::SAMPLE_RATE;
use wavegraph_audio::FRAMES;
use wavegraph_core::sample::I24;
use wavegraph_core::{Event, Process, ProcessContext};
use wavegraph_fx::{
    BeatClock, BeatDivision, Delay, Flanger, FlangerControls, Message, REVERB_SAMPLES, Reverb,
    Slicer, SlicerControls,
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum BeatEffect {
    Echo,
    Flanger,
    Slicer,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct FxSettings {
    /// Negative sweeps the low-pass closed. Positive opens the high-pass cutoff.
    pub(crate) filter: i8,
    pub(crate) reverb: u8,
    pub(crate) beat: BeatEffect,
    pub(crate) enabled: bool,
    pub(crate) division: BeatDivision,
    pub(crate) depth: u8,
}

impl Default for FxSettings {
    fn default() -> Self {
        Self {
            filter: 0,
            reverb: 0,
            beat: BeatEffect::Echo,
            enabled: false,
            division: BeatDivision::ONE,
            depth: 64,
        }
    }
}

// Four beats at the detector's 60 BPM minimum, with fader and jog bend at minimum.
const MAX_ECHO: usize = (4 * SAMPLE_RATE as usize * SUBFRAMES).div_ceil(Pitch::MIN_STEP);

struct ChannelStorage {
    delay: Box<[i16]>,
    reverb: Box<[i32; REVERB_SAMPLES]>,
}

impl Default for ChannelStorage {
    fn default() -> Self {
        Self {
            delay: vec![0; MAX_ECHO].into_boxed_slice(),
            reverb: Box::new([0; REVERB_SAMPLES]),
        }
    }
}

#[derive(Default)]
pub(crate) struct FxStorage([ChannelStorage; 2]);

struct Channel<'a> {
    filter: Filter,
    reverb: Reverb<'a>,
    reverb_gain: ReturnGain,
    echo: Delay<'a>,
    echo_gain: ReturnGain,
    flanger: Flanger,
    slicer: Slicer,
}

/// Smooth level edits and punches on the wet audio itself.
#[derive(Default)]
struct ReturnGain(i32);

impl ReturnGain {
    // At two gain units per sample it takes at most 64 frames to go fully dry.
    const RELEASE: usize = 64;

    #[allow(
        clippy::arithmetic_side_effects,
        reason = "Q23 × Q7 fits i32. The trimmed return adds at most four Q23 units to the dry signal."
    )]
    fn mix(
        &mut self,
        fx: &mut impl Process<Message, I24>,
        samples: &mut [I24],
        target: u8,
        trim: i32,
    ) {
        let target = i32::from(target.min(128));
        let mut wet = [I24::default(); FRAMES];
        for block in samples.chunks_mut(FRAMES) {
            fx.process(&mut ProcessContext {
                frames: block.len(),
                inputs: &[block],
                outputs: &mut [&mut wet],
                events: &[Event {
                    frame: 0,
                    port: 0,
                    message: Message::Wet(128),
                }],
                emit: &mut Err,
            });
            for (sample, wet) in block.iter_mut().zip(&wet) {
                self.0 += (target - self.0).clamp(-2, 2);
                *sample = I24::from_pcm_i32(sample.inner() + ((wet.inner() * self.0) >> 7) * trim);
            }
        }
    }

    fn release_frames(&self) -> usize {
        usize::try_from(self.0)
            .expect("nonnegative gain")
            .div_ceil(2)
    }
}

pub(crate) struct DeckFx<'a> {
    pub(super) pitch: Pitch,
    channels: [Channel<'a>; 2],
    settings: FxSettings,
    active: Option<BeatEffect>,
    echo_interval: usize,
    // Continue the outgoing modulation processor through its native bypass slew.
    release: usize,
}

impl<'a> DeckFx<'a> {
    pub(crate) fn new(storage: &'a mut FxStorage) -> Self {
        Self {
            pitch: Pitch::default(),
            channels: storage.0.each_mut().map(|s| Channel {
                filter: Filter::default(),
                reverb: Reverb::new(&mut s.reverb),
                reverb_gain: ReturnGain::default(),
                echo: Delay::new(&mut s.delay, SAMPLE_RATE).expect("four-second echo line"),
                echo_gain: ReturnGain::default(),
                flanger: Flanger::new(SAMPLE_RATE).expect("engine sample rate"),
                slicer: Slicer::new(SAMPLE_RATE).expect("engine sample rate"),
            }),
            settings: FxSettings::default(),
            active: None,
            echo_interval: 0,
            release: 0,
        }
    }

    pub(crate) fn set_settings(&mut self, settings: FxSettings) {
        if self.settings.filter != settings.filter {
            for channel in &mut self.channels {
                channel.filter.set(settings.filter);
            }
        }
        self.settings = settings;
    }

    fn selected(&self) -> Option<BeatEffect> {
        (self.settings.enabled && self.settings.depth > 0).then_some(self.settings.beat)
    }

    pub(crate) fn reset(&mut self) {
        self.active = None;
        self.echo_interval = 0;
        self.release = 0;
        for channel in &mut self.channels {
            channel.filter.clear();
            channel.reverb.clear();
            channel.echo.clear();
            channel.reverb_gain = ReturnGain::default();
            channel.echo_gain = ReturnGain::default();
            channel.flanger = Flanger::new(SAMPLE_RATE).expect("engine sample rate");
            channel.slicer = Slicer::new(SAMPLE_RATE).expect("engine sample rate");
        }
    }

    /// Drain through the last audible PCM16 echo. Series effects add their tails.
    #[allow(
        clippy::arithmetic_side_effects,
        reason = "All intervals are bounded by the maximum echo interval"
    )]
    pub(crate) fn remaining_tail(&self, elapsed: usize) -> usize {
        let rate = SAMPLE_RATE as usize;
        let mut frames = if self.settings.filter == 0 {
            0
        } else {
            rate / 4
        };
        if self.settings.reverb != 0 {
            frames += rate * 4;
        }
        let mut release = self
            .release
            .max(self.channels[0].filter.transition_frames());
        if self.settings.reverb == 0 {
            release = release.max(self.channels[0].reverb_gain.release_frames());
        }
        if self.active == self.selected() {
            frames += match self.active {
                // At 35% feedback a full-scale PCM16 impulse falls below one LSB.
                Some(BeatEffect::Echo) => self.echo_interval * 12,
                Some(BeatEffect::Flanger) => 2048,
                _ => 0,
            };
        } else if self.active.is_some() {
            release = ReturnGain::RELEASE;
        }
        frames.saturating_sub(elapsed).max(release)
    }

    pub(crate) fn process(
        &mut self,
        left: &mut [I24],
        right: &mut [I24],
        timing: Option<BeatTiming>,
        position: usize,
        fraction: usize,
    ) {
        let selected = timing.and_then(|timing| {
            self.selected()
                .filter(|&effect| effect == BeatEffect::Echo || timing.first_transient.is_some())
        });
        let switched = self.active != selected;
        if switched && self.active.is_some() {
            self.release = ReturnGain::RELEASE;
        }
        self.active = selected;
        let s = self.settings;
        // Scale both clock units by ten to keep the detector's decimal place.
        // The phase anchor remains in source time. The number of output
        // samples per beat changes as the deck speeds up or slows down.
        let rate = u32::try_from(self.pitch.output_frames(SAMPLE_RATE as usize * 10))
            .expect("bounded deck playback rate");
        let clock = timing.map(|t| BeatClock {
            bpm: t.bpm.get(),
            beats: s.division,
        });
        let interval = clock
            .filter(|_| selected == Some(BeatEffect::Echo))
            .and_then(|c| c.beats.frames(c.bpm, (rate, 1)));
        self.echo_interval = interval.map_or(0, |frames| {
            usize::try_from(frames).unwrap_or(MAX_ECHO).min(MAX_ECHO)
        });
        let lfo = clock
            .filter(|_| matches!(selected, Some(BeatEffect::Flanger | BeatEffect::Slicer)))
            .zip(timing.and_then(|t| t.first_transient))
            .map(|(c, first_transient)| {
                let mut lfo = c.lfo(rate, None);
                // The Q32 phase increment is rounded. Count back from zero if
                // this span contains the onset so its exact sample starts the cycle.
                let phase = first_transient
                    .checked_sub(position)
                    .map(|distance| self.pitch.crossing(distance, fraction))
                    .filter(|&offset| offset < left.len())
                    .and_then(|offset| u32::try_from(offset).ok())
                    .map_or_else(
                        || cycle_phase(c, position, fraction, first_transient),
                        |offset| 0u32.wrapping_sub(lfo.increment.wrapping_mul(offset)),
                    );
                lfo.phase = Some(phase);
                lfo
            });
        let count = left.len();
        for (channel, samples) in self.channels.iter_mut().zip([left, right]) {
            channel.filter.process(samples);
            if s.reverb != 0 || channel.reverb_gain.0 != 0 {
                // Compensate the small room tank's conservative internal excitation.
                channel
                    .reverb_gain
                    .mix(&mut channel.reverb, samples, s.reverb, 4);
                if channel.reverb_gain.0 == 0 {
                    channel.reverb.clear();
                }
            }

            if let Some(interval) = interval {
                channel.echo.set_time(interval);
            }
            if interval.is_some() || channel.echo_gain.0 != 0 {
                let level = if interval.is_some() { s.depth } else { 0 };
                channel.echo_gain.mix(&mut channel.echo, samples, level, 1);
                if channel.echo_gain.0 == 0 {
                    channel.echo.clear();
                }
            }

            if selected == Some(BeatEffect::Flanger) {
                if switched {
                    channel.flanger = Flanger::new(SAMPLE_RATE).expect("engine sample rate");
                }
                channel.flanger.set_controls(FlangerControls {
                    mix: s.depth / 2,
                    ..FlangerControls::INITIAL
                });
                channel
                    .flanger
                    .set_phase(lfo.expect("active modulation clock"));
            } else if self.release != 0 {
                channel.flanger.bypass();
            }
            if selected == Some(BeatEffect::Flanger)
                || (self.release != 0 && !channel.flanger.is_dry())
            {
                for sample in &mut *samples {
                    *sample = channel.flanger.tick(*sample);
                }
            }
            if selected == Some(BeatEffect::Slicer) || self.release != 0 {
                let enabled = selected == Some(BeatEffect::Slicer);
                channel.slicer.set_controls(SlicerControls {
                    enabled,
                    depth: s.depth,
                });
                if enabled {
                    channel
                        .slicer
                        .set_phase(lfo.expect("active modulation clock"));
                }
                channel.slicer.process_in_place(samples);
            }
        }
        self.release = self.release.saturating_sub(count);
    }
}
// Express signed distance from the transient modulo twelve quarter notes,
// a whole number of cycles at every division. Reduce each frame index
// before multiplying by BPM so far-apart seeks cannot overflow.
#[allow(
    clippy::arithmetic_side_effects,
    clippy::cast_possible_truncation,
    reason = "Modulo twelve beats, the remainder and its Q32 representation fit u64"
)]
fn cycle_phase(clock: BeatClock, position: usize, fraction: usize, first_transient: usize) -> u32 {
    let denominator = 600 * u64::from(SAMPLE_RATE);
    let cycle = 12 * denominator;
    let offset = position as u64 % cycle + cycle - first_transient as u64 % cycle;
    let beats = (offset * u64::from(clock.bpm)) % cycle;
    // The sub-frame contribution fits in Q32 after the whole-frame modulo.
    let subframe = ((fraction as u64 * u64::from(clock.bpm)) << 32) / SUBFRAMES as u64;
    let phase = (((beats % denominator) << 32) + subframe) / denominator;
    clock.phase((beats / denominator + (phase >> 32)) as u32, phase as u32)
}

#[cfg(test)]
mod tests;
