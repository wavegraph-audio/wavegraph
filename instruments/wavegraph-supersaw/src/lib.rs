#![no_std]
#![cfg_attr(pi32v2_simd, feature(asm_experimental_arch))]
#![cfg_attr(not(pi32v2_simd), forbid(unsafe_code))]
#![deny(unsafe_code)]
#![doc = include_str!("../README.md")]

mod decimator;
mod filter;
#[cfg(pi32v2_simd)]
mod pi32v2;
#[cfg(feature = "ui")]
mod ui;

pub use wavegraph_core::Tuning;
pub use wavegraph_envelopes::adsr::Adsr;
pub use wavegraph_voices::VoiceMode;

use core::f32::consts::PI;
use decimator::{Decimator, Scratch};
use filter::{Coefficients, FilterParams, LowPass};
use micromath::F32;
use wavegraph_core::sample::FromSample;
use wavegraph_core::{Port, Process, ProcessContext, midi::Note};
use wavegraph_envelopes::adsr::{Envelope, Timing};
use wavegraph_voices::keyboard::{KeyAction, KeyEvent, Keyboard, POLYPHONY};

/// Initial detune on the 0–127 panel scale.
pub const DEFAULT_DETUNE: u8 = 80;
/// Initial mix on the 0–127 panel scale.
pub const DEFAULT_MIX: u8 = 96;
/// Initial low-pass cutoff at the foot of the filter envelope.
pub const DEFAULT_CUTOFF_HZ: u16 = 5_000;
/// The original short gate, with a velocity-sensitive peak.
pub const DEFAULT_AMP_ENVELOPE: Adsr = Adsr {
    attack_us: 2_000,
    decay_us: 160_000,
    sustain_percent: 100,
    release_us: 2_000,
};
/// Open the filter on the strike and settle to a brighter held tone.
pub const DEFAULT_FILTER_ENVELOPE: Adsr = Adsr {
    attack_us: 8_000,
    decay_us: 250_000,
    sustain_percent: 35,
    release_us: 125_000,
};

/// Scalar parameter identities, independent of a host's control layout.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum Parameter {
    /// Base low-pass cutoff frequency.
    Cutoff,
    /// Low-pass resonance.
    Resonance,
    /// Pitch spread of the side saws.
    Detune,
    /// Level of the side saws.
    Mix,
}

/// Notes and panel controls for the instrument's message inlet.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Message {
    /// Change the keyboard mode, revoicing held notes immediately.
    VoiceMode(VoiceMode),
    /// Play a MIDI note. A zero velocity releases the matching note.
    NoteOn {
        /// Note number. Values above 127 are ignored.
        note: u8,
        /// Strike velocity, clamped to 127.
        velocity: u8,
    },
    /// Release this note if it still owns the voice.
    NoteOff(u8),
    /// Set the pitch spread of the six side saws, clamped to 0–127.
    Detune(u8),
    /// Set the level of the six side saws, clamped to 0–127.
    Mix(u8),
    /// Set the base low-pass cutoff in Hz. Zero selects 1 Hz.
    CutoffHz(u16),
    /// Set the low-pass resonance, clamped to 0–127.
    Resonance(u8),
    /// Edit the amplitude contour, including during a note or release.
    AmpEnvelope(Adsr),
    /// Edit the contour that sweeps cutoff up to two octaves above its base.
    FilterEnvelope(Adsr),
}

const BLOCK_FRAMES: usize = 32;

// Side offsets from the oscillator DSP, in units of 1/128 of the detune base.
const SPREAD: [i32; 6] = [128, -128, 408, -412, 704, -720];

// Measured MIDI-to-detune curve, in units of 1/16384 of the note frequency.
#[allow(
    clippy::arithmetic_side_effects,
    reason = "The MIDI segments produce integers in 1..=321."
)]
fn detune_amount(value: u8) -> i32 {
    let value = i32::from(value.min(127));
    match value {
        0..=63 => 1 + value / 2,
        64..=80 => value - 31,
        81..=120 => 49 + 2 * (value - 80),
        121..=123 => 129 + 8 * (value - 120),
        124 => 169,
        125 => 193,
        126 => 225,
        _ => 321,
    }
}

fn side_gain(mix: u8) -> u16 {
    u16::from(mix.min(127).saturating_add(6) / 4)
}

#[derive(Clone, Copy, Debug)]
struct Saw {
    phase: u32,
    step: u32,
}

impl Saw {
    #[allow(
        clippy::cast_possible_wrap,
        reason = "Reinterpret the wrapping phase as a bipolar ramp."
    )]
    fn tick(&mut self) -> i32 {
        self.phase = self.phase.wrapping_add(self.step);
        (self.phase as i32) >> 8
    }

    #[allow(
        clippy::arithmetic_side_effects,
        reason = "Seven signed 24-bit ramps weighted by at most 25 + 6*33 fit in i32."
    )]
    fn mix(saws: &mut [Self; 7], side_gain: i32) -> i32 {
        let [center, sides @ ..] = saws;
        let sides: i32 = sides.iter_mut().map(Saw::tick).sum();
        center.tick() * 25 + sides * side_gain
    }
}

/// A source for one block. The FIR supplies the two destination slices
/// when it has finished restoring the previous block's history.
struct SevenSaws<'a> {
    saws: &'a mut [Saw; 7],
    params: &'a Params,
    #[cfg(pi32v2_simd)]
    ramps: &'a mut [[i32; 2]; BLOCK_FRAMES],
}

impl SevenSaws<'_> {
    /// Fuse a filter with the source. Each pair contains consecutive
    /// internal samples, so the second tick must see the first tick's state.
    fn filter(self, mut tick: impl FnMut(i32) -> f32) -> impl FnOnce(&mut [f32], &mut [f32]) {
        move |first, second| {
            // Select the backend once for this block. The paired kernel
            // mixes all seven ramps before we visit the results in order.
            #[cfg(pi32v2_simd)]
            if self.params.paired_ramps {
                let ramps = &mut self.ramps[..first.len()];
                pi32v2::mix(self.saws, self.params.side_gain, ramps);
                for ((a, b), pair) in first.iter_mut().zip(second).zip(ramps) {
                    *a = tick(pair[0]);
                    *b = tick(pair[1]);
                }
                return;
            }

            // Portable targets can feed the filter one sample at a time.
            let mut next = || tick(Saw::mix(self.saws, i32::from(self.params.side_gain)));
            for (a, b) in first.iter_mut().zip(second) {
                [*a, *b] = [next(), next()];
            }
        }
    }
}

/// Four independent seven-saw voices sharing a tuning table and panel controls.
#[derive(Clone, Debug)]
pub struct Supersaw<'a>(SupersawVoices<'a, POLYPHONY>);

/// A fixed bank of seven-saw voices. Poly mode allocates all N slots.
/// The shared keyboard remembers four roots for chord and unison changes.
#[derive(Clone, Debug)]
pub struct SupersawVoices<'a, const N: usize> {
    tuning: &'a Tuning,
    keyboard: Keyboard,
    voices: [Voice; N],
    // Most recent strike first. Moving indices preserves the large FIR histories in place.
    order: [usize; N],
    params: Params,
}

#[derive(Clone, Debug)]
struct Params {
    #[cfg(pi32v2_simd)]
    paired_ramps: bool,
    detune: i32,
    side_gain: u16,
    filter: FilterParams,
    filter_timing: Timing,
    amp_timing: Timing,
    velocity_slew: f32,
}

#[derive(Clone, Debug)]
struct Voice {
    saws: [Saw; 7],
    note: u8,
    hp_coeff: f32,
    hp_state: f32,
    decimator: Decimator,
    filter: LowPass,
    modulation: Modulation,
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Modulation {
    g: f32,
    filter_env: Envelope,
    amp_env: Envelope,
    velocity: f32,
    target_velocity: f32,
}

#[derive(Clone, Copy, Default)]
struct ControlFrame {
    filter: Coefficients,
    gain: f32,
}

impl ControlFrame {
    fn new(filter: Coefficients, gain: f32) -> Self {
        Self { filter, gain }
    }
}

impl Modulation {
    // Avoid a second call frame around the filter envelope on pi32v2.
    #[inline(always)]
    fn sweep(env: &mut Envelope, g: &mut f32, p: &Params) -> Coefficients {
        // The filter envelope drives a smoothed cutoff. Neither the
        // contour nor the smoothing history depends on oscillator pitch.
        let cutoff = env.advance(&p.filter_timing);
        p.filter.coefficients(g, cutoff)
    }

    fn advance_into(&mut self, p: &Params, frame: &mut ControlFrame) {
        let mut sweep = || Self::sweep(&mut self.filter_env, &mut self.g, p);
        let mut velocity = || {
            self.velocity +=
                (self.target_velocity - self.velocity).clamp(-p.velocity_slew, p.velocity_slew);
            self.velocity
        };
        let mut amplitude = || self.amp_env.advance(&p.amp_timing);
        *frame = include!(concat!(env!("OUT_DIR"), "/control.rs"));
    }
}

#[derive(Default)]
struct ControlBlock {
    frames: [ControlFrame; BLOCK_FRAMES],
    states: Option<(Modulation, Modulation)>,
}

struct RenderScratch {
    fir: Scratch,
    controls: ControlBlock,
    #[cfg(pi32v2_simd)]
    ramps: [[i32; 2]; BLOCK_FRAMES],
}

impl RenderScratch {
    fn new() -> Self {
        Self {
            fir: Scratch::new(),
            controls: ControlBlock::default(),
            #[cfg(pi32v2_simd)]
            ramps: [[0; 2]; BLOCK_FRAMES],
        }
    }
}

impl ControlBlock {
    fn for_voice(&mut self, voice: &mut Modulation, len: usize, p: &Params) -> &[ControlFrame] {
        let frames = &mut self.frames[..len];
        // Notes struck together can have identical modulation for the whole block.
        // Compare both envelopes, the smoothed cutoff and velocity, including its target.
        if let Some((start, end)) = self.states
            && start == *voice
        {
            *voice = end;
        } else if let Some((first, rest)) = frames.split_first_mut() {
            let start = *voice;
            voice.advance_into(p, first);
            // An event ends the block. With fixed parameters, a filter
            // or velocity slew that returns to its starting state will
            // repeat that state on every remaining frame.
            let fixed_filter = voice.filter_env == start.filter_env && voice.g == start.g;
            let fixed_velocity = voice.velocity == start.velocity;
            let remaining = u32::try_from(rest.len()).expect("at most 31 frames");
            if fixed_velocity && voice.amp_env.advance_if_constant(&p.amp_timing, remaining) {
                // A full-sustain amp can stay flat throughout the filter
                // sweep. Its clock has already consumed the remaining time.
                if fixed_filter {
                    rest.fill(*first);
                } else {
                    let velocity = || voice.velocity;
                    let amplitude = || voice.amp_env.level();
                    let mut sweep = || Modulation::sweep(&mut voice.filter_env, &mut voice.g, p);
                    include!(concat!(env!("OUT_DIR"), "/sweep.rs"));
                }
            } else if fixed_filter && fixed_velocity {
                let sweep = || first.filter;
                let velocity = || voice.velocity;
                let mut amplitude = || voice.amp_env.advance(&p.amp_timing);
                include!(concat!(env!("OUT_DIR"), "/held.rs"));
            } else {
                for frame in rest {
                    voice.advance_into(p, frame);
                }
            }
            self.states = Some((start, *voice));
        }
        frames
    }
}

impl Voice {
    fn new(step: u32, detune: i32) -> Self {
        // Stagger the initial phases once. Subsequent notes and knob turns keep them.
        let phases = [
            0,
            0x1d83_0000,
            0xb710_0000,
            0x4839_0000,
            0x95c1_0000,
            0xf2ae_0000,
            0x68d4_0000,
        ];
        let mut voice = Self {
            saws: phases.map(|phase| Saw { phase, step: 0 }),
            note: 69,
            hp_coeff: 0.0,
            hp_state: 0.0,
            decimator: Decimator::new(),
            filter: LowPass::default(),
            modulation: Modulation {
                g: 0.0,
                filter_env: Envelope::IDLE,
                amp_env: Envelope::IDLE,
                velocity: 0.0,
                target_velocity: 0.0,
            },
        };
        voice.set_pitch(step, detune);
        voice
    }

    #[allow(
        clippy::cast_precision_loss,
        reason = "The filter coefficient only needs f32 precision."
    )]
    fn set_pitch(&mut self, output_step: u32, detune: i32) {
        let step = output_step / 2;
        self.saws[0].step = step;
        self.retune_sides(detune);
        // Bilinear one-pole high-pass at the fundamental, running at the internal rate.
        let g = F32(step as f32 * (PI / 4_294_967_296.0)).tan().0;
        self.hp_coeff = g / (1.0 + g);
    }

    #[allow(
        clippy::arithmetic_side_effects,
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "The signed 64-bit product fits. All resulting steps are within 12% of the center step, which is at most 2^30."
    )]
    fn retune_sides(&mut self, detune: i32) {
        let center = i64::from(self.saws[0].step);
        // The detune control and oscillator weights have 14 and 7 fractional bits.
        let detuned = center * i64::from(detune);
        for (saw, weight) in self.saws[1..].iter_mut().zip(SPREAD) {
            saw.step = (center + ((detuned * i64::from(weight)) >> 21)) as u32;
        }
    }

    fn release(&mut self, p: &Params) {
        self.modulation.amp_env.gate_off(&p.amp_timing);
        self.modulation.filter_env.gate_off(&p.filter_timing);
    }

    fn strike(&mut self, note: Note, step: u32, p: &Params) {
        self.note = note.number;
        self.set_pitch(step, p.detune);
        self.modulation.target_velocity = f32::from(note.velocity.min(127)) / 127.0;
        if self.modulation.amp_env.is_idle() {
            self.hp_state = 0.0;
            self.decimator = Decimator::new();
            self.filter = LowPass::default();
            self.modulation.g = p.filter.base_warp();
            self.modulation.velocity = self.modulation.target_velocity;
        } else {
            self.release(p);
        }
        self.modulation.amp_env.gate_on(&p.amp_timing);
        self.modulation.filter_env.gate_on(&p.filter_timing);
    }

    #[allow(
        clippy::cast_possible_truncation,
        reason = "Phase accumulation wraps modulo 2^32, including when skipping silent frames."
    )]
    fn advance_idle(&mut self, frames: usize, p: &Params) {
        let ticks = (frames as u32).wrapping_mul(2);
        for saw in &mut self.saws {
            saw.phase = saw.phase.wrapping_add(saw.step.wrapping_mul(ticks));
        }
        // The VCF can still be releasing after the VCA closes. Only
        // its level at the next strike matters. Unlike phase, a release
        // cannot wrap and lasts at most u32::MAX frames.
        let filter = &mut self.modulation.filter_env;
        if !filter.is_idle() {
            filter.advance_by(&p.filter_timing, u32::try_from(frames).unwrap_or(u32::MAX));
        }
    }

    fn render_add(&mut self, output: &mut [f32], p: &Params, scratch: &mut RenderScratch) {
        if self.modulation.amp_env.is_idle() {
            self.advance_idle(output.len(), p);
            return;
        }
        let len = output.len();
        let source = SevenSaws {
            saws: &mut self.saws,
            params: p,
            #[cfg(pi32v2_simd)]
            ramps: &mut scratch.ramps,
        };
        let stack = || source;

        // At twice the output rate the trapezoidal one-pole splits the
        // difference from its stored state into a low-pass increment
        // and a high-pass residual. Double the increment to carry the
        // midpoint integration through to the next internal sample.
        let tick = |mixed: i32| {
            // Fixed headroom keeps the center gain independent of MIX.
            #[allow(clippy::cast_precision_loss, reason = "Round only the final ramp mix.")]
            let input = mixed as f32 * (1.0 / 4_294_967_296.0);
            let delta = input - self.hp_state;
            let low = delta * self.hp_coeff;
            self.hp_state += low + low;
            delta - low
        };
        let high_pass = |source| SevenSaws::filter(source, tick);

        // Each block producer consumes its scratch borrow once. Its
        // output slice remains valid until this key has been mixed.
        let fir = &mut scratch.fir;
        let decimate = |fill| {
            let workspace = fir;
            self.decimator.process(workspace, len, fill)
        };
        let cached = &mut scratch.controls;
        let controls = || {
            let block = cached;
            block.for_voice(&mut self.modulation, len, p)
        };

        // Decimation and modulation now agree on the output rate. Fuse
        // the low-pass and VCA into the accumulation of this key.
        let mut filter_amp = |samples: &[f32], controls: &[ControlFrame]| {
            for ((out, &value), frame) in output.iter_mut().zip(samples).zip(controls) {
                let sample = || value;
                let control = || frame;
                let coefficients = |f: &ControlFrame| f.filter;
                let level = |f: &ControlFrame| f.gain;
                *out += include!(concat!(env!("OUT_DIR"), "/output.rs"));
            }
        };
        include!(concat!(env!("OUT_DIR"), "/voice.rs"));
    }
}

impl<'a> Supersaw<'a> {
    /// Create four silent voices at the tuning table's output rate.
    #[must_use]
    pub fn new(tuning: &'a Tuning) -> Self {
        Self(SupersawVoices::new(tuning))
    }

    /// Select the paired-integer oscillator kernel for this instrument.
    ///
    /// # Safety
    /// The executing core must implement the AC791N paired 32-bit saturating add.
    #[cfg(pi32v2_simd)]
    #[allow(unsafe_code)]
    #[must_use]
    pub unsafe fn with_paired_ramps(mut self) -> Self {
        self.0.params.paired_ramps = true;
        self
    }

    /// Apply a shared keyboard gesture at the current frame.
    pub fn apply_key(&mut self, event: KeyEvent) {
        self.0.apply_key(event);
    }
}

impl<S: FromSample<f32>> Process<Message, S> for Supersaw<'_> {
    fn inlets(&self) -> &[Port] {
        &[Port::Message]
    }
    fn outlets(&self) -> &[Port] {
        &[Port::Signal]
    }

    fn process(&mut self, cx: &mut ProcessContext<'_, '_, Message, S>) {
        self.0.process(cx);
    }
}

impl<'a, const N: usize> SupersawVoices<'a, N> {
    /// Construct N silent voices at the tuning table's output rate.
    /// Keep initialization in the FM-1 constructor for its stack profile.
    #[inline(always)]
    #[must_use]
    pub fn new(tuning: &'a Tuning) -> Self {
        let period = tuning.sample_period();
        let detune = detune_amount(DEFAULT_DETUNE);
        let voice = Voice::new(tuning.phase_step(69), detune);
        Self {
            tuning,
            keyboard: Keyboard::EMPTY,
            voices: core::array::from_fn(|_| voice.clone()),
            order: core::array::from_fn(|i| i),
            params: Params {
                #[cfg(pi32v2_simd)]
                paired_ramps: false,
                detune,
                side_gain: side_gain(DEFAULT_MIX),
                filter: FilterParams::new(period),
                filter_timing: DEFAULT_FILTER_ENVELOPE.at_sample_period(period),
                amp_timing: DEFAULT_AMP_ENVELOPE.at_sample_period(period),
                velocity_slew: 500.0 * period,
            },
        }
    }

    fn revoice(&mut self, retune: bool) {
        self.order = core::array::from_fn(|i| i);
        for (i, voice) in self.voices.iter_mut().enumerate() {
            // The internal oscillator halves the output step for 2x oversampling.
            if let Some((note, step)) = self.keyboard.tuned_voice(i, self.tuning)
                && step > 1
            {
                if retune && voice.modulation.amp_env.is_gated() {
                    voice.set_pitch(step, self.params.detune);
                } else {
                    voice.strike(note, step, &self.params);
                }
            } else {
                voice.release(&self.params);
            }
        }
    }

    /// Apply a note or parameter change at the current frame.
    pub fn apply(&mut self, message: Message) {
        let period = self.tuning.sample_period();
        let p = &mut self.params;
        match message {
            Message::Detune(value) => {
                p.detune = detune_amount(value);
                for voice in &mut self.voices {
                    voice.retune_sides(p.detune);
                }
            }
            Message::Mix(value) => p.side_gain = side_gain(value),
            Message::CutoffHz(hz) => p.filter.set_cutoff(hz, period),
            Message::Resonance(value) => p.filter.set_resonance(value),
            Message::AmpEnvelope(adsr) => {
                let next = adsr.at_sample_period(period);
                for v in &mut self.voices {
                    v.modulation.amp_env.retime(&p.amp_timing, &next);
                }
                p.amp_timing = next;
            }
            Message::FilterEnvelope(adsr) => {
                let next = adsr.at_sample_period(period);
                for v in &mut self.voices {
                    v.modulation.filter_env.retime(&p.filter_timing, &next);
                }
                p.filter_timing = next;
            }
            Message::VoiceMode(mode) => self.apply_key(KeyEvent::Mode(mode)),
            Message::NoteOff(note) => self.apply_key(KeyEvent::Off(note)),
            Message::NoteOn { note, velocity } => self.apply_key(KeyEvent::On { note, velocity }),
        }
    }

    /// Apply a shared keyboard gesture at the current frame.
    pub fn apply_key(&mut self, event: KeyEvent) {
        // The 2x oscillator halves the step. Reject a sub-tick pitch
        // before it can take root priority, but always forward releases.
        if let KeyEvent::On {
            note,
            velocity: 1..,
        } = event
            && self.tuning.phase_step(note) == 1
        {
            return;
        }

        let p = &self.params;
        match self.keyboard.apply(event, self.tuning) {
            KeyAction::Ignore => {}
            KeyAction::Revoice { retune } => self.revoice(retune),
            KeyAction::Release(note) => {
                for voice in &mut self.voices {
                    if voice.note == note {
                        voice.release(p);
                    }
                }
            }
            KeyAction::Assign(key, step) => {
                if N == 0 {
                    return;
                }
                let rank = self
                    .order
                    .iter()
                    .position(|&i| {
                        self.voices[i].modulation.amp_env.is_gated()
                            && self.voices[i].note == key.number
                    })
                    .or_else(|| {
                        self.order
                            .iter()
                            .position(|&i| self.voices[i].modulation.amp_env.is_idle())
                    })
                    .or_else(|| {
                        self.order
                            .iter()
                            .rposition(|&i| !self.voices[i].modulation.amp_env.is_gated())
                    })
                    .unwrap_or(N.saturating_sub(1));
                self.order[..=rank].rotate_right(1);
                self.voices[self.order[0]].strike(key, step, p);
            }
        }
    }

    fn render<S: FromSample<f32>>(&mut self, output: &mut [S]) {
        // Skip the workspace when consecutive messages share a frame.
        if output.is_empty() {
            return;
        }
        if self.voices.iter().all(|v| v.modulation.amp_env.is_idle()) {
            for voice in &mut self.voices {
                voice.advance_idle(output.len(), &self.params);
            }
            output.fill_with(|| S::from_sample(0.0));
            return;
        }
        let mut scratch = RenderScratch::new();
        for chunk in output.chunks_mut(BLOCK_FRAMES) {
            let mut mix = [0.0; BLOCK_FRAMES];
            let mix = &mut mix[..chunk.len()];
            scratch.controls.states = None;
            for voice in &mut self.voices {
                voice.render_add(mix, &self.params, &mut scratch);
            }
            for (out, value) in chunk.iter_mut().zip(mix) {
                *out = S::from_sample(value.clamp(-1.0, 1.0 - f32::EPSILON));
            }
        }
    }
}

impl<S: FromSample<f32>, const N: usize> Process<Message, S> for SupersawVoices<'_, N> {
    fn inlets(&self) -> &[Port] {
        &[Port::Message]
    }
    fn outlets(&self) -> &[Port] {
        &[Port::Signal]
    }

    fn process(&mut self, cx: &mut ProcessContext<'_, '_, Message, S>) {
        wavegraph_voices::render_mono_events(self, cx, Self::apply, Self::render);
    }
}
