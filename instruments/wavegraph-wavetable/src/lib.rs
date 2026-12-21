#![no_std]
#![forbid(unsafe_code)]
#![doc = include_str!("../README.md")]

mod bank;
#[cfg(feature = "catalog")]
mod catalog;
#[cfg(feature = "catalog")]
pub use catalog::INSTRUMENT;
pub mod parameter;
pub use parameter::{DESCRIPTORS, Parameter};
mod preset;
pub use preset::{FACTORY_BANKS, PRESETS, Preset};
mod scan;
#[cfg(feature = "ui")]
mod ui;

pub use bank::{BANKS, Bank};
// Give the compiler the alignment of the XIP data. A byte slice would
// require four separate byte loads for every word on the FM-1.
#[cfg(feature = "compact")]
macro_rules! compact {
    ($file:literal) => {{
        const BYTES: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/", $file));
        const WORDS: &[u32] = &{
            let (chunks, tail) = BYTES.as_chunks::<4>();
            assert!(tail.is_empty());
            let mut words = [0; BYTES.len() / 4];
            let mut i = 0;
            while i < words.len() {
                words[i] = u32::from_le_bytes(chunks[i]);
                i += 1;
            }
            words
        };
        WORDS
    }};
}

/// WTD1 words in the same order as [`FACTORY_BANKS`]. Each bank can be
/// placed in its own flash section and borrowed with [`Bank::from_delta12`].
#[cfg(feature = "compact")]
pub static COMPACT_BANKS: [&[u32]; 4] = [
    compact!("house.wtd"),
    compact!("analog.wtd"),
    compact!("reso-saw.wtd"),
    compact!("vocal-formants.wtd"),
];
pub use scan::{Mode, Scan};
pub use wavegraph_core::Tuning;
pub use wavegraph_envelopes::adsr::Adsr;
pub use wavegraph_voices::{Chord, VoiceMode};

use bank::Level;
use core::borrow::Borrow;
use scan::{Cursor, Travel};
use wavegraph_core::sample::FromSample;
use wavegraph_core::{Port, Process, ProcessContext, midi::Note};
use wavegraph_envelopes::adsr::{Envelope, Timing};
use wavegraph_voices::{Keyboard, VoiceBank, VoiceState};

/// Simultaneous voices, each with an independent oscillator and scan clock.
pub const POLYPHONY: usize = 4;

/// Amplitude contour shared by the WaveEdit programs.
pub const DEFAULT_ENVELOPE: Adsr = Adsr {
    attack_us: 12_000,
    decay_us: 125_000,
    sustain_percent: 85,
    release_us: 160_000,
};

/// Factory frame sweep in envelope mode. A held note settles halfway back.
pub const DEFAULT_POSITION_ENVELOPE: Adsr = Adsr {
    attack_us: 80_000,
    decay_us: 320_000,
    sustain_percent: 50,
    release_us: 125_000,
};

/// Sample-timed controls accepted on inlet zero.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Message {
    /// Change voice allocation, immediately revoicing any held keys.
    VoiceMode(VoiceMode),
    /// Strike a MIDI note. Velocity zero releases it.
    NoteOn {
        /// MIDI note number in 0–127.
        note: u8,
        /// Strike velocity, clamped to 127.
        velocity: u8,
    },
    /// Release the matching pitch.
    NoteOff(u8),
    /// Select a bank from the supplied catalog. Unknown indices are ignored.
    Bank(u8),
    /// Change the frame traversal of every voice. Editing the time preserves progress.
    Scan(Scan),
    /// Change the amplitude envelope, including on sounding voices.
    Envelope(Adsr),
    /// Shape the frame position in [`Mode::Envelope`], including on sounding voices.
    PositionEnvelope(Adsr),
}

#[derive(Clone, Copy, Debug)]
struct Voice {
    note: u8,
    velocity: u8,
    phase: u32,
    step: u32,
    level: Level,
    gain: f32,
    cursor: Cursor,
    envelope: Envelope,
    position_envelope: Envelope,
}

impl Voice {
    fn idle() -> Self {
        Self {
            note: 0,
            velocity: 0,
            phase: 0,
            step: 0,
            level: Level::for_step(0),
            gain: 0.0,
            cursor: Cursor::default(),
            envelope: Envelope::IDLE,
            position_envelope: Envelope::IDLE,
        }
    }

    fn state(&self) -> VoiceState {
        VoiceState::from_envelope(self.note, &self.envelope)
    }

    fn strike<W: Copy>(
        &mut self,
        note: Note,
        step: u32,
        bank: Bank<'_, W>,
        timing: &Timing,
        position_timing: Option<&Timing>,
    ) {
        *self = Self {
            note: note.number,
            velocity: note.velocity,
            step,
            level: Level::for_step(step),
            gain: bank.gain(note.velocity),
            ..Self::idle()
        };
        self.envelope.gate_on(timing);
        if let Some(timing) = position_timing {
            self.position_envelope.gate_on(timing);
        }
    }

    fn release(&mut self, timing: &Timing, position_timing: &Timing) {
        if self.envelope.is_gated() {
            self.envelope.gate_off(timing);
            self.position_envelope.gate_off(position_timing);
        }
    }
}

/// Four voices sharing read-only banks and tuning. The most recent strike
/// takes priority. Reuse a matching note, then an idle slot, then the oldest
/// release tail, then the oldest held note.
#[derive(Debug)]
pub struct Wavetable<'a, T = &'a Tuning, W = u8> {
    tuning: T,
    banks: &'a [Bank<'a, W>],
    bank: Bank<'a, W>,
    scan: Scan,
    travel: Travel,
    timing: Timing,
    position_timing: Timing,
    keyboard: Keyboard,
    voices: VoiceBank<Voice, POLYPHONY>,
}

impl<'a> Wavetable<'a> {
    /// Create a silent instrument on the first bank, using the resonant scan
    /// settings. Returns `None` for an empty catalog or more than 256 banks.
    #[must_use]
    pub fn new(tuning: &'a Tuning, banks: &'a [Bank<'a>]) -> Option<Self> {
        Self::with_tuning(tuning, banks)
    }
}

impl<'a> Wavetable<'a, &'a Tuning, u32> {
    /// Like [`Wavetable::new`], using an all-WTD1 catalog.
    #[must_use]
    pub fn from_delta_banks(tuning: &'a Tuning, banks: &'a [Bank<'a, u32>]) -> Option<Self> {
        Self::with_tuning(tuning, banks)
    }
}

impl<'a, T: Borrow<Tuning>, W: Copy> Wavetable<'a, T, W> {
    // A rack can own its tuning. Embedded voices still share a borrowed table.
    fn with_tuning(tuning: T, banks: &'a [Bank<'a, W>]) -> Option<Self> {
        let &bank = banks.first()?;
        if banks.len() > 256 {
            return None;
        }
        let period = tuning.borrow().sample_period();
        Some(Self {
            tuning,
            banks,
            bank,
            scan: Scan::RESONANT,
            travel: Travel::new(Scan::RESONANT, bank.last, period),
            timing: DEFAULT_ENVELOPE.at_sample_period(period),
            position_timing: DEFAULT_POSITION_ENVELOPE.at_sample_period(period),
            keyboard: Keyboard::EMPTY,
            voices: VoiceBank::new([Voice::idle(); POLYPHONY]),
        })
    }

    /// Current frame of the newest sounding voice, or the manual/start frame
    /// when idle. Fractional positions report their lower neighbor.
    #[must_use]
    pub fn frame(&self) -> u8 {
        self.frame_position().to_be_bytes()[0]
    }

    /// Position in 1/256 of a frame. Two-frame banks use the fractional
    /// part to show the key transient while the whole frame still reads 0.
    #[must_use]
    pub fn frame_position(&self) -> u16 {
        let (cursor, level) = self
            .voices
            .slots()
            .iter()
            .find(|v| !v.envelope.is_idle())
            .map_or((Cursor::default(), 0.0), |v| {
                (v.cursor, v.position_envelope.level())
            });
        self.travel.position(cursor, level)
    }

    fn scan(&mut self, scan: Scan) {
        let travel = Travel::new(scan, self.bank.last, self.tuning.borrow().sample_period());
        for voice in self.voices.slots_mut() {
            travel.retime(&mut voice.cursor, self.travel);
            if scan.mode == Mode::Envelope && self.scan.mode != Mode::Envelope {
                voice.position_envelope = Envelope::IDLE;
                if voice.envelope.is_gated() {
                    voice.position_envelope.gate_on(&self.position_timing);
                }
            }
        }
        self.scan = scan;
        self.travel = travel;
    }

    fn revoice(&mut self, retune: bool) {
        let position_timing = (self.scan.mode == Mode::Envelope).then_some(&self.position_timing);
        for (i, voice) in self.voices.slots_mut().iter_mut().enumerate() {
            if let Some((note, step)) = self.keyboard.tuned_voice(i, self.tuning.borrow()) {
                if retune && voice.envelope.is_gated() {
                    voice.step = step;
                    voice.level = Level::for_step(step);
                } else {
                    voice.strike(note, step, self.bank, &self.timing, position_timing);
                }
            } else {
                voice.release(&self.timing, &self.position_timing);
            }
        }
    }

    fn apply(&mut self, message: Message) {
        match message {
            Message::Scan(scan) => self.scan(scan),
            Message::Bank(index) => {
                if let Some(&bank) = self.banks.get(usize::from(index)) {
                    self.bank = bank;
                    // Held notes and release tails switch frames in place.
                    // Recover their gain from the original strike each time.
                    for voice in self.voices.slots_mut() {
                        voice.gain = bank.gain(voice.velocity);
                    }
                    self.scan(self.scan);
                }
            }
            Message::Envelope(adsr) => {
                let timing = adsr.at_sample_period(self.tuning.borrow().sample_period());
                for voice in self.voices.slots_mut() {
                    voice.envelope.retime(&self.timing, &timing);
                }
                self.timing = timing;
            }
            Message::PositionEnvelope(adsr) => {
                let timing = adsr.at_sample_period(self.tuning.borrow().sample_period());
                for voice in self.voices.slots_mut() {
                    voice
                        .position_envelope
                        .retime(&self.position_timing, &timing);
                }
                self.position_timing = timing;
            }

            Message::VoiceMode(mode) => {
                let retune = self.keyboard.mode.is_unison() && mode.is_unison();
                if self.keyboard.set_mode(mode) {
                    self.revoice(retune);
                }
            }
            Message::NoteOff(note) | Message::NoteOn { note, velocity: 0 } => {
                let newest = self.keyboard.release(note);
                if self.keyboard.mode == VoiceMode::Poly {
                    for voice in self.voices.slots_mut() {
                        if voice.note == note {
                            voice.release(&self.timing, &self.position_timing);
                        }
                    }
                } else if newest {
                    self.revoice(false);
                }
            }
            Message::NoteOn { note, velocity } => {
                let Some((note, step)) =
                    self.keyboard
                        .press_tuned(note, velocity, self.tuning.borrow())
                else {
                    return;
                };
                if self.keyboard.mode == VoiceMode::Poly {
                    if let Some(voice) = self.voices.assign(note.number, Voice::state) {
                        voice.strike(
                            note,
                            step,
                            self.bank,
                            &self.timing,
                            (self.scan.mode == Mode::Envelope).then_some(&self.position_timing),
                        );
                    }
                } else {
                    self.revoice(false);
                }
            }
        }
    }

    #[allow(
        clippy::cast_precision_loss,
        reason = "Interpolated PCM16 fits exactly in f32."
    )]
    fn render<S: FromSample<f32>>(&mut self, output: &mut [S])
    where
        W: bank::ReadCycle,
    {
        let voices = self.voices.sounding_prefix_mut(|v| !v.envelope.is_idle());
        if voices.is_empty() {
            output.fill_with(|| S::from_sample(0.0));
            return;
        }
        for sample in output {
            let mut sum = 0.0;
            for v in &mut *voices {
                if !v.envelope.is_idle() {
                    let level = if self.scan.mode == Mode::Envelope {
                        v.position_envelope.advance(&self.position_timing)
                    } else {
                        0.0
                    };
                    let position = self.travel.position(v.cursor, level);
                    let value = self.bank.sample(v.level, v.phase, position);
                    sum += value as f32 * v.gain * v.envelope.advance(&self.timing);
                    v.phase = v.phase.wrapping_add(v.step);
                    self.travel.advance(&mut v.cursor);
                }
            }
            *sample = S::from_sample(sum);
        }
    }
}

impl<'a, S: FromSample<f32>, W: bank::ReadCycle> Process<Message, S>
    for Wavetable<'a, &'a Tuning, W>
{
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
