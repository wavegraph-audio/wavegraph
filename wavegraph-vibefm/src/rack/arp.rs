//! A live phrase temporarily owns the gate, including its silent intervals.
//! Keep tracking the clip underneath so it can resume on the last key-up.
use super::{Instrument, Line, Melodic, NoteChange, Strike, Strip};
use crate::poly::{Keys, VOICES};
use wavegraph_arp::{Chord, Clock, Config};
use wavegraph_core::{midi::MidiMessage, sample::I24};

pub(super) struct Player {
    keys: Keys,
    chord: Chord,
    clock: Clock,
    config: Config,
    bpm: u16,
}

impl Player {
    pub(super) fn new(hz: u32) -> Self {
        Self {
            keys: [None; VOICES],
            chord: Chord::new(),
            clock: Clock::new(hz, 1).expect("host clock"),
            config: Config::INITIAL,
            bpm: 120,
        }
    }

    pub(super) fn clear(&mut self) {
        self.keys.fill(None);
        self.chord.clear();
        let Ok(()) = self.clock.stop(|_| Ok::<_, core::convert::Infallible>(()));
    }

    pub(super) fn active(&self) -> bool {
        !self.chord.is_empty()
    }

    pub(super) fn sync(&mut self, keys: Keys, config: Option<Config>, bpm: u16) {
        let Some(config) = config else {
            if self.active() {
                self.clear();
            }
            return;
        };
        self.bpm = bpm;
        if self.config.latch && !config.latch {
            self.chord.release_latch();
        }
        self.config = config;
        // Retire pitches first so the latch sees a new phrase even when
        // the last release and first attack arrived in the same block.
        for old in self.keys.iter().flatten() {
            if !keys
                .iter()
                .flatten()
                .any(|k| k.note.number == old.note.number && k.attack == old.attack)
            {
                self.chord
                    .input(MidiMessage::Off(old.note.number), config.latch);
            }
        }
        // HeldNotes publishes newest first, but AsPlayed wants strike order.
        for key in keys.iter().rev().flatten() {
            if !self
                .keys
                .iter()
                .flatten()
                .any(|old| old.note.number == key.note.number && old.attack == key.attack)
            {
                self.chord.input(MidiMessage::On(key.note), config.latch);
            }
        }
        self.keys = keys;
        if !self.active() {
            self.clear();
        }
    }

    pub(super) fn render(
        &mut self,
        strip: &mut Strip<'_>,
        instrument: Instrument,
        mid: &mut [I24],
        side: &mut [I24],
        mut send: impl FnMut(usize, NoteChange),
    ) {
        let mut start = 0;
        if self.active() {
            let Ok(()) = self
                .clock
                .render(&self.chord, self.config, self.bpm, mid.len(), |ev| {
                    // At full gate an off and an on share an offset. Never
                    // ask a synth to advance through that boundary twice.
                    if start < ev.frame {
                        strip.render(
                            instrument,
                            &mut mid[start..ev.frame],
                            &mut side[start..ev.frame],
                        );
                        start = ev.frame;
                    }
                    if let Some(change) = strip.arp(instrument, Action::Step(ev.message)) {
                        send(ev.frame, change);
                    }
                    Ok::<_, core::convert::Infallible>(())
                });
        }
        strip.render(instrument, &mut mid[start..], &mut side[start..]);
    }
}

#[derive(Clone, Copy)]
pub(super) enum Action {
    Take,
    Step(MidiMessage),
    Return { resume: bool, silence: bool },
}

impl Strip<'_> {
    pub(super) fn arp(&mut self, instrument: Instrument, action: Action) -> Option<NoteChange> {
        match instrument {
            Instrument::Tb303 => self.bass.arp(action),
            Instrument::Mono => self.synth.arp(action),
            Instrument::Poly => self.poly.arp(action),
            Instrument::Hoover => self.hoover.arp(action),
            Instrument::Guitar => self.guitar.arp(action),
            Instrument::Supersaw => self.supersaw.arp(action),
            Instrument::Tr808 | Instrument::Tr909 => None,
        }
    }
}

impl<V: Melodic> Line<V> {
    fn arp(&mut self, action: Action) -> Option<NoteChange> {
        match action {
            Action::Take => {
                let old = self.sounding();
                self.arpeggiating = true;
                self.live = None;
                self.model.release(old?.number);
                Some(NoteChange::Release)
            }
            Action::Step(MidiMessage::On(note)) => {
                // Send one literal pitch even when the Poly panel has a
                // one-key chord selected. Keep that shape for clip playback.
                let mut voicing = [None; VOICES];
                voicing[0] = Some(note);
                self.model.strike(
                    Strike {
                        root: note,
                        voicing,
                    },
                    false,
                    None,
                );
                self.live = Some(note);
                Some(NoteChange::Play { note, slide: false })
            }
            Action::Step(MidiMessage::Off(number)) => self.release_live(number, false),
            Action::Step(_) => None,
            Action::Return { resume, silence } => {
                self.arpeggiating = false;
                let old = self.live.take();
                if silence {
                    self.model.reset();
                }
                if resume && let Some(attack) = self.clip {
                    self.model.strike(attack, false, old);
                    return Some(NoteChange::Play {
                        note: attack.root,
                        slide: false,
                    });
                }
                let note = old?;
                if !silence {
                    self.model.release(note.number);
                }
                Some(NoteChange::Release)
            }
        }
    }
}

#[test]
fn a_restrike_after_all_releases_replaces_the_latched_chord() {
    use crate::poly::Key;
    use wavegraph_core::midi::Note;
    let mut player = Player::new(3200);
    let mut keys = [None; VOICES];
    let key = |number, attack| {
        Some(Key {
            note: Note {
                number,
                velocity: 100,
            },
            attack,
        })
    };
    let config = Some(Config {
        latch: true,
        ..Config::INITIAL
    });
    keys[0] = key(64, 1);
    keys[1] = key(60, 1);
    player.sync(keys, config, 120);
    keys[0] = key(64, 2);
    keys[1] = None;
    player.sync(keys, config, 120);
    let Ok(()) = player
        .clock
        .render(&player.chord, player.config, 120, 1, |_| {
            Ok::<_, core::convert::Infallible>(())
        });
    assert_eq!(player.clock.sounding(), Some(64));
}
