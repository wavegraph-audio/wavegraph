//! Two permanent deck strips share one transport and one effect editor.
//!
//! PRESETS focuses transport. SELECT crossfades in MIX, browses in the
//! library, and routes Beat FX in FX. The audio worker sees only committed
//! insert choices.

#[cfg(feature = "controller")]
mod pads;
mod tempo;

#[cfg(not(target_os = "none"))]
use fm1_controls::Switch;
use fm1_controls::{
    Button, Encoder, Leds, PianoKey, PlayColor, Scan,
    buttons::{ButtonGroup, ButtonLights, FunctionButtonId as Id, FunctionButtons, Rate},
    turn_bounded,
};

/// Internal platter scale shared by both players. Each tick spans four
/// quarter ticks so a paused rim can scrub at a quarter of top speed.
#[cfg(feature = "controller")]
pub(crate) const PLATTER_TICKS_PER_TURN: i32 = 248;

/// Outside encoders select an unsynchronized effect in EDIT.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Channel {
    Filter,
    Reverb,
}

/// Each FILTER knob follows its own insert or one of the two shared
/// Beat FX controls. The selected insert already lives on the deck.
#[cfg(feature = "controller")]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum FxKnob {
    Insert,
    Depth,
    Interval,
}

/// ALGORITHM selects the tempo-synchronized effect while FX is visible.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Beat {
    Echo,
    Spiral,
    Flanger,
    Slicer,
}

/// The shared return can follow a single strip or the master mix.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Route {
    A,
    B,
    Master,
}

/// One set of synchronized controls follows the selected source. Switching
/// sources changes neither transport focus nor either insert's amount.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct BeatFx {
    pub route: Route,
    pub beat: Beat,
    /// Wet depth in percent, retained across bypass.
    pub depth: u8,
    pub enabled: bool,
    /// Index into 1/8, 1/4, 1/2, 1, and 2 quarter notes.
    pub division: u8,
}

impl BeatFx {
    pub const fn new() -> Self {
        Self {
            route: Route::A,
            beat: Beat::Echo,
            depth: 35,
            enabled: false,
            division: 2,
        }
    }

    fn route(&mut self, ticks: i8) {
        let routes = [Route::A, Route::B, Route::Master];
        let current = match self.route {
            Route::A => 0,
            Route::B => 1,
            Route::Master => 2,
        };
        self.route = routes[usize::from(turn_bounded(current, ticks, 1, 0..=2))];
    }

    fn algorithm(&mut self, ticks: i8) {
        let current = match self.beat {
            Beat::Echo => 0_i16,
            Beat::Spiral => 1,
            Beat::Flanger => 2,
            Beat::Slicer => 3,
        };
        self.beat = match current.saturating_add(i16::from(ticks)).rem_euclid(4) {
            0 => Beat::Echo,
            1 => Beat::Spiral,
            2 => Beat::Flanger,
            _ => Beat::Slicer,
        };
    }
}

/// Each bank changes what the same four physical encoders do.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Bank {
    Mix,
    Fx,
    Edit,
}

/// The reason a SYNC press could not link the decks.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum SyncUnavailable {
    Tracks,
    Analysis,
    Range,
}

/// One deck's transport, platter, and insert.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Settings {
    pub playing: bool,
    /// Strip gains in whole dB, low to high, before the insert.
    #[cfg(feature = "controller")]
    pub eq: [i8; 3],
    /// Value of the other insert. Switching the knob between filter
    /// and room must leave both processors at their current settings.
    #[cfg(feature = "controller")]
    pub other_amount: i8,
    /// Browser firmware always uses USB. Host previews can also use the demo.
    #[cfg(feature = "browser")]
    pub usb: bool,
    #[cfg(feature = "browser")]
    pub usb_audio: crate::stream::State,
    /// A change requests a jump, even if already paused.
    pub cue: u8,
    /// Absolute PCM frame on USB, or cyclic Q32 beats on a demo record.
    #[cfg(feature = "controller")]
    pub seek: u64,
    /// Touch stops the motor while leaving the platter free to move.
    #[cfg(feature = "controller")]
    pub hold: bool,
    /// Wrapping displacement since the last cue, in quarter ticks.
    #[cfg(feature = "controller")]
    pub jog: i32,
    /// Sender clock of the latest displacement, modulo 8192 milliseconds.
    #[cfg(feature = "controller")]
    pub jog_ms: Option<u16>,
    /// Momentary rim bend in tenths of a percent.
    #[cfg(feature = "controller")]
    pub bend: i8,
    /// Crossfader multiplier in Q7, where 128 is unity.
    #[cfg(feature = "controller")]
    pub cross: u8,
    /// Tenths of a percent relative to the recording, from -80 to 80.
    pub pitch: i16,
    /// Only the paired tempo transition can change this snapshot.
    sync: Option<tempo::Match>,
    /// Hold the musical pitch independently of the transport speed.
    #[cfg(feature = "key-lock")]
    pub key_lock: bool,
    /// Signed transposition relative to the recording. Bypass retains it.
    #[cfg(feature = "key-lock")]
    pub semitones: i8,
    /// Channel level in percent.
    pub gain: u8,
    /// Platter top and rim respectively. Left is -1, released is 0, right is 1.
    pub scrub: i8,
    pub nudge: i8,
    pub channel: Channel,
    /// Filter spans -50 (low-pass) to +50 (high-pass). Reverb spans 0 to 100.
    pub amount: i8,
}

impl Settings {
    pub(crate) fn insert_amount(&self, channel: Channel) -> i8 {
        if self.channel == channel {
            return self.amount;
        }
        #[cfg(feature = "controller")]
        {
            self.other_amount
        }
        #[cfg(not(feature = "controller"))]
        {
            0
        }
    }

    #[cfg(feature = "controller")]
    pub(crate) fn select_insert(&mut self, channel: Channel) {
        if self.channel != channel {
            core::mem::swap(&mut self.amount, &mut self.other_amount);
            self.channel = channel;
        }
    }

    /// Persistent tempo in parts per thousand. One pitch detent is 0.1%.
    /// Show the setting even with the motor stopped or a hand on the rim.
    pub(crate) fn tempo_rate(&self) -> i16 {
        1000_i16.saturating_add(self.pitch.clamp(-80, 80))
    }

    /// Both the USB resampler and the beat clock use this running rate.
    /// Combine the two momentary nudges before enforcing the 4% limit.
    pub(crate) fn motor_rate(&self) -> i16 {
        let bend = 40_i16.saturating_mul(i16::from(self.nudge));
        #[cfg(feature = "controller")]
        let bend = bend.saturating_add(i16::from(self.bend));
        self.tempo_rate().saturating_add(bend.clamp(-40, 40))
    }

    /// Both surfaces accept transport on a validated track even while
    /// its decoder is catching up with the most recent cue.
    pub(crate) fn loaded(&self) -> bool {
        #[cfg(feature = "browser")]
        if self.usb {
            use crate::stream::State;
            return matches!(self.usb_audio, State::Ready | State::Seeking);
        }
        true
    }

    /// PRESETS can move focus in the same sweep as PLAY. Refresh the
    /// transport bindings against the destination before reading the edge.
    fn transport(&self, buttons: &mut FunctionButtons) {
        if !self.loaded() && !self.playing {
            buttons.unregister(Id::Play);
            buttons.unregister(Id::Rec);
            return;
        }
        buttons.register(Id::Rec);
        buttons.register(Id::Play);
        buttons.play_mut().set_color(if self.playing {
            PlayColor::Green
        } else {
            PlayColor::Amber
        });
    }

    const fn new() -> Self {
        Self {
            playing: false,
            #[cfg(feature = "controller")]
            eq: [0; 3],
            #[cfg(feature = "controller")]
            other_amount: 0,
            #[cfg(feature = "browser")]
            usb: cfg!(target_os = "none"),
            #[cfg(feature = "browser")]
            usb_audio: crate::stream::State::Empty,
            cue: 0,
            #[cfg(feature = "controller")]
            seek: 0,
            #[cfg(feature = "controller")]
            hold: false,
            #[cfg(feature = "controller")]
            jog: 0,
            #[cfg(feature = "controller")]
            jog_ms: None,
            #[cfg(feature = "controller")]
            bend: 0,
            #[cfg(feature = "controller")]
            cross: 128,
            pitch: 0,
            sync: None,
            #[cfg(feature = "key-lock")]
            key_lock: false,
            #[cfg(feature = "key-lock")]
            semitones: 0,
            gain: 70,
            scrub: 0,
            nudge: 0,
            channel: Channel::Filter,
            amount: 0,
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
        #[cfg(feature = "key-lock")]
        {
            self.key_lock = usb;
            self.semitones = 0;
        }
    }

    pub(crate) fn jump(&mut self, position: u64) {
        self.cue = self.cue.wrapping_add(1);
        #[cfg(feature = "browser")]
        if self.usb_audio == crate::stream::State::Ready {
            self.usb_audio = crate::stream::State::Seeking;
        }
        #[cfg(feature = "controller")]
        {
            self.seek = position & ((1 << 39) - 1);
            self.jog = 0;
            self.jog_ms = None;
        }
        #[cfg(not(feature = "controller"))]
        debug_assert_eq!(position, 0);
    }

    fn mix(&mut self, outer: i8, inner: i8) {
        self.pitch = self.pitch.saturating_add(i16::from(outer)).clamp(-80, 80);
        self.gain = turn_bounded(self.gain, inner, 2, 0..=100);
    }

    fn effect(&mut self, outer: i8) {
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
    pub(crate) intro: crate::startup::Intro,
    #[cfg(feature = "browser")]
    pub(crate) startup: crate::startup::Startup,
    #[cfg(feature = "browser")]
    pub(crate) browser: crate::browser::Input,
    pub decks: [Settings; 2],
    /// Hundredths of BPM on the original recording. Zero means unknown.
    #[cfg(feature = "browser")]
    bpm: [u32; 2],
    #[cfg(feature = "browser")]
    supplied: [bool; 2],
    /// Sequence number and result of the latest SYNC request. Repeated
    /// presses can refresh the same notice without a clock in the controls.
    #[cfg(feature = "browser")]
    pub(crate) sync_notice: (u8, Option<SyncUnavailable>),
    /// Only CPU0 needs the markers. Keep them out of each audio job.
    #[cfg(feature = "controller")]
    pub(crate) cues: [wavegraph_dj_core::Cues; 2],
    pub focus: usize,
    #[cfg(feature = "controller")]
    transport: wavegraph_dj_core::DeckFocus,
    pub overview: bool,
    pub bank: Bank,
    pub fx: BeatFx,
    #[cfg(feature = "controller")]
    modes: pads::FxModes,
    /// EDIT stages the common insert type, never the amounts or transport.
    pub pending: Channel,
    pub diagnostics: bool,
    /// A latched FFT failure removes key editing until the next boot.
    #[cfg(feature = "key-lock")]
    pub key_fault: bool,
    #[cfg(feature = "controller")]
    pub crossfader: u8,
    #[cfg(feature = "controller")]
    pub retry: u8,
    /// Only a paused pairing attempt can consume ENV.
    #[cfg(feature = "controller")]
    pub pairing_failed: bool,
}

impl Controls {
    pub const fn new() -> Self {
        let decks = [Settings::new(); 2];
        Self {
            #[cfg(feature = "browser")]
            intro: crate::startup::Intro::Skip,
            #[cfg(feature = "browser")]
            startup: crate::startup::Startup::Running,
            #[cfg(feature = "browser")]
            browser: crate::browser::Input::new(),
            decks,
            #[cfg(feature = "browser")]
            bpm: [0; 2],
            #[cfg(feature = "browser")]
            supplied: [false; 2],
            #[cfg(feature = "browser")]
            sync_notice: (0, None),
            #[cfg(feature = "controller")]
            cues: [wavegraph_dj_core::Cues::EMPTY; 2],
            focus: 0,
            #[cfg(feature = "controller")]
            transport: wavegraph_dj_core::DeckFocus::new(),
            overview: true,
            bank: Bank::Mix,
            fx: BeatFx::new(),
            #[cfg(feature = "controller")]
            modes: pads::FxModes::new(),
            pending: Channel::Filter,
            diagnostics: false,
            #[cfg(feature = "key-lock")]
            key_fault: false,
            #[cfg(feature = "controller")]
            crossfader: 64,
            #[cfg(feature = "controller")]
            retry: 0,
            #[cfg(feature = "controller")]
            pairing_failed: false,
        }
    }

    /// USB and MIDI can change the page between sweeps. Derive it from
    /// live state for input, then again after dispatch for the next sweep.
    /// Keep PWM history in the scanner, outside the mixer's snapshots.
    pub(crate) fn buttons(&self) -> FunctionButtons {
        let mut buttons = FunctionButtons::new();
        buttons.register(Id::Home);
        #[cfg(feature = "controller")]
        if self.pairing_failed {
            buttons.register(Id::Env);
        }
        #[cfg(feature = "browser")]
        if self.startup.waiting() {
            if matches!(self.startup, crate::startup::Startup::Computer(_))
                && self.intro == crate::startup::Intro::Skip
            {
                buttons.unregister(Id::Home);
            }
            if self.startup.offers_sel() {
                buttons.register(Id::Sel).pulse(Rate::Slow);
            }
            return buttons;
        }

        // GLO is a true toggle. SEL changes roles with the page, so
        // opening a folder must never change the Beat FX latch.
        buttons.register_toggle(Id::Glo).steady();
        buttons.set_on(Id::Glo, self.overview);
        buttons.register(Id::Sel);
        let fx = buttons.register(Id::Fx);
        if self.bank != Bank::Mix {
            fx.blink(Rate::Slow);
        }
        #[cfg(feature = "browser")]
        {
            if self.browser.open {
                buttons.register(Id::Arp);
            } else if self.bank == Bank::Mix
                && self
                    .decks
                    .iter()
                    .all(|d| d.usb && d.usb_audio == crate::stream::State::Empty)
            {
                // Match the invitation on the setup screen. Stop pulsing
                // as soon as either deck receives an assignment.
                buttons.register(Id::Sel).pulse(Rate::Slow);
            }
        }
        #[cfg(feature = "browser")]
        let effect = !self.browser.open && self.bank != Bank::Mix;
        #[cfg(not(feature = "browser"))]
        let effect = true;
        if effect && !self.fx.enabled {
            buttons.register(Id::Sel).dim();
        }
        #[cfg(feature = "controller")]
        if effect && self.modes.any() {
            buttons.unregister(Id::Sel);
        }
        #[cfg(feature = "controller")]
        if self.crossfader != 64 {
            buttons.register(Id::Lfo);
        }
        self.focused_buttons(&mut buttons);
        buttons
    }

    /// Refresh the destination in the same sweep as PRESETS. In the library
    /// ARP belongs to the browser, even while a deck is playing.
    fn focused_buttons(&self, buttons: &mut FunctionButtons) {
        let deck = &self.decks[self.focus];
        deck.transport(buttons);
        #[cfg(feature = "browser")]
        if self.browser.open {
            return;
        }
        if self.sync_active() {
            buttons.register(Id::Seq).steady();
        } else if self.can_request_sync() {
            buttons.register(Id::Seq).dim();
        } else {
            buttons.unregister(Id::Seq);
        }
        if self.bank != Bank::Mix {
            let edit = buttons.register(Id::Edit);
            if self.bank == Bank::Edit {
                edit.blink(Rate::Fast);
            }
        }
        #[cfg(feature = "key-lock")]
        if self.bank == Bank::Mix {
            if self.key_fault || !deck.usb || !deck.loaded() {
                buttons.unregister(Id::Edit);
            } else if deck.key_lock {
                buttons.register(Id::Edit).steady();
            } else {
                buttons.register(Id::Edit).dim();
            }
        }
    }

    pub fn scan(&mut self, scan: &Scan) {
        self.route(scan, |encoder| scan.encoder_delta(encoder));
    }

    #[cfg(feature = "controller")]
    pub(crate) fn running(&self) -> [bool; 2] {
        [0, 1].map(|i| self.decks[i].playing && !self.cues[i].previewing())
    }

    #[cfg(feature = "controller")]
    pub(crate) fn follow_transport(&mut self) {
        if let Some(deck) = self.transport.update(self.running()) {
            self.focus = deck;
        }
    }

    /// The file probe may have yielded to PLAY. Check again under the
    /// same lock that switches sources, without doing I/O in the lock.
    #[cfg(feature = "browser")]
    pub(crate) fn load_usb(&mut self, index: usize) -> bool {
        if self.decks[index].playing {
            return false;
        }
        if self.decks[index].usb_audio == crate::stream::State::Empty
            && self.running() == [false; 2]
        {
            self.focus = index;
        }
        self.set_bpm(index, 0);
        self.decks[index].set_usb(true);
        #[cfg(feature = "key-lock")]
        if self.key_fault {
            self.decks[index].key_lock = false;
        }
        self.cues[index] = wavegraph_dj_core::Cues::EMPTY;
        true
    }

    #[cfg(feature = "browser")]
    pub(crate) fn clear_usb(&mut self) {
        self.unlink();
        self.bpm = [0; 2];
        self.startup.mount(false);
        self.cues.fill(wavegraph_dj_core::Cues::EMPTY);
        self.transport = wavegraph_dj_core::DeckFocus::new();
        for deck in &mut self.decks {
            // An empty port can retry during the boot scratch. Avoid
            // issuing a new cue unless a real assignment was lost.
            if deck.usb && deck.usb_audio != crate::stream::State::Empty {
                deck.set_usb(false);
            }
        }
    }

    /// The host preview supplies detents separately. Build a debounced
    /// sweep so its button presses use the same registrations as hardware.
    #[cfg(not(target_os = "none"))]
    pub(crate) fn apply(
        &mut self,
        pressed: impl Fn(Button) -> bool,
        held: impl Fn(Switch) -> bool,
        turn: impl Fn(Encoder) -> i8,
    ) {
        let mut before = Vec::new();
        let mut now = Vec::new();
        for button in Button::ALL {
            let key = Switch::Button(button);
            if pressed(button) {
                now.push(key);
            } else if held(key) {
                before.push(key);
                now.push(key);
            }
        }
        now.extend(PianoKey::all().map(Switch::Piano).filter(|&key| held(key)));
        self.route(&Scan::from_switches(&before, &now), turn);
    }

    fn route(&mut self, scan: &Scan, turn: impl Fn(Encoder) -> i8) {
        let mut buttons = self.buttons();
        buttons.update(scan);
        #[cfg(feature = "controller")]
        if buttons[Id::Env].pressed() {
            self.retry = self.retry.wrapping_add(1);
            self.pairing_failed = false;
        }
        #[cfg(feature = "browser")]
        if self.startup.waiting() {
            if buttons[Id::Home].pressed() {
                self.intro = crate::startup::Intro::Skip;
                if !matches!(self.startup, crate::startup::Startup::Computer(_)) {
                    self.startup = crate::startup::Startup::Running;
                }
                self.browser.home();
            } else if buttons[Id::Sel].pressed() {
                self.startup = crate::startup::Startup::Standalone;
                self.pairing_failed = false;
            }
            // Consume the bypass press. Only a fresh SEL opens the library.
            return;
        }
        // Route all coalesced turns to the bank that will be drawn.
        // PRESETS owns focus in all banks, even on the sweep that loads
        // a file. Refresh before interpreting PLAY, SEQ, or EDIT.
        let focus = turn(Encoder::Presets);
        if focus != 0 {
            self.focus = usize::from(focus > 0);
            self.focused_buttons(&mut buttons);
        }
        // When leaving EDIT, apply the last detent before committing.
        let fx = buttons[Id::Fx].pressed();
        let edit = buttons[Id::Edit].pressed();
        let leaving = self.bank == Bank::Edit && (fx || edit);
        #[cfg(feature = "controller")]
        if fx || (edit && self.bank != Bank::Mix) {
            self.modes.implicit = false;
        }
        match self.bank {
            Bank::Mix if fx => self.bank = Bank::Fx,
            Bank::Fx if fx => self.bank = Bank::Mix,
            Bank::Fx if edit => {
                self.pending = self.decks[self.focus].channel;
                self.bank = Bank::Edit;
            }
            _ => {}
        }
        let selection = turn(Encoder::Select);
        #[cfg(feature = "browser")]
        let browsing = self.browser.panel(
            &buttons,
            selection,
            self.bank == Bank::Mix,
            self.focus,
            self.decks[self.focus].playing,
        );
        #[cfg(not(feature = "browser"))]
        let browsing = false;
        let was_synced = self.sync_active();
        if !browsing && buttons[Id::Seq].pressed() {
            self.toggle_sync(self.focus);
        }
        if !browsing {
            if self.bank == Bank::Mix {
                #[cfg(feature = "key-lock")]
                if !fx && buttons[Id::Edit].available() {
                    let deck = &mut self.decks[self.focus];
                    if edit {
                        deck.key_lock = !deck.key_lock;
                    }
                    if deck.key_lock {
                        deck.semitones = deck
                            .semitones
                            .saturating_add(turn(Encoder::Algorithm))
                            .clamp(-2, 2);
                    }
                }
            } else {
                #[cfg(feature = "controller")]
                let prior = self.fx.route;
                self.fx.route(selection);
                #[cfg(feature = "controller")]
                if self.fx.route != prior {
                    self.modes.shared = FxKnob::Insert;
                }
                self.fx.algorithm(turn(Encoder::Algorithm));
            }
        }

        let selected = &mut self.decks[self.focus];
        if buttons.rec().pressed() {
            #[cfg(feature = "controller")]
            self.cues[self.focus].cancel();
            selected.jump(0);
            selected.playing = false;
        } else if buttons.play().pressed() {
            #[cfg(feature = "controller")]
            {
                selected.playing = self.cues[self.focus].play(selected.playing);
            }
            #[cfg(not(feature = "controller"))]
            {
                selected.playing = !selected.playing;
            }
        }
        #[cfg(feature = "controller")]
        if buttons.play().pressed() || buttons.rec().pressed() {
            self.follow_transport();
        }
        if !browsing && buttons[Id::Sel].pressed() {
            self.fx.enabled = !self.fx.enabled;
        }

        // Recompute both platters from levels every sweep. Opposite keys
        // cancel, and releasing either restores the direction still held.
        let direction = |[left, right]: [PianoKey; 2]| {
            i8::from(scan.is_down(right)).saturating_sub(i8::from(scan.is_down(left)))
        };
        for (i, deck) in self.decks.iter_mut().enumerate() {
            #[cfg(feature = "browser")]
            if deck.usb && deck.usb_audio != crate::stream::State::Ready {
                deck.scrub = 0;
                deck.nudge = 0;
                continue;
            }
            deck.scrub = direction(WHITE[i]);
            deck.nudge = direction(BLACK[i]);
        }

        let home = buttons[Id::Home].is_down();
        #[cfg(feature = "browser")]
        let home = self.browser.diagnostics(home);
        self.diagnostics = !browsing && home;
        // Let the player choose when to restore the far deck after a
        // disconnect. An automatic return could unmute a cued record.
        #[cfg(feature = "controller")]
        if buttons[Id::Lfo].pressed() {
            crate::controller::crossfade(self, 64);
        } else if !browsing && self.bank == Bank::Mix {
            // Move eight MIDI units from the last physical or panel position.
            // Treat the right stop as 128 on the way back so both ends
            // are exactly eight detents from the center at 64.
            let ticks = selection;
            if ticks != 0 {
                let from = if self.crossfader == 127 {
                    128
                } else {
                    self.crossfader
                };
                crate::controller::crossfade(self, turn_bounded(from, ticks, 8, 0..=127));
            }
        }
        self.overview = buttons[Id::Glo].is_on();

        let [k1, k2, k3, k4] = Encoder::KNOBS.map(turn);
        match self.bank {
            Bank::Mix => {
                // Do not let a turn from the unlink sweep replace the
                // restored tempo. Both channel gains stay live.
                let frozen = was_synced || self.sync_active();
                self.decks[0].mix(if frozen { 0 } else { k1 }, k2);
                self.decks[1].mix(if frozen { 0 } else { k4 }, k3);
            }
            Bank::Fx | Bank::Edit => {
                self.fx.division = turn_bounded(self.fx.division, k2, 1, 0..=4);
                self.fx.depth = turn_bounded(self.fx.depth, k3, 5, 0..=100);
                if self.bank == Bank::Fx {
                    self.decks[0].effect(k1);
                    self.decks[1].effect(k4);
                } else if k1 % 2 != 0 || k4 % 2 != 0 {
                    // Either outside knob switches both inserts. Simultaneous
                    // turns count once, so a two-handed edit cannot cancel itself.
                    self.pending = match self.pending {
                        Channel::Filter => Channel::Reverb,
                        Channel::Reverb => Channel::Filter,
                    };
                }
            }
        }

        if leaving {
            if !fx {
                // Reset both amounts to dry only on a type change. A
                // negative filter setting is not a valid reverb level.
                for deck in &mut self.decks {
                    if deck.channel != self.pending {
                        #[cfg(feature = "controller")]
                        {
                            deck.other_amount = 0;
                        }
                        deck.channel = self.pending;
                        deck.amount = 0;
                    }
                }
            }
            self.bank = Bank::Fx;
        }
        #[cfg(feature = "browser")]
        if buttons[Id::Home].pressed() {
            self.bank = Bank::Mix;
            #[cfg(feature = "controller")]
            {
                self.modes.implicit = false;
            }
        }
    }

    /// One PWM sample per complete sweep, independent of LCD traffic.
    pub fn leds(&self, lights: &mut ButtonLights, tick: u32) -> Leds {
        let mut leds = Leds::default();
        #[cfg(feature = "browser")]
        let tick = self.startup.lamp_tick(tick);
        lights.apply(&self.buttons(), &mut leds, tick);
        // The two-second recovery chord is available on every page.
        leds.set(Button::OctaveDown, true);
        leds.set(Button::OctaveUp, true);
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
    use Encoder::{Algorithm, Knob1, Knob2, Knob3, Knob4, Presets, Select};
    use fm1_controls::PlayLedState;

    // Supply simultaneous switch edges, held piano keys, and encoder turns.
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
    fn overview_toggles_once_per_press_and_stays_available() {
        let mut c = Controls::new();
        let glo = [Button::Glo.into()];
        c.scan(&Scan::from_switches(&[], &glo));
        c.scan(&Scan::from_switches(&glo, &glo));
        assert!(!c.overview);
        assert!(c.buttons()[Id::Glo].available());
        c.scan(&Scan::from_switches(&glo, &[]));
        c.scan(&Scan::from_switches(&[], &glo));
        assert!(c.overview);
        assert!(c.buttons()[Id::Glo].is_on());
    }

    #[cfg(feature = "controller")]
    #[test]
    fn select_moves_the_shared_crossfader_and_lfo_wins_a_simultaneous_turn() {
        let mut c = Controls::new();
        for (ticks, position, gains) in [
            (-8, 0, [128, 0]),
            (8, 64, [128, 128]),
            (8, 127, [0, 128]),
            (-8, 64, [128, 128]),
        ] {
            sweep(&mut c, &[], &[], &[(Select, ticks)]);
            assert_eq!(c.crossfader, position);
            assert_eq!(c.decks.map(|d| d.cross), gains);
            assert_eq!(c.buttons()[Id::Lfo].available(), position != 64);
        }

        crate::controller::crossfade(&mut c, 37);
        sweep(&mut c, &[Button::Fx], &[], &[(Select, 1), (Presets, 1)]);
        assert_eq!(c.bank, Bank::Fx);
        assert_eq!((c.crossfader, c.focus, c.fx.route), (37, 1, Route::B));
        sweep(&mut c, &[Button::Fx], &[], &[]);
        sweep(&mut c, &[Button::Lfo], &[], &[(Select, -1)]);
        assert_eq!(c.crossfader, 64);
        assert!(!c.buttons()[Id::Lfo].available());
    }

    #[cfg(feature = "browser")]
    #[test]
    fn presets_is_live_in_the_library_only_after_setup() {
        let mut c = Controls::boot();
        sweep(&mut c, &[], &[], &[(Presets, 1)]);
        assert_eq!((c.focus, c.crossfader), (0, 64));
        sweep(&mut c, &[Button::Home], &[], &[]);
        sweep(&mut c, &[Button::Sel], &[], &[]);
        assert!(c.browser.open);
        sweep(&mut c, &[], &[], &[(Presets, 1), (Select, -1)]);
        assert_eq!((c.focus, c.crossfader), (1, 64));
        assert!(c.browser.open);
    }

    #[cfg(feature = "browser")]
    #[test]
    fn seq_matches_the_other_motor_without_moving_cues_or_stealing_gain() {
        use fm1_controls::buttons::Animation;
        let mut c = Controls::new();
        for (i, bpm) in [12_825, 13_000].into_iter().enumerate() {
            assert!(c.load_usb(i));
            c.decks[i].usb_audio = crate::stream::State::Ready;
            c.decks[i].seek = [100, 3456][i];
            c.set_bpm(i, bpm);
        }
        let positions = c.decks.map(|d| (d.cue, d.seek));
        sweep(
            &mut c,
            &[Button::Play],
            &[],
            &[(Presets, -1), (Knob1, 15), (Knob4, -31)],
        );
        assert_eq!(c.buttons()[Id::Seq].animation(), Some(Animation::Dim));
        // B should follow 128.25 * 1.015 = 130.17375 BPM. A held
        // nudge changes the live speed but never the persistent target.
        sweep(&mut c, &[Button::Seq], &[54], &[(Presets, 1), (Select, -2)]);
        assert_eq!((c.focus, c.crossfader), (1, 48));
        assert_eq!(c.buttons()[Id::Seq].animation(), Some(Animation::Steady));
        assert_eq!(c.decks.map(|d| d.pitch), [15, 1]);
        assert_eq!(c.decks[0].motor_rate(), 975);
        assert_eq!(c.decks.map(|d| d.bpm_tenths(0)), [1302; 2]);
        assert_eq!(c.decks.map(|d| (d.cue, d.seek)), positions);
        assert_eq!(c.decks.map(|d| d.playing), [true, false]);
        for (rate48, unity) in [(false, 65_510.), (true, 71_303.)] {
            let expected = unity * 130.17375 / 130.;
            let step = f64::from(c.decks[1].source_step(rate48));
            assert!((step - expected).abs() <= 0.5);
        }
        sweep(
            &mut c,
            &[],
            &[],
            &[(Knob1, -30), (Knob2, 3), (Knob3, -5), (Knob4, 80)],
        );
        assert_eq!(c.decks.map(|d| (d.pitch, d.gain)), [(15, 76), (1, 60)]);
        sweep(&mut c, &[Button::Seq], &[], &[(Presets, -1), (Knob4, 6)]);
        assert!(!c.sync_active());
        assert_eq!(c.decks.map(|d| d.pitch), [15, -31]);
        assert_eq!(c.decks.map(|d| (d.cue, d.seek)), positions);
        sweep(&mut c, &[], &[], &[(Knob1, 1), (Knob4, -1)]);
        assert_eq!(c.decks.map(|d| d.pitch), [16, -32]);
    }

    #[cfg(feature = "browser")]
    #[test]
    fn sync_requires_usable_tempos_and_expires_only_on_an_accepted_replacement() {
        let mut c = Controls::new();
        for i in 0..2 {
            assert!(c.load_usb(i));
            c.decks[i].usb_audio = crate::stream::State::Ready;
        }
        c.set_bpm(0, 12_000);
        c.estimate_bpm(0, 14_000);
        c.decks[0].playing = true;
        assert!(c.buttons()[Id::Seq].available());
        c.estimate_bpm(1, 12_961);
        c.toggle_sync(0);
        assert!(!c.sync_active(), "do not clamp a false match");
        assert_eq!(c.sync_notice.1, Some(SyncUnavailable::Range));
        c.estimate_bpm(1, 12_960);
        c.toggle_sync(0);
        assert_eq!(c.sync_notice.1, None);
        assert_eq!(c.decks[0].pitch, 80);
        c.estimate_bpm(1, 12_635);
        assert_eq!(c.decks[1].bpm_tenths(12_635), 1296);
        c.decks[1].jump(1024);
        assert!(c.sync_active());
        assert!(!c.load_usb(0));
        assert!(c.sync_active());
        assert!(c.load_usb(1));
        assert_eq!(c.decks[0].pitch, 0);
        assert!(!c.sync_active());
        c.decks[1].usb_audio = crate::stream::State::Ready;
        assert!(c.buttons()[Id::Seq].available());
        c.set_bpm(1, 11_040);
        c.toggle_sync(0);
        assert_eq!(c.decks[0].pitch, -80);
        c.clear_usb();
        assert!(!c.sync_active());
        assert_eq!(c.decks[0].pitch, 0);
    }

    #[cfg(feature = "browser")]
    #[test]
    fn transport_follows_the_new_focus_even_on_the_presets_sweep() {
        let mut c = Controls::boot();
        sweep(&mut c, &[Button::Home], &[], &[]);
        assert!(!c.buttons().play().available());
        assert!(!c.buttons().rec().available());
        assert!(!c.buttons()[Id::Edit].available());
        assert!(!c.buttons()[Id::Arp].available());
        c.decks[1].usb_audio = crate::stream::State::Ready;
        sweep(&mut c, &[Button::Play], &[], &[(Presets, 1)]);
        assert!(c.decks[1].playing);
        assert_eq!(c.buttons().play().color(), PlayColor::Green);
        sweep(&mut c, &[Button::Play], &[], &[(Presets, -1)]);
        assert!(!c.buttons().play().available());
        assert!(!c.decks[0].playing);
        assert!(c.decks[1].playing);
    }

    #[cfg(feature = "key-lock")]
    #[test]
    fn key_lock_follows_focus_and_leaves_both_tempo_knobs_live() {
        use crate::stream::State;
        use fm1_controls::buttons::{Animation, DimPwm};
        let mut c = Controls::boot();
        assert!(!c.buttons()[Id::Edit].available());
        sweep(&mut c, &[Button::Home], &[], &[]);
        assert!(c.load_usb(1));
        assert!(!c.buttons()[Id::Edit].available());
        c.decks[1].usb_audio = State::Ready;
        assert_eq!(c.focus, 1);
        assert!(c.decks[1].key_lock);
        assert_eq!(c.buttons()[Id::Edit].animation(), Some(Animation::Steady));
        sweep(&mut c, &[Button::Edit], &[], &[]);
        sweep(&mut c, &[], &[], &[(Presets, -1)]);
        // Focus and re-engage B from an empty A in one sweep.
        sweep(
            &mut c,
            &[Button::Edit],
            &[],
            &[(Presets, 1), (Algorithm, i8::MIN), (Knob1, 3), (Knob4, -2)],
        );
        assert_eq!(c.decks.map(|d| d.pitch), [3, -2]);
        assert_eq!(
            c.decks.map(|d| (d.key_lock, d.semitones)),
            [(false, 0), (true, -2)]
        );
        let mut lights = ButtonLights::default();
        assert!(c.leds(&mut lights, 0).is_on(Button::Edit));
        // Holding a toggle across a scan never retriggers it.
        let held = [Button::Edit.into()];
        c.scan(&Scan::from_switches(&held, &held));
        assert!(c.decks[1].key_lock);
        sweep(&mut c, &[Button::Edit], &[], &[(Presets, -1)]);
        assert!(!c.buttons()[Id::Edit].available());
        assert!(!c.decks[0].key_lock);

        assert!(c.load_usb(0));
        c.decks[0].usb_audio = State::Ready;
        assert_eq!(c.buttons()[Id::Edit].animation(), Some(Animation::Steady));
        sweep(&mut c, &[Button::Edit], &[], &[]);
        assert_eq!(c.buttons()[Id::Edit].animation(), Some(Animation::Dim));
        let mut dim = DimPwm::default();
        let mut lights = ButtonLights::default();
        for _ in 0..12 {
            assert_eq!(c.leds(&mut lights, 0).is_on(Button::Edit), dim.sample());
        }
        sweep(&mut c, &[Button::Edit], &[], &[(Algorithm, i8::MAX)]);
        assert_eq!(c.buttons()[Id::Edit].animation(), Some(Animation::Steady));
        assert_eq!(c.decks.map(|d| d.semitones), [2, -2]);
        sweep(&mut c, &[Button::Edit], &[], &[(Algorithm, -1)]);
        assert_eq!(
            c.decks.map(|d| (d.key_lock, d.semitones)),
            [(false, 2), (true, -2)]
        );
        assert!(c.load_usb(1));
        assert_eq!(
            c.decks.map(|d| (d.key_lock, d.semitones)),
            [(false, 2), (true, 0)]
        );
    }

    #[cfg(feature = "key-lock")]
    #[test]
    fn key_lock_does_not_claim_rescan_or_fx_and_disables_on_fault() {
        let mut c = Controls::new();
        assert!(c.load_usb(0));
        c.decks[0].usb_audio = crate::stream::State::Ready;
        sweep(&mut c, &[], &[], &[(Algorithm, 1)]);
        let decks = c.decks;
        assert!(decks[0].key_lock);
        sweep(&mut c, &[Button::Sel], &[], &[]);
        sweep(&mut c, &[Button::Arp], &[], &[(Algorithm, -1)]);
        assert_eq!(c.browser.pop(), Some(crate::browser::Command::Rescan));
        sweep(&mut c, &[Button::Home, Button::Arp], &[], &[]);
        sweep(&mut c, &[Button::Fx, Button::Arp], &[], &[(Algorithm, 1)]);
        assert_eq!(c.fx.beat, Beat::Spiral);
        assert!(!c.buttons()[Id::Arp].available());
        sweep(&mut c, &[Button::Fx, Button::Edit], &[], &[]);
        assert!(c.buttons()[Id::Edit].available());
        c.key_fault = true;
        assert!(!c.buttons()[Id::Edit].available());
        sweep(&mut c, &[Button::Edit], &[], &[(Algorithm, 1)]);
        assert_eq!(c.decks, decks);
        sweep(&mut c, &[Button::Sel], &[], &[]);
        assert!(c.buttons()[Id::Arp].available(), "rescan still works");
        assert!(c.load_usb(1));
        assert!(!c.decks[1].key_lock, "a load must not re-arm a failed FFT");
    }

    #[test]
    fn both_platters_are_live_independent_of_focus_and_transport() {
        let mut c = Controls::new();
        sweep(&mut c, &[Button::Play], &[53, 78], &[]);
        assert_eq!((c.decks[0].scrub, c.decks[1].nudge), (-1, 1));
        let mut lights = ButtonLights::default();
        let leds = c.leds(&mut lights, 0);
        assert!(leds.is_on(PianoKey::WHITE[0]));
        assert!(leds.is_on(PianoKey::BLACK[10]));
        assert_eq!(leds.play(), PlayLedState::Green);

        sweep(&mut c, &[], &[53, 55, 75, 78], &[(Presets, 2)]);
        assert_eq!((c.decks[0].scrub, c.decks[1].nudge), (0, 0));
        assert_eq!(c.leds(&mut lights, 1).play(), PlayLedState::Red);
        sweep(&mut c, &[Button::Play], &[55, 75], &[]);
        assert_eq!((c.decks[0].scrub, c.decks[1].nudge), (1, -1));
        assert!(c.decks.iter().all(|d| d.playing));

        sweep(&mut c, &[], &[54, 79], &[]);
        assert_eq!((c.decks[0].nudge, c.decks[1].scrub), (-1, 1));
        sweep(&mut c, &[Button::Rec], &[56, 77], &[(Presets, -1)]);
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
        assert_eq!(c.focus, 0);
        assert_eq!(c.fx.route, Route::B);
        assert_eq!(c.fx.beat, Beat::Spiral);
        assert_eq!((c.fx.enabled, c.fx.division, c.fx.depth), (true, 4, 25));
        assert_eq!(c.decks.map(|d| d.amount), [-8, 8]);
        assert!(c.buttons()[Id::Sel].available());

        let live = c.decks;
        sweep(&mut c, &[Button::Fx, Button::Glo, Button::Home], &[], &[]);
        assert_eq!(c.bank, Bank::Mix);
        assert!(c.diagnostics);
        assert!(c.buttons()[Id::Glo].available());
        assert!(!c.buttons()[Id::Glo].is_on());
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
        assert_eq!(c.pending, Channel::Reverb);
        assert_eq!(c.fx.beat, Beat::Echo);
        assert!(c.buttons()[Id::Edit].available());
        assert_eq!(c.decks, before);
        sweep(&mut c, &[Button::Fx], &[], &[(Knob4, 1)]);
        assert_eq!(c.decks, before);

        sweep(&mut c, &[Button::Edit], &[], &[(Knob2, 1)]);
        sweep(&mut c, &[Button::Play], &[53], &[(Algorithm, 1)]);
        sweep(&mut c, &[Button::Edit], &[53], &[(Knob4, 1)]);
        assert_eq!(c.bank, Bank::Fx);
        let [a, b] = c.decks;
        assert_eq!(
            (c.fx.beat, c.fx.enabled, c.fx.division),
            (Beat::Spiral, true, 3)
        );
        assert_eq!(
            (a.channel, a.amount, a.scrub, a.playing),
            (Channel::Reverb, 0, -1, true)
        );
        assert_eq!((b.channel, b.amount), (Channel::Reverb, 0));
        sweep(&mut c, &[], &[], &[(Knob1, 4), (Knob4, 15)]);
        assert_eq!(c.decks.map(|d| d.amount), [8, 30]);
        sweep(&mut c, &[Button::Edit], &[], &[(Knob1, 1), (Knob4, 1)]);
        assert_eq!(c.pending, Channel::Filter);
        sweep(&mut c, &[Button::Edit], &[], &[]);
        assert_eq!(
            c.decks.map(|d| (d.channel, d.amount)),
            [(Channel::Filter, 0); 2]
        );
    }

    #[test]
    fn master_route_is_independent_of_transport_and_algorithm() {
        let mut c = Controls::new();
        sweep(&mut c, &[], &[], &[(Presets, 1)]);
        sweep(
            &mut c,
            &[Button::Fx, Button::Play],
            &[],
            &[(Select, 7), (Algorithm, -1)],
        );
        assert_eq!((c.focus, c.decks[1].playing), (1, true));
        assert_eq!((c.fx.route, c.fx.beat), (Route::Master, Beat::Slicer));
        sweep(
            &mut c,
            &[],
            &[],
            &[(Select, -1), (Algorithm, 1), (Knob2, -1), (Knob3, 2)],
        );
        assert_eq!(
            (c.fx.route, c.fx.beat, c.fx.division, c.fx.depth),
            (Route::B, Beat::Echo, 1, 45)
        );
        sweep(&mut c, &[Button::Sel], &[], &[(Select, -7), (Algorithm, 2)]);
        assert_eq!(
            (c.fx.enabled, c.fx.route, c.fx.beat),
            (true, Route::A, Beat::Flanger)
        );
        assert_eq!(c.focus, 1);
        sweep(&mut c, &[Button::Fx], &[], &[]);
        sweep(&mut c, &[], &[], &[(Presets, -1)]);
        assert_eq!((c.focus, c.fx.route), (0, Route::A));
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
        assert_eq!(c.decks.map(|d| d.amount), [-50, 50]);
        assert_eq!((c.fx.division, c.fx.depth), (4, 0));
        sweep(&mut c, &[], &[], &[(Knob1, 25), (Knob4, -25)]);
        assert_eq!(c.decks.map(|d| d.amount), [0, 0]);
    }
}
