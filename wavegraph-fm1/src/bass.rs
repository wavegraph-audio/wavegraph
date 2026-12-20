//! TB-303 panel values and their corresponding WaveGraph messages.

use crate::instrument::{EventBatch, Voice, push_control};
pub(super) use wavegraph_303::ui::encoder::Knob;
use wavegraph_303::{
    FactoryPreset, Message, Muffler, Parameter, Program, Waveform,
    ui::{
        cutoff,
        encoder::{ATTACK_US, Position},
    },
};

pub(super) mod envelope;
pub(super) mod presets;
pub(super) mod space;

/// A selected dial or switch on the 303 faceplate.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Control {
    Knob(Knob),
    Muffler,
    Waveform,
}

impl Control {
    pub(super) const COUNT: usize = Knob::PANEL.len() + 2;

    pub(super) fn at(slot: u8) -> Option<Self> {
        let slot = usize::from(slot);
        if let Some(&knob) = Knob::PANEL.get(slot) {
            return Some(Self::Knob(knob));
        }
        [Self::Muffler, Self::Waveform]
            .get(slot.saturating_sub(Knob::PANEL.len()))
            .copied()
    }
}

/// A recall request retained in panel snapshots, including when a scan is dropped.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct PresetSelection {
    pub(super) index: u8,
    revision: u32,
}

impl PresetSelection {
    pub(super) const FIRST: Self = Self {
        index: 0,
        revision: 0,
    };
    pub(super) const SECOND: Self = Self {
        index: 1,
        revision: 0,
    };

    pub(super) fn turn(&mut self, detents: i8) {
        if detents != 0 {
            self.index = presets::turn(self.index, detents);
            // A whole bank turn must still recall the sound after live edits.
            self.revision = self.revision.wrapping_add(1);
        }
    }
}

pub(super) use wavegraph_303::tb03::SLIDE_CC as CC_SLIDE;
pub(super) const CC_WAVE: u8 = Parameter::Waveform.cc();
// TB-03 delay time and feedback are sent only to the external instrument.
use wavegraph_303::tb03::DELAY_CCS;
// Each local control uses its instrument-defined slot. The remaining two
// slots latch CC18 and CC19 for the external delay.
pub(super) const VOICE_COUNT: usize = Parameter::Muffler as usize;
const _: () = assert!(VOICE_COUNT + 1 == Parameter::ALL.len());
pub(super) const AUTOMATION_COUNT: usize = VOICE_COUNT + DELAY_CCS.len();

pub(super) fn voice_ccs() -> impl Iterator<Item = u8> {
    Parameter::ALL[..VOICE_COUNT]
        .iter()
        .copied()
        .map(Parameter::cc)
}

pub(super) fn automation_ccs() -> impl Iterator<Item = u8> {
    voice_ccs().chain(DELAY_CCS)
}

// The factory bank is compiled into panel snapshots. Check that each cutoff
// and attack setting has an exact knob position.
#[allow(
    clippy::panic,
    reason = "Factory bank validation during constant evaluation."
)]
const fn factory_detent(table: &[u16], value: u16) -> u8 {
    let mut step = 0u8;
    while (step as usize) < table.len() {
        if table[step as usize] == value {
            return step;
        }
        step = step.saturating_add(1);
    }
    panic!("factory setting has no matching panel detent");
}

fn nearest(table: &[u16], value: u16) -> u8 {
    let upper = table
        .partition_point(|&point| point < value)
        .min(table.len().saturating_sub(1));
    let lower = upper.saturating_sub(1);
    let index = if value.abs_diff(table[lower]) < value.abs_diff(table[upper]) {
        lower
    } else {
        upper
    };
    u8::try_from(index).expect("at most 128 entries")
}

const fn positions(detents: [u8; 8]) -> [Position; 8] {
    let mut result = [Position::new(0); 8];
    let mut i = 0;
    while i < result.len() {
        result[i] = Position::new(detents[i]);
        i = i.saturating_add(1);
    }
    result
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct Controls {
    values: [Position; 8],
    // A turn at either stop still claims the knob. Per-knob revisions keep
    // simultaneous turns distinct from MIDI, native edits, and preset recall.
    turns: [u8; Knob::ALL.len()],
    // The nearest CC for external feedback and exact local settings for edited knobs.
    // Keep the raw bits so comparing two panel snapshots needs no float operations.
    midi: [Option<u8>; 8],
    native: [u32; 8],
    pub(super) slide: bool,
    pub(super) muffler: Muffler,
    pub(super) last: Knob,
}

impl Controls {
    fn message(&self, knob: Knob) -> Message {
        let i = knob as usize;
        if self.midi[i].is_some() {
            return knob
                .parameter()
                .from_native(f32::from_bits(self.native[i]))
                .expect("validated 303 value");
        }
        knob.message(self.values[i].detent())
    }

    pub(super) const INITIAL: Self = Self {
        // 500 Hz, 50% resonance, 24 semitones, 600 ms, concert pitch, 1.5 ms, 50% accent, OD off.
        values: positions([18, 50, 24, 60, 120, 5, 50, 0]),
        turns: [0; Knob::ALL.len()],
        midi: [None; 8],
        native: [0; 8],
        slide: false,
        muffler: Muffler::Off,
        last: Knob::Cutoff,
    };

    const fn from_preset(preset: FactoryPreset) -> Self {
        let p = preset.patch();
        Self {
            values: positions([
                factory_detent(&cutoff::ENCODER_HZ, p.cutoff_hz),
                p.resonance,
                p.env_semitones,
                p.decay,
                120,
                factory_detent(&ATTACK_US, p.attack_us),
                p.accent,
                p.overdrive,
            ]),
            muffler: p.muffler,
            ..Self::INITIAL
        }
    }

    /// Hand the three automated controls back to their retained panel settings.
    #[cfg(test)]
    pub(super) fn automation_reset(self) -> [Message; 3] {
        [Knob::Cutoff, Knob::Resonance, Knob::Overdrive].map(|knob| self.message(knob))
    }

    #[allow(
        clippy::arithmetic_side_effects,
        reason = "A seven-bit value scaled to the panel range fits u16."
    )]
    pub(super) fn set_midi(&mut self, cc: u8, value: u8, voice: &mut Voice) {
        if cc == CC_SLIDE {
            self.slide = value >= 64;
        } else if cc == CC_WAVE {
            voice.waveform = u8::from(value >= 64);
        } else if let Some(knob) = Knob::from_cc(cc) {
            let (lo, hi) = knob.limits();
            self.values[knob as usize] = Position::new(match knob {
                Knob::Cutoff => cutoff::encoder_detent(Parameter::MIDI_CUTOFF[usize::from(value)]),
                Knob::Attack => nearest(
                    &ATTACK_US,
                    u16::try_from(u32::from(value) * 60_000 / 127).expect("attack range"),
                ),
                _ => lo.saturating_add(
                    u8::try_from((u16::from(hi - lo) * u16::from(value) + 63) / 127)
                        .expect("panel detent"),
                ),
            });
            self.midi[knob as usize] = Some(value);
            self.native[knob as usize] = midi_voice_value(knob.parameter(), value)
                .native_value()
                .expect("303 knob")
                .to_bits();
        }
    }

    /// Preserve a native edit between encoder detents. Only external MIDI and the
    /// panel marker round the value. Turning the encoder resumes from that marker.
    pub(super) fn edit(&mut self, message: Message, voice: &mut Voice) {
        match message {
            Message::Waveform(wave) => voice.waveform = u8::from(wave == Waveform::Square),
            Message::Muffler(position) => self.muffler = position,
            _ => {
                if let Some((knob, detent)) = Knob::from_message(message) {
                    let i = knob as usize;
                    self.values[i] = Position::new(detent);
                    let mut program = Program::default();
                    program.set(message);
                    self.midi[i] = Some(program.midi_value(knob.parameter()));
                    self.native[i] = message.native_value().expect("303 knob").to_bits();
                }
            }
        }
    }

    /// MIDI value nearest to the retained panel setting when a clip releases this control.
    #[allow(
        clippy::arithmetic_side_effects,
        reason = "Panel detents and controller ranges are bounded."
    )]
    pub(super) fn midi_value(self, cc: u8, voice: Voice) -> Option<u8> {
        if cc == CC_WAVE {
            return Some(if voice.waveform == 0 { 0 } else { 127 });
        }
        let knob = Knob::from_cc(cc)?;
        if let Some(v) = self.midi[knob as usize] {
            return Some(v);
        }
        let detent = self.detent(knob);
        let (lo, hi) = knob.limits();
        Some(match knob {
            Knob::Cutoff => nearest(&Parameter::MIDI_CUTOFF, self.cutoff_hz()),
            Knob::Attack => u8::try_from((u32::from(self.attack_us()) * 127 + 30_000) / 60_000)
                .expect("7-bit attack"),
            Knob::Tuning if detent <= 120 => {
                u8::try_from((u16::from(detent) * 64 + 60) / 120).expect("negative tuning")
            }
            Knob::Tuning => {
                64 + u8::try_from((u16::from(detent - 120) * 63 + 60) / 120)
                    .expect("positive tuning")
            }
            _ => {
                let range = u16::from(hi - lo);
                u8::try_from((u16::from(detent - lo) * 127 + range / 2) / range)
                    .expect("7-bit controller")
            }
        })
    }

    pub(super) fn restore(self, cc: u8, voice: Voice) -> Option<Message> {
        if cc == CC_WAVE {
            return Some(Message::Waveform(voice.bass_waveform()));
        }
        Some(self.message(Knob::from_cc(cc)?))
    }

    pub(super) fn position(&self, knob: Knob) -> Position {
        self.values[knob as usize]
    }

    pub(super) fn detent(&self, knob: Knob) -> u8 {
        self.position(knob).detent()
    }

    pub(super) fn turn_muffler(&mut self, detents: i8) {
        let position = (self.muffler as u8).saturating_add_signed(detents);
        self.muffler = match position {
            0 => Muffler::Off,
            1 => Muffler::One,
            _ => Muffler::Two,
        };
    }

    pub(super) fn muffler_label(self) -> &'static str {
        match self.muffler {
            Muffler::Off => "OFF",
            Muffler::One => "1",
            Muffler::Two => "2",
        }
    }

    #[cfg(test)]
    pub(super) fn turn_knobs(&mut self, detents: [i8; 4]) {
        for (&knob, delta) in Knob::direct().iter().zip(detents) {
            self.sweep(knob, delta);
        }
    }

    pub(super) fn sweep(&mut self, knob: Knob, detents: i8) {
        self.turn_with(knob, detents, Knob::turn_direct);
    }

    pub(super) fn turned_since(&self, previous: &Self, knob: Knob) -> bool {
        self.turns[knob as usize] != previous.turns[knob as usize]
    }

    pub(super) fn turn(&mut self, knob: Knob, detents: i8) {
        self.turn_with(knob, detents, |knob, value, delta| {
            Position::new(knob.turn(value.detent(), delta))
        });
    }

    #[inline(never)]
    fn turn_with(&mut self, knob: Knob, detents: i8, turn: fn(Knob, Position, i8) -> Position) {
        if detents == 0 {
            return;
        }
        let revision = &mut self.turns[knob as usize];
        *revision = revision.wrapping_add(1);
        self.midi[knob as usize] = None;
        self.native[knob as usize] = 0;
        let value = &mut self.values[knob as usize];
        *value = turn(knob, *value, detents);
        self.last = knob;
    }

    fn cutoff_hz(self) -> u16 {
        cutoff::ENCODER_HZ[usize::from(self.detent(Knob::Cutoff))]
    }

    fn attack_us(self) -> u16 {
        ATTACK_US[usize::from(self.detent(Knob::Attack))]
    }

    fn tuning_cents(self) -> i16 {
        let step = i16::from(self.detent(Knob::Tuning));
        step.saturating_sub(120).saturating_mul(10)
    }

    pub(super) fn readout(self, knob: Knob) -> (&'static [u8], i32, &'static [u8]) {
        let value = i32::from(self.detent(knob));
        let (number, units): (_, &[u8; 5]) = match knob {
            Knob::Cutoff => (i32::from(self.cutoff_hz()), b"HZ   "),
            Knob::Resonance | Knob::Accent => (value, b"PCT  "),
            Knob::EnvMod => (value, b"ST   "),
            Knob::Decay => (value.saturating_mul(10), b"MS   "),
            Knob::Tuning => (i32::from(self.tuning_cents()), b"CENTS"),
            Knob::Attack => {
                let us = self.attack_us();
                if us.is_multiple_of(1000) {
                    (i32::from(us / 1000), b"MS   ")
                } else {
                    (i32::from(us), b"US   ")
                }
            }
            Knob::Overdrive => (value.saturating_mul(100).saturating_add(18) / 36, b"PCT  "),
        };
        (knob.name(), number, units)
    }

    /// Expand the compact encoder and MIDI values at their original precision.
    pub(super) fn program(self, voice: Voice) -> Program {
        let mut program = Program {
            waveform: voice.bass_waveform(),
            muffler: self.muffler,
            ..Program::default()
        };
        for knob in Knob::ALL {
            program.set(self.message(knob));
        }
        program
    }

    pub(super) fn events(self, previous: Self, voice: Voice, old_voice: Voice) -> EventBatch {
        let mut batch = EventBatch::new();
        if self.values != previous.values
            || self.midi != previous.midi
            || self.native != previous.native
        {
            for knob in Knob::ALL {
                let i = knob as usize;
                // A fractional step can change without an audible edit at a stop.
                if self.values[i].detent() == previous.values[i].detent()
                    && self.midi[i] == previous.midi[i]
                    && self.native[i] == previous.native[i]
                {
                    continue;
                }
                let message = self.message(knob);
                push_control(&mut batch, message);
            }
        }
        if self.muffler != previous.muffler {
            push_control(&mut batch, Message::Muffler(self.muffler));
        }
        if voice.waveform != old_voice.waveform {
            push_control(&mut batch, Message::Waveform(voice.bass_waveform()));
        }
        let before = old_voice.sounding();
        let next = voice.sounding();
        if before != next || voice.gate.phrase != old_voice.gate.phrase {
            let message = match (before, next) {
                (_, Some(note)) => {
                    Message::note_on(note, self.slide || voice.gate.legato_from(old_voice.gate))
                }
                (Some(old), None) => Message::NoteOff(old.number),
                (None, None) => return batch,
            };
            push_control(&mut batch, message);
        }
        batch
    }
}

impl Voice {
    fn bass_waveform(self) -> Waveform {
        if self.waveform == 0 {
            Waveform::Sawtooth
        } else {
            Waveform::Square
        }
    }
}

/// Translate the TB-03 voice controls at the graph boundary.
pub(super) fn midi_parameter(cc: u8, value: u8) -> Option<Message> {
    wavegraph_303::tb03::parameter(cc).map(|parameter| midi_voice_value(parameter, value))
}

// Preserve the FM-1's original rounded semitone multiplier, including in
// controller explanations. Computing the division last changes some low bits.
pub(crate) fn tuning(value: u8) -> f32 {
    (f32::from(value) - 64.0) * (12.0 / if value < 64 { 64.0 } else { 63.0 })
}

fn midi_voice_value(parameter: Parameter, value: u8) -> Message {
    match parameter {
        Parameter::Tuning => Message::TuningSemitones(tuning(value)),
        _ => parameter.message(value),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn automation_uses_the_same_cutoff_scale_as_the_encoder() {
        for (detent, hz) in cutoff::ENCODER_HZ.into_iter().enumerate() {
            assert_eq!(usize::from(cutoff::encoder_detent(hz)), detent);
        }
        assert_eq!(cutoff::encoder_detent(0), 0);
        assert_eq!(cutoff::encoder_detent(u16::MAX), 42);
        assert_eq!(
            cutoff::encoder_detent(316),
            presets::PRESETS[0].controls.detent(Knob::Cutoff)
        );
    }

    #[test]
    fn the_first_encoder_edits_cutoff_in_native_hz_after_midi_readback() {
        let cc = Parameter::Cutoff.cc();
        let mut controls = Controls::INITIAL;
        let mut voice = Voice::INITIAL;
        controls.set_midi(cc, 64, &mut voice);
        assert_eq!(
            controls.restore(cc, voice),
            Some(Parameter::Cutoff.message(64))
        );
        let detent = controls.detent(Knob::Cutoff);
        controls.turn_knobs([1, 0, 0, 0]);
        let change = cutoff::Change::from_encoder(detent.saturating_add(2));
        assert_eq!(controls.restore(cc, voice), Some(change.message()));
        assert_eq!(controls.program(voice).cutoff_hz, change.hz);
    }

    #[test]
    fn the_second_encoder_moves_five_points_after_exact_cc71_readback() {
        let mut controls = Controls::INITIAL;
        let mut voice = Voice::INITIAL;
        let cc = Parameter::Resonance.cc();
        controls.set_midi(cc, 64, &mut voice);
        assert_eq!(controls.detent(Knob::Resonance), 50);
        assert_eq!(
            controls.restore(cc, voice),
            Some(Parameter::Resonance.message(64))
        );
        let before = controls.program(voice);
        controls.turn_knobs([0, 1, 0, 0]);
        assert_eq!(controls.restore(cc, voice), Some(Message::Resonance(0.55)));
        assert_eq!(
            controls.program(voice),
            Program {
                resonance: 0.55,
                ..before
            }
        );
        controls.turn_knobs([0, 127, 0, 0]);
        assert_eq!(controls.restore(cc, voice), Some(Message::Resonance(1.0)));
        controls.turn_knobs([0, -128, 0, 0]);
        assert_eq!(controls.restore(cc, voice), Some(Message::Resonance(0.0)));
    }

    #[test]
    fn settling_a_fraction_at_the_cutoff_stop_does_not_resend_the_edit() {
        let mut controls = Controls::INITIAL;
        controls.turn(Knob::Cutoff, 13);
        controls.sweep(Knob::Cutoff, 5);
        // Fine step 31 plus 5 * 2.1 reads as step 42 before the final clamp.
        assert_eq!(controls.cutoff_hz(), 8000);
        let previous = controls;
        controls.sweep(Knob::Cutoff, 1);
        assert_ne!(
            controls.position(Knob::Cutoff),
            previous.position(Knob::Cutoff)
        );
        assert!(
            controls
                .events(previous, Voice::INITIAL, Voice::INITIAL)
                .is_empty()
        );
    }

    #[test]
    fn direct_decay_resumes_from_the_nearest_detent_after_a_native_edit() {
        let mut controls = Controls::INITIAL;
        let mut voice = Voice::INITIAL;
        controls.edit(Message::DecaySeconds(0.337), &mut voice);
        controls.turn_knobs([0, 0, 1, 0]);
        assert_eq!(controls.program(voice).decay_seconds, 0.337);
        controls.turn_knobs([0, 0, 0, 1]);
        assert_eq!(controls.readout(Knob::Decay).1, 440);
        assert_eq!(controls.program(voice).decay_seconds, 0.44);
        controls.turn_knobs([0, 0, 0, -1]);
        assert_eq!(controls.program(voice).decay_seconds, 0.34);
    }

    #[test]
    fn envelope_encoders_retain_exact_midi_until_their_own_detent_moves() {
        let mut controls = Controls::INITIAL;
        let mut voice = Voice::INITIAL;
        let depth = Parameter::EnvMod;
        let decay = Parameter::Decay;
        for p in [depth, decay] {
            controls.set_midi(p.cc(), 64, &mut voice);
            assert_eq!(controls.restore(p.cc(), voice), Some(p.message(64)));
        }
        assert_eq!(controls.detent(Knob::EnvMod), 36);
        assert_eq!(controls.detent(Knob::Decay), 103);
        controls.turn_knobs([0, 0, 1, 0]);
        assert_eq!(controls.program(voice).env_octaves, 40.0 / 12.0);
        assert_eq!(controls.restore(decay.cc(), voice), Some(decay.message(64)));
        controls.turn_knobs([0, 0, 0, -1]);
        assert_eq!(controls.program(voice).decay_seconds, 0.93);
        assert_eq!(controls.readout(Knob::EnvMod).1, 40);
        assert_eq!(controls.readout(Knob::Decay).1, 930);
    }
}
