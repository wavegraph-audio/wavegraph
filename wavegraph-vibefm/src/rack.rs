//! Four independent mixer strips. Each strip owns its voices, so assigning
//! the same instrument twice never shares envelopes, controls, or note gates.

use crate::{
    edit::Voicing,
    instrument::Instrument,
    output::{BASS_TRACKS, NoteChange, Output, Port},
    poly::{Chord, Keys, VOICES},
    sequence::Sequence,
    supersaw::Patch as SawPatch,
    synth::Patch,
};
use wavegraph_303::{FactoryPreset, Message, Parameter, Performance, Program, Tb303};
use wavegraph_808::Tr808;
use wavegraph_909::Tr909;
use wavegraph_core::sample::I24;
use wavegraph_core::{
    Process, ProcessContext,
    midi::{MidiMessage, Note},
    parameter::ManualPolicy,
};
use wavegraph_fx::{ChannelMixer, MixerMessage};
use wavegraph_guitar::Params as GuitarPatch;
use wavegraph_hoover::Patch as HooverPatch;
use wavegraph_sequencer::track::NoteRoute;
use wavegraph_voices::{SubtractiveVoice, Tuning};

mod arp;
pub(crate) mod effects;
mod poly;
use poly::Poly;

/// A sequencer attack owns its voicing until the matching release. Keep
/// the two together so a live override can restore the exact held chord
/// even if someone edits that step while the keys are down.
#[derive(Clone, Copy)]
struct Strike {
    root: Note,
    voicing: Voicing,
}

impl Strike {
    fn single(root: Note) -> Self {
        Self {
            root,
            voicing: [None; VOICES],
        }
    }
}

/// The melodic instruments share the sequencer's held-note and slide
/// decisions. Only the 303 interprets the factory patterns' knob changes.
trait Melodic {
    fn strike(&mut self, attack: Strike, slide: bool, previous: Option<Note>);
    fn release(&mut self, pitch: u8);
    fn reset(&mut self);
    fn release_clip(&mut self) {}
    fn automate(&mut self, _cc: u8, _value: u8) {}
}

struct Bass {
    voice: Tb303,
    program: Performance,
}

impl Bass {
    fn new(rate: f32, preset: FactoryPreset) -> Self {
        let base = Program::from(preset);
        // Resonant factory peaks exceed unity before conversion to the Q23 mixer.
        // Keep the free-running oscillator independent of DAW buffer boundaries.
        let mut voice = Tb303::new(rate)
            .with_compact_ladder()
            .with_output_gain(0.25);
        for param in Parameter::ALL {
            voice.apply(base.message(param));
        }
        Self {
            voice,
            program: Performance::new(base).expect("valid factory program"),
        }
    }
}

impl Melodic for Bass {
    fn strike(&mut self, attack: Strike, slide: bool, _: Option<Note>) {
        self.voice.apply(Message::note_on(attack.root, slide));
    }

    fn release(&mut self, pitch: u8) {
        self.voice.apply(Message::NoteOff(pitch));
    }

    fn reset(&mut self) {
        self.voice.apply(Message::Reset);
    }

    fn release_clip(&mut self) {
        self.program.release_clip(|msg| self.voice.apply(msg));
    }

    fn automate(&mut self, cc: u8, value: u8) {
        if let Some(param) = wavegraph_303::tb03::parameter(cc)
            && let Some(msg) = self.program.automate(param, value)
        {
            self.voice.apply(msg);
        }
    }
}

struct Synth<'a> {
    tuning: &'a Tuning,
    voice: SubtractiveVoice<'a>,
    patch: Patch,
}

impl<'a> Synth<'a> {
    fn new(tuning: &'a Tuning, patch: Patch) -> Self {
        let mut voice = SubtractiveVoice::new(tuning).with_idle_suspension();
        patch.apply(&mut voice);
        Self {
            tuning,
            voice,
            patch,
        }
    }

    fn render(&mut self, output: &mut [I24]) {
        self.voice.render(output);
        // SubtractiveVoice reserves a factor of 16 for mixing. The rack's
        // scope and faders expect peaks near one quarter of full scale.
        // Restore two of those four bits before either tap.
        for sample in output {
            *sample = I24::from_pcm_i32(sample.inner() << 2);
        }
    }
}

impl Melodic for Synth<'_> {
    fn strike(&mut self, attack: Strike, slide: bool, previous: Option<Note>) {
        // Changing pitch with the gate up preserves both envelope stages.
        // A new live attack can replace a clip or a coalesced key release.
        // Lower that gate first so both envelopes start a new attack.
        if !slide && let Some(old) = previous {
            self.voice.release(old.number);
        }
        self.voice.strike(attack.root);
    }

    fn release(&mut self, pitch: u8) {
        self.voice.release(pitch);
    }

    fn reset(&mut self) {
        // STOP and instrument changes cut release tails and filter memory.
        *self = Self::new(self.tuning, self.patch);
    }
}

struct Line<V> {
    model: V,
    live: Option<Note>,
    arpeggiating: bool,
    clip: Option<Strike>,
    slide: bool,
}

impl<V: Melodic> Line<V> {
    fn new(model: V) -> Self {
        Self {
            model,
            live: None,
            arpeggiating: false,
            clip: None,
            slide: false,
        }
    }

    fn sounding(&self) -> Option<Note> {
        self.live
            .or_else(|| self.clip.filter(|_| !self.arpeggiating).map(|s| s.root))
    }

    fn live_note(&mut self, note: Note, slide: bool) -> NoteChange {
        self.model
            .strike(Strike::single(note), slide, self.sounding());
        self.live = Some(note);
        NoteChange::Play { note, slide }
    }

    fn stop(&mut self) {
        self.live = None;
        self.arpeggiating = false;
        self.clear_clip();
        self.model.reset();
    }

    fn clear_clip(&mut self) {
        self.clip = None;
        self.slide = false;
        self.model.release_clip();
    }

    fn release_live(&mut self, number: u8, silence: bool) -> Option<NoteChange> {
        let old = self.live?;
        if old.number != number {
            return None;
        }
        self.live = None;
        if let Some(attack) = self.clip.filter(|_| !self.arpeggiating) {
            self.model.strike(attack, true, Some(old));
            return Some(NoteChange::Play {
                note: attack.root,
                slide: true,
            });
        }
        if silence {
            self.model.reset();
        } else {
            self.model.release(number);
        }
        Some(NoteChange::Release)
    }

    #[cfg(test)]
    fn clip_event(&mut self, message: MidiMessage) -> Option<NoteChange> {
        self.voiced_event(message, [None; VOICES])
    }

    fn voiced_event(&mut self, message: MidiMessage, voicing: Voicing) -> Option<NoteChange> {
        match message {
            MidiMessage::On(note) => {
                let attack = Strike {
                    root: note,
                    voicing,
                };
                let old = self.clip.replace(attack).map(|s| s.root);
                if self.live.is_none() && !self.arpeggiating {
                    let slide = self.slide || old.is_some();
                    self.model.strike(attack, slide, old);
                    return Some(NoteChange::Play { note, slide });
                }
            }
            MidiMessage::Off(pitch) => {
                if self.clip.is_some_and(|s| s.root.number == pitch) {
                    self.clip = None;
                    if self.live.is_none() && !self.arpeggiating {
                        self.model.release(pitch);
                        return Some(NoteChange::Release);
                    }
                }
            }
            MidiMessage::Control(121, _) => {
                // A new pattern drops the old clip's automation. A tied
                // pitch still owns its gate across this boundary.
                self.slide = false;
                self.model.release_clip();
            }
            MidiMessage::Control(123, _) => {
                let released = self
                    .clip
                    .filter(|_| self.live.is_none() && !self.arpeggiating);
                if let Some(old) = released {
                    self.model.release(old.root.number);
                }
                self.clear_clip();
                return released.map(|_| NoteChange::Release);
            }
            MidiMessage::Control(wavegraph_303::tb03::SLIDE_CC, value) => self.slide = value >= 64,
            MidiMessage::Control(cc, value) => self.model.automate(cc, value),
        }
        None
    }
}

/// Build all models at the host rate. The 909s borrow the same
/// read-only cymbal recordings, but advance independent playback heads.
/// Only the selected model renders. A swap just cuts its outgoing sound.
struct Strip<'a> {
    bass: Line<Bass>,
    synth: Line<Synth<'a>>,
    poly: Line<Poly<poly::Synth<'a>>>,
    hoover: Line<Poly<poly::Hoover<'a>>>,
    guitar: Line<Poly<poly::Guitar>>,
    supersaw: Line<Poly<poly::Saw<'a>>>,
    kit808: Tr808,
    kit909: Tr909<'static>,
}

impl<'a> Strip<'a> {
    fn new(ch: usize, rate: f32, hz: u32, tuning: &'a Tuning) -> Self {
        let preset = FactoryPreset::ALL[Instrument::Tb303.model(ch)];
        Self {
            bass: Line::new(Bass::new(rate, preset)),
            synth: Line::new(Synth::new(tuning, Patch::initial())),
            poly: Line::new(Poly::new(tuning, Patch::poly())),
            hoover: Line::new(Poly::new(tuning, HooverPatch::DOMINATOR)),
            guitar: Line::new(Poly::new(hz, GuitarPatch::NINE_PM)),
            supersaw: Line::new(Poly::new(tuning, SawPatch::INITIAL)),
            kit808: Tr808::new(hz, 1).expect("valid host rate"),
            kit909: Tr909::factory_at_rate(hz).expect("valid host rate and cymbals"),
        }
    }

    fn stop(&mut self, instrument: Instrument) {
        match instrument {
            Instrument::Tb303 => self.bass.stop(),
            Instrument::Mono => self.synth.stop(),
            Instrument::Poly => self.poly.stop(),
            Instrument::Hoover => self.hoover.stop(),
            Instrument::Guitar => self.guitar.stop(),
            Instrument::Supersaw => self.supersaw.stop(),
            Instrument::Tr808 => self.kit808.send(wavegraph_808::Message::Stop),
            Instrument::Tr909 => self.kit909.stop(),
        }
    }

    fn drum_note(&mut self, instrument: Instrument, note: Note) {
        match instrument {
            Instrument::Tr808 => {
                if let Some(hit) = wavegraph_808::Message::note_on(note.number, note.velocity) {
                    self.kit808.send(hit);
                }
            }
            Instrument::Tr909 => self.kit909.note_on(note),
            Instrument::Tb303
            | Instrument::Mono
            | Instrument::Poly
            | Instrument::Hoover
            | Instrument::Guitar
            | Instrument::Supersaw => {}
        }
    }

    fn clip_event(
        &mut self,
        instrument: Instrument,
        event: MidiMessage,
        voicing: Voicing,
    ) -> Option<NoteChange> {
        match instrument {
            Instrument::Tb303 => return self.bass.voiced_event(event, voicing),
            Instrument::Mono => return self.synth.voiced_event(event, voicing),
            Instrument::Poly => return self.poly.voiced_event(event, voicing),
            Instrument::Hoover => return self.hoover.voiced_event(event, voicing),
            Instrument::Guitar => return self.guitar.voiced_event(event, voicing),
            Instrument::Supersaw => return self.supersaw.voiced_event(event, voicing),
            Instrument::Tr808 | Instrument::Tr909 => {}
        }
        if let MidiMessage::On(note) = event {
            self.drum_note(instrument, note);
        }
        None
    }

    fn active_drums(&self, instrument: Instrument) -> u8 {
        let flags = match instrument {
            Instrument::Tb303
            | Instrument::Mono
            | Instrument::Poly
            | Instrument::Hoover
            | Instrument::Guitar
            | Instrument::Supersaw => {
                return 0;
            }
            Instrument::Tr808 => wavegraph_808::Voice::ALL.map(|v| self.kit808.voice_active(v)),
            Instrument::Tr909 => wavegraph_909::Voice::ALL.map(|v| self.kit909.voice_active(v)),
        };
        flags
            .into_iter()
            .enumerate()
            .fold(0, |bits, (i, on)| bits | (u8::from(on) << i))
    }

    fn render(&mut self, instrument: Instrument, out: &mut [I24], side: &mut [I24]) {
        match instrument {
            Instrument::Tb303 => mono(&mut self.bass.model.voice, out),
            Instrument::Mono => self.synth.model.render(out),
            Instrument::Poly => self.poly.model.render(out),
            Instrument::Hoover => self.hoover.model.render_mid_side(out, side),
            Instrument::Guitar => self.guitar.model.render(out),
            Instrument::Supersaw => self.supersaw.model.render(out),
            Instrument::Tr808 => mono(&mut self.kit808, out),
            Instrument::Tr909 => mono(&mut self.kit909, out),
        }
    }
}

// The host test harness runs on small worker stacks. Each strip includes
// six sets of string delay lines and an ensemble, even while parked.
// Box strips independently in tests so constructing a rack never copies an
// entire four-strip bank through the caller's stack. Firmware stays heapless.
#[cfg(test)]
extern crate alloc;
#[cfg(test)]
type StoredStrip<'a> = alloc::boxed::Box<Strip<'a>>;
#[cfg(not(test))]
type StoredStrip<'a> = Strip<'a>;

pub(crate) struct Rack<'a, P = ()> {
    pub(crate) sequence: Sequence,
    strips: [StoredStrip<'a>; 4],
    arps: [arp::Player; 4],
    pub(crate) mixer: effects::Mixer,
    pub(crate) effects: effects::Effects<'a>,
    pub(crate) output: Output<P>,
}

// Process-based voices use outlet zero for the mono Q23 mix.
fn mono<M>(voice: &mut impl Process<M, I24>, output: &mut [I24]) {
    voice.process(&mut ProcessContext {
        frames: output.len(),
        inputs: &[],
        outputs: &mut [output],
        events: &[],
        emit: &mut Err,
    });
}

#[cfg(test)]
impl Rack<'static, ()> {
    pub(crate) fn new(rate: f32) -> Self {
        Self::with_port(rate, ())
    }
}

impl<'a, P: Port> Rack<'a, P> {
    #[allow(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "The SDK reports a physical sample rate in Hz; bound malformed hosts before constructing the clock."
    )]
    pub(crate) fn host_rate(rate: f32) -> (f32, u32) {
        let rate = if rate.is_finite() && (1_000.0..=384_000.0).contains(&rate) {
            rate
        } else {
            48_000.0
        };
        (rate, (rate + 0.5) as u32)
    }

    /// The host keeps one tuning table alive for the whole session. A
    /// mutable slot prevents replacing it while any voice still borrows it.
    pub(crate) fn with_output(
        rate: f32,
        output: Output<P>,
        storage: &'a mut Option<Tuning>,
    ) -> Self {
        let (rate, hz) = Self::host_rate(rate);
        let tuning = storage.insert(Tuning::new(hz, 1).expect("valid host clock"));
        Self::build(rate, hz, output, tuning)
    }

    #[cfg(test)]
    pub(crate) fn with_port(rate: f32, port: P) -> Self {
        let (rate, hz) = Self::host_rate(rate);
        let tuning = match hz {
            3200 => &const { Tuning::new(3200, 1).expect("sequencer test clock") },
            44100 => &const { Tuning::new(44100, 1).expect("CD clock") },
            48000 => &const { Tuning::new(48000, 1).expect("studio clock") },
            _ => unreachable!("use with_output for other test clocks"),
        };
        Self::build(rate, hz, Output::new(port), tuning)
    }

    fn build(rate: f32, hz: u32, output: Output<P>, tuning: &'a Tuning) -> Self {
        #[cfg(test)]
        let strip = |ch| alloc::boxed::Box::new(Strip::new(ch, rate, hz, tuning));
        #[cfg(not(test))]
        let strip = |ch| Strip::new(ch, rate, hz, tuning);
        Self {
            sequence: Sequence::new(hz),
            strips: [strip(0), strip(1), strip(2), strip(3)],
            arps: core::array::from_fn(|_| arp::Player::new(hz)),
            mixer: ChannelMixer::new().with_dry_headroom(1),
            effects: effects::Effects::new(rate, hz),
            output,
        }
    }

    /// Apply an assignment change even when intermediate choices were
    /// coalesced. An old held key must never reappear on the new assignment.
    pub(crate) fn assign(&mut self, channel: usize, instrument: Instrument, slot: u8) {
        let Some(previous) = self.sequence.assign(channel, instrument, slot) else {
            return;
        };
        if self.output.route.source() == Some(BASS_TRACKS[channel]) {
            self.output.disconnect();
        }
        self.strips[channel].stop(previous);
        self.arps[channel].clear();
        self.effects.reset(channel);
    }

    pub(crate) fn attach_effects(&mut self, memory: &'a mut effects::Memory) {
        self.effects.attach(memory);
    }

    pub(crate) fn attach(&mut self, route: NoteRoute<u8>) {
        self.output.route = route;
        if let Some(ch) = BASS_TRACKS
            .iter()
            .position(|&track| Some(track) == route.source())
            && let Some(note) = self.gate(ch)
        {
            self.output
                .send(BASS_TRACKS[ch], 0, NoteChange::Play { note, slide: false });
        }
    }

    pub(crate) fn gate(&self, channel: usize) -> Option<Note> {
        match self.sequence.instrument(channel) {
            Instrument::Tb303 => self.strips[channel].bass.sounding(),
            Instrument::Mono => self.strips[channel].synth.sounding(),
            Instrument::Poly => self.strips[channel].poly.sounding(),
            Instrument::Hoover => self.strips[channel].hoover.sounding(),
            Instrument::Guitar => self.strips[channel].guitar.sounding(),
            Instrument::Supersaw => self.strips[channel].supersaw.sounding(),
            Instrument::Tr808 | Instrument::Tr909 => None,
        }
    }

    pub(crate) fn set_synth(&mut self, channel: usize, patch: Patch) {
        let synth = &mut self.strips[channel].synth.model;
        patch.apply_changes(synth.patch, &mut synth.voice);
        synth.patch = patch;
    }

    pub(crate) fn set_poly(&mut self, channel: usize, patch: Patch) {
        self.strips[channel].poly.model.set_patch(patch);
    }

    pub(crate) fn set_hoover(&mut self, channel: usize, patch: HooverPatch) {
        self.strips[channel].hoover.model.set_patch(patch);
    }

    pub(crate) fn set_guitar(&mut self, channel: usize, patch: GuitarPatch) {
        self.strips[channel].guitar.model.set_patch(patch);
    }

    pub(crate) fn set_supersaw(&mut self, channel: usize, patch: SawPatch) {
        self.strips[channel].supersaw.model.set_patch(patch);
    }

    pub(crate) fn poly_notes(&self, channel: usize) -> [Option<u8>; VOICES] {
        match self.sequence.instrument(channel) {
            Instrument::Poly => self.strips[channel].poly.model.pitches(),
            Instrument::Hoover => self.strips[channel].hoover.model.pitches(),
            Instrument::Guitar => self.strips[channel].guitar.model.pitches(),
            Instrument::Supersaw => self.strips[channel].supersaw.model.pitches(),
            _ => [None; VOICES],
        }
    }

    pub(crate) fn poly_keys(
        &mut self,
        channel: usize,
        keys: Keys,
        chord: Chord,
        slide: bool,
        silence: bool,
    ) {
        let strip = &mut self.strips[channel];
        let change = match self.sequence.instrument(channel) {
            Instrument::Poly => strip.poly.keys(keys, chord, slide, silence),
            Instrument::Hoover => strip.hoover.keys(keys, Chord::Off, slide, silence),
            Instrument::Guitar => strip.guitar.keys(keys, Chord::Off, slide, silence),
            Instrument::Supersaw => strip.supersaw.keys(keys, Chord::Off, slide, silence),
            _ => return,
        };
        if let Some(change) = change {
            self.output.send(BASS_TRACKS[channel], 0, change);
        }
    }

    pub(crate) fn bass_message(&mut self, channel: usize, message: Message) {
        let bass = &mut self.strips[channel].bass.model;
        if let Some(message) = bass.program.edit(message, ManualPolicy::TakeOver) {
            bass.voice.apply(message);
        }
    }

    pub(crate) fn bass_preset(&mut self, channel: usize, preset: FactoryPreset) {
        let bass = &mut self.strips[channel].bass.model;
        bass.program.recall(preset, |msg| bass.voice.apply(msg));
    }

    #[cfg(test)]
    pub(crate) fn program(&self, channel: usize) -> &Program {
        self.strips[channel].bass.model.program.base()
    }

    pub(crate) fn automation(&self, channel: usize) -> [u8; Parameter::ALL.len()] {
        if self.sequence.instrument(channel) != Instrument::Tb303 {
            return [u8::MAX; Parameter::ALL.len()];
        }
        let performance = &self.strips[channel].bass.model.program;
        Parameter::ALL.map(|p| performance.automated(p).unwrap_or(u8::MAX))
    }

    pub(crate) fn stop(&mut self) {
        self.output.release();
        self.effects.stop();
        for (ch, strip) in self.strips.iter_mut().enumerate() {
            strip.stop(self.sequence.instrument(ch));
            self.arps[ch].clear();
        }
    }

    pub(crate) fn drum_gain(&mut self, channel: usize, voice: usize, value: u8) {
        let strip = &mut self.strips[channel];
        match self.sequence.instrument(channel) {
            Instrument::Tr808 => {
                if let Some(&v) = wavegraph_808::Voice::ALL.get(voice) {
                    strip.kit808.set_gain(v, value);
                }
            }
            Instrument::Tr909 => {
                if let Some(&v) = wavegraph_909::Voice::ALL.get(voice) {
                    strip.kit909.set_gain(v, value);
                }
            }
            Instrument::Tb303
            | Instrument::Mono
            | Instrument::Poly
            | Instrument::Hoover
            | Instrument::Guitar
            | Instrument::Supersaw => {}
        }
    }

    pub(crate) fn drum808_controls(&mut self, channel: usize, controls: wavegraph_808::Controls) {
        self.strips[channel]
            .kit808
            .send(wavegraph_808::Message::Controls(controls));
    }

    pub(crate) fn drum909_decay(&mut self, channel: usize, percent: [u8; 3]) {
        self.strips[channel].kit909.set_decay(percent);
    }

    pub(crate) fn active_drums(&self) -> [u8; 4] {
        core::array::from_fn(|ch| self.strips[ch].active_drums(self.sequence.instrument(ch)))
    }

    pub(crate) fn gain(&mut self, channel: usize, level: u8) {
        if let Ok(track) = u8::try_from(channel) {
            self.mixer.control(MixerMessage::Level { track, level });
        }
    }

    /// Report both current ownership and the edge back to direct keys.
    pub(crate) fn sync_arp(
        &mut self,
        ch: usize,
        keys: Keys,
        config: Option<wavegraph_arp::Config>,
        bpm: u16,
        reset: bool,
        silence: bool,
    ) -> (bool, bool) {
        let player = &mut self.arps[ch];
        let was = player.active();
        if reset {
            player.clear();
        }
        player.sync(keys, config, bpm);
        let active = player.active();
        if was != active || (reset && active) {
            let action = if active {
                arp::Action::Take
            } else {
                arp::Action::Return {
                    resume: keys[0].is_none(),
                    silence,
                }
            };
            if let Some(change) = self.strips[ch].arp(self.sequence.instrument(ch), action) {
                self.output.send(BASS_TRACKS[ch], 0, change);
            }
        }
        (active, was && !active)
    }

    pub(crate) fn live_note(&mut self, channel: usize, number: u8, velocity: u8, slide: bool) {
        let note = Note { number, velocity };
        let strip = &mut self.strips[channel];
        let instrument = self.sequence.instrument(channel);
        let change = match instrument {
            Instrument::Tb303 => strip.bass.live_note(note, slide),
            Instrument::Mono => strip.synth.live_note(note, slide),
            Instrument::Poly => strip.poly.live_note(note, slide),
            Instrument::Hoover => strip.hoover.live_note(note, slide),
            Instrument::Guitar => strip.guitar.live_note(note, slide),
            Instrument::Supersaw => strip.supersaw.live_note(note, slide),
            Instrument::Tr808 | Instrument::Tr909 => return strip.drum_note(instrument, note),
        };
        self.output.send(BASS_TRACKS[channel], 0, change);
    }

    pub(crate) fn release(&mut self, channel: usize, number: u8, silence: bool) {
        let strip = &mut self.strips[channel];
        let change = match self.sequence.instrument(channel) {
            Instrument::Tb303 => strip.bass.release_live(number, silence),
            Instrument::Mono => strip.synth.release_live(number, silence),
            Instrument::Poly => strip.poly.release_live(number, silence),
            Instrument::Hoover => strip.hoover.release_live(number, silence),
            Instrument::Guitar => strip.guitar.release_live(number, silence),
            Instrument::Supersaw => strip.supersaw.release_live(number, silence),
            Instrument::Tr808 | Instrument::Tr909 => None,
        };
        if let Some(change) = change {
            self.output.send(BASS_TRACKS[channel], 0, change);
        }
    }

    #[cfg(test)]
    pub(crate) fn render(&mut self, output: &mut [f32]) -> [u8; 4] {
        self.render_with_tap(output, usize::MAX, |_| {})
    }

    #[cfg(test)]
    pub(crate) fn render_with_tap(
        &mut self,
        output: &mut [f32],
        selected: usize,
        on_stem: impl FnMut(&[I24]),
    ) -> [u8; 4] {
        self.render_stereo_with_tap(
            output,
            &mut alloc::vec![0.; output.len()],
            selected,
            on_stem,
        )
    }

    pub(crate) fn render_stereo_with_tap(
        &mut self,
        mut left: &mut [f32],
        mut right: &mut [f32],
        selected: usize,
        mut on_stem: impl FnMut(&[I24]),
    ) -> [u8; 4] {
        assert_eq!(left.len(), right.len());
        let mut peaks = [0; 4];
        let block_frames = left.len();
        // Sequence owns the assignments. They are constant until the next
        // block, even when a queued pattern starts partway through this one.
        let instruments: [Instrument; 4] = core::array::from_fn(|ch| self.sequence.instrument(ch));
        while !left.is_empty() {
            let frame = block_frames.saturating_sub(left.len());
            self.sequence.tick_voiced(|ch, msg, notes| {
                if let Some(change) = self.strips[ch].clip_event(instruments[ch], msg, notes) {
                    self.output.send(BASS_TRACKS[ch], frame, change);
                }
            });
            let frames = self.sequence.advance(left.len().min(SPAN));
            let (l, l_rest) = left.split_at_mut(frames);
            let (r, r_rest) = right.split_at_mut(frames);
            left = l_rest;
            right = r_rest;
            let mut stereo = [false; 4];
            let mut signals = [[I24::default(); SPAN]; 4];
            let mut sides = [[I24::default(); SPAN]; 4];
            for (ch, signal) in signals.iter_mut().enumerate() {
                let mid = &mut signal[..frames];
                let side = &mut sides[ch][..frames];
                self.arps[ch].render(
                    &mut self.strips[ch],
                    instruments[ch],
                    mid,
                    side,
                    |offset, change| {
                        self.output
                            .send(BASS_TRACKS[ch], frame.saturating_add(offset), change)
                    },
                );
                if selected == ch {
                    on_stem(mid);
                }
                // Decode before mixing. The scope sees the mono stem, the
                // meter reads both speakers, and the same fader and mute
                // apply to the chorus as to the dry signal.
                if instruments[ch] == Instrument::Guitar {
                    self.effects.guitar(ch, mid);
                }
                let ensemble = instruments[ch] == Instrument::Hoover;
                if ensemble {
                    decode_stereo(mid, side);
                }
                stereo[ch] = self.effects.insert(ch, mid, side, ensemble);
                let other = if stereo[ch] { &side[..] } else { &[] };
                let magnitude = mid
                    .iter()
                    .chain(other)
                    .map(|s| s.inner().unsigned_abs())
                    .max()
                    .unwrap_or(0);
                let gain = self.mixer.levels()[ch];
                let post = magnitude.saturating_mul(u32::from(gain)) >> 23;
                peaks[ch] = peaks[ch].max(u8::try_from(post.min(127)).expect("seven-bit peak"));
            }
            let inputs = signals.each_ref().map(|s| &s[..frames]);
            let other = stereo.contains(&true).then(|| {
                core::array::from_fn(|ch| {
                    if stereo[ch] {
                        &sides[ch][..frames]
                    } else {
                        inputs[ch]
                    }
                })
            });
            self.effects
                .mix(&mut self.mixer, &inputs, other.as_ref(), l, r);
        }
        if block_frames != 0 {
            self.output.finish_block(block_frames.saturating_sub(1));
        }
        peaks
    }
}

const SPAN: usize = 128;

/// The ensemble returns M = (L + R)/2 and S = (L - R)/2. Reuse its
/// buffers for L = M + S and R = M - S, with the same Q23 scale.
fn decode_stereo(mid: &mut [I24], side: &mut [I24]) {
    assert_eq!(mid.len(), side.len());
    for (l, r) in mid.iter_mut().zip(side) {
        let (m, s) = (l.inner(), r.inner());
        *l = I24::from_pcm_i32(m.saturating_add(s));
        *r = I24::from_pcm_i32(m.saturating_sub(s));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use wavegraph_sequencer::Transport;

    #[test]
    fn mono_tracks_the_shared_voice_across_clocks_legato_and_release() {
        for (rate, hz) in [(44_100., 44_100), (48_000., 48_000), (96_000., 96_000)] {
            let mut storage = None;
            let mut rack = Rack::with_output(rate, Output::new(()), &mut storage);
            rack.assign(3, Instrument::Mono, 0);
            let tuning = Tuning::new(hz, 1).expect("test clock");
            let mut reference = SubtractiveVoice::new(&tuning);
            Patch::initial().apply(&mut reference);
            let low = Note {
                number: 48,
                velocity: 104,
            };
            let high = Note {
                number: 60,
                velocity: 112,
            };
            let compare = |rack: &mut Rack, voice: &mut SubtractiveVoice<'_>| {
                let mut expected = [I24::SILENCE; 127];
                let mut actual = [I24::SILENCE; 127];
                voice.render(&mut expected);
                rack.strips[3].render(Instrument::Mono, &mut actual, &mut [I24::SILENCE; 127]);
                assert_eq!(
                    actual,
                    expected.map(|sample| I24::from_pcm_i32(sample.inner() << 2))
                );
                assert!(actual.iter().any(|s| *s != I24::SILENCE));
            };
            rack.live_note(3, low.number, low.velocity, false);
            reference.strike(low);
            for _ in 0..6 {
                compare(&mut rack, &mut reference);
            }

            // A 303 clip's CC cannot move the Monosynth's filter.
            rack.strips[3].clip_event(
                Instrument::Mono,
                MidiMessage::Control(Parameter::Cutoff.cc(), 0),
                [None; VOICES],
            );
            rack.live_note(3, high.number, high.velocity, true);
            reference.strike(high);
            rack.release(3, low.number, false);
            assert_eq!(rack.gate(3), Some(high));
            compare(&mut rack, &mut reference);

            // A fresh strike on the same key has a new attack, even when
            // the release and strike land within one audio callback.
            rack.live_note(3, high.number, high.velocity, false);
            reference.release(high.number);
            reference.strike(high);
            compare(&mut rack, &mut reference);

            rack.release(3, high.number, false);
            reference.release(high.number);
            assert_eq!(rack.gate(3), None);
            compare(&mut rack, &mut reference);
            rack.stop();
            let mut out = [1.; 128];
            rack.render(&mut out);
            assert_eq!(out, [0.; 128]);
        }
    }

    #[test]
    fn four_copies_play_independently_and_a_swap_only_cuts_its_own_tail() {
        for instrument in Instrument::ALL {
            let mut rack = Rack::new(48_000.);
            for channel in 0..4 {
                rack.assign(channel, instrument, 0);
                rack.live_note(channel, 36, 127, false);
            }
            let mut block = [0.; 256];
            // The Hoover's attack can stay below one meter division for
            // the first block. Let its envelope rise before testing swaps.
            if instrument == Instrument::Hoover {
                rack.render(&mut [0.; 2048]);
            }
            let peaks = rack.render(&mut block);
            assert!(peaks.into_iter().all(|p| p > 0), "{instrument:?} {peaks:?}");
            if instrument.is_melodic() {
                assert_eq!(rack.active_drums(), [0; 4]);
            } else {
                assert_eq!(rack.active_drums(), [1; 4]);
                rack.drum_gain(2, 0, 0);
                let [a, b, c, d] = rack.render(&mut block);
                assert_eq!(c, 0);
                assert!(a > 0 && b > 0 && d > 0);
                rack.drum_gain(2, 0, 64);
            }

            // Leaving and returning before the next render must not let a
            // held key or the remainder of a kick reappear on strip four.
            let other = if instrument.is_melodic() {
                Instrument::Tr909
            } else {
                Instrument::Tb303
            };
            rack.assign(3, other, 0);
            rack.assign(3, instrument, 0);
            let [a, b, c, d] = rack.render(&mut block);
            assert_eq!(d, 0);
            assert!(a > 0 && b > 0 && c > 0);
            assert_eq!(rack.active_drums()[3], 0);
            rack.stop();
            assert_eq!(rack.render(&mut block), [0; 4]);
        }
    }

    #[test]
    fn replacing_a_muted_strip_leaves_the_other_three_sample_identical() {
        let mut reference = Rack::new(48_000.);
        let mut swapped = Rack::new(48_000.);
        let mut transport = Transport::INITIAL;
        transport.toggle();
        for rack in [&mut reference, &mut swapped] {
            rack.gain(3, 0);
            rack.sequence.transport(transport);
        }
        // Change the fourth strip during a sounding passage, between
        // sequencer ticks, and compare the complete audible mix.
        let mut dry = [0.; 251];
        let mut actual = [0.; 251];
        for block in 0..128 {
            match block {
                1 => swapped.assign(3, Instrument::Tb303, 0),
                37 => swapped.assign(3, Instrument::Tr808, 1),
                60 => swapped.assign(3, Instrument::Mono, 0),
                79 => swapped.assign(3, Instrument::Tr909, 2),
                _ => {}
            }
            reference.render(&mut dry);
            swapped.render(&mut actual);
            assert_eq!(actual.map(f32::to_bits), dry.map(f32::to_bits));
        }
    }

    #[test]
    fn swapping_a_bass_releases_automation_but_preserves_the_edited_sound() {
        let mut rack = Rack::new(44_100.);
        rack.assign(3, Instrument::Tb303, 0);
        let param = Parameter::Cutoff;
        rack.bass_message(3, param.message(84));
        let saved = *rack.program(3);
        // A clip change releases manual takeover and permits new automation.
        rack.strips[3].bass.clip_event(MidiMessage::Control(123, 0));
        rack.strips[3]
            .bass
            .clip_event(MidiMessage::Control(param.cc(), 12));
        assert_eq!(rack.automation(3)[param as usize], 12);
        assert_eq!(rack.automation(1)[param as usize], u8::MAX);
        rack.assign(3, Instrument::Tr909, 0);
        assert_eq!(rack.automation(3), [u8::MAX; Parameter::ALL.len()]);
        rack.assign(3, Instrument::Tb303, 0);
        assert_eq!(rack.automation(3)[param as usize], u8::MAX);
        assert_eq!(rack.program(3), &saved);
        assert_eq!(
            rack.strips[3].bass.model.program.effective(param),
            param.message(84)
        );
    }

    #[test]
    fn four_dry_stems_reconstruct_the_mix_at_the_same_event_offsets() {
        let mut mixed = Rack::new(48_000.0);
        extern crate alloc;
        // Each independent reference has four full pattern banks.
        // Keep their storage off the host test thread's stack.
        let mut solos = alloc::vec::Vec::with_capacity(4);
        for solo in 0..4 {
            let mut rack = Rack::new(48_000.0);
            for channel in 0..4 {
                if channel != solo {
                    rack.gain(channel, 0);
                }
            }
            solos.push(rack);
        }
        let mut transport = Transport::INITIAL;
        transport.toggle();
        for rack in core::iter::once(&mut mixed).chain(solos.iter_mut()) {
            rack.sequence.transport(transport);
        }
        let mut heard = [false; 4];
        let mut output = [0.0; 257];
        for _ in 0..300 {
            mixed.render(&mut output);
            let stems: [[f32; 257]; 4] = core::array::from_fn(|i| {
                let mut stem = [0.0; 257];
                let peaks = solos[i].render(&mut stem);
                for (ch, peak) in peaks.into_iter().enumerate() {
                    if ch == i {
                        heard[i] |= peak != 0;
                    } else {
                        assert_eq!(peak, 0);
                    }
                }
                stem
            });
            for (frame, &sample) in output.iter().enumerate() {
                let sum: f32 = stems.iter().map(|s| s[frame]).sum();
                // Four independent Q23 dry buses each round toward minus infinity.
                assert!((sample - sum).abs() <= 4.0 / 8_388_608.0);
            }
        }
        assert_eq!(heard, [true; 4]);
    }

    #[test]
    fn arp_gaps_keep_tracking_the_clip_and_bypass_restores_the_current_pitch() {
        use crate::poly::Key;
        let mut rack = Rack::new(3200.);
        let note = |number| Note {
            number,
            velocity: 100,
        };
        rack.strips[0].bass.clip_event(MidiMessage::On(note(36)));
        let mut keys = [None; VOICES];
        keys[0] = Some(Key {
            note: note(60),
            attack: 1,
        });
        let config = Some(wavegraph_arp::Config::INITIAL);
        rack.sync_arp(0, keys, config, 120, false, false);
        rack.render(&mut [0.; 240]);
        assert_eq!(rack.gate(0), Some(note(60)));
        rack.render(&mut [0.; 1]);
        assert_eq!(rack.gate(0), None);
        rack.strips[0].bass.clip_event(MidiMessage::Off(36));
        rack.strips[0].bass.clip_event(MidiMessage::On(note(41)));
        assert_eq!(rack.gate(0), None);
        rack.sync_arp(0, [None; VOICES], config, 120, false, false);
        assert_eq!(rack.gate(0), Some(note(41)));
        rack.sync_arp(0, keys, config, 120, false, false);
        rack.assign(0, Instrument::Poly, 0);
        rack.render(&mut [0.; 512]);
        assert_eq!(rack.gate(0), None);
    }

    #[test]
    fn clip_and_live_notes_release_only_their_own_gate() {
        let mut rack = Rack::new(44_100.0);
        let clip = Note {
            number: 36,
            velocity: 110,
        };
        rack.strips[0].bass.clip_event(MidiMessage::On(clip));
        rack.live_note(0, 36, 115, false);
        rack.strips[0].bass.clip_event(MidiMessage::Off(36));
        assert_eq!(
            rack.strips[0].bass.live,
            Some(Note {
                number: 36,
                velocity: 115
            })
        );
        let mut out = [0.0; 256];
        assert_ne!(rack.render(&mut out)[0], 0);
        rack.strips[0].bass.clip_event(MidiMessage::On(clip));
        rack.release(0, 36, false);
        assert_eq!(rack.strips[0].bass.clip.map(|s| s.root), Some(clip));
        rack.stop();
        rack.render(&mut out);
        assert!(out.iter().all(|&x| x == 0.0));
    }

    #[test]
    fn the_scope_follows_the_selected_instrument_before_its_fader() {
        let mut rack = Rack::new(48_000.0);
        rack.gain(1, 0);
        rack.live_note(1, 36, 110, false);
        let mut out = [1.0; 256];
        let mut heard = false;
        let mut frames = 0usize;
        let peaks = rack.render_with_tap(&mut out, 1, |stem| {
            frames = frames.saturating_add(stem.len());
            heard |= stem.iter().any(|s| s.inner() != 0);
        });
        assert!(heard);
        assert_eq!(frames, out.len());
        assert_eq!(peaks, [0; 4]);
        assert!(out.iter().all(|&x| x == 0.0));
        rack.render_with_tap(&mut out, 0, |stem| {
            assert!(stem.iter().all(|s| s.inner() == 0));
        });
    }

    #[test]
    fn manual_edits_override_clip_automation_and_preserve_both_programs() {
        let mut rack = Rack::new(48_000.0);
        let param = Parameter::Cutoff;
        let untouched = *rack.program(1);
        let set = |rack: &mut Rack, v| {
            rack.strips[0]
                .bass
                .clip_event(MidiMessage::Control(param.cc(), v))
        };
        set(&mut rack, 30);
        assert_eq!(rack.automation(0)[param as usize], 30);
        rack.bass_message(0, param.message(75));
        set(&mut rack, 12);
        assert_eq!(rack.automation(0)[param as usize], u8::MAX);
        rack.strips[0].bass.clip_event(MidiMessage::Control(123, 0));
        set(&mut rack, 12);
        assert_eq!(rack.automation(0)[param as usize], 12);
        rack.stop();
        assert_eq!(
            rack.strips[0].bass.model.program.effective(param),
            param.message(75)
        );
        assert_eq!(*rack.program(1), untouched);
    }
}
