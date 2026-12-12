//! A six-voice, allocation-free rhythm section modeled on the Roland TR-808.
//!
//! Build a kick and open-hat downbeat, close the hat on the next sixteenth,
//! and keep an isolated kick for a sidechain detector. At 120 BPM and
//! 48 kHz, a sixteenth lasts 6,000 frames.
//!
//! ```
//! use wavegraph_808::{Message, Tr808, Voice};
//!
//! let mut kit = Tr808::new(48_000, 1).unwrap();
//! let mut mix = [0_i16; 6_000];
//! let mut sidechain = [0_i16; 6_000];
//!
//! kit.send(Message::Accent(96));
//! kit.trigger(Voice::Kick, 110);
//! kit.trigger(Voice::OpenHat, 80);
//! kit.render_mix_kick(&mut mix, &mut sidechain);
//! # assert!(sidechain.iter().any(|&v| v != 0));
//!
//! kit.send(Message::Accent(0));
//! kit.trigger(Voice::ClosedHat, 90);
//! kit.render_mix_kick(&mut mix, &mut sidechain);
//! ```
//!
//! ## Follow a strike
//!
//! - [Bass drum](BassDrum#from-the-bridged-t-network-to-a-ringing-body).
//!   Follow a trigger through the bridged-T network and the pitch transient.
//!   [Two equal strikes](BassDrum#why-the-second-kick-can-get-softer) show
//!   what happens when the second pulse arrives at a different phase.
//! - [Snare head and wires](SnareDrum#head-and-wires). Trace Tone and Snappy
//!   into two decaying resonances and a separate noise envelope.
//! - [Metal bank](Metal#one-metal-source-for-the-hats-and-cowbell). Follow
//!   the same six oscillators into the [hats](HiHat#why-an-open-hat-closes)
//!   and two of them into the [cowbell](Cowbell#from-the-oscillator-pair-to-the-bell).
//! - [Handclap](HandClap#four-attacks-and-a-tail). One trigger makes four
//!   short attacks and a diffuse tail from the same filtered noise.
//!
//! [`Tr808`] connects these paths. See [`Voice::outlet`] for the dry stems,
//! [`Message::note_on`] for MIDI input, and [`Controls`] for the panel.
//! The [shared percussion primitives](wavegraph_monosynth::percussion)
//! derive the resonator and filter updates used by these voices.

#![no_std]
#![forbid(unsafe_code)]

#[cfg(feature = "catalog")]
mod catalog;
#[cfg(feature = "catalog")]
pub use catalog::{INSTRUMENT, TIMBRE_DIALS};

mod parameter;
#[cfg(feature = "ui")]
mod ui;
pub use parameter::DESCRIPTORS;
mod voices;

use core::ops::Range;
pub use voices::{BassDrum, Cowbell, HandClap, HiHat, Metal, SnareDrum};
use wavegraph_core::{Port, Process, ProcessContext};
use wavegraph_sample::FromSample;

/// The drum voices in signal-outlet order. Outlet 0 carries the mono mix.
///
/// The [note patch] supplies both the receive keys ([`from_midi_note`](Self::from_midi_note))
/// and the preferred transmit key ([`midi_note`](Self::midi_note)). A host
/// can use the same voice for an incoming note, a sequencer lane, and a dry
/// [signal outlet](Self::outlet). The first stem is outlet 1 and index 0 in
/// [`Tr808::next_voices`].
///
/// [note patch]: https://github.com/wavegraph-audio/wavegraph/blob/main/instruments/wavegraph-808/tr808.wg
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Voice {
    /// Bass drum.
    Kick,
    /// Snare drum.
    Snare,
    /// Closed hi-hat.
    ClosedHat,
    /// Open hi-hat.
    OpenHat,
    /// Hand clap.
    Clap,
    /// Cowbell.
    Cowbell,
}

impl Voice {
    /// All voices, in dry-stem order.
    pub const ALL: [Self; 6] = [
        Self::Kick,
        Self::Snare,
        Self::ClosedHat,
        Self::OpenHat,
        Self::Clap,
        Self::Cowbell,
    ];

    /// Dry signal outlet (the kit mix is outlet zero).
    #[must_use]
    pub const fn outlet(self) -> usize {
        (self as usize).saturating_add(1)
    }
}

include!(concat!(env!("OUT_DIR"), "/midi.rs"));

#[inline]
fn mix_pcm(sum: i32) -> i16 {
    i16::try_from(sum.clamp(i32::from(i16::MIN), i32::from(i16::MAX))).expect("clamped PCM16")
}

/// Bass and snare panel settings, each in the range 0 to 127.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Controls {
    /// Kick transient brightness. Scales the [attack click](BassDrum::set_tone).
    pub kick_tone: u8,
    /// Kick body decay. Sets the [ringing time constant](BassDrum::set_decay).
    pub kick_decay: u8,
    /// Balance between the [two snare resonances](SnareDrum::set_tone).
    pub snare_tone: u8,
    /// Level of the [snare-wire noise](SnareDrum::set_snappy).
    pub snappy: u8,
}

impl Controls {
    /// Factory kit settings.
    pub const INITIAL: Self = Self {
        kick_tone: 78,
        kick_decay: 57,
        snare_tone: 58,
        snappy: 91,
    };
}

/// Frame-stamped kit commands, received on inlet zero.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Message {
    /// Strike a voice with a MIDI velocity. Zero is a no-op.
    Strike(Voice, u8),
    /// Shared excitation boost for subsequent strikes (0 to 127).
    Accent(u8),
    /// Change the timbre of the bass drum and snare.
    Controls(Controls),
    /// Set a child's output level (127 is unity).
    Level(Voice, u8),
    /// Silence all voices immediately.
    Stop,
}

impl Message {
    /// Translate a MIDI note-on. Unmapped notes and zero velocity are ignored.
    #[must_use]
    pub fn note_on(note: u8, velocity: u8) -> Option<Self> {
        Voice::from_midi_note(note)
            .filter(|_| velocity != 0)
            .map(|v| Self::Strike(v, velocity))
    }
}

/// Six playable voices, a shared [`Metal`] bank, a mono sum, and six dry stems.
///
/// ## From trigger to outlets
///
/// In a graph, inlet 0 receives [`Message`] events. The kit renders up to
/// each event, applies it, and renders the addressed frame with the new state.
/// [`Message::note_on`] translates MIDI keys from the kit's note patch.
/// A one-shot keeps ringing after key release. Supply the graph's sample
/// clock to [`new`](Self::new), e.g. `24_000_000 / 544` Hz on the FM-1,
/// as separate numerator and denominator.
///
/// The six voice outputs are dry signed PCM16 samples. Outlet 0 sums them in
/// `i32` and clips once to the PCM16 range. Outlets 1 through 6 expose the
/// same samples in [`Voice::ALL`] order. An insert can take a stem and return
/// the processed signal to a mix built from stems. A sidechain can tap the
/// kick alongside the full mix with [`render_mix_kick`](Self::render_mix_kick).
///
/// ## Wiring the individual voices
///
/// Each drum also implements [`Process`] with a velocity message of type
/// `u8`. Feed both [`HiHat`]s from the first signal outlet of a single
/// [`Metal`] node. Enable [`Metal::with_cowbell_outlet`] and feed its second
/// outlet to [`Cowbell`]. This reproduces the kit's shared oscillator phases.
/// When driving standalone hats, implement the kit's
/// [open/closed interaction](Self::trigger) in the caller.
#[derive(Clone, Copy, Debug)]
pub struct Tr808 {
    kick: BassDrum,
    snare: SnareDrum,
    closed: HiHat,
    open: HiHat,
    clap: HandClap,
    cowbell: Cowbell,
    metal: Metal,
    silent_metal_frames: u32,
    closed_this_frame: bool,
    opened_this_frame: bool,
    accent: f32,
}

impl Tr808 {
    /// Construct at a rational sample rate between 1 and 384 kHz.
    #[must_use]
    pub fn new(numerator: u32, denominator: u32) -> Option<Self> {
        let clock = voices::Clock::new(numerator, denominator)?;
        Some(Self {
            kick: BassDrum::from_clock(clock),
            snare: SnareDrum::from_clock(clock),
            closed: HiHat::from_clock(clock, false),
            open: HiHat::from_clock(clock, true),
            clap: HandClap::from_clock(clock),
            cowbell: Cowbell::from_clock(clock),
            metal: Metal::from_clock(clock),
            silent_metal_frames: 0,
            closed_this_frame: false,
            opened_this_frame: false,
            accent: 1.0,
        })
    }

    /// Apply a message immediately before the next sample.
    ///
    /// On the 808, the shared accent level is present before the instrument
    /// trigger. Each voice's gate takes a pulse from that common line.
    /// [Roland's pulse common circuit, p. 5][accent-circuit], shows how one
    /// setting can drive several drums on a step.
    ///
    /// WaveGraph's Accent scales the *next strike*. With velocity and accent
    /// normalized to 0 through 1, its strength is `velocity * (1 + 0.25 * accent)`.
    /// Raising it can change the kick's attack pitch as well as its level.
    /// Send Accent before Strike to accent that beat. [`Message::Level`]
    /// instead scales the outgoing voice, including its current tail, with
    /// unity at 127. The host fader [`set_gain`](Self::set_gain) writes the
    /// same gain with unity at 64.
    ///
    /// [accent-circuit]: https://notebook.zoeblade.com/Downloads/Documentation/Roland/TR-808_service_notes.pdf#page=5
    pub fn send(&mut self, message: Message) {
        match message {
            Message::Strike(voice, velocity) => self.trigger(voice, velocity),
            Message::Accent(value) => self.accent = 1.0 + 0.25 * voices::unit(value),
            Message::Controls(c) => {
                self.kick.set_tone(c.kick_tone);
                self.kick.set_decay(c.kick_decay);
                self.snare.set_tone(c.snare_tone);
                self.snare.set_snappy(c.snappy);
            }
            Message::Level(voice, level) => self.set_amplitude(voice, voices::unit(level)),
            Message::Stop => {
                self.kick.stop();
                self.snare.stop();
                self.closed.stop();
                self.open.stop();
                self.clap.stop();
                self.cowbell.stop();
                self.closed_this_frame = false;
                self.opened_this_frame = false;
            }
        }
    }

    /// Set a voice's output gain, including its ringing tail. Zero mutes,
    /// 64 is unity, and 127 gives just under 6 dB of boost.
    pub fn set_gain(&mut self, voice: Voice, value: u8) {
        self.set_amplitude(voice, f32::from(value.min(127)) / 64.0);
    }

    /// Strike a child at the current frame.
    ///
    /// A closed hit chokes a ringing open hat. An open hit stops the closed
    /// hat. If both arrive before the next sample, only the open hat sounds,
    /// with its fast choke decay, in either event order.
    pub fn trigger(&mut self, voice: Voice, velocity: u8) {
        if velocity == 0 {
            return;
        }

        let strength = voices::unit(velocity) * self.accent;
        match voice {
            Voice::Kick => self.kick.excite(strength),
            Voice::Snare => self.snare.excite(strength),
            Voice::Clap => self.clap.excite(strength),
            Voice::Cowbell => self.cowbell.excite(strength),
            Voice::ClosedHat => {
                // Remember the hit even if an open hit follows on this frame.
                self.closed_this_frame = true;
                self.open.choke();
                if !self.opened_this_frame {
                    self.closed.excite(strength);
                }
            }
            Voice::OpenHat => {
                self.opened_this_frame = true;
                self.closed.stop();
                self.open.excite(strength);

                // A closed hit already seen on this frame still wins the choke.
                if self.closed_this_frame {
                    self.open.choke();
                }
            }
        }
    }

    /// Whether a child is still ringing.
    #[must_use]
    pub fn voice_active(&self, voice: Voice) -> bool {
        match voice {
            Voice::Kick => self.kick.is_active(),
            Voice::Snare => self.snare.is_active(),
            Voice::ClosedHat => self.closed.is_active(),
            Voice::OpenHat => self.open.is_active(),
            Voice::Clap => self.clap.is_active(),
            Voice::Cowbell => self.cowbell.is_active(),
        }
    }

    fn resume_metal(&mut self) {
        if self.silent_metal_frames != 0 {
            self.metal
                .advance(core::mem::take(&mut self.silent_metal_frames));
        }
    }

    fn skip_silence(&mut self, frames: usize) -> bool {
        if Voice::ALL.into_iter().any(|v| self.voice_active(v)) {
            return false;
        }

        // Defer free-running metal until it is audible again. Both elapsed
        // frames and oscillator phase wrap modulo 2^32, even on 64-bit hosts.
        #[allow(clippy::cast_possible_truncation)]
        let advance = frames as u32;
        self.silent_metal_frames = self.silent_metal_frames.wrapping_add(advance);
        true
    }

    /// Advance once and return the six PCM16 stems in [`Voice::ALL`] order.
    #[inline]
    pub fn next_voices(&mut self) -> [i16; 6] {
        self.closed_this_frame = false;
        self.opened_this_frame = false;

        // Advance the bank once and read both taps at the same phase.
        let (closed, open, bell) =
            if self.closed.is_active() || self.open.is_active() || self.cowbell.is_active() {
                self.resume_metal();
                let metal = self.metal.next_frame();
                (
                    self.closed.next_frame(metal),
                    self.open.next_frame(metal),
                    self.cowbell.next_frame(self.metal.cowbell_tap()),
                )
            } else {
                self.silent_metal_frames = self.silent_metal_frames.wrapping_add(1);
                (0, 0, 0)
            };

        [
            self.kick.next_frame(),
            self.snare.next_frame(),
            closed,
            open,
            self.clap.next_frame(),
            bell,
        ]
    }

    /// Render the mono sum and isolated kick together, e.g. for a sidechain detector.
    ///
    /// The two outputs share a single advance of the kick resonator. In each
    /// span of up to 32 frames the kit accumulates the dry samples in `i32`
    /// before clipping the sum. The kick tap comes from its own dry output,
    /// even when other voices drive the mix into clipping.
    ///
    /// # Panics
    /// Panics if the two buffers have different lengths.
    #[allow(
        clippy::arithmetic_side_effects,
        reason = "The sum of six PCM16 stems fits in i32."
    )]
    pub fn render_mix_kick<S: FromSample<i16> + Copy>(&mut self, mix: &mut [S], kick: &mut [S]) {
        const SPAN: usize = 32;
        assert_eq!(mix.len(), kick.len());
        if mix.is_empty() {
            return;
        }
        if self.skip_silence(mix.len()) {
            mix.fill(S::from_sample_(0));
            kick.fill(S::from_sample_(0));
            return;
        }
        self.closed_this_frame = false;
        self.opened_this_frame = false;

        // Keep each active voice's state hot across a span. The wide sum lets
        // simultaneous hits cancel before the single PCM16 clip at the output.
        for (mix, kick) in mix.chunks_mut(SPAN).zip(kick.chunks_mut(SPAN)) {
            let mut sums = [0_i32; SPAN];
            let sums = &mut sums[..mix.len()];
            if self.kick.is_active() {
                for (sum, key) in sums.iter_mut().zip(kick) {
                    let sample = self.kick.next_frame();
                    *sum = i32::from(sample);
                    *key = S::from_sample_(sample);
                }
            } else {
                kick.fill(S::from_sample_(0));
            }

            if self.snare.is_active() {
                for sum in &mut *sums {
                    *sum += i32::from(self.snare.next_frame());
                }
            }
            if self.clap.is_active() {
                for sum in &mut *sums {
                    *sum += i32::from(self.clap.next_frame());
                }
            }

            if self.closed.is_active() || self.open.is_active() || self.cowbell.is_active() {
                self.resume_metal();
                for sum in &mut *sums {
                    let metal = self.metal.next_frame();
                    *sum += i32::from(self.closed.next_frame(metal))
                        + i32::from(self.open.next_frame(metal))
                        + i32::from(self.cowbell.next_frame(self.metal.cowbell_tap()));
                }
            } else {
                let frames = u32::try_from(mix.len()).expect("at most one span");
                self.silent_metal_frames = self.silent_metal_frames.wrapping_add(frames);
            }

            for (out, &sum) in mix.iter_mut().zip(sums.iter()) {
                *out = S::from_sample_(mix_pcm(sum));
            }
        }
    }

    fn render<S: FromSample<i16> + Copy>(
        &mut self,
        outputs: &mut [&mut [S]],
        frames: Range<usize>,
    ) {
        if frames.is_empty() {
            return;
        }

        if self.skip_silence(frames.len()) {
            for out in outputs {
                out[frames.clone()].fill(S::from_sample_(0));
            }
            return;
        }

        let (mix, stems) = outputs.split_at_mut(1);
        for frame in frames {
            let voices = self.next_voices();
            let sum: i32 = voices.into_iter().map(i32::from).sum();
            mix[0][frame] = S::from_sample_(mix_pcm(sum));
            for (out, sample) in stems.iter_mut().zip(voices) {
                out[frame] = S::from_sample_(sample);
            }
        }
    }
}

impl<S: FromSample<i16> + Copy> Process<Message, S> for Tr808 {
    fn inlets(&self) -> &[Port] {
        &[Port::Message]
    }
    fn outlets(&self) -> &[Port] {
        &[Port::Signal; 7]
    }
    fn process(&mut self, cx: &mut ProcessContext<'_, '_, Message, S>) {
        let mut start = 0;
        for event in cx.events {
            self.render(cx.outputs, start..event.frame);
            self.send(event.message);
            start = event.frame;
        }
        self.render(cx.outputs, start..cx.frames);
    }
}
