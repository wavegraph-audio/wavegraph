//! Audio-flow binding of the four instrument instances to the VIBE output.

use crate::{
    output::{BASS_TRACKS, NoteChange, Output, Port},
    sequence::Sequence,
};
use wavegraph_303::{FactoryPreset, Message, Parameter, Performance, Program, Tb303};
use wavegraph_808::Tr808;
use wavegraph_909::Tr909;
use wavegraph_core::sample::{FromSample, I24};
use wavegraph_core::{
    Process, ProcessContext,
    midi::{MidiMessage, Note},
    parameter::ManualPolicy,
};
use wavegraph_fx::{ChannelMixer, MixerMessage};
use wavegraph_sequencer::track::{NoteRoute, TrackId};

struct Bass {
    track: TrackId,
    voice: Tb303,
    program: Performance,
    live: Option<Note>,
    clip: Option<Note>,
    slide: bool,
}

impl Bass {
    fn new(track: TrackId, rate: f32, preset: FactoryPreset) -> Self {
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
            track,
            voice,
            program: Performance::new(base).expect("valid factory program"),
            live: None,
            clip: None,
            slide: false,
        }
    }

    fn play(&mut self, note: Note, slide: bool) -> NoteChange {
        self.voice.apply(Message::note_on(note, slide));
        NoteChange::Play { note, slide }
    }

    fn clear_clip(&mut self) {
        self.clip = None;
        self.slide = false;
        self.program.release_clip(|msg| self.voice.apply(msg));
    }

    fn release_live(&mut self, number: u8, silence: bool) -> Option<NoteChange> {
        if self.live?.number != number {
            return None;
        }
        self.live = None;
        if let Some(clip) = self.clip {
            return Some(self.play(clip, true));
        }
        self.voice.apply(if silence {
            Message::Reset
        } else {
            Message::NoteOff(number)
        });
        Some(NoteChange::Release)
    }

    fn clip_event(&mut self, message: MidiMessage) -> Option<NoteChange> {
        match message {
            MidiMessage::On(note) => {
                let legato = self.slide || self.clip.is_some();
                self.clip = Some(note);
                if self.live.is_none() {
                    return Some(self.play(note, legato));
                }
            }
            MidiMessage::Off(pitch) => {
                if self.clip.is_some_and(|n| n.number == pitch) {
                    self.clip = None;
                    if self.live.is_none() {
                        self.voice.apply(Message::NoteOff(pitch));
                        return Some(NoteChange::Release);
                    }
                }
            }
            MidiMessage::Control(121, _) => {
                // A new pattern drops the old clip's automation. A tied
                // pitch still owns its gate across this boundary.
                self.slide = false;
                self.program.release_clip(|msg| self.voice.apply(msg));
            }
            MidiMessage::Control(123, _) => {
                let released = self.clip.filter(|_| self.live.is_none());
                if let Some(old) = released {
                    self.voice.apply(Message::NoteOff(old.number));
                }
                self.clear_clip();
                return released.map(|_| NoteChange::Release);
            }
            MidiMessage::Control(wavegraph_303::tb03::SLIDE_CC, value) => self.slide = value >= 64,
            MidiMessage::Control(cc, value) => {
                if let Some(param) = wavegraph_303::tb03::parameter(cc)
                    && let Some(msg) = self.program.automate(param, value)
                {
                    self.voice.apply(msg);
                }
            }
        }
        None
    }
}

struct Instruments {
    bass: [Bass; 2],
    kit808: Tr808,
    kit909: Tr909<'static>,
}

impl Instruments {
    fn drum_note(&mut self, channel: usize, note: Note) {
        match channel {
            2 => {
                if let Some(hit) = wavegraph_808::Message::note_on(note.number, note.velocity) {
                    self.kit808.send(hit);
                }
            }
            3 => self.kit909.note_on(note),
            _ => {}
        }
    }

    fn clip_event(&mut self, channel: usize, event: MidiMessage) -> Option<(TrackId, NoteChange)> {
        if let Some(bass) = self.bass.get_mut(channel) {
            return Some((bass.track, bass.clip_event(event)?));
        } else if let MidiMessage::On(note) = event {
            self.drum_note(channel, note);
        }
        None
    }
}

pub(crate) struct Rack<P = ()> {
    pub(crate) sequence: Sequence,
    voices: Instruments,
    mixer: ChannelMixer<4>,
    pub(crate) output: Output<P>,
}

// Every voice implements Process with a mono Q23 mix as outlet zero.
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
impl Rack<()> {
    pub(crate) fn new(rate: f32) -> Self {
        Self::with_port(rate, ())
    }
}

impl<P: Port> Rack<P> {
    #[allow(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "The SDK reports a physical sample rate in Hz; bound malformed hosts before constructing the clock."
    )]
    pub(crate) fn with_port(rate: f32, port: P) -> Self {
        let rate = if rate.is_finite() && (1_000.0..=384_000.0).contains(&rate) {
            rate
        } else {
            48_000.0
        };
        let hz = (rate + 0.5) as u32;
        Self {
            sequence: Sequence::new(hz),
            voices: Instruments {
                bass: [
                    Bass::new(BASS_TRACKS[0], rate, FactoryPreset::AcidHouse),
                    Bass::new(BASS_TRACKS[1], rate, FactoryPreset::Harmony),
                ],
                kit808: Tr808::new(hz, 1).expect("valid host rate"),
                kit909: Tr909::factory_at_rate(hz).expect("valid host rate and cymbals"),
            },
            mixer: ChannelMixer::new().with_dry_headroom(1),
            output: Output::new(port),
        }
    }

    pub(crate) fn attach(&mut self, route: NoteRoute<u8>) {
        self.output.route = route;
        if let Some(bass) = self
            .voices
            .bass
            .iter()
            .find(|b| Some(b.track) == route.source())
            && let Some(note) = bass.live.or(bass.clip)
        {
            self.output
                .send(bass.track, 0, NoteChange::Play { note, slide: false });
        }
    }

    pub(crate) fn bass_message(&mut self, channel: usize, message: Message) {
        if let Some(bass) = self.voices.bass.get_mut(channel)
            && let Some(message) = bass.program.edit(message, ManualPolicy::TakeOver)
        {
            bass.voice.apply(message);
        }
    }

    pub(crate) fn bass_preset(&mut self, channel: usize, preset: FactoryPreset) {
        if let Some(bass) = self.voices.bass.get_mut(channel) {
            bass.program.recall(preset, |msg| bass.voice.apply(msg));
        }
    }

    #[cfg(test)]
    pub(crate) fn program(&self, channel: usize) -> &Program {
        self.voices.bass[channel].program.base()
    }

    pub(crate) fn automation(&self, channel: usize) -> [u8; Parameter::ALL.len()] {
        let performance = &self.voices.bass[channel].program;
        Parameter::ALL.map(|p| performance.automated(p).unwrap_or(u8::MAX))
    }

    pub(crate) fn stop(&mut self) {
        self.output.release();
        for bass in &mut self.voices.bass {
            bass.live = None;
            bass.clear_clip();
            bass.voice.apply(Message::Reset);
        }
        self.voices.kit808.send(wavegraph_808::Message::Stop);
        self.voices.kit909.stop();
    }

    pub(crate) fn drum_gain(&mut self, channel: usize, voice: usize, value: u8) {
        match channel {
            2 => {
                if let Some(&v) = wavegraph_808::Voice::ALL.get(voice) {
                    self.voices.kit808.set_gain(v, value);
                }
            }
            3 => {
                if let Some(&v) = wavegraph_909::Voice::ALL.get(voice) {
                    self.voices.kit909.set_gain(v, value);
                }
            }
            _ => {}
        }
    }

    pub(crate) fn drum808_controls(&mut self, controls: wavegraph_808::Controls) {
        self.voices
            .kit808
            .send(wavegraph_808::Message::Controls(controls));
    }

    pub(crate) fn drum909_decay(&mut self, percent: [u8; 3]) {
        self.voices.kit909.set_decay(percent);
    }

    pub(crate) fn active_drums(&self) -> [u8; 2] {
        let active = |flags: [bool; 6]| {
            flags
                .into_iter()
                .enumerate()
                .fold(0, |bits, (i, on)| bits | (u8::from(on) << i))
        };
        [
            active(wavegraph_808::Voice::ALL.map(|v| self.voices.kit808.voice_active(v))),
            active(wavegraph_909::Voice::ALL.map(|v| self.voices.kit909.voice_active(v))),
        ]
    }

    pub(crate) fn gain(&mut self, channel: usize, level: u8) {
        if let Ok(track) = u8::try_from(channel) {
            self.mixer.control(MixerMessage::Level { track, level });
        }
    }

    pub(crate) fn live_note(&mut self, channel: usize, number: u8, velocity: u8, slide: bool) {
        let note = Note { number, velocity };
        if let Some(bass) = self.voices.bass.get_mut(channel) {
            bass.live = Some(note);
            let change = bass.play(note, slide);
            self.output.send(bass.track, 0, change);
        } else {
            self.voices.drum_note(channel, note);
        }
    }

    pub(crate) fn release(&mut self, channel: usize, number: u8, silence: bool) {
        if let Some(bass) = self.voices.bass.get_mut(channel)
            && let Some(change) = bass.release_live(number, silence)
        {
            self.output.send(bass.track, 0, change);
        }
    }

    #[cfg(test)]
    pub(crate) fn render(&mut self, output: &mut [f32]) -> [u8; 4] {
        self.render_with_tap(output, usize::MAX, |_| {})
    }

    pub(crate) fn render_with_tap(
        &mut self,
        mut output: &mut [f32],
        selected: usize,
        mut on_stem: impl FnMut(&[I24]),
    ) -> [u8; 4] {
        const SPAN: usize = 128;
        let mut peaks = [0; 4];
        let block_frames = output.len();
        while !output.is_empty() {
            let frame = block_frames.saturating_sub(output.len());
            self.sequence.tick(|ch, msg| {
                if let Some((track, change)) = self.voices.clip_event(ch, msg) {
                    self.output.send(track, frame, change);
                }
            });
            let frames = self.sequence.advance(output.len().min(SPAN));
            let (out, rest) = output.split_at_mut(frames);
            output = rest;
            let mut signals = [[I24::default(); SPAN]; 4];
            let [bass1, bass2, kit808, kit909] = &mut signals;
            mono(&mut self.voices.bass[0].voice, &mut bass1[..frames]);
            mono(&mut self.voices.bass[1].voice, &mut bass2[..frames]);
            mono(&mut self.voices.kit808, &mut kit808[..frames]);
            mono(&mut self.voices.kit909, &mut kit909[..frames]);
            let inputs = signals.each_ref().map(|s| &s[..frames]);
            if let Some(&stem) = inputs.get(selected) {
                on_stem(stem);
            }
            for ((peak, &gain), input) in peaks.iter_mut().zip(self.mixer.levels()).zip(inputs) {
                let magnitude = input
                    .iter()
                    .map(|s| s.inner().unsigned_abs())
                    .max()
                    .unwrap_or(0);
                let post = magnitude.saturating_mul(u32::from(gain)) >> 23;
                *peak = (*peak).max(u8::try_from(post.min(127)).expect("seven-bit peak"));
            }
            let mut dry = [I24::default(); SPAN];
            let mut send = [I24::default(); SPAN];
            self.mixer.process(&mut ProcessContext {
                frames,
                inputs: &inputs,
                outputs: &mut [&mut dry[..frames], &mut send[..frames]],
                events: &[],
                emit: &mut Err,
            });
            for (dst, src) in out.iter_mut().zip(dry) {
                *dst = f32::from_sample(src);
            }
        }
        if block_frames != 0 {
            self.output.finish_block(block_frames.saturating_sub(1));
        }
        peaks
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use wavegraph_sequencer::Transport;

    #[test]
    fn four_dry_stems_reconstruct_the_mix_at_the_same_event_offsets() {
        let mut mixed = Rack::new(48_000.0);
        let mut solos: [Rack; 4] = core::array::from_fn(|solo| {
            let mut rack = Rack::new(48_000.0);
            for channel in 0..4 {
                if channel != solo {
                    rack.gain(channel, 0);
                }
            }
            rack
        });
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
    fn clip_and_live_notes_release_only_their_own_gate() {
        let mut rack = Rack::new(44_100.0);
        let clip = Note {
            number: 36,
            velocity: 110,
        };
        rack.voices.clip_event(0, MidiMessage::On(clip));
        rack.live_note(0, 36, 115, false);
        rack.voices.clip_event(0, MidiMessage::Off(36));
        assert_eq!(
            rack.voices.bass[0].live,
            Some(Note {
                number: 36,
                velocity: 115
            })
        );
        let mut out = [0.0; 256];
        assert_ne!(rack.render(&mut out)[0], 0);
        rack.voices.clip_event(0, MidiMessage::On(clip));
        rack.release(0, 36, false);
        assert_eq!(rack.voices.bass[0].clip, Some(clip));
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
            rack.voices
                .clip_event(0, MidiMessage::Control(param.cc(), v))
        };
        set(&mut rack, 30);
        assert_eq!(rack.automation(0)[param as usize], 30);
        rack.bass_message(0, param.message(75));
        set(&mut rack, 12);
        assert_eq!(rack.automation(0)[param as usize], u8::MAX);
        rack.voices.clip_event(0, MidiMessage::Control(123, 0));
        set(&mut rack, 12);
        assert_eq!(rack.automation(0)[param as usize], 12);
        rack.stop();
        assert_eq!(
            rack.voices.bass[0].program.effective(param),
            param.message(75)
        );
        assert_eq!(*rack.program(1), untouched);
    }
}
