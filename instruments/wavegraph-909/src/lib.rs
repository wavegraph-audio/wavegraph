//! A six-voice TR-909-style drum kit. Follow a strike from the MIDI key to
//! the [kit's signal outlets](Tr909#one-strike-seven-outlets).
//!
//! - [`BassDrum`] combines a pitch-swept body with a brief noise attack.
//!   [`SnareDrum`] mixes two oscillators with filtered noise for the wires.
//! - [`HandClap`] shapes a single noise source into a group of attacks and
//!   a darker tail. Each of these three models can also run as its own node.
//! - The [cymbal players](Samples#cymbal-roms-and-one-shot-playback) read
//!   three clips. The [hat choke](Tr909::trigger) decides which of the two
//!   hat players can sound on a particular frame.
//! - [`Controls`] describes the tunable voice parameters. The
//!   [rack mix](Tr909::render_driven_mix) adds parallel drive to the kick
//!   while keeping a clean signal for the sidechain.
//!
//! Give each clip distinct PCM values to see where its cursor is after a
//! strike. The six dry outputs are in [`Voice::ALL`] order.
//!
//! ```
//! use wavegraph_909::{Samples, Tr909, Voice};
//!
//! let mut kit = Tr909::new(Samples {
//!     closed_hat: &[3, 0, 2, 0],
//!     open_hat: &[8, 0, 7, 0],
//!     ride: &[12, 0, 11, 0],
//! }).unwrap();
//!
//! // The simultaneous open and closed strikes select the open hat.
//! kit.trigger(Voice::OpenHat);
//! kit.trigger(Voice::ClosedHat);
//! kit.trigger(Voice::Ride);
//! assert_eq!(kit.next_voices(), [0, 0, 0, 0, 8, 12]);
//!
//! // One frame later the closed hat cuts off the open hat. The ride advances.
//! kit.trigger(Voice::ClosedHat);
//! assert_eq!(kit.next_voices(), [0, 0, 0, 3, 0, 11]);
//! ```

#![no_std]
#![forbid(unsafe_code)]

mod analog;
#[cfg(feature = "catalog")]
mod catalog;
mod clap;
mod controls;
mod pattern;
#[cfg(feature = "catalog")]
pub use catalog::{INSTRUMENT, KitSound};

#[cfg(feature = "ui")]
pub mod ui;

pub use analog::{BassDrum, SnareDrum};
pub use clap::HandClap;
pub use controls::{Controls, DESCRIPTORS, Parameter, Setting};
use core::ops::Range;
pub use pattern::DEMO_PATTERN;
use wavegraph_core::sample::{FromSample, I24};
use wavegraph_core::{Port, Process, ProcessContext};
use wavegraph_voices::pcm::OneShot;
use wavegraph_voices::percussion::Clock;

/// A drum in the [note patch], and the message that strikes it on inlet zero.
///
/// Each named patch outlet declares its accepted MIDI keys. The first is the
/// preferred transmit key. The build turns those declarations into
/// [receive](Self::from_midi_note) and [transmit](Self::midi_note) matches.
/// The host selects the MIDI channel.
///
/// In [`Self::ALL`] order, the primary keys are 36, 38, 39, 42, 46, and 51.
/// These follow the factory assignments of the [TR-8], [TR-8S], and [TR-1000].
/// The WaveGraph patch also accepts 35 (kick), 40 (snare), and 44 (closed
/// hat). For example, triggering the kick with note 35 sounds the same lane
/// as 36, and a sequencer sends 36 when playing that lane externally.
/// Alternate keys can address other sounds on a customized hardware kit.
///
/// [note patch]: https://github.com/wavegraph-audio/wavegraph/blob/main/instruments/wavegraph-909/tr909.wg
/// [TR-8]: https://cdn.roland.com/assets/media/pdf/TR-8_MIDI_Imple_Chart_e02_W.pdf
/// [TR-8S]: https://static.roland.com/assets/media/pdf/TR-8S_MIDIImpleChart_eng01_W.pdf
/// [TR-1000]: https://static.roland.com/assets/media/pdf/TR-1000_MIDI_ImpleChart_eng01_W.pdf
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Voice {
    /// Bass drum.
    Kick,
    /// Snare drum.
    Snare,
    /// Hand clap.
    Clap,
    /// Closed hi-hat.
    ClosedHat,
    /// Open hi-hat.
    OpenHat,
    /// Ride cymbal.
    Ride,
}

impl Voice {
    /// The six voices in dry-outlet order.
    pub const ALL: [Self; 6] = [
        Self::Kick,
        Self::Snare,
        Self::Clap,
        Self::ClosedHat,
        Self::OpenHat,
        Self::Ride,
    ];

    /// This voice's dry signal outlet. Outlet zero carries the kit mix.
    #[must_use]
    pub const fn outlet(self) -> usize {
        (self as usize).saturating_add(1)
    }
}

include!(concat!(env!("OUT_DIR"), "/midi.rs"));

/// Mono s16le clips at the graph's playback rate. Empty clips are silent.
///
/// ## Cymbal ROMs and one-shot playback
///
/// On the TR-909 a hi-hat trigger resets address counters IC70 and IC71.
/// The open/closed selection chooses a range of the shared IC69 ROM. Latch
/// IC68 and resistor array RA9 turn each stored word into a voltage. Roland
/// compressed the recorded dynamics before encoding them. On playback a
/// voltage-controlled amplifier shapes the hat's decay, with VR21 (closed)
/// or VR23 (open) setting the charging rate of C135. The ride uses its own
/// recorded waveform and derives its envelope from the advancing ROM address.
/// See the digital voice generators in [Roland's service notes, p. 5].
///
/// In WaveGraph a [`OneShot`] cursor stands in for the address counters. At
/// the native rate a strike rewinds the clip, each frame reads the next signed
/// little-endian sample, and the end of the clip yields silence. With a capture
/// of a hardware output, the recording carries the decay and timbre at the
/// settings used for the take. [`Self::X0XPROC1`] supplies Fugue State Audio's
/// original synthesized hits with their own envelopes. The kit applies no
/// further cymbal decay envelope. The two independent hat cursors share a
/// [choke rule](Tr909::trigger), and the ride rings independently.
///
/// [Roland's service notes, p. 5]: https://notebook.zoeblade.com/Downloads/Documentation/Roland/TR-909_service_notes.pdf#page=5
#[derive(Clone, Copy, Debug)]
pub struct Samples<'a> {
    /// Closed hi-hat recording.
    pub closed_hat: &'a [u8],
    /// Open hi-hat recording.
    pub open_hat: &'a [u8],
    /// Ride cymbal recording.
    pub ride: &'a [u8],
}

impl Samples<'static> {
    /// Fugue State Audio's CC0 `x0xproc1` kit at 44.1 kHz (148,124 bytes of PCM).
    ///
    /// Each stereo source was folded to mono as `0.2 * left + 0.2 * right`
    /// to leave headroom for other voices. The full closed-hat, open-hat,
    /// and ride takes contain 8,476, 23,223, and 42,363 mono frames,
    /// respectively. See the [source files, license, and conversion command].
    ///
    /// [source files, license, and conversion command]: https://github.com/wavegraph-audio/wavegraph/blob/main/instruments/wavegraph-909/samples/README.md
    pub const X0XPROC1: Self = Self {
        closed_hat: include_bytes!("../samples/closed-hat.s16le"),
        open_hat: include_bytes!("../samples/open-hat.s16le"),
        ride: include_bytes!("../samples/ride.s16le"),
    };
}

/// A hybrid drum kit with one mix and six independent voice outputs.
///
/// ## One strike, seven outlets
///
/// The graph renders up to each event's frame, calls [`trigger`](Self::trigger),
/// and then renders starting at that frame. Several events with the same frame
/// reach the voices before any audio advances. A strike can also enter via
/// [`note_on`](Self::note_on), which maps a nonzero seven-bit MIDI velocity to a
/// trigger. Every accepted velocity starts the same envelope. The per-voice
/// [gain](Self::set_gain) sets level independently of the strike.
///
/// Each frame, [`next_voices`](Self::next_voices) advances the three models
/// and three sample cursors once. A voice with raw PCM16 value `p` and gain
/// `g` contributes `clamp_i16((p * g) >> 6)`. Gain 64 is unity, and gain
/// 32 halves the amplitude. Outlets 1 through 6 carry those values in
/// [`Voice::ALL`] order. Outlet 0 sums those same values in a wide accumulator
/// and saturates on conversion to full-scale audio. Two loud voices can clip
/// the mix while both dry outlets retain their individual waveforms.
///
/// The rack can take a different path through [`render_driven_mix`](Self::render_driven_mix)
/// to apply parallel kick drive and get a dedicated compressor key.
///
/// Put the closed hat on frame two of a four-frame graph block. The clip
/// contains one sample, 0x4000, or half scale. At unity gain it reaches
/// both the hat outlet and the mono mix on exactly that frame.
///
/// ```
/// use wavegraph_909::{Samples, Tr909, Voice};
/// use wavegraph_core::{Event, Process, ProcessContext};
///
/// let mut kit = Tr909::new(Samples {
///     closed_hat: &[0x00, 0x40],
///     ..Samples::X0XPROC1
/// }).unwrap();
/// let mut buses = [[0.0_f32; 4]; 7];
/// kit.process(&mut ProcessContext {
///     frames: 4,
///     inputs: &[],
///     outputs: &mut buses.each_mut().map(|bus| bus.as_mut_slice()),
///     events: &[Event { frame: 2, port: 0, message: Voice::ClosedHat }],
///     emit: &mut Err,
/// });
///
/// assert_eq!(buses[Voice::ClosedHat.outlet()], [0.0, 0.0, 0.5, 0.0]);
/// assert_eq!(buses[0], buses[Voice::ClosedHat.outlet()]);
/// ```
#[derive(Clone, Copy, Debug)]
pub struct Tr909<'a> {
    clock: Clock,
    controls: Controls,
    closed_hat: OneShot<'a>,
    open_hat: OneShot<'a>,
    ride: OneShot<'a>,
    clap: HandClap,
    kick: BassDrum,
    snare: SnareDrum,
    gains: [u8; 6],
    // An open strike wins over a closed strike until audio time advances.
    opened_this_frame: bool,
}

impl<'a> Tr909<'a> {
    /// Borrow the three cymbal recordings and run the drum models at 44.1 kHz.
    /// Returns `None` for an incomplete PCM frame.
    #[must_use]
    pub fn new(samples: Samples<'a>) -> Option<Self> {
        Self::with_sample_rate(samples, 44_100, 1)
    }

    /// Use the factory x0xproc1 cymbals at their recorded pitch on an integer-Hz host clock.
    /// Returns `None` for a zero rate.
    ///
    /// At 44.1 kHz each output frame consumes one source frame. At another
    /// rate [`OneShot::from_pcm16le_at_rate`] advances by approximately
    /// `44_100 / hz` source frames per output frame. For example, at 48 kHz
    /// the second output falls 0.91875 of the way from source frame 0 to 1.
    /// For adjacent amplitudes `a` and `b` and fractional position `f`, the
    /// interpolated amplitude is `a + (b - a) * f`. The sampler retains 32
    /// fractional bits of position and uses the top 15 as the mix coefficient.
    /// The synthesized voices use the host clock directly.
    #[cfg(feature = "resample")]
    #[must_use]
    pub fn factory_at_rate(hz: u32) -> Option<Self> {
        let samples = Samples::X0XPROC1;
        let cymbal = |bytes| OneShot::from_pcm16le_at_rate(bytes, 44_100, hz);
        Self::with_cymbals(
            [
                cymbal(samples.closed_hat)?,
                cymbal(samples.open_hat)?,
                cymbal(samples.ride)?,
            ],
            hz,
            1,
            100,
        )
    }

    /// Use a graph clock of `numerator / denominator` frames per second.
    /// Supply PCM at that rate. A zero clock or incomplete PCM frame returns `None`.
    #[must_use]
    pub fn with_sample_rate(
        samples: Samples<'a>,
        numerator: u32,
        denominator: u32,
    ) -> Option<Self> {
        Self::with_decay(samples, numerator, denominator, 100)
    }

    /// Construct at a rational sample rate with shorter modeled drum tails.
    /// `decay_percent` scales their amplitude decay times (100 is stock,
    /// larger values select 100). Pitch sweeps, clap burst timing and sampled
    /// cymbals keep their original timing.
    #[must_use]
    pub fn with_decay(
        samples: Samples<'a>,
        numerator: u32,
        denominator: u32,
        decay_percent: u8,
    ) -> Option<Self> {
        Self::with_cymbals(
            [
                OneShot::from_pcm16le(samples.closed_hat)?,
                OneShot::from_pcm16le(samples.open_hat)?,
                OneShot::from_pcm16le(samples.ride)?,
            ],
            numerator,
            denominator,
            decay_percent,
        )
    }

    /// Supply closed hat, open hat and ride players in that order. The clock and
    /// modeled drum decay have the same meaning as in [`Self::with_decay`].
    /// Returns `None` for a zero clock.
    #[must_use]
    pub fn with_cymbals(
        [mut closed_hat, mut open_hat, mut ride]: [OneShot<'a>; 3],
        numerator: u32,
        denominator: u32,
        decay_percent: u8,
    ) -> Option<Self> {
        let clock = Clock::new(numerator, denominator)?;
        closed_hat.stop();
        open_hat.stop();
        ride.stop();
        let decay = f32::from(decay_percent.min(100)) / 100.0;
        Some(Self {
            clock,
            controls: Controls::with_decay(decay_percent),
            clap: HandClap::from_clock(clock, decay),
            kick: BassDrum::from_clock(clock, decay),
            snare: SnareDrum::from_clock(clock, decay),
            closed_hat,
            open_hat,
            ride,
            gains: [64; 6],
            opened_this_frame: false,
        })
    }

    /// Set kick, snare and clap amplitude decays independently, as percentages
    /// of their stock time constants. Updates preserve each sounding voice.
    pub fn set_decay(&mut self, percent: [u8; 3]) {
        let [kick, snare, clap] = percent.map(|p| p.min(100));
        self.apply_setting(Setting::KickDecay(kick));
        self.apply_setting(Setting::SnareDecay(snare));
        self.apply_setting(Setting::ClapDecay(clap));
    }

    /// Sound settings currently applied to the kit.
    #[must_use]
    pub fn controls(&self) -> Controls {
        self.controls
    }

    /// Apply a sound controller. CC 75 retains the original linked-decay mapping.
    pub fn control_change(&mut self, cc: u8, value: u8) {
        if cc == controls::LINKED_DECAY_CC {
            self.set_decay([controls::decay_from_midi(value); 3]);
        } else if let Some(parameter) = Parameter::from_cc(cc) {
            self.set_parameter(parameter, value);
        }
    }

    /// Adjust one dial from a seven-bit controller.
    pub fn set_parameter(&mut self, parameter: Parameter, value: u8) {
        self.apply_setting(parameter.from_midi(value));
    }

    /// Edit a sounding voice in native units while preserving its envelope.
    /// Returns false if the value lies outside the dial's range.
    pub fn apply_setting(&mut self, setting: Setting) -> bool {
        if !setting.is_valid() {
            return false;
        }
        match setting {
            Setting::KickTuneHz(hz) => {
                self.controls.kick_hz = hz;
                self.kick.set_frequency(self.clock, hz);
            }
            Setting::KickDecay(p) => {
                self.controls.decays[0] = p;
                self.kick.set_decay(self.clock, f32::from(p) / 100.0);
            }
            Setting::SnareDecay(p) => {
                self.controls.decays[1] = p;
                self.snare.set_decay(self.clock, f32::from(p) / 100.0);
            }
            Setting::ClapDecay(p) => {
                self.controls.decays[2] = p;
                self.clap.set_decay(self.clock, f32::from(p) / 100.0);
            }
        }
        true
    }

    /// Set a voice's output gain, including its ringing tail. Zero mutes,
    /// 64 is unity and 127 gives just under 6 dB of boost.
    pub fn set_gain(&mut self, voice: Voice, value: u8) {
        self.gains[voice as usize] = value.min(127);
    }

    /// Deliver a MIDI note-on at the current frame. One-shots play at their
    /// instrument level. Zero velocity, invalid data and unmapped keys are silent.
    pub fn note_on(&mut self, note: wavegraph_core::midi::Note) {
        if (1..=127).contains(&note.velocity)
            && let Some(voice) = Voice::from_midi_note(note.number)
        {
            self.trigger(voice);
        }
    }

    /// Strike a voice at the current audio frame.
    ///
    /// The two hats share a choke group. Opening the hat stops any closed
    /// sample and sets `opened_this_frame`. A closed strike on that same
    /// frame therefore leaves the open hat sounding. In the reverse order the
    /// open strike stops the newly triggered closed hat before its first PCM
    /// frame is read. This priority follows the [ReBirth RB-338 manual, p. 35].
    ///
    /// Once audio advances, a closed strike cuts the open hat off at its
    /// current sample and starts the closed recording from the beginning.
    /// An empty render span leaves the two strikes on the same audio frame.
    /// The ride rings through either event.
    ///
    /// [ReBirth RB-338 manual, p. 35]: https://www.deepsonic.ch/deep/docs_manuals/propellerhead_rebirth_rb338_v2.01_manual.pdf#page=35
    pub fn trigger(&mut self, voice: Voice) {
        match voice {
            Voice::Clap => self.clap.trigger(),
            Voice::Kick => self.kick.trigger(),
            Voice::Snare => self.snare.trigger(),
            Voice::OpenHat => {
                self.opened_this_frame = true;
                self.closed_hat.stop();
                self.open_hat.trigger();
            }
            Voice::ClosedHat => {
                if !self.opened_this_frame {
                    self.open_hat.stop();
                    self.closed_hat.trigger();
                }
            }
            Voice::Ride => self.ride.trigger(),
        }
    }

    /// Silence all voices immediately, including ringing cymbals.
    pub fn stop(&mut self) {
        self.closed_hat.stop();
        self.open_hat.stop();
        self.ride.stop();
        self.kick.stop();
        self.snare.stop();
        self.clap.stop();
        self.opened_this_frame = false;
    }

    /// Whether the voice's envelope or sample is still running. Choking a hat
    /// clears it immediately, even when another voice continues to ring.
    #[must_use]
    pub fn voice_active(&self, voice: Voice) -> bool {
        match voice {
            Voice::Kick => self.kick.is_active(),
            Voice::Snare => self.snare.is_active(),
            Voice::Clap => self.clap.is_active(),
            Voice::ClosedHat => self.closed_hat.is_active(),
            Voice::OpenHat => self.open_hat.is_active(),
            Voice::Ride => self.ride.is_active(),
        }
    }

    /// Advance every voice by one span, visiting the dry stems that were active
    /// at its start. The callback can mix each stem before the scratch is reused.
    /// An empty span preserves same-frame hi-hat choke ordering.
    #[inline(never)]
    pub fn render_active_stems(&mut self, scratch: &mut [i16], mut mix: impl FnMut(Voice, &[i16])) {
        for voice in Voice::ALL {
            if self.mix_stem(voice, scratch.iter_mut(), |out, pcm| *out = pcm) {
                mix(voice, scratch);
            }
        }
    }

    /// Advance one dry stem and mix it directly into the destination. Returns
    /// true if the voice was active at the start of a nonempty span. Call once
    /// for each voice over the same span before sending the next trigger.
    pub fn mix_stem<I: ExactSizeIterator>(
        &mut self,
        voice: Voice,
        output: I,
        mut mix: impl FnMut(I::Item, i16),
    ) -> bool {
        let gain = self.gains[voice as usize];
        self.mix_raw_stem(voice, output, |out, pcm| mix(out, scale(pcm, gain)))
    }

    #[inline(never)]
    fn mix_raw_stem<I: ExactSizeIterator>(
        &mut self,
        voice: Voice,
        output: I,
        mut mix: impl FnMut(I::Item, i16),
    ) -> bool {
        if output.len() == 0 {
            return false;
        }

        // A nonempty span advances audio time even for a silent stem.
        self.opened_this_frame = false;
        if !self.voice_active(voice) {
            return false;
        }

        match voice {
            Voice::Kick => output.for_each(|out| mix(out, self.kick.next_frame())),
            Voice::Snare => output.for_each(|out| mix(out, self.snare.next_frame())),
            Voice::Clap => output.for_each(|out| mix(out, self.clap.next_frame())),
            Voice::ClosedHat => self.closed_hat.mix_into(output, mix),
            Voice::OpenHat => self.open_hat.mix_into(output, mix),
            Voice::Ride => self.ride.mix_into(output, mix),
        }
        true
    }

    /// Render the rack mix with parallel kick drive and a separate clean kick
    /// for sidechaining. The kick fader follows the drive so it changes only
    /// the output level. The other five `trims` are in dry-outlet order, in
    /// units of 1/256, in addition to each voice's adjustable gain.
    ///
    /// If the raw kick is `p` in PCM16 units, its clean contribution is
    /// `p * gain / 64` in the same units. Q23 has eight more fractional bits,
    /// so the corresponding integer in `key` is `p * (gain << 2)`, limited to
    /// the signed 24-bit range. The audible bus applies the same scaling to
    /// the result of [`BassDrum::parallel_drive`]. Moving the kick fader
    /// changes both levels while preserving the drive's input level.
    ///
    /// # Panics
    ///
    /// Panics if the output buffers have different lengths.
    #[inline]
    #[allow(
        clippy::arithmetic_side_effects,
        reason = "PCM16 times a byte trim and a seven-bit gain fits i32. The six Q23 contributions fit the wide sum."
    )]
    pub fn render_driven_mix(&mut self, out: &mut [I24], key: &mut [I24], trims: [u8; 5]) {
        assert_eq!(out.len(), key.len());
        if !Voice::ALL.into_iter().any(|v| self.voice_active(v)) {
            out.fill(I24::default());
            key.fill(I24::default());
            return;
        }

        // PCM16 -> Q23 contributes 256 and the fader contributes gain / 64.
        // Fold the two factors together before visiting any kick frames.
        let kick_gain = i32::from(self.gains[Voice::Kick as usize]) << 2;

        const CHUNK: usize = 128;
        for (out, key) in out.chunks_mut(CHUNK).zip(key.chunks_mut(CHUNK)) {
            let mut sum = [0_i32; CHUNK];
            let kick_frames = sum.iter_mut().zip(key.iter_mut());
            if !self.mix_raw_stem(Voice::Kick, kick_frames, |(total, key), pcm| {
                *key = I24::from_pcm_i32(i32::from(pcm) * kick_gain);
                *total = BassDrum::parallel_drive(pcm) * kick_gain;
            }) {
                key.fill(I24::default());
            }

            // For the other voices, the trim's divisor of 256 cancels the
            // PCM16-to-Q23 factor. Add each contribution to the wide bus.
            for (&voice, trim) in Voice::ALL[1..].iter().zip(trims) {
                let gain = i32::from(self.gains[voice as usize]) * i32::from(trim);
                self.mix_raw_stem(voice, sum[..out.len()].iter_mut(), |total, pcm| {
                    *total += (i32::from(pcm) * gain) >> 6;
                });
            }

            // Borrow the wide bus so a short hit never copies all 128 sums.
            for (out, &s) in out.iter_mut().zip(&sum) {
                *out = I24::from_pcm_i32(s);
            }
        }
    }

    /// Advance all six voices one frame and return dry PCM in [`Voice::ALL`] order.
    #[inline]
    pub fn next_voices(&mut self) -> [i16; 6] {
        self.opened_this_frame = false;

        let pcm = [
            self.kick.next_frame(),
            self.snare.next_frame(),
            self.clap.next_frame(),
            self.closed_hat.next_frame(),
            self.open_hat.next_frame(),
            self.ride.next_frame(),
        ];

        core::array::from_fn(|i| scale(pcm[i], self.gains[i]))
    }

    /// Render only the mono mix, using the same gain as signal outlet zero.
    #[inline]
    pub fn next_mix_frame<S: FromSample<i32>>(&mut self) -> S {
        mix(&self.next_voices())
    }

    fn render<S: FromSample<i32>>(&mut self, outputs: &mut [&mut [S]], frames: Range<usize>) {
        let (mixed, stems) = outputs.split_at_mut(1);
        for frame in frames {
            let voices = self.next_voices();
            mixed[0][frame] = mix(&voices);
            for (pcm, stem) in voices.into_iter().zip(stems.iter_mut()) {
                stem[frame] = S::from_sample(i32::from(pcm) << 16);
            }
        }
    }
}

#[inline]
#[allow(
    clippy::arithmetic_side_effects,
    clippy::cast_possible_truncation,
    reason = "A PCM16 sample times a seven-bit gain fits i32; clamp before narrowing."
)]
fn scale(pcm: i16, gain: u8) -> i16 {
    ((i32::from(pcm) * i32::from(gain)) >> 6).clamp(i32::from(i16::MIN), i32::from(i16::MAX)) as i16
}

#[inline]
fn mix<S: FromSample<i32>>(voices: &[i16; 6]) -> S {
    let sum: i32 = voices.iter().copied().map(i32::from).sum();
    S::from_sample(sum.saturating_mul(1 << 16))
}

impl<S: FromSample<i32>> Process<Voice, S> for Tr909<'_> {
    fn inlets(&self) -> &[Port] {
        &[Port::Message]
    }

    fn outlets(&self) -> &[Port] {
        &[Port::Signal; 7]
    }

    fn process(&mut self, cx: &mut ProcessContext<'_, '_, Voice, S>) {
        // Leave the addressed frame for the new strike. An empty range between
        // simultaneous events lets the hat choke resolve before either sounds.
        let mut start = 0;
        for event in cx.events {
            self.render(cx.outputs, start..event.frame);
            self.trigger(event.message);
            start = event.frame;
        }
        self.render(cx.outputs, start..cx.frames);
    }
}

// Each modeled voice can also occupy a graph node on its own. A unit message
// strikes it; the kit calls the same trigger and render methods for its stems.
macro_rules! impl_drum_process {
    ($($voice:ty),+) => {$(
        impl<S: FromSample<i16>> Process<(), S> for $voice {
            fn inlets(&self) -> &[Port] { &[Port::Message] }
            fn outlets(&self) -> &[Port] { &[Port::Signal] }

            fn process(&mut self, cx: &mut ProcessContext<'_, '_, (), S>) {
                let output = &mut cx.outputs[0];
                let mut start = 0;
                for event in cx.events {
                    for sample in &mut output[start..event.frame] {
                        *sample = S::from_sample(self.next_frame());
                    }
                    self.trigger();
                    start = event.frame;
                }
                for sample in &mut output[start..cx.frames] {
                    *sample = S::from_sample(self.next_frame());
                }
            }
        }
    )+};
}
impl_drum_process!(HandClap, BassDrum, SnareDrum);
