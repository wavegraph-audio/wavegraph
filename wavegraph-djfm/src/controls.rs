//! Two permanent deck strips share one transport and one effect editor.
//!
//! A sweep chooses the focused transport first. Numbered encoders and platter
//! keys always address their physical deck. The audio worker sees only the
//! live settings, so browsing the editor cannot interrupt either record.

use fm1_controls::{Button, Encoder, Leds, PianoKey, PlayLedState, Scan, Switch, turn_bounded};

/// Outside encoders select an unsynchronized effect in EDIT.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Channel {
    Filter,
    Reverb,
}

/// Inside encoders select a tempo-synchronized effect in EDIT.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Beat {
    Echo,
    Flanger,
    Slicer,
}

/// Each bank changes what the same four physical encoders do.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Bank {
    Mix,
    Fx,
    Edit,
}

/// One deck's transport, platter, and two active effect slots.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Settings {
    pub playing: bool,
    /// Browser firmware always uses USB. Host previews can also use the demo.
    #[cfg(feature = "browser")]
    pub usb: bool,
    #[cfg(feature = "browser")]
    pub usb_audio: crate::stream::State,
    /// A change requests a jump, even if already paused.
    pub cue: u8,
    /// Q32 beats from the first downbeat, modulo the 128-beat arrangement.
    #[cfg(feature = "hercules")]
    pub seek: u64,
    /// Touch stops the motor while leaving the platter free to move.
    #[cfg(feature = "hercules")]
    pub hold: bool,
    /// Wrapping displacement since the last cue, in quarter ticks.
    #[cfg(feature = "hercules")]
    pub jog: i32,
    /// Sender clock of the latest displacement, modulo 8192 milliseconds.
    #[cfg(feature = "hercules")]
    pub jog_ms: Option<u16>,
    /// Momentary rim bend in tenths of a percent.
    #[cfg(feature = "hercules")]
    pub bend: i8,
    /// Crossfader multiplier in Q7, where 128 is unity.
    #[cfg(feature = "hercules")]
    pub cross: u8,
    /// Tenths of a percent relative to the recording, from -80 to 80.
    pub pitch: i16,
    /// Channel level in percent.
    pub gain: u8,
    /// Platter top and rim respectively. Left is -1, released is 0, right is 1.
    pub scrub: i8,
    pub nudge: i8,
    pub channel: Channel,
    /// Filter spans -50 (low-pass) to +50 (high-pass). Reverb spans 0 to 100.
    pub amount: i8,
    pub beat: Beat,
    /// Wet depth in percent, retained across bypass.
    pub depth: u8,
    pub enabled: bool,
    /// Index into 1/8, 1/4, 1/2, 1, and 2 quarter notes.
    pub division: u8,
}

impl Settings {
    const fn new(beat: Beat) -> Self {
        Self {
            playing: false,
            #[cfg(feature = "browser")]
            usb: cfg!(target_os = "none"),
            #[cfg(feature = "browser")]
            usb_audio: crate::stream::State::Empty,
            cue: 0,
            #[cfg(feature = "hercules")]
            seek: 0,
            #[cfg(feature = "hercules")]
            hold: false,
            #[cfg(feature = "hercules")]
            jog: 0,
            #[cfg(feature = "hercules")]
            jog_ms: None,
            #[cfg(feature = "hercules")]
            bend: 0,
            #[cfg(feature = "hercules")]
            cross: 128,
            pitch: 0,
            gain: 70,
            scrub: 0,
            nudge: 0,
            channel: Channel::Filter,
            amount: 0,
            beat,
            depth: 35,
            enabled: false,
            division: 2,
        }
    }

    #[cfg(feature = "browser")]
    fn set_usb(&mut self, usb: bool) {
        self.jump(0);
        self.usb = usb || cfg!(target_os = "none");
        self.usb_audio = if usb {
            crate::stream::State::Loading
        } else {
            crate::stream::State::Empty
        };
        self.playing = false;
        self.hold = false;
        self.bend = 0;
        self.scrub = 0;
        self.nudge = 0;
    }

    pub(crate) fn jump(&mut self, position: u64) {
        self.cue = self.cue.wrapping_add(1);
        #[cfg(feature = "browser")]
        if self.usb_audio == crate::stream::State::Ready {
            self.usb_audio = crate::stream::State::Loading;
        }
        #[cfg(feature = "hercules")]
        {
            self.seek = position & ((1 << 39) - 1);
            self.jog = 0;
            self.jog_ms = None;
        }
        #[cfg(not(feature = "hercules"))]
        debug_assert_eq!(position, 0);
    }

    fn mix(&mut self, outer: i8, inner: i8) {
        self.pitch = self.pitch.saturating_add(i16::from(outer)).clamp(-80, 80);
        self.gain = turn_bounded(self.gain, inner, 2, 0..=100);
    }

    fn effect(&mut self, outer: i8, inner: i8) {
        // The two filter halves each take 25 detents to traverse. The even
        // stops keep the bypass point reachable from either extreme.
        let limits = match self.channel {
            Channel::Filter => (-50, 50),
            Channel::Reverb => (0, 100),
        };
        self.amount = self
            .amount
            .saturating_add(outer.saturating_mul(2))
            .clamp(limits.0, limits.1);
        self.depth = turn_bounded(self.depth, inner, 5, 0..=100);
    }

    fn choose(&mut self, outer: i8, inner: i8) {
        // Two channel effects alternate on odd turns. Wrap the beat selector
        // modulo three so either direction works across the ends of the list.
        if outer % 2 != 0 {
            self.channel = match self.channel {
                Channel::Filter => Channel::Reverb,
                Channel::Reverb => Channel::Filter,
            };
        }
        let start = match self.beat {
            Beat::Echo => 0_i16,
            Beat::Flanger => 1,
            Beat::Slicer => 2,
        };
        self.beat = match start.saturating_add(i16::from(inner)).rem_euclid(3) {
            0 => Beat::Echo,
            1 => Beat::Flanger,
            _ => Beat::Slicer,
        };
    }

    fn assign(&mut self, choice: Self) {
        // A replacement starts dry. Copy only the two assignments so that
        // transport, platter, and beat timing edits made in EDIT survive.
        if self.channel != choice.channel {
            self.channel = choice.channel;
            self.amount = 0;
        }
        if self.beat != choice.beat {
            self.beat = choice.beat;
            self.enabled = false;
        }
    }
}

/// Down and up keys for one pair, in physical order. B's black keys are
/// D#5 and F#5, separated by the gap between E and F.
const WHITE: [[PianoKey; 2]; 2] = [
    [PianoKey::WHITE[0], PianoKey::WHITE[1]],
    [PianoKey::WHITE[14], PianoKey::WHITE[15]],
];
const BLACK: [[PianoKey; 2]; 2] = [
    [PianoKey::BLACK[0], PianoKey::BLACK[1]],
    [PianoKey::BLACK[9], PianoKey::BLACK[10]],
];

/// State updated once per completed, debounced panel sweep.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Controls {
    #[cfg(feature = "browser")]
    pub(crate) browser: crate::browser::Input,
    pub decks: [Settings; 2],
    pub focus: usize,
    pub overview: bool,
    pub bank: Bank,
    /// Only channel and beat names are staged. See Settings::assign.
    pub pending: [Settings; 2],
    pub diagnostics: bool,
    #[cfg(feature = "hercules")]
    pub crossfader: u8,
    #[cfg(feature = "hercules")]
    pub retry: u8,
}

impl Controls {
    pub const fn new() -> Self {
        let decks = [Settings::new(Beat::Echo), Settings::new(Beat::Slicer)];
        Self {
            #[cfg(feature = "browser")]
            browser: crate::browser::Input::new(),
            decks,
            focus: 0,
            overview: true,
            bank: Bank::Mix,
            pending: decks,
            diagnostics: false,
            #[cfg(feature = "hercules")]
            crossfader: 64,
            #[cfg(feature = "hercules")]
            retry: 0,
        }
    }

    pub fn scan(&mut self, scan: &Scan) {
        self.apply(
            |button| scan.pressed(button),
            |switch| scan.is_down(switch),
            |encoder| scan.encoder_delta(encoder),
        );
    }

    /// The file probe may have yielded to PLAY. Check again under the
    /// same lock that switches sources, without doing I/O in the lock.
    #[cfg(feature = "browser")]
    pub(crate) fn load_usb(&mut self, index: usize) -> bool {
        let deck = &mut self.decks[index];
        if deck.playing {
            return false;
        }
        deck.set_usb(true);
        true
    }

    #[cfg(feature = "browser")]
    pub(crate) fn clear_usb(&mut self) {
        for deck in &mut self.decks {
            // An empty port can retry during the boot scratch. Avoid
            // issuing a new cue unless a real assignment was lost.
            if deck.usb && deck.usb_audio != crate::stream::State::Empty {
                deck.set_usb(false);
            }
        }
    }

    pub(crate) fn apply(
        &mut self,
        pressed: impl Fn(Button) -> bool,
        held: impl Fn(Switch) -> bool,
        turn: impl Fn(Encoder) -> i8,
    ) {
        // SELECT is directional. More clicks toward the same deck keep it
        // selected, even if the sweep also includes a transport command.
        let selection = turn(Encoder::Select);
        #[cfg(feature = "browser")]
        let browsing = self.browser.panel(
            &pressed,
            selection,
            self.bank == Bank::Mix,
            self.focus,
            self.decks[self.focus].playing,
        );
        #[cfg(not(feature = "browser"))]
        let browsing = false;
        if !browsing && selection != 0 {
            self.focus = usize::from(selection > 0);
        }

        let selected = &mut self.decks[self.focus];
        #[cfg(feature = "browser")]
        let playable = !selected.usb || selected.usb_audio == crate::stream::State::Ready;
        if pressed(Button::Rec) {
            selected.jump(0);
            selected.playing = false;
        } else if pressed(Button::Play) {
            #[cfg(not(feature = "browser"))]
            let playable = true;
            selected.playing = playable && !selected.playing;
        }
        if !browsing && pressed(Button::Sel) {
            selected.enabled = !selected.enabled;
        }
        selected.division = turn_bounded(selected.division, turn(Encoder::Algorithm), 1, 0..=4);

        // Recompute both platters from levels every sweep. Opposite keys
        // cancel, and releasing either restores the direction still held.
        let direction = |[left, right]: [PianoKey; 2]| {
            i8::from(held(right.into())).saturating_sub(i8::from(held(left.into())))
        };
        for (i, deck) in self.decks.iter_mut().enumerate() {
            #[cfg(feature = "browser")]
            if deck.usb {
                deck.nudge = direction(BLACK[i]);
                continue;
            }
            deck.scrub = direction(WHITE[i]);
            deck.nudge = direction(BLACK[i]);
        }

        let home = held(Button::Home.into());
        #[cfg(feature = "browser")]
        let home = self.browser.diagnostics(home);
        self.diagnostics = !browsing && home;
        #[cfg(feature = "hercules")]
        if pressed(Button::Env) {
            self.retry = self.retry.wrapping_add(1);
        }
        // Let the player choose when to restore the far deck after a
        // disconnect. An automatic return could unmute a cued record.
        #[cfg(feature = "hercules")]
        if pressed(Button::Lfo) {
            crate::hercules::crossfade(self, 64);
        }
        if pressed(Button::Glo) {
            self.overview = !self.overview;
        }

        // Enter a bank before routing coalesced turns. Delay leaving EDIT
        // until after its final detent so it cannot leak into a live knob.
        let fx = pressed(Button::Fx);
        let edit = pressed(Button::Edit);
        let leaving = self.bank == Bank::Edit && (fx || edit);
        match self.bank {
            Bank::Mix if fx => self.bank = Bank::Fx,
            Bank::Fx if fx => self.bank = Bank::Mix,
            Bank::Fx if edit => {
                self.pending = self.decks;
                self.bank = Bank::Edit;
            }
            _ => {}
        }

        // The two inner encoders meet at the center. Reverse B's pair so
        // each strip receives its outside and inside turns in that order.
        let [k1, k2, k3, k4] = Encoder::KNOBS.map(turn);
        for (i, (outer, inner)) in [(k1, k2), (k4, k3)].into_iter().enumerate() {
            if (outer, inner) == (0, 0) {
                continue;
            }
            match self.bank {
                Bank::Mix => self.decks[i].mix(outer, inner),
                Bank::Fx => self.decks[i].effect(outer, inner),
                Bank::Edit => self.pending[i].choose(outer, inner),
            }
        }

        // FX cancels, even if EDIT is pressed simultaneously.
        if leaving {
            if !fx {
                for (deck, choice) in self.decks.iter_mut().zip(self.pending) {
                    deck.assign(choice);
                }
            }
            self.bank = Bank::Fx;
        }
        #[cfg(feature = "browser")]
        if pressed(Button::Home) {
            self.bank = Bank::Mix;
        }
    }

    /// Transport and SEL follow focus. The piano lamps follow both strips.
    pub fn leds(&self) -> Leds {
        let mut leds = Leds::default();
        let deck = self.decks[self.focus];
        leds.set_play(if deck.playing {
            PlayLedState::Green
        } else {
            PlayLedState::Red
        });
        leds.set(Button::Sel, deck.enabled);
        leds.set(Button::Fx, self.bank != Bank::Mix);
        leds.set(Button::Edit, self.bank == Bank::Edit);
        leds.set(Button::Glo, self.overview);
        leds.set(Button::Home, self.diagnostics);
        #[cfg(feature = "browser")]
        if self.browser.open {
            leds.set(Button::Seq, true);
            leds.set(Button::Sel, true);
        }
        #[cfg(feature = "hercules")]
        leds.set(Button::Lfo, self.crossfader != 64);
        for (i, deck) in self.decks.iter().enumerate() {
            for ([left, right], direction) in [(WHITE[i], deck.scrub), (BLACK[i], deck.nudge)] {
                leds.set(left, direction < 0);
                leds.set(right, direction > 0);
            }
        }
        leds
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use Encoder::{Algorithm, Knob1, Knob2, Knob3, Knob4, Select};

    // Scan owns its matrix privately. Substitute just the three queries a
    // sweep supplies and run the ordinary panel routing and LED code.
    fn sweep(c: &mut Controls, buttons: &[Button], notes: &[u8], turns: &[(Encoder, i8)]) {
        c.apply(
            |button| buttons.contains(&button),
            |key| match key {
                Switch::Button(button) => buttons.contains(&button),
                Switch::Piano(key) => notes.contains(&key.midi_note()),
            },
            |encoder| {
                turns
                    .iter()
                    .find(|(which, _)| *which == encoder)
                    .map_or(0, |(_, n)| *n)
            },
        );
    }

    #[test]
    fn both_platters_are_live_independent_of_focus_and_transport() {
        let mut c = Controls::new();
        sweep(&mut c, &[Button::Play], &[53, 78], &[]);
        assert_eq!((c.decks[0].scrub, c.decks[1].nudge), (-1, 1));
        assert!(c.leds().is_on(PianoKey::WHITE[0]));
        assert!(c.leds().is_on(PianoKey::BLACK[10]));
        assert_eq!(c.leds().play(), PlayLedState::Green);

        sweep(&mut c, &[], &[53, 55, 75, 78], &[(Select, 2)]);
        assert_eq!((c.decks[0].scrub, c.decks[1].nudge), (0, 0));
        assert_eq!(c.leds().play(), PlayLedState::Red);
        sweep(&mut c, &[Button::Play], &[55, 75], &[]);
        assert_eq!((c.decks[0].scrub, c.decks[1].nudge), (1, -1));
        assert!(c.decks.iter().all(|d| d.playing));

        sweep(&mut c, &[], &[54, 79], &[]);
        assert_eq!((c.decks[0].nudge, c.decks[1].scrub), (-1, 1));
        sweep(&mut c, &[Button::Rec], &[56, 77], &[(Select, -1)]);
        assert_eq!((c.decks[0].nudge, c.decks[1].scrub), (1, -1));
        assert_eq!((c.decks[0].playing, c.decks[0].cue), (false, 1));
        assert_eq!((c.decks[1].playing, c.decks[1].cue), (true, 0));
        c.scan(&Scan::default());
        assert!(c.decks.iter().all(|d| (d.nudge, d.scrub) == (0, 0)));
    }

    #[test]
    fn dedicated_encoders_never_steal_algorithm_or_transport_focus() {
        let mut c = Controls::new();
        sweep(
            &mut c,
            &[],
            &[],
            &[(Knob1, 3), (Knob2, -2), (Knob3, 2), (Knob4, -3)],
        );
        assert_eq!(c.decks.map(|d| (d.pitch, d.gain)), [(3, 66), (-3, 74)]);

        sweep(
            &mut c,
            &[Button::Fx, Button::Sel],
            &[],
            &[(Select, 1), (Algorithm, -1), (Knob1, -4)],
        );
        sweep(&mut c, &[], &[], &[(Algorithm, 1)]);
        sweep(&mut c, &[], &[], &[(Knob2, 2), (Knob3, -2), (Knob4, 4)]);
        sweep(&mut c, &[], &[], &[(Algorithm, 1)]);
        assert_eq!(c.focus, 1);
        assert_eq!(
            c.decks.map(|d| (d.enabled, d.division)),
            [(false, 2), (true, 3)]
        );
        assert_eq!(c.decks.map(|d| (d.amount, d.depth)), [(-8, 45), (8, 25)]);
        assert!(c.leds().is_on(Button::Sel));

        let live = c.decks;
        sweep(&mut c, &[Button::Fx, Button::Glo, Button::Home], &[], &[]);
        assert_eq!(c.bank, Bank::Mix);
        assert!(c.diagnostics);
        assert!(!c.leds().is_on(Button::Glo));
        c.scan(&Scan::default());
        assert!(!c.diagnostics);
        assert_eq!(c.decks, live);
    }

    #[test]
    fn browsing_can_be_cancelled_and_commit_preserves_performance_edits() {
        let mut c = Controls::new();
        sweep(
            &mut c,
            &[Button::Fx, Button::Sel],
            &[],
            &[(Knob1, 5), (Knob4, -3)],
        );
        let before = c.decks;
        sweep(&mut c, &[Button::Edit], &[], &[(Knob1, -1), (Knob3, 1)]);
        assert_eq!(c.pending[0].channel, Channel::Reverb);
        assert_eq!(c.pending[1].beat, Beat::Echo);
        assert!(c.leds().is_on(Button::Edit));
        assert_eq!(c.decks, before);
        sweep(&mut c, &[Button::Fx], &[], &[(Knob4, 1)]);
        assert_eq!(c.decks, before);

        sweep(&mut c, &[Button::Edit], &[], &[(Knob2, 1)]);
        sweep(&mut c, &[Button::Play], &[53], &[(Algorithm, 1)]);
        sweep(&mut c, &[Button::Edit], &[53], &[(Knob4, 1)]);
        assert_eq!(c.bank, Bank::Fx);
        let [a, b] = c.decks;
        assert_eq!((a.beat, a.enabled, a.division), (Beat::Flanger, false, 3));
        assert_eq!(
            (a.channel, a.amount, a.scrub, a.playing),
            (Channel::Filter, 10, -1, true)
        );
        assert_eq!(
            (b.channel, b.amount, b.beat),
            (Channel::Reverb, 0, Beat::Slicer)
        );
    }

    #[test]
    fn batched_turns_stop_at_the_limits() {
        let mut c = Controls::new();
        let turns = [
            (Knob1, i8::MIN),
            (Knob2, i8::MAX),
            (Knob3, i8::MIN),
            (Knob4, i8::MAX),
        ];
        sweep(&mut c, &[], &[], &turns);
        assert_eq!(c.decks.map(|d| (d.pitch, d.gain)), [(-80, 100), (80, 0)]);
        sweep(&mut c, &[Button::Fx], &[], &turns);
        assert_eq!(c.decks.map(|d| (d.amount, d.depth)), [(-50, 100), (50, 0)]);
        sweep(&mut c, &[], &[], &[(Knob1, 25), (Knob4, -25)]);
        assert_eq!(c.decks.map(|d| d.amount), [0, 0]);
    }
}
